use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use tokio::{
    sync::{
        broadcast::{self, error::RecvError},
        mpsc, watch,
    },
    time::sleep,
};
use uuid::Uuid;

use crate::{
    attention::{Attention, Feed, Source, Tab, Why},
    chats::{self, Chat, Chats, Duty, Lifecycle},
    cloud_hosts::CloudHosts,
    config::{Agent, Config, Rig},
    epics::{Author, Call, Continuation, Epic, Epics, Event, Keep, Pause, Review, Run, Schedule, Status},
    git,
    holder::Owner,
    projects::{Kind, Project, Projects, Role, Worktree},
    snapshots::Snapshots,
    templates::{REMEDIATOR, RESOLVER, REVIEWER, TICKET},
    terminals::Terminals,
    usage::{Reading, Usage},
    website_access::Grants,
};

mod drawer;
mod landing;
mod loss;
mod submodules;
mod worktrees;
pub(crate) use submodules::checked_out;
pub(crate) use worktrees::{branch_spec, discard_warning};

pub use worktrees::Refusal;

const TAIL: usize = 40;

/// The loop: Runs that start Tickets in their own worktrees, take their Verdicts, and merge them one at a time, then
/// review the Epic branch and remediate what the Review finds.
pub struct Runs {
    data_dir: PathBuf,
    storage: crate::storage::Storage,
    worktrees: String,
    epics: Arc<Epics>,
    chats: Arc<Chats>,
    terminals: Arc<Terminals>,
    projects: Arc<Projects>,
    cloud_hosts: Arc<CloudHosts>,
    config: watch::Receiver<Arc<Config>>,
    attention: Arc<Feed>,
    usage: Arc<Usage>,
    snapshots: Arc<Snapshots>,
    grants: Arc<Grants>,
    starting: Arc<Mutex<HashSet<(String, Slot)>>>,
    moving_drawer: tokio::sync::Mutex<()>,
    cutting: tokio::sync::Mutex<()>,
    merges: mpsc::UnboundedSender<String>,
    schedule: mpsc::UnboundedSender<String>,
    views: Mutex<HashMap<Uuid, (Option<String>, Vec<String>)>>,
    common_dirs: Mutex<HashMap<String, PathBuf>>,
}

impl Runs {
    /// Matches Claims to the Chats restored before it, then starts the merge queue and the Runs' scheduling,
    /// picking up whatever was left merging, uncleaned or unscheduled when the server last stopped.
    pub fn new(
        data_dir: &Path,
        epics: Arc<Epics>,
        chats: Arc<Chats>,
        terminals: Arc<Terminals>,
        projects: Arc<Projects>,
        cloud_hosts: Arc<CloudHosts>,
        config: watch::Receiver<Arc<Config>>,
        attention: Arc<Feed>,
        usage: Arc<Usage>,
        snapshots: Arc<Snapshots>,
        grants: Arc<Grants>,
    ) -> io::Result<Arc<Self>> {
        let utf8 = |path: PathBuf| path.into_os_string().into_string().map_err(|_| io::Error::other("a path is not UTF-8"));
        let (merges, queued) = mpsc::unbounded_channel();
        let (schedule, scheduled) = mpsc::unbounded_channel();
        let lifecycle = chats.lifecycle();
        let runs = Arc::new(Self {
            data_dir: data_dir.to_owned(),
            storage: crate::storage::Storage::new(data_dir),
            worktrees: utf8(crate::paths::canonicalize(data_dir)?.join("worktrees"))?,
            epics,
            chats,
            terminals,
            projects,
            cloud_hosts,
            config,
            attention,
            usage,
            snapshots,
            grants,
            starting: Arc::default(),
            moving_drawer: tokio::sync::Mutex::new(()),
            cutting: tokio::sync::Mutex::new(()),
            merges,
            schedule,
            views: Mutex::default(),
            common_dirs: Mutex::default(),
        });
        runs.reconcile();
        tokio::spawn(Arc::clone(&runs).merge_queued(queued));
        tokio::spawn(Arc::clone(&runs).schedule(scheduled, lifecycle));
        for slug in runs.epics.slugs() {
            let _ = runs.merges.send(slug);
        }
        Ok(runs)
    }

    /// Flags every in-progress Ticket whose Chat did not come back with the server, keeping its Claim and worktree,
    /// and every merging one whose Resolver did not, keeping its merge in progress and the merges after it waiting.
    fn reconcile(&self) {
        let live: HashSet<String> = self.chats.list().into_iter().map(|chat| chat.id).collect();
        for slug in self.epics.slugs() {
            let Ok(epic) = self.epics.get(&slug) else { continue };
            for (&number, ticket) in &epic.tickets {
                let chat = match ticket.status {
                    Status::InProgress if !ticket.releasing => ticket.claim.as_ref().map(|claim| &claim.chat),
                    Status::Merging => ticket.resolver.as_ref(),
                    _ => None,
                };
                let Some(chat) = chat.filter(|chat| !live.contains(*chat)) else { continue };
                if ticket.attention.is_none() {
                    let lost = Event::RestoreFailed { ticket: number, chat: chat.clone() };
                    if let Err(error) = self.epics.record(&slug, lost) {
                        eprintln!("cannot flag {slug}/{number}'s missing Chat: {error}");
                    }
                }
            }
            let Some(review) = epic.reviewing() else { continue };
            let remediator = review.remediator.iter().filter_map(|remediator| remediator.chat.as_deref());
            for chat in review.reviewers.iter().filter_map(|reviewer| reviewer.chat.as_deref()).chain(remediator) {
                let reason = format!("Its Chat {chat} did not come back when Stampede restarted.");
                if let Some(lost) = abandon(review, chat, reason).filter(|_| !live.contains(chat))
                    && let Err(error) = self.epics.record(&slug, lost)
                {
                    eprintln!("cannot give up on {slug}'s missing Chat {chat}: {error}");
                }
            }
        }
    }

    async fn schedule(self: Arc<Self>, mut scheduled: mpsc::UnboundedReceiver<String>, mut lifecycle: broadcast::Receiver<Lifecycle>) {
        let mut changes = self.epics.subscribe();
        {
            let mut projects = self.projects.subscribe();
            let mut chats = self.chats.subscribe();
            if projects.borrow().is_empty() && self.epics.slugs().is_empty() && !self.storage.exists() {
                tokio::select! {
                    _ = projects.wait_for(|list| !list.is_empty()) => {}
                    _ = chats.recv() => {}
                    _ = changes.recv() => {}
                }
            }
        }
        let mut readings = self.usage.subscribe();
        let mut config = self.config.clone();
        let mut called = BTreeMap::new();
        let mut closing = HashSet::new();
        let mut resets = BTreeMap::new();
        let mut slugs = self.epics.slugs();
        let mut maintenance = tokio::time::interval(Duration::from_secs(60));
        loop {
            for slug in slugs.drain(..) {
                self.release(&slug, &mut closing);
                if let Ok(epic) = self.epics.get(&slug) {
                    for ticket in epic.tickets.values().filter(|ticket| matches!(ticket.status, Status::Merged | Status::Skipped)) {
                        if let Some(claim) = &ticket.claim {
                            self.chats.end(&claim.chat);
                        }
                    }
                    for claim in epic.tickets.values().filter_map(|ticket| ticket.claim.as_ref()) {
                        self.limited(&claim.chat);
                    }
                }
                self.sweep(&slug).await;
                self.meter(&slug, &mut resets).await;
                self.continue_owed(&slug);
                self.recover(&slug);
                if self.fill(&slug) {
                    self.finish(&slug).await;
                }
                self.nest(&slug).await;
                self.call(&slug, &mut called).await;
            }
            let reset = resets.values().min().map(|&at: &u64| Duration::from_millis(at.saturating_sub(now())));
            tokio::select! {
                _ = maintenance.tick() => {
                    let storage = self.storage.clone();
                    let settings = self.config.borrow().storage.clone();
                    match tokio::task::spawn_blocking(move || storage.maintain(&settings)).await {
                        Ok(Ok(())) => {},
                        result => eprintln!("cannot maintain temporary storage: {result:?}"),
                    }
                    self.prune();
                    slugs = self.epics.slugs();
                },
                Ok(()) = readings.changed() => slugs = self.epics.slugs(),
                Ok(()) = config.changed() => slugs = self.epics.slugs(),
                () = sleep(reset.unwrap_or_default()), if reset.is_some() => slugs = resets.keys().cloned().collect(),
                Some(slug) = scheduled.recv() => slugs.push(slug),
                changed = changes.recv() => match changed {
                    Ok(slug) => slugs.push(slug),
                    Err(RecvError::Lagged(_)) => slugs = self.epics.slugs(),
                    Err(RecvError::Closed) => break,
                },
                event = lifecycle.recv() => match event {
                    Ok(event) => {
                        match &event {
                            Lifecycle::Ended(chat) => {
                                closing.remove(&chat.id);
                                self.released(chat);
                                self.abandoned(chat);
                            }
                            Lifecycle::Status(chat, chats::Status::Done) => self.limited(chat),
                            _ => {}
                        }
                        slugs.extend(self.epics.holding(event.chat()).or_else(|| self.epics.reviewed(event.chat())));
                        if matches!(event, Lifecycle::Status(_, chats::Status::Done) | Lifecycle::Ended(_))
                            && let Some(slug) = self.epics.resolving(event.chat())
                        {
                            let _ = self.merges.send(slug);
                        }
                    }
                    Err(RecvError::Lagged(_)) => {
                        closing.clear();
                        slugs = self.epics.slugs();
                        for slug in &slugs {
                            let _ = self.merges.send(slug.clone());
                        }
                    }
                    Err(RecvError::Closed) => break,
                },
            }
        }
    }

    fn recover(&self, slug: &str) {
        let Ok(epic) = self.epics.get(slug) else { return };
        for (&number, ticket) in &epic.tickets {
            let Some(chat) = epic.retryable_chat(ticket) else { continue };
            self.chats.retry_interrupted(chat, || {
                self.epics.record(slug, Event::TurnRetried { ticket: number, chat: chat.to_owned() }).is_ok()
            });
        }
    }

    fn fill(self: &Arc<Self>, slug: &str) -> bool {
        // Read starts first: a start records its outcome before it ends, so the Epic read next cannot miss it.
        let starting = self.starting(slug);
        let Ok(epic) = self.epics.get(slug) else { return false };
        let tickets = starting.iter().filter_map(|slot| match slot {
            Slot::Ticket(number) => Some(*number),
            _ => None,
        });
        let (rig, tickets) = match epic.schedule(tickets) {
            Schedule::Wait => return false,
            Schedule::Review(run) => return self.review(&epic, run, &starting),
            Schedule::Start { rig, tickets } => (rig, tickets),
        };
        for number in tickets {
            let Ok(starting) = Starting::new(self, slug, Slot::Ticket(number)) else { continue };
            let (runs, slug, rig) = (Arc::clone(self), slug.to_owned(), rig.to_owned());
            tokio::spawn(async move {
                if let Err(reason) = runs.take(&slug, number, &rig).await {
                    let storage_paused = runs.epics.get(&slug).is_ok_and(|epic| epic.run.as_ref()
                        .is_some_and(|run| matches!(run.paused, Some(Pause::Storage { .. }))));
                    if !storage_paused { runs.start_failed(&slug, number, reason); }
                }
                drop(starting);
            });
        }
        false
    }

    fn starting(&self, slug: &str) -> Vec<Slot> {
        self.starting.lock().unwrap().iter().filter(|(other, _)| other == slug).map(|&(_, slot)| slot).collect()
    }

    /// Steps a Run whose Tickets are all done through its Review: Reviewers up to its parallel limit, in the order it
    /// names them, then a Remediator once every Reviewer is done and a Finding awaits judgment. Says whether the Run has
    /// finished, which a Run without Reviewers does at once.
    fn review(self: &Arc<Self>, epic: &Epic, run: &Run, starting: &[Slot]) -> bool {
        let slug = &epic.slug;
        let Some(review) = epic.reviewing() else {
            let reviewable = !run.reviewers.is_empty() && epic.integration.is_some() && epic.tickets.values().all(|ticket| ticket.status.resolved());
            if reviewable && run.paused.is_none() && let Err(error) = self.epics.record(slug, Event::ReviewStarted) {
                eprintln!("cannot start {slug}'s Review: {error}");
            }
            return !reviewable;
        };
        if let Some(remediator) = &review.remediator {
            return remediator.done();
        }
        let reviewing = starting.iter().filter(|slot| matches!(slot, Slot::Reviewer(_))).count()
            + review.reviewers.iter().filter(|reviewer| !reviewer.done()).count();
        let begun = |number: &u32| review.reviewers.iter().any(|reviewer| reviewer.number == *number) || starting.contains(&Slot::Reviewer(*number));
        let waiting: Vec<u32> = (1..=run.reviewers.len() as u32).filter(|number| !begun(number)).collect();
        if waiting.is_empty() && reviewing == 0 {
            if !epic.findings.iter().any(|finding| finding.judgment.is_none()) {
                return true;
            }
            if run.paused.is_some() {
                return false;
            }
            let (Some(rig), Ok(starting)) = (run.remediator.clone(), Starting::new(self, slug, Slot::Remediator)) else { return false };
            let (runs, slug) = (Arc::clone(self), slug.to_owned());
            tokio::spawn(async move {
                if let Err(reason) = runs.start_remediator(&slug, &rig).await
                    && let Err(error) = runs.epics.record(&slug, Event::RemediationFailed { rig, reason })
                {
                    eprintln!("cannot record that {slug}'s Remediator did not start: {error}");
                }
                drop(starting);
            });
            return false;
        }
        if run.paused.is_some() {
            return false;
        }
        for number in waiting.into_iter().take((run.parallel as usize).saturating_sub(reviewing)) {
            let Ok(starting) = Starting::new(self, slug, Slot::Reviewer(number)) else { continue };
            let (runs, slug, rig) = (Arc::clone(self), slug.to_owned(), run.reviewers[number as usize - 1].clone());
            tokio::spawn(async move {
                if let Err(reason) = runs.start_reviewer(&slug, number, &rig).await {
                    let storage_paused = runs.epics.get(&slug).is_ok_and(|epic| epic.run.as_ref()
                        .is_some_and(|run| matches!(run.paused, Some(Pause::Storage { .. }))));
                    if !storage_paused && let Err(error) = runs.epics.record(&slug, Event::ReviewerFailed { reviewer: number, rig, reason }) {
                        eprintln!("cannot record that {slug}'s Reviewer {number} did not start: {error}");
                    }
                }
                drop(starting);
            });
        }
        false
    }

    /// Starts a Reviewer in its own worktree, detached at the Epic branch's head and set up as a Ticket's would be.
    async fn start_reviewer(&self, slug: &str, number: u32, rig: &str) -> Result<(), String> {
        let epic = self.epics.get(slug)?;
        let rig = self.rig(rig)?;
        let project = self.project(&epic).await?;
        if let Some(message) = self.storage_pressure(Path::new(&project.path)).await {
            let _ = self.epics.record(slug, Event::RunPaused { pause: Pause::Storage { message: message.clone() } });
            return Err(message);
        }
        let integration = epic.integration.clone().ok_or_else(|| format!("{slug} has no Integration Worktree to review"))?;
        let worktree = self.worktree(slug, &format!("review-{number}"));
        remove_worktree(&integration, Path::new(&worktree)).await;
        git::run_alone(&integration, &["worktree", "add", "--detach", &worktree, &epic_branch(slug)]).await?;
        let started = async {
            submodules::init(Path::new(&worktree), &integration)
                .await
                .map_err(|error| format!("Stampede could not check out the submodules of its worktree: {error}"))?;
            let place = format!("Reviewer {number}'s new worktree");
            run_setup(&self.storage, &self.config, epic.setup.as_deref().unwrap_or_default(), &worktree, &place).await?;
            let home = self.home(slug, &project, &worktree, Role::Reviewer(number));
            match self.chats.create(&home, Path::new(&worktree), &rig, None, Some(Duty::Reviewer)).await {
                Ok(chat) => Ok((home, chat)),
                Err(error) => {
                    if home.id != project.id {
                        self.close_project(&home.id);
                    }
                    Err(format!("Its Chat could not start: {error}."))
                }
            }
        };
        let (home, chat) = match started.await {
            Ok(started) => started,
            Err(error) => {
                remove_worktree(&integration, Path::new(&worktree)).await;
                return Err(error);
            }
        };
        let event = Event::ReviewerStarted { reviewer: number, rig: rig.name.clone(), chat: chat.id.clone(), worktree: PathBuf::from(&worktree) };
        if let Err(error) = self.epics.record(slug, event) {
            self.chats.close(&chat.id);
            if home.id != project.id {
                self.close_project(&home.id);
            }
            remove_worktree(&integration, Path::new(&worktree)).await;
            return Err(error);
        }
        self.chats.send_opening(&chat.id, &self.reviewer_prompt(&epic, number));
        Ok(())
    }

    /// Starts the Remediator in the Integration Worktree, where it fixes the Findings it accepts.
    async fn start_remediator(&self, slug: &str, rig: &str) -> Result<(), String> {
        let epic = self.epics.get(slug)?;
        let rig = self.rig(rig)?;
        let integration = epic.integration.as_deref().ok_or_else(|| format!("{slug} has no Integration Worktree to remediate"))?;
        let project = self.project(&epic).await?;
        let project = self.home(slug, &project, &integration.to_string_lossy(), Role::Integration);
        let chat = self.chats.create(&project, integration, &rig, None, Some(Duty::Remediator)).await.map_err(|error| format!("Its Chat could not start: {error}."))?;
        if let Err(error) = self.epics.record(slug, Event::RemediationStarted { rig: rig.name.clone(), chat: chat.id.clone() }) {
            self.chats.close(&chat.id);
            return Err(error);
        }
        self.chats.send_opening(&chat.id, &self.remediator_prompt(&epic));
        Ok(())
    }

    fn rig(&self, name: &str) -> Result<Rig, String> {
        let found = self.config.borrow().rigs.iter().find(|rig| rig.name == name).cloned();
        found.ok_or_else(|| format!("Its Rig {name} is no longer in the config."))
    }

    /// Ends the Chats of the Reviewers and the Remediator that are done once their turns end, and of the rest once their
    /// Run has ended, removing each Reviewer's worktree with its Chat.
    async fn sweep(&self, slug: &str) {
        let Ok(epic) = self.epics.get(slug) else { return };
        let Some(review) = &epic.review else { return };
        let live = self.chats.list();
        let idle = |chat: &Option<String>| chat.as_ref().is_none_or(|id| live.iter().all(|other| other.id != *id || other.status == chats::Status::Done));
        let over = |done: bool, chat: &Option<String>| if done { idle(chat) } else { review.ended };
        for reviewer in review.reviewers.iter().filter(|reviewer| over(reviewer.done(), &reviewer.chat)) {
            if let Some(chat) = &reviewer.chat {
                #[cfg(unix)]
                self.chats.end(chat);
                #[cfg(windows)]
                if self.chats.stop(chat).await.is_err() { self.chats.end(chat); }
            }
            if let (Some(worktree), Some(integration)) = (&reviewer.worktree, &epic.integration)
                && worktree.exists()
            {
                remove_worktree(integration, worktree).await;
            }
        }
        if let Some(chat) = review.remediator.as_ref().filter(|remediator| over(remediator.done(), &remediator.chat)).and_then(|remediator| remediator.chat.as_ref()) {
            self.chats.end(chat);
        }
    }

    /// Gives up on a Reviewer or the Remediator whose Chat stopped before it was done.
    fn abandoned(&self, chat: &Chat) {
        let Some(slug) = self.epics.reviewing(&chat.id) else { return };
        let Some(review) = self.epics.get(&slug).ok().and_then(|epic| epic.reviewing().cloned()) else { return };
        let Some(lost) = abandon(&review, &chat.id, format!("Its Chat {} stopped before it was done.", chat.id)) else { return };
        if let Err(error) = self.epics.record(&slug, lost) {
            eprintln!("cannot give up on {slug}'s Chat {}: {error}", chat.id);
        }
    }

    /// Stops the Chat of each Ticket going back to not started, once, or releases the Ticket now when it has none.
    fn release(&self, slug: &str, closing: &mut HashSet<String>) {
        let Ok(epic) = self.epics.get(slug) else { return };
        for (&number, ticket) in epic.tickets.iter().filter(|(_, ticket)| ticket.releasing) {
            let (Some(claim), Some(worktree)) = (&ticket.claim, &ticket.worktree) else { continue };
            if closing.insert(claim.chat.clone()) && !self.chats.end(&claim.chat) {
                closing.remove(&claim.chat);
                self.give_back(slug, number, Keep { worktree: worktree.clone(), agent: None, session: None });
            }
        }
    }

    /// Returns the in-progress Ticket a Chat held once that Chat has stopped, keeping its worktree and Agent session.
    fn released(&self, chat: &Chat) {
        let Some(slug) = self.epics.holding(&chat.id) else { return };
        let Ok(epic) = self.epics.get(&slug) else { return };
        let held = epic.tickets.iter().find(|(_, ticket)| ticket.claim.as_ref().is_some_and(|claim| claim.chat == chat.id));
        let Some((&number, ticket)) = held.filter(|(_, ticket)| ticket.status == Status::InProgress) else { return };
        let Some(worktree) = ticket.worktree.clone() else { return };
        self.give_back(&slug, number, Keep { worktree, agent: Some(chat.agent), session: chat.agent_session.clone() });
    }

    fn give_back(&self, slug: &str, number: u32, keep: Keep) {
        if let Err(error) = self.epics.record(slug, Event::Released { ticket: number, keep }) {
            eprintln!("cannot release {slug}/{number}: {error}");
        }
    }

    async fn take(&self, slug: &str, number: u32, rig: &str) -> Result<String, String> {
        let epic = self.epics.get(slug)?;
        let project = self.project(&epic).await?;
        let rig = epic.ticket(number)?.rig.as_deref().unwrap_or(rig);
        let found = self.config.borrow().rigs.iter().find(|other| other.name == rig).cloned();
        let rig = found.ok_or_else(|| format!("The Run's Rig {rig} is no longer in the config, so Stampede could not start a Chat."))?;
        self.begin(slug, number, &project, &rig, true).await
    }

    /// Flags a Ticket the live Run could not start, unless its failed Setup Command already has, so the Run moves on.
    fn start_failed(&self, slug: &str, number: u32, reason: String) {
        let unflagged = self.epics.get(slug).is_ok_and(|epic| {
            epic.run.is_some() && epic.tickets.get(&number).is_some_and(|ticket| ticket.attention.is_none())
        });
        if unflagged && let Err(error) = self.epics.record(slug, Event::StartFailed { ticket: number, reason }) {
            eprintln!("cannot flag {slug}/{number}: {error}");
        }
    }

    /// Records that the Run has finished, and pushes to every browser not showing its Epic.
    async fn finish(&self, slug: &str) {
        if let Err(error) = self.epics.record(slug, Event::RunFinished) {
            return eprintln!("cannot finish {slug}'s Run: {error}");
        }
        self.push(slug, chats::Status::Done).await;
    }

    async fn push(&self, slug: &str, status: chats::Status) {
        if let Ok(item) = self.item(slug, status).await {
            self.attention.call(item, self.showing(slug), None);
        }
        if self.shown(slug) {
            let _ = self.epics.record(slug, Event::Viewed);
        }
    }

    async fn meter(&self, slug: &str, resets: &mut BTreeMap<String, u64>) {
        resets.remove(slug);
        let Ok(epic) = self.epics.get(slug) else { return };
        let Some(run) = epic.run.as_ref().filter(|run| !epic.archived && run.paused != Some(Pause::User)) else { return };
        let project = epic.project.parent().unwrap_or(&epic.project);
        let over = self.storage_pressure(project).await.map(|message| Pause::Storage { message }).or_else(|| self.over(&epic, run));
        let recorded = match (&run.paused, &over) {
            (None, Some(pause)) => match self.epics.record(slug, Event::RunPaused { pause: pause.clone() }) {
                Ok(()) => {
                    self.push(slug, chats::Status::Waiting).await;
                    Ok(())
                }
                error => error,
            },
            (Some(Pause::Storage { .. }), Some(Pause::Storage { .. })) => Ok(()),
            (Some(paused), Some(pause)) if paused != pause => self.epics.record(slug, Event::RunPaused { pause: pause.clone() }),
            (Some(_), None) => self.epics.record_if(slug, Event::RunResumed, |epic| match epic.run.as_ref().and_then(|run| run.paused.as_ref()) {
                Some(Pause::Usage { .. } | Pause::Storage { .. }) => Ok(()),
                _ => Err(format!("{slug}'s Run is no longer paused for usage")),
            }),
            _ => Ok(()),
        };
        if let Err(error) = recorded {
            eprintln!("cannot pause or resume {slug}'s Run for usage: {error}");
        }
        if let Some(Pause::Usage { resets_at: Some(at), .. }) = over {
            resets.insert(slug.to_owned(), at);
        }
    }

    async fn storage_pressure(&self, project: &Path) -> Option<String> {
        let storage = self.storage.clone();
        let project = project.to_owned();
        let minimum = self.config.borrow().storage.min_free_gib;
        match tokio::task::spawn_blocking(move || storage.pressure(&project, minimum)).await {
            Ok(Ok(message)) => message,
            result => Some(format!("Could not check available disk space: {result:?}")),
        }
    }

    fn over(&self, epic: &Epic, run: &Run) -> Option<Pause> {
        let config = self.config.borrow();
        let mut names: Vec<&str> = epic.tickets.values().filter(|ticket| !ticket.status.resolved()).map(|ticket| {
            ticket.claim.as_ref().map(|claim| claim.rig.as_str()).or(ticket.rig.as_deref()).unwrap_or(&run.rig)
        }).collect();
        if names.is_empty() {
            names.extend(reviewing_rigs(epic, run));
        }
        let agents: Vec<_> = names.into_iter().filter_map(|name| config.rigs.iter().find(|rig| rig.name == name).map(|rig| rig.agent)).collect();
        usage_pause(run.paused.as_ref(), &agents, &self.usage.readings(), config.pause_at, now())
    }

    fn limited(&self, chat: &str) {
        let Some(slug) = self.epics.holding(chat) else { return };
        let Some(turn) = self.chats.cut_off(chat) else { return };
        let holds = |epic: &Epic| {
            let held = epic.tickets.iter().find(|(_, ticket)| ticket.claim.as_ref().is_some_and(|claim| claim.chat == chat));
            match held {
                Some((&number, ticket)) if ticket.status == Status::InProgress && !ticket.releasing => Ok(number),
                _ => Err(format!("{chat} holds no in-progress Ticket")),
            }
        };
        let Ok(number) = self.epics.get(&slug).and_then(|epic| holds(&epic)) else { return };
        if self.epics.get(&slug).is_ok_and(|epic| {
            epic.run.is_none()
                || epic.tickets[&number].claim.as_ref().is_some_and(|claim| claim.cut_turn.as_ref() == Some(&turn))
        }) {
            return;
        }
        if let Err(error) = self.epics.record_if(&slug, Event::TurnCut { ticket: number, turn }, |epic| holds(epic).map(drop)) {
            eprintln!("cannot owe {slug}/{number}'s Chat a continue: {error}");
        }
    }

    fn continue_owed(&self, slug: &str) {
        let Ok(epic) = self.epics.get(slug) else { return };
        for (&number, ticket) in epic.tickets.iter().filter(|(_, ticket)| ticket.status == Status::InProgress && !ticket.releasing) {
            let Some(claim) = &ticket.claim else { continue };
            let (Some(Continuation::Due), Some(turn)) = (claim.continuation, &claim.cut_turn) else { continue };
            let still = |epic: &Epic| {
                let held = &epic.tickets[&number];
                if !epic.archived && epic.run.as_ref().is_some_and(|run| run.paused.is_none()) && !held.releasing
                    && held.claim.as_ref().is_some_and(|now| now.chat == claim.chat && now.continuation == Some(Continuation::Due))
                {
                    Ok(())
                } else {
                    Err(format!("{slug}/{number}'s Chat is no longer owed that continue"))
                }
            };
            self.chats.continue_cut_off(&claim.chat, turn, || {
                self.epics.record_if(slug, Event::TurnContinued { ticket: number }, still).is_ok()
            });
            if self.chats.cut_off(&claim.chat).as_ref() != Some(turn) {
                let _ = self.epics.record_if(slug, Event::TurnContinued { ticket: number }, |epic| {
                    if epic.tickets[&number].claim.as_ref().is_some_and(|now| now.chat == claim.chat && now.continuation.is_some()) {
                        Ok(())
                    } else {
                        Err("No continuation is pending".to_owned())
                    }
                });
            }
        }
    }

    async fn call(&self, slug: &str, called: &mut BTreeMap<String, Attention>) {
        let epic = self.epics.get(slug).ok().filter(|epic| !epic.archived);
        let call = epic.as_ref().and_then(|epic| epic.call.as_ref());
        let call = if call.is_some() && self.shown(slug) && self.epics.record(slug, Event::Viewed).is_ok() { None } else { call };
        let item = match call {
            None => None,
            Some(call) => {
                let (status, since, why, failed) = match call {
                    Call::Finished { at } => (chats::Status::Done, *at, "Run finished · ready to land".to_owned(), false),
                    Call::Paused { at } => {
                        let reason = match epic.as_ref().and_then(|epic| epic.run.as_ref()).and_then(|run| run.paused.as_ref()) {
                            Some(Pause::User) => "by hand".to_owned(),
                            Some(Pause::Storage { message }) => message.clone(),
                            Some(Pause::Usage { resets_at, .. }) => match resets_at {
                                Some(reset) => format!("usage ran out · resets {}", chats::resets_utc(*reset, *at)),
                                None => "usage ran out".to_owned(),
                            },
                            None => String::new(),
                        };
                        (chats::Status::Waiting, *at, format!("Run paused · {reason}"), false)
                    }
                    Call::LandingRefused { at, reason } => (chats::Status::Waiting, *at, reason.clone(), true),
                };
                let Ok(mut item) = self.item(slug, status).await else { return };
                item.since = Some(since);
                item.why = Some(Why { text: chats::short_line(&why), code: None });
                item.failed = failed;
                Some(item)
            }
        };
        if item.as_ref() == called.get(slug) { return }
        match item {
            None => { called.remove(slug); }
            Some(item) => { called.insert(slug.to_owned(), item); }
        }
        self.attention.publish(Source::Epics, called.values().cloned().collect());
    }

    async fn item(&self, slug: &str, status: chats::Status) -> Result<Attention, String> {
        let project = self.project(&self.epics.get(slug)?).await?;
        let (tab, label) = (Tab::Epic { epic: slug.to_owned() }, format!("Epic {slug}"));
        Ok(Attention { host: None, project_id: Some(project.id), tab, label, status, since: None, why: None, failed: false })
    }

    /// The open Project that checks out the Epic's repository, its main checkout before any other worktree,
    /// and never a worktree Project a Run opened.
    async fn project(&self, epic: &Epic) -> Result<Project, String> {
        let mut found = None;
        for project in self.projects.list().iter().filter(|project| project.worktree.is_none()) {
            let path = Path::new(&project.path);
            if self.common_dir(&project.path).await.as_deref() == Some(epic.project.as_path()) {
                if epic.project.parent() == Some(path) {
                    return Ok(project.clone());
                }
                found.get_or_insert_with(|| project.clone());
            }
        }
        found.ok_or_else(|| format!("No open Project checks out {}'s repository, so Stampede could not start a Chat.", epic.slug))
    }

    async fn common_dir(&self, path: &str) -> Option<PathBuf> {
        if let Some(common_dir) = self.common_dirs.lock().unwrap().get(path) {
            return Some(common_dir.clone());
        }
        let common_dir = git::common_dir(Path::new(path)).await?;
        self.common_dirs.lock().unwrap().insert(path.to_owned(), common_dir.clone());
        Some(common_dir)
    }

    fn home(&self, slug: &str, parent: &Project, worktree: &str, role: Role) -> Project {
        let live = self.epics.get(slug).is_ok_and(|epic| epic.run.is_some() && !epic.archived);
        if !live || parent.worktree.is_some() {
            return parent.clone();
        }
        self.projects.nest(worktree, Worktree { parent: parent.id.clone(), kind: Kind::Epic { epic: slug.to_owned(), role } })
    }

    async fn nest(&self, slug: &str) {
        let Ok(epic) = self.epics.get(slug) else { return };
        let worktrees = Path::new(&self.worktrees).join(slug);
        let projects = self.projects.list();
        let reviewed = |number: u32| {
            epic.review.as_ref().is_none_or(|review| {
                review.ended || review.reviewers.iter().find(|reviewer| reviewer.number == number).is_none_or(|reviewer| reviewer.done())
            })
        };
        for project in projects.iter() {
            let path = Path::new(&project.path);
            match &project.worktree {
                Some(Worktree { kind: Kind::Epic { epic, .. }, .. }) if epic != slug => continue,
                Some(Worktree { kind: Kind::Branch { .. } | Kind::Detached { .. }, .. }) => continue,
                None if !path.starts_with(&worktrees) => continue,
                _ if path.exists() => continue,
                _ => {}
            }
            if let Some(Worktree { kind: Kind::Epic { role, .. }, .. }) = &project.worktree {
                let done = match role {
                    Role::Ticket(number) => epic.tickets.get(number).is_some_and(|ticket| matches!(ticket.status, Status::Merged | Status::Skipped)),
                    Role::Reviewer(number) => reviewed(*number),
                    Role::Integration => false,
                };
                if done {
                    self.close_project(&project.id);
                    continue;
                }
            }
            let parent = match &project.worktree {
                Some(worktree) => Some(worktree.parent.clone()),
                None => self.project(&epic).await.ok().map(|parent| parent.id),
            };
            match parent {
                Some(parent) => self.unnest(&project.id, &parent),
                None => self.close_project(&project.id),
            }
        }
        let Ok(entries) = fs::read_dir(&worktrees) else { return };
        let missing: Vec<(PathBuf, Role)> = entries
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                let role = role(path.file_name()?.to_str()?)?;
                Some((path, role))
            })
            .filter(|(path, _)| !projects.iter().any(|project| Path::new(&project.path) == path))
            .collect();
        if missing.is_empty() {
            return;
        }
        let Ok(parent) = self.project(&epic).await else { return };
        let live = self.chats.list();
        let chatting = |number: u32| {
            epic.review.iter().flat_map(|review| &review.reviewers).any(|reviewer| {
                reviewer.number == number && reviewer.chat.as_ref().is_some_and(|chat| live.iter().any(|other| other.id == *chat))
            })
        };
        for (path, role) in missing {
            // A live Reviewer without a worktree Project keeps its Chat in the parent, so nesting would split them.
            if let Role::Reviewer(number) = role
                && (reviewed(number) || chatting(number))
            {
                continue;
            }
            self.projects.nest(&path.to_string_lossy(), Worktree { parent: parent.id.clone(), kind: Kind::Epic { epic: slug.to_owned(), role } });
        }
    }

    fn prune(&self) {
        for project in self.projects.list().iter() {
            if let Some(Worktree { parent, kind: Kind::Branch { .. } | Kind::Detached { .. } }) = &project.worktree
                && !Path::new(&project.path).exists()
            {
                self.unnest(&project.id, parent);
            }
        }
    }

    fn unnest(&self, id: &str, parent: &str) {
        for terminal in self.terminals.owned(&Owner::Project(id.to_owned())) {
            self.terminals.close(&terminal.id);
        }
        self.chats.hand_over(id, parent);
        self.projects.close(id);
    }

    pub fn close_project(&self, id: &str) {
        let projects = self.projects.list();
        for nested in projects.iter().filter(|project| project.worktree.as_ref().is_some_and(|worktree| worktree.parent == id)) {
            self.close_project(&nested.id);
        }
        for terminal in self.terminals.owned(&Owner::Project(id.to_owned())) {
            self.terminals.close(&terminal.id);
        }
        for chat in self.chats.owned(&Owner::Project(id.to_owned())) {
            self.chats.close(&chat.id);
        }
        self.projects.close(id);
    }

    /// Records which Epics a Device shows, and that the user has seen any finished Run among them.
    pub fn view(&self, connection: Uuid, browser: Option<String>, slugs: Vec<String>) {
        for slug in &slugs {
            let _ = self.epics.record(slug, Event::Viewed);
        }
        let mut views = self.views.lock().unwrap();
        if slugs.is_empty() {
            views.remove(&connection);
        } else {
            views.insert(connection, (browser, slugs));
        }
    }

    fn shown(&self, slug: &str) -> bool {
        self.views.lock().unwrap().values().any(|(_, shown)| shown.iter().any(|shown| shown == slug))
    }

    fn showing(&self, slug: &str) -> HashSet<String> {
        let views = self.views.lock().unwrap();
        let showing = views.values().filter(|(_, shown)| shown.iter().any(|shown| shown == slug));
        showing.filter_map(|(browser, _)| browser.clone()).collect()
    }

    fn worktree(&self, slug: &str, name: &str) -> String {
        Path::new(&self.worktrees).join(slug).join(name).display().to_string()
    }

    /// Starts a Frontier Ticket by hand, outside any Run.
    pub async fn start(&self, slug: &str, number: u32, project: &Project, rig: &Rig) -> Result<String, String> {
        let _starting = Starting::new(self, slug, Slot::Ticket(number))?;
        self.begin(slug, number, project, rig, false).await
    }

    /// Starts a Frontier Ticket: cuts its worktree and runs the Setup Command there, or takes the worktree its released
    /// Claim kept, then gives it to a new Chat, which resumes the kept session when there is one. A Run's start gives
    /// up if the Run stops before the Claim is recorded.
    async fn begin(&self, slug: &str, number: u32, project: &Project, rig: &Rig, run: bool) -> Result<String, String> {
        let epic = self.epics.get(slug)?;
        if let Some(message) = self.storage_pressure(Path::new(&project.path)).await {
            if run {
                let _ = self.epics.record(slug, Event::RunPaused { pause: Pause::Storage { message: message.clone() } });
            }
            return Err(message);
        }
        let Some(setup) = epic.setup.clone() else {
            return Err(format!(
                "{slug} has no Setup Command yet; record one, \"\" when a fresh worktree needs nothing, before starting its Tickets"
            ));
        };
        let ticket = epic.ticket(number)?;
        let selected = ticket.rig.as_ref().map(|name| {
            self.config.borrow().rigs.iter().find(|rig| rig.name == *name).cloned()
                .ok_or_else(|| format!("The Ticket's Rig {name} is no longer in the config."))
        }).transpose()?;
        let rig = selected.as_ref().unwrap_or(rig);
        if !epic.frontier().any(|(other, _)| other == number) {
            let unresolved = |blocker: &&u32| epic.tickets.get(blocker).is_none_or(|blocker| !blocker.status.resolved());
            let blockers: Vec<_> = ticket.blockers.iter().filter(unresolved).map(|blocker| format!("{slug}/{blocker}")).collect();
            return Err(match ticket.status {
                Status::NotStarted => format!("{slug}/{number} is not on the Frontier until {} are merged or skipped", blockers.join(", ")),
                status => format!("{slug}/{number} is {status}, so it is not on the Frontier"),
            });
        }
        let live = |epic: &Epic| match &epic.run {
            None if run => Err(format!("{slug}'s Run stopped before {slug}/{number} had its Chat")),
            _ => Ok(()),
        };
        let integration = {
            let _cutting = self.cutting.lock().await;
            match self.epics.get(slug)?.integration {
                Some(integration) => integration.to_string_lossy().into_owned(),
                None => self.cut(&epic, project, &setup, number).await?,
            }
        };
        let kept = ticket.worktree.as_deref().filter(|worktree| worktree.exists());
        let (worktree, branch) = match kept {
            Some(kept) => {
                let name = kept.file_name().map(|name| name.to_string_lossy()).unwrap_or_default();
                (kept.to_string_lossy().into_owned(), ticket_branch(slug, &name))
            }
            None => {
                let (worktree, branch) = self.fresh(Path::new(&integration), slug, number).await;
                git::run_alone(Path::new(&integration), &["worktree", "add", "-b", &branch, &worktree, &epic_branch(slug)]).await?;
                if let Err(error) = submodules::init(Path::new(&worktree), Path::new(&integration)).await {
                    discard(&integration, &worktree, &branch).await;
                    return Err(format!("Stampede could not check out the submodules of {slug}/{number}'s new worktree: {error}"));
                }
                if let Err(note) = run_setup(&self.storage, &self.config, &setup, &worktree, "this Ticket's new worktree").await {
                    discard(&integration, &worktree, &branch).await;
                    return Err(self.setup_failed(slug, number, note));
                }
                (worktree, branch)
            }
        };
        let abandon = async |error: String| {
            if kept.is_none() {
                discard(&integration, &worktree, &branch).await;
            }
            Err(error)
        };
        if let Err(error) = live(&self.epics.get(slug)?) {
            return abandon(error).await;
        }
        let resume = ticket.kept.as_ref().filter(|_| kept.is_some()).filter(|resume| selected.is_none() || resume.agent == rig.agent);
        let rig = match resume {
            Some(resume) if resume.agent != rig.agent => self.config.borrow().rig_for(resume.agent),
            _ => rig.clone(),
        };
        let home = self.home(slug, project, &worktree, Role::Ticket(number));
        let chat = match self.chats.create(&home, Path::new(&worktree), &rig, resume.map(|resume| resume.session.as_str()), Some(Duty::Ticket)).await {
            Ok(chat) => chat,
            Err(error) => return abandon(format!("cannot start a Chat for {slug}/{number}: {error}")).await,
        };
        let claim = Event::Claimed { ticket: number, chat: chat.id.clone(), rig: rig.name.clone(), worktree: PathBuf::from(&worktree) };
        if let Err(error) = self.epics.record_if(slug, claim, live) {
            self.chats.close(&chat.id);
            return abandon(error).await;
        }
        let text = match resume {
            Some(_) => self.carry_on(&epic, number, &branch),
            None => self.prompt(&epic, number, &branch),
        };
        self.chats.send_opening(&chat.id, &text);
        Ok(chat.id)
    }

    /// The worktree and branch `<n>`, or `<n>-2`, `<n>-3`… when an earlier Claim on the Ticket left them behind.
    async fn fresh(&self, repo: &Path, slug: &str, number: u32) -> (String, String) {
        let mut attempt = 1;
        loop {
            let name = if attempt == 1 { number.to_string() } else { format!("{number}-{attempt}") };
            let (worktree, branch) = (self.worktree(slug, &name), ticket_branch(slug, &name));
            let exists = git::run(repo, &["rev-parse", "-q", "--verify", &format!("refs/heads/{branch}")]).await.is_ok();
            if !exists && !Path::new(&worktree).exists() {
                return (worktree, branch);
            }
            attempt += 1;
        }
    }

    /// Cuts the Epic branch from the Project's current branch, checked out in a new Integration Worktree.
    async fn cut(&self, epic: &Epic, project: &Project, setup: &str, number: u32) -> Result<String, String> {
        let slug = &epic.slug;
        let checkout = Path::new(&project.path);
        let base = git::run(checkout, &["symbolic-ref", "--short", "HEAD"])
            .await
            .map_err(|_| format!("{} is not on a branch, so there is nothing to cut {slug}'s branch from", project.path))?;
        let (branch, worktree) = (epic_branch(slug), self.worktree(slug, "integration"));
        git::run_alone(checkout, &["worktree", "add", "-b", &branch, &worktree, &base]).await?;
        if let Err(error) = submodules::init(Path::new(&worktree), checkout).await {
            discard(&project.path, &worktree, &branch).await;
            return Err(format!("Stampede could not check out the submodules of {slug}'s new Integration Worktree: {error}"));
        }
        if let Err(note) = run_setup(&self.storage, &self.config, setup, &worktree, "the Epic's new Integration Worktree").await {
            discard(&project.path, &worktree, &branch).await;
            return Err(self.setup_failed(slug, number, note));
        }
        self.epics.record(slug, Event::BranchCut { base, worktree: worktree.clone().into() })?;
        Ok(worktree)
    }

    fn setup_failed(&self, slug: &str, number: u32, note: String) -> String {
        let recorded = self
            .epics
            .record(slug, Event::NoteAdded { ticket: number, author: Author::Stampede, text: note })
            .and_then(|()| self.epics.record(slug, Event::SetupFailed { ticket: number }));
        if let Err(error) = recorded {
            eprintln!("cannot record {slug}/{number}'s failed setup: {error}");
        }
        format!("The Setup Command failed for {slug}/{number}; its Note has the end of the output")
    }

    /// The Ticket Template, then the Ticket itself, which `templates::recognize` shows as what followed `/ticket`.
    fn prompt(&self, epic: &Epic, number: u32, branch: &str) -> String {
        let ticket = &epic.tickets[&number];
        let reference = format!("{}/{number}", epic.slug);
        format!(
            "{}\n\nYour Ticket is {reference}, on the branch `{branch}`.\n\n## {reference}: {}\n\n{}",
            TICKET.opening(&self.data_dir),
            ticket.title,
            ticket.body.trim_end()
        )
    }

    /// What a resumed session is sent in place of the Ticket Template.
    fn carry_on(&self, epic: &Epic, number: u32, branch: &str) -> String {
        let reference = format!("{}/{number}", epic.slug);
        format!(
            "Stampede stopped this Chat before {reference} had its Verdict, and has resumed it in the same worktree. Carry on where you stopped, and finish with exactly one Verdict.\n\nYour Ticket is {reference}, on the branch `{branch}`."
        )
    }

    /// The Resolver Template, then the merge it resolves, which `templates::recognize` shows as what followed `/resolver`.
    fn resolver_prompt(&self, epic: &Epic, number: u32, commit: &str, files: &str) -> String {
        let slug = &epic.slug;
        format!(
            "{}\n\nYour merge is {slug}/{number}, {}: its commit `{commit}` conflicted in {files} when merged into `{}`.",
            RESOLVER.opening(&self.data_dir),
            epic.tickets[&number].title,
            epic_branch(slug)
        )
    }

    /// The Reviewer Template, then which Reviewer it is, which `templates::recognize` shows as what followed `/reviewer`.
    fn reviewer_prompt(&self, epic: &Epic, number: u32) -> String {
        format!(
            "{}\n\nYou are Reviewer {number} of the Epic {}, reviewing `{}` against `{}`.",
            REVIEWER.opening(&self.data_dir),
            epic.slug,
            epic_branch(&epic.slug),
            epic.base.as_deref().unwrap_or("the branch it was cut from")
        )
    }

    /// The Remediator Template, then the Epic it remediates, which `templates::recognize` shows as what followed `/remediator`.
    fn remediator_prompt(&self, epic: &Epic) -> String {
        format!(
            "{}\n\nYou are the Remediator of the Epic {}, on `{}`, which was cut from `{}`.",
            REMEDIATOR.opening(&self.data_dir),
            epic.slug,
            epic_branch(&epic.slug),
            epic.base.as_deref().unwrap_or("the branch it was cut from")
        )
    }

    /// Commits what the Ticket's Chat left uncommitted, records the Verdict, and queues the merge.
    pub async fn complete(&self, slug: &str, number: u32, cwd: &Path, message: &str) -> Result<String, String> {
        let worktree = self.held(slug, number, cwd)?;
        if message.trim().is_empty() {
            return Err("the commit message is empty".to_owned());
        }
        if !git::run(&worktree, &["status", "--porcelain"]).await?.is_empty() {
            git::run(&worktree, &["add", "-A"]).await?;
            git::run(&worktree, &["commit", "-q", "-m", message]).await?;
        }
        let commit = git::run(&worktree, &["rev-parse", "HEAD"]).await?;
        self.epics.record(slug, Event::Completed { ticket: number, commit })?;
        let _ = self.merges.send(slug.to_owned());
        Ok(format!("Recorded the Verdict: {slug}/{number} is complete, and Stampede merges it into the Integration Worktree next."))
    }

    pub fn skip(&self, slug: &str, number: u32, cwd: &Path, reason: &str) -> Result<String, String> {
        self.held(slug, number, cwd)?;
        if reason.trim().is_empty() {
            return Err("the reason is empty".to_owned());
        }
        self.epics.record(slug, Event::Skipped { ticket: number, reason: reason.to_owned() })?;
        let _ = self.merges.send(slug.to_owned());
        Ok(format!("Recorded the Verdict: {slug}/{number} is skipped."))
    }

    /// Records a Finding of the Reviewer whose worktree holds `cwd`.
    pub fn add_finding(&self, slug: &str, cwd: &Path, title: &str, body: &str) -> Result<String, String> {
        let cwd = crate::paths::canonicalize(cwd).unwrap_or_else(|_| cwd.to_owned());
        let added = self.epics.record_from(slug, |epic| {
            let rig = reviewer_at(epic, &cwd)?.rig.clone();
            let finding = epic.findings.last().map_or(1, |last| last.number + 1);
            Ok(Event::FindingAdded { finding, rig, title: title.to_owned(), body: body.to_owned() })
        })?;
        let Event::FindingAdded { finding, .. } = added else { unreachable!("a Finding was recorded") };
        Ok(format!("Added Finding {finding} to {slug}."))
    }

    /// Records that the Reviewer whose worktree holds `cwd` has reported, after which Stampede ends its Chat.
    pub fn reviewed(&self, slug: &str, cwd: &Path) -> Result<String, String> {
        let cwd = crate::paths::canonicalize(cwd).unwrap_or_else(|_| cwd.to_owned());
        let reported = self.epics.record_from(slug, |epic| Ok(Event::ReviewerReported { reviewer: reviewer_at(epic, &cwd)?.number }))?;
        let Event::ReviewerReported { reviewer } = reported else { unreachable!("a report was recorded") };
        Ok(format!("Recorded that Reviewer {reviewer} of {slug} has reported. Stampede ends this Chat and discards its worktree next."))
    }

    pub fn judge(&self, slug: &str, finding: u32, accepted: bool, reason: &str, cwd: &Path) -> Result<String, String> {
        integrated(&self.epics.get(slug)?, cwd, "A Finding is judged")?;
        self.epics.record(slug, Event::FindingJudged { finding, accepted, reason: reason.to_owned() })?;
        Ok(format!("{} Finding {finding} of {slug}.", if accepted { "Accepted" } else { "Rejected" }))
    }

    /// Commits what the Remediator left uncommitted and records that the Epic is remediated, once every Finding is judged.
    pub async fn remediated(&self, slug: &str, cwd: &Path, message: &str) -> Result<String, String> {
        let epic = self.epics.get(slug)?;
        let integration = integrated(&epic, cwd, "The Remediator's Verdict is taken")?;
        if message.trim().is_empty() {
            return Err("the commit message is empty".to_owned());
        }
        epic.check(&Event::Remediated { commit: String::new() })?;
        if !git::run(&integration, &["status", "--porcelain"]).await?.is_empty() {
            git::run(&integration, &["add", "-A"]).await?;
            git::run(&integration, &["commit", "-q", "-m", message]).await?;
        }
        let commit = git::run(&integration, &["rev-parse", "HEAD"]).await?;
        self.epics.record(slug, Event::Remediated { commit: commit.clone() })?;
        Ok(format!("Recorded the Verdict: {slug} is remediated at {}, and its Run finishes next.", &commit[..commit.len().min(12)]))
    }

    /// The worktree of an in-progress Ticket, provided `cwd` lies inside it.
    fn held(&self, slug: &str, number: u32, cwd: &Path) -> Result<PathBuf, String> {
        let epic = self.epics.get(slug)?;
        let ticket = epic.ticket(number)?;
        if ticket.status != Status::InProgress {
            return Err(format!("{slug}/{number} is {}, not in progress, so it takes no Verdict", ticket.status));
        }
        let worktree = ticket.worktree.clone().ok_or_else(|| format!("{slug}/{number} has no Ticket Worktree"))?;
        let cwd = crate::paths::canonicalize(cwd).unwrap_or_else(|_| cwd.to_owned());
        if !cwd.starts_with(&worktree) {
            return Err(format!(
                "a Verdict on {slug}/{number} is taken only from inside its Ticket Worktree, {}, and this ran in {}",
                worktree.display(),
                cwd.display()
            ));
        }
        Ok(worktree)
    }

    async fn merge_queued(self: Arc<Self>, mut queued: mpsc::UnboundedReceiver<String>) {
        while let Some(slug) = queued.recv().await {
            while let Ok(epic) = self.epics.get(&slug) {
                let next = epic.queue.first().map(|&number| (number, epic.tickets[&number].resolver.as_deref()));
                let settled = match next {
                    Some((number, None)) => self.merge(&epic, number).await,
                    Some((number, Some(resolver))) if self.resolved(&epic, number, resolver).await => {
                        self.epics.record(&slug, Event::MergeResolved { ticket: number }).map(|()| self.chats.close(resolver))
                    }
                    _ => match epic.tickets.iter().find(|(_, ticket)| ticket.awaits_cleanup()) {
                        Some((&number, _)) => self.clean(&epic, number).await,
                        None => break,
                    },
                };
                if let Err(error) = settled {
                    eprintln!("cannot settle {slug}: {error}");
                    break;
                }
            }
        }
    }

    /// Merges a completed Ticket into the Integration Worktree, leaving a conflicted merge to a Resolver Chat. The
    /// submodule commits it records are fetched from its Ticket Worktree first, and it is not merged without them.
    async fn merge(&self, epic: &Epic, number: u32) -> Result<(), String> {
        let slug = &epic.slug;
        let ticket = epic.ticket(number)?;
        let integration = epic.integration.as_deref().ok_or_else(|| format!("{slug} has no Integration Worktree"))?;
        let commit = ticket.commit.as_deref().ok_or_else(|| format!("{slug}/{number} has no completed commit"))?;
        let worktree = ticket.worktree.as_deref().ok_or_else(|| format!("{slug}/{number} has no Ticket Worktree"))?;
        let moved = match submodules::carry(worktree, integration, "HEAD", commit).await {
            Ok(moved) => moved,
            Err(why) => {
                let text = format!("Stampede did not merge {slug}/{number}, because {why}.");
                self.epics.record(slug, Event::NoteAdded { ticket: number, author: Author::Stampede, text })?;
                let reason = "Its submodule commit could not be fetched into the Integration Worktree, so Stampede did not merge it; its Note names the submodule and commit.";
                return self.epics.record(slug, Event::MergeFailed { ticket: number, reason: reason.to_owned() });
            }
        };
        let message = format!("Merge {slug}/{number}: {}", ticket.title);
        let error = match git::run(integration, &["merge", "--no-ff", "--no-edit", "-m", &message, commit]).await {
            Ok(_) => {
                if let Err(error) = submodules::sync(integration, &moved).await {
                    let text = format!(
                        "Stampede merged {slug}/{number} but could not check out its submodule commits in the Integration Worktree, which shows them as changed until they are: {error}"
                    );
                    self.epics.record(slug, Event::NoteAdded { ticket: number, author: Author::Stampede, text })?;
                }
                return self.epics.record(slug, Event::Merged { ticket: number });
            }
            Err(error) => error,
        };
        if git::run(integration, &["rev-parse", "-q", "--verify", "MERGE_HEAD"]).await.is_err() {
            let reason = format!("Its merge into the Integration Worktree failed: {error}");
            return self.epics.record(slug, Event::MergeFailed { ticket: number, reason });
        }
        let conflicts = git::run(integration, &["diff", "--name-only", "--diff-filter=U"]).await.unwrap_or_default();
        let files = conflicts.lines().collect::<Vec<_>>().join(", ");
        let Err(error) = self.start_resolver(epic, number, integration, commit, &files).await else { return Ok(()) };
        git::run(integration, &["merge", "--abort"]).await?;
        let reason = format!("Its merge into the Integration Worktree conflicted in {files}, so Stampede aborted it. {error}");
        self.epics.record(slug, Event::MergeFailed { ticket: number, reason })
    }

    /// Starts a Resolver Chat in the Integration Worktree with the live Run's Rig, or the Rig its Ticket was started with.
    async fn start_resolver(&self, epic: &Epic, number: u32, integration: &Path, commit: &str, files: &str) -> Result<(), String> {
        let slug = &epic.slug;
        let claim = epic.ticket(number)?.claim.as_ref();
        let name = epic.run.as_ref().map(|run| &run.rig).or(claim.map(|claim| &claim.rig));
        let name = name.ok_or_else(|| format!("{slug}/{number} names no Rig for a Resolver."))?;
        let rig = self.config.borrow().rigs.iter().find(|rig| rig.name == *name).cloned();
        let rig = rig.ok_or_else(|| format!("Its Rig {name} is no longer in the config, so Stampede could not start a Resolver."))?;
        let project = self.project(epic).await?;
        let project = self.home(slug, &project, &integration.to_string_lossy(), Role::Integration);
        let chat = self
            .chats
            .create(&project, integration, &rig, None, Some(Duty::Resolver))
            .await
            .map_err(|error| format!("Its Resolver Chat could not start: {error}."))?;
        if let Err(error) = self.epics.record(slug, Event::MergeConflicted { ticket: number, resolver: chat.id.clone() }) {
            self.chats.close(&chat.id);
            return Err(error);
        }
        self.chats.send_opening(&chat.id, &self.resolver_prompt(epic, number, commit, files));
        Ok(())
    }

    /// Whether the Resolver's turn has ended with the merge committed, HEAD containing the Ticket and nothing left
    /// uncommitted once the submodules are checked out at the commits the merge records.
    async fn resolved(&self, epic: &Epic, number: u32, resolver: &str) -> bool {
        if self.chats.list().iter().any(|chat| chat.id == resolver && chat.status != chats::Status::Done) {
            return false;
        }
        let (Some(integration), Some(commit)) = (epic.integration.as_deref(), epic.tickets[&number].commit.as_deref()) else {
            return false;
        };
        if git::run(integration, &["rev-parse", "-q", "--verify", "MERGE_HEAD"]).await.is_ok()
            || git::run(integration, &["merge-base", "--is-ancestor", commit, "HEAD"]).await.is_err()
        {
            return false;
        }
        if let Ok(paths) = submodules::checked_out(integration).await {
            let _ = submodules::sync(integration, &paths).await;
        }
        git::run(integration, &["status", "--porcelain"]).await.is_ok_and(|status| status.is_empty())
    }

    /// Removes a resolved Ticket's worktree and branch, unless that would lose work. The worktree is clean only when
    /// its submodules are too, and is then removed with `--force`, which git requires of a worktree with submodules.
    async fn clean(&self, epic: &Epic, number: u32) -> Result<(), String> {
        let slug = &epic.slug;
        let ticket = epic.ticket(number)?;
        let integration = epic.integration.as_deref().ok_or_else(|| format!("{slug} has no Integration Worktree"))?;
        let worktree = ticket.worktree.as_deref().ok_or_else(|| format!("{slug}/{number} has no Ticket Worktree"))?;
        let name = worktree.file_name().map(|name| name.to_string_lossy()).unwrap_or_default();
        let (path, branch) = (worktree.to_string_lossy(), ticket_branch(slug, &name));
        let kept = |reason: String| Event::WorktreeKept { ticket: number, reason };
        #[cfg(windows)]
        if let Some(claim) = &ticket.claim {
            let _ = self.chats.stop(&claim.chat).await;
        }
        let event = match submodules::status(worktree).await {
            Err(_) if !worktree.exists() => {
                git::run_alone(integration, &["worktree", "prune"]).await?;
                Event::WorktreeRemoved { ticket: number }
            }
            Err(error) => kept(format!("Stampede kept its Ticket Worktree at {path}, where git status failed: {error}")),
            Ok(status) if !status.is_empty() => {
                kept(format!("Its Ticket Worktree at {path} has uncommitted changes, so Stampede kept it."))
            }
            Ok(_) if git::run(integration, &["merge-base", "--is-ancestor", &branch, &epic_branch(slug)]).await.is_err() => kept(format!(
                "Stampede kept its Ticket Worktree at {path} and its branch {branch}, which has commits the Epic branch lacks."
            )),
            Ok(_) => match git::run_alone(integration, &["worktree", "remove", "--force", &path]).await {
                Err(error) => kept(format!("git could not remove its Ticket Worktree at {path}: {error}")),
                Ok(_) => {
                    if let Err(error) = git::run_alone(integration, &["branch", "-D", &branch]).await {
                        eprintln!("cannot delete {branch}: {error}");
                    }
                    Event::WorktreeRemoved { ticket: number }
                }
            },
        };
        self.epics.record(slug, event)
    }
}

/// What a Run starts a Chat for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Slot {
    Ticket(u32),
    Reviewer(u32),
    Remediator,
}

/// Marks a Ticket, Reviewer or Remediator as starting, so a second start cannot race the first through its setup.
/// The start holds a slot of a live Run until it ends, when the Run is stepped again.
struct Starting {
    starting: Arc<Mutex<HashSet<(String, Slot)>>>,
    schedule: mpsc::UnboundedSender<String>,
    key: (String, Slot),
}

impl Starting {
    fn new(runs: &Runs, slug: &str, slot: Slot) -> Result<Self, String> {
        let key = (slug.to_owned(), slot);
        if !runs.starting.lock().unwrap().insert(key.clone()) {
            return Err(match slot {
                Slot::Ticket(number) => format!("{slug}/{number} is already starting"),
                Slot::Reviewer(number) => format!("{slug}'s Reviewer {number} is already starting"),
                Slot::Remediator => format!("{slug}'s Remediator is already starting"),
            });
        }
        Ok(Self { starting: Arc::clone(&runs.starting), schedule: runs.schedule.clone(), key })
    }
}

impl Drop for Starting {
    fn drop(&mut self) {
        self.starting.lock().unwrap().remove(&self.key);
        let _ = self.schedule.send(self.key.0.clone());
    }
}

fn role(name: &str) -> Option<Role> {
    if name == "integration" {
        return Some(Role::Integration);
    }
    if let Some(number) = name.strip_prefix("review-") {
        return number.parse().ok().map(Role::Reviewer);
    }
    name.split('-').next()?.parse().ok().map(Role::Ticket)
}

fn usage_pause(paused: Option<&Pause>, agents: &[Agent], readings: &[Reading], threshold: f64, now: u64) -> Option<Pause> {
    let mut paused_window = None;
    if let Some(Pause::Usage { agent, window, resets_at }) = paused {
        paused_window = Some((*agent, *window));
        let latest = readings.iter().find(|reading| reading.group.is_none() && (reading.agent, reading.window) == (*agent, *window));
        let waiting = match resets_at {
            Some(at) => *at > now,
            None => latest.is_none_or(|reading| reading.used.is_some_and(|used| used >= threshold) && reading.resets_at.is_none_or(|at| at > now)),
        };
        if waiting {
            return Some(Pause::Usage {
                agent: *agent,
                window: *window,
                resets_at: resets_at.or_else(|| latest.and_then(|reading| reading.resets_at)),
            });
        }
    }
    readings
        .iter()
        .filter(|reading| {
            reading.group.is_none() && (agents.contains(&reading.agent) || paused_window == Some((reading.agent, reading.window)))
                && reading.used.is_some_and(|used| used >= threshold) && reading.resets_at.is_none_or(|at| at > now)
        })
        .max_by_key(|reading| reading.resets_at.unwrap_or(u64::MAX))
        .map(|reading| Pause::Usage { agent: reading.agent, window: reading.window, resets_at: reading.resets_at })
}

fn epic_branch(slug: &str) -> String {
    format!("stampede/{slug}/epic")
}

fn ticket_branch(slug: &str, name: &str) -> String {
    format!("stampede/{slug}/{name}")
}

/// Runs the Setup Command in a fresh worktree, giving a Note with the end of its output when it fails.
async fn run_setup(storage: &crate::storage::Storage, config: &watch::Receiver<Arc<Config>>, command: &str, worktree: &str, place: &str) -> Result<(), String> {
    if command.trim().is_empty() {
        return Ok(());
    }
    let owner = format!("setup-{}", Uuid::new_v4());
    let storage = storage.prepare(&owner, Path::new(worktree), &BTreeMap::new()).await.map_err(|error| error.to_string())?;
    let mut setup = crate::terminals::shell_command(config.borrow().shell.as_deref(), command, false)
        .map_err(|error| format!("The Setup Command `{command}` could not run in {place}: {error}"))?;
    setup.current_dir(worktree)
        .envs(&storage.env)
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = async {
        crate::processes::spawn_grouped_async(&mut setup, crate::processes::Group::Independent)?.wait_with_output().await
    }.await
        .map_err(|error| format!("The Setup Command `{command}` could not run in {place}: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
    let lines: Vec<&str> = text.trim_end().lines().collect();
    let tail = lines[lines.len().saturating_sub(TAIL)..].join("\n");
    Err(format!("The Setup Command `{command}` failed in {place} ({}). The end of its output:\n\n```text\n{tail}\n```", output.status))
}

/// The Rigs of the Reviewers a Run has yet to finish with, and of its Remediator until it is done.
fn reviewing_rigs<'a>(epic: &'a Epic, run: &'a Run) -> impl Iterator<Item = &'a str> {
    let review = epic.reviewing();
    let done = move |number: usize| review.is_some_and(|review| review.reviewers.iter().any(|reviewer| reviewer.number as usize == number && reviewer.done()));
    let reviewers = run.reviewers.iter().enumerate().filter(move |(index, _)| !done(index + 1)).map(|(_, rig)| rig.as_str());
    let remediating = review.and_then(|review| review.remediator.as_ref()).is_none_or(|remediator| !remediator.done());
    reviewers.chain(run.remediator.as_deref().filter(|_| remediating))
}

/// The Reviewer of the live Review, not yet done, whose worktree holds `cwd`.
fn reviewer_at<'a>(epic: &'a Epic, cwd: &Path) -> Result<&'a crate::epics::Reviewer, String> {
    let reviewers = epic.reviewing().into_iter().flat_map(|review| &review.reviewers);
    let mut held = reviewers.filter(|reviewer| !reviewer.done() && reviewer.worktree.as_ref().is_some_and(|worktree| cwd.starts_with(worktree)));
    held.next().ok_or_else(|| {
        format!("only a Reviewer of {}, from inside its worktree while it reviews, records Findings and reports, and this ran in {}", epic.slug, cwd.display())
    })
}

/// The Epic's Integration Worktree, provided `cwd` lies inside it.
fn integrated(epic: &Epic, cwd: &Path, what: &str) -> Result<PathBuf, String> {
    let integration = epic.integration.clone().ok_or_else(|| format!("{} has no Integration Worktree", epic.slug))?;
    let cwd = crate::paths::canonicalize(cwd).unwrap_or_else(|_| cwd.to_owned());
    if !cwd.starts_with(&integration) {
        return Err(format!("{what} only from inside {}'s Integration Worktree, {}, and this ran in {}", epic.slug, integration.display(), cwd.display()));
    }
    Ok(integration)
}

/// The event that gives up on the Reviewer or Remediator holding `chat`, unless it is already done.
fn abandon(review: &Review, chat: &str, reason: String) -> Option<Event> {
    let holds = |held: &Option<String>| held.as_deref() == Some(chat);
    if let Some(reviewer) = review.reviewers.iter().find(|reviewer| holds(&reviewer.chat)) {
        return (!reviewer.done()).then(|| Event::ReviewerFailed { reviewer: reviewer.number, rig: reviewer.rig.clone(), reason });
    }
    let remediator = review.remediator.as_ref().filter(|remediator| holds(&remediator.chat) && !remediator.done())?;
    Some(Event::RemediationFailed { rig: remediator.rig.clone(), reason })
}

/// Removes a Reviewer's detached worktree, which holds nothing worth keeping.
async fn remove_worktree(repo: &Path, worktree: &Path) {
    let removed = match worktree.exists() {
        true => git::run_alone(repo, &["worktree", "remove", "--force", &worktree.to_string_lossy()]).await,
        false => git::run_alone(repo, &["worktree", "prune"]).await,
    };
    if let Err(error) = removed {
        eprintln!("cannot remove {}: {error}", worktree.display());
    }
}

/// Removes a worktree and branch made moments ago, which hold nothing yet.
async fn discard(repo: &str, worktree: &str, branch: &str) {
    let repo = Path::new(repo);
    let removed = git::run_alone(repo, &["worktree", "remove", "--force", worktree]).await;
    if let Err(error) = removed.and(git::run_alone(repo, &["branch", "-D", branch]).await) {
        eprintln!("cannot discard {worktree}: {error}");
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::Window;

    #[test]
    fn a_learned_reset_holds_the_original_window_until_its_deadline() {
        let agent = Agent::ClaudeCode;
        let window = Window::FiveHour;
        let unknown = Pause::Usage { agent, window, resets_at: None };
        let announced = [Reading::new(agent, window, 0.95, Some(1000))];
        let check = |at| usage_pause(Some(&unknown), &[agent], &announced, 0.9, at);
        let pause = check(999).unwrap();
        assert_eq!(pause, Pause::Usage { agent, window, resets_at: Some(1000) });
        assert_eq!(check(1000), None);
        assert_eq!(check(1001), None);

        let low = [Reading::new(agent, window, 0.1, None)];
        assert_eq!(usage_pause(Some(&pause), &[Agent::Codex], &low, 0.9, 999).as_ref(), Some(&pause));
        assert_eq!(usage_pause(Some(&pause), &[Agent::Codex], &low, 0.9, 1000), None);
    }
}
