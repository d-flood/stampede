//! Automations: standing instructions the Host carries out once the user approves them, whether or not the Chat that proposed them is still open.

mod analysis;
pub mod delivery;
mod events;
mod evidence;
pub mod logic;
pub mod retire;
pub mod schedule;

use std::{collections::BTreeSet, io, path::{Path, PathBuf}, sync::{Arc, Mutex}, time::Duration};

use axum::{Json, extract::{Path as Param, Query, State}, http::StatusCode};
use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params, types::Type};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};
use tokio::sync::{Semaphore, watch};

use crate::{
    AppState,
    assistants::{Assistant, Assistants, TEMPORARY, copies, calls::{Answer, Barred, Call, Line, Role, Wanted as Asked, cut}, directions::Rule, integrations::deceptive, scope::Scope, host_programs::{Program, Wanted as Command}, new_id, now, private_dir},
    attention::{Attention, Feed, Source, Tab, Why},
    chats::{self, Chat, Item, errand::{Closing, Ended, Errand}, sessions::Known, tool_reply},
    epics::Epics,
    files::Failure,
    holder::Owner,
    push::{Push, Undelivered},
};
use analysis::{Analysis, Covered, Selected, Window};
use evidence::{Found, found, proof, receipt};
use delivery::{Conversations, Delivery, News, Place, Receipt, Target, Wanted};
use logic::{Job, Logic, Next, Worker};
use events::{Happened, LOOPING, When, arm, disarm};
use schedule::{Repeat, Trigger, offset, zone};

pub const TOOL: &str = "project_automation";
pub const CLAUDE_TOOL: &str = "mcp__stampede_chat__project_automation";
const MESSAGE_CHARS: usize = 500;
const PROMPT_CHARS: usize = 4000;
const REPORT_BYTES: usize = 16 * 1024;
/// How long an analysis may take before Stampede gives up on it.
const WRITING: Duration = Duration::from_secs(30 * 60);
const MINUTE: i64 = 60 * 1000;
const MAX_MINUTES: i64 = 5 * 366 * 24 * 60;
/// How long past its time a notification is still worth sending, once the Host is back or the user resumes it.
const LATE: i64 = 24 * 60 * 60 * 1000;
/// An action the user meant for one moment can surprise them long after it, so a call waits far less.
const CALL_LATE: i64 = 15 * 60 * 1000;
/// A rule that starts again anyway has less reason to catch up than one that never will.
const REPEAT_LATE: i64 = 4 * 60 * 60 * 1000;
/// How long someone who was warned keeps their sign-in, counted from when the warning was known to be on their screen.
const WARNING: i64 = 5 * 60 * 1000;
const PAGE: i64 = 20;
/// The most logic this Host evaluates at once.
const DECIDING: usize = 4;
/// Timers stand still while a computer sleeps, so a long wait rereads the clock this often.
const RECHECK: Duration = Duration::from_secs(30);
const CHANGED: &str = "This Automation changed since you last saw it. Review it again.";
const GONE: &str = "This Automation no longer exists.";
const PASSED: &str = "That time has passed. Choose a later one.";
const INTERRUPTED: &str = "Stampede stopped while sending this, and didn't send it again.";
const UNHEARD: &str = "Stampede stopped before it heard back, so this may have happened. It wasn't tried again.";
const NOTHING_BOUND: &str = "This Automation only sends a message.";
const NARROWED: &str = "What its Assistant may read changed while this was being written, so Stampede stopped it.";
const UNCONNECTED: &str = "Use an integration only from Home. A Project's Chat can only propose a reminder.";

/// Reads the time from the system, or from a file a test sets.
pub struct Clock(Option<PathBuf>);

impl Clock {
    pub fn new(test_root: Option<&Path>) -> Self {
        Self(test_root.map(|root| root.join("clock")).filter(|file| file.exists()))
    }

    fn now(&self) -> i64 {
        match &self.0 {
            Some(file) => std::fs::read_to_string(file).ok().and_then(|text| text.trim().parse().ok()).unwrap_or_default(),
            None => now(),
        }
    }

    /// Waits until `deadline`, or forever without one.
    async fn until(&self, deadline: Option<i64>) {
        let Some(deadline) = deadline else { return std::future::pending().await };
        let recheck = if self.0.is_some() { Duration::from_millis(20) } else { RECHECK };
        while let left @ 1.. = deadline - self.now() {
            tokio::time::sleep(recheck.min(Duration::from_millis(left as u64))).await;
        }
    }
}

/// Everything an approval can authorize; a new kind of action is a new variant with its own review.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Step {
    Notify { message: String },
    /// Calls one tool of an MCP server, exactly as shown. A warning is several with roles, each made only once the last has proven itself.
    Call(Box<Call>),
    /// Decides based on what its inputs say and it remembers. The calls that read those follow it, then the ones it may make.
    Logic(Box<Logic>),
    /// Runs a program of this Host's, outside Logic’s limits.
    Program(Box<Program>),
    /// Starts a Chat that can only read, once there is something new, and reports what its Agent answers.
    Analysis(Box<Analysis>),
    /// Sends a conversation a message its Agent answers, as if the user had.
    Prompt(Box<Prompt>),
}

/// A message to an Agent, exactly as the user approved it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Prompt {
    to: Target,
    text: String,
    /// Whether the user lets it start the conversation's Agent when that isn't running.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    reopen: bool,
}

impl Step {
    fn call(&self) -> Option<&Call> {
        if let Self::Call(call) = self { Some(call) } else { None }
    }

    fn role(&self) -> Option<Role> {
        self.call().and_then(|call| call.role)
    }

    fn logic(&self) -> Option<&Logic> {
        if let Self::Logic(logic) = self { Some(logic) } else { None }
    }

    /// Whether what it makes is only words for the user, which have to go somewhere and can wait longer than an action.
    fn tells(&self) -> bool {
        matches!(self, Self::Notify { .. } | Self::Analysis(_))
    }
}

/// Whom the steps of a warning concern, if they are one.
fn warned(steps: &[Step]) -> Option<&str> {
    let find = steps[0].call().filter(|call| call.role == Some(Role::Find))?;
    find.arguments.get(find.target.as_ref()?)?.as_str()
}

fn signs_out(steps: &[Step]) -> bool {
    steps.last().is_some_and(|step| step.role() == Some(Role::SignOut))
}

fn label(steps: &[Step]) -> String {
    match (warned(steps), &steps[0]) {
        (Some(name), _) if signs_out(steps) => format!("Warn {name}, then sign out 5 minutes later"),
        (Some(name), _) => format!("Warn {name}"),
        (None, Step::Notify { message }) => message.clone(),
        (None, Step::Call(call)) => call.label(),
        (None, Step::Logic(logic)) => logic.name.clone(),
        (None, Step::Program(program)) => program.label(),
        (None, Step::Analysis(analysis)) => analysis.name.clone(),
        (None, Step::Prompt(prompt)) => format!("Send “{}” a message", prompt.to.title()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Status {
    /// Its current revision waits for the user's approval, so nothing can start.
    Proposed,
    Scheduled,
    Paused,
    Finished,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Cause {
    Scheduled,
    Manual,
    Event,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Running,
    Succeeded,
    Failed,
    /// It may or may not have happened, so Stampede never repeats it.
    Uncertain,
    /// Its time passed, and its expiry with it, before it could start.
    Missed,
    /// What the user approved no longer held, so nothing was done.
    Blocked,
    /// The user had a report that couldn't arrive go somewhere else.
    Redirected,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Project {
    id: String,
    path: String,
}

/// Whose Automation it is, which decides what it may do and where it may deliver.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Belongs {
    Project(Project),
    /// Home or a Project's assistant, by its id.
    Assistant(String),
}

impl Belongs {
    /// What it is stored under.
    fn columns(&self) -> (&str, &str, Option<&str>) {
        match self {
            Self::Project(project) => (&project.id, &project.path, None),
            Self::Assistant(id) => ("", "", Some(id)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Origin {
    chat_id: String,
    title: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Automation {
    id: String,
    revision: i64,
    status: Status,
    #[serde(flatten)]
    belongs: Belongs,
    origin: Origin,
    trigger: Trigger,
    steps: Vec<Step>,
    delivery: Delivery,
    /// What its logic kept for next time.
    #[serde(skip_serializing_if = "Option::is_none")]
    state: Option<Value>,
    /// How far the reports it delivered reach.
    #[serde(skip_serializing_if = "Option::is_none")]
    covered_until: Option<i64>,
    /// How many milliseconds past its time it may still start.
    grace: i64,
    /// When what it is due to do, or is doing, can no longer happen.
    #[serde(skip_serializing_if = "Option::is_none")]
    expires_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_due: Option<i64>,
    /// The earliest it signs anyone out, which moves with the warning.
    #[serde(skip_serializing_if = "Option::is_none")]
    sign_out_at: Option<i64>,
    /// When the user approved the current revision, unless that approval ended.
    #[serde(skip_serializing_if = "Option::is_none")]
    approved_at: Option<i64>,
    /// Why Stampede paused it or ended its approval.
    #[serde(skip_serializing_if = "Option::is_none")]
    held: Option<String>,
    updated_at: i64,
    occurrences: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    latest: Option<Occurrence>,
    /// Whether it has an occurrence, or a reason it is held, that no Device has shown.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    unseen: bool,
    /// Why its reports are held up, longest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    undelivered: Vec<delivery::Undelivered>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Occurrence {
    id: i64,
    #[serde(skip)]
    label: String,
    revision: i64,
    cause: Cause,
    #[serde(skip_serializing_if = "Option::is_none")]
    due_at: Option<i64>,
    /// What it was started by, or, with `gap`, what Stampede can't account for.
    #[serde(skip_serializing_if = "Option::is_none")]
    event: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    gap: bool,
    /// How many other times or events it stands for, which started nothing of their own.
    #[serde(skip_serializing_if = "none")]
    skipped: i64,
    started_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    finished_at: Option<i64>,
    /// When its next step is due, while it waits for that.
    #[serde(skip_serializing_if = "Option::is_none")]
    next_at: Option<i64>,
    outcome: Outcome,
    /// What an analysis looked at.
    #[serde(skip_serializing_if = "Option::is_none")]
    window: Option<Window>,
    /// Whether no Device has shown it yet.
    unseen: bool,
    steps: Vec<Attempt>,
    deliveries: Vec<Receipt>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Attempt {
    step: Step,
    attempt: i64,
    outcome: Outcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    /// What the server answered, the program printed, or the logic had to tell the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    evidence: Option<String>,
    /// When a step of a warning was proven to have happened.
    #[serde(skip_serializing_if = "Option::is_none")]
    confirmed_at: Option<i64>,
}

fn none(count: &i64) -> bool {
    *count == 0
}

/// An unfinished Automation that would call an integration.
#[derive(Serialize)]
pub struct Dependent {
    id: String,
    label: String,
    status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    held: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Listed {
    /// Whether the user paused every new start on this Host.
    paused: bool,
    /// Every unfinished Automation, then those with something in flight or undelivered, then the latest finished ones.
    automations: Vec<Automation>,
    /// Moves on with every report that arrives in a conversation.
    reported: i64,
}

#[derive(Serialize)]
pub struct Page<T> {
    items: Vec<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<String>,
}

/// What this process claimed of an occurrence, which nothing else may perform.
enum Claimed {
    /// Pushes to browsers, which are the whole of a notification and only announce a report.
    Push { occurrence: i64, item: Attention, browsers: Vec<String> },
    Report(i64),
    /// The step an occurrence is at.
    Step(i64),
}

pub enum Error {
    Refused(String),
    Broken(rusqlite::Error),
}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self { Self::Broken(error) }
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        match error {
            Error::Refused(reason) => (StatusCode::CONFLICT, reason),
            Error::Broken(error) => (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()),
        }
    }
}

fn refuse<T>(reason: impl Into<String>) -> Result<T, Error> {
    Err(Error::Refused(reason.into()))
}

/// What a Device asks of the revision of an Automation it shows.
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
pub enum Action {
    Approve { revision: i64 },
    /// Replaces the revision with one the user wrote, which approves it. `later` puts it off by so many minutes instead of naming a time.
    Edit { revision: i64, message: Option<String>, at: Option<String>, repeat: Option<Repeat>, late_minutes: Option<i64>, later: Option<i64>, delivery: Option<Wanted> },
    Pause { revision: i64 },
    Resume { revision: i64 },
    Cancel { revision: i64 },
    /// Ends its approval, so nothing starts until the user approves it again.
    Revoke { revision: i64 },
    /// Gives the warning now and leaves out the sign-out, once Stampede stopped the two together.
    Warn { revision: i64 },
    /// Proposes the same call to what would answer it now, for the user to approve.
    Rebind { revision: i64 },
    Run { revision: i64 },
    /// Records that a Device showed the user its occurrences.
    Seen,
    /// Tries again to deliver what an occurrence and those held up with it already produced, elsewhere if the user chose so.
    Deliver { occurrence: i64, to: Option<Place> },
    Dismiss { occurrence: i64 },
}

pub struct Automations {
    db: Arc<Mutex<Connection>>,
    listed: watch::Sender<Arc<Listed>>,
    clock: Clock,
    attention: Arc<Feed>,
    push: Arc<Push>,
    pub conversations: Conversations,
    deciding: Semaphore,
    epics: Arc<Epics>,
}

impl Automations {
    /// Opens the saved Automations, settles what an earlier run of this Host left unfinished, and starts what is due.
    pub fn load(data_dir: &Path, clock: Clock, attention: Arc<Feed>, push: Arc<Push>, conversations: Conversations, epics: Arc<Epics>) -> io::Result<Arc<Self>> {
        let (dir, lifecycle) = (data_dir.join("automations"), conversations.chats.lifecycle());
        private_dir(&dir)?;
        let mut db = connect(&dir.join("automations.sqlite")).map_err(io::Error::other)?;
        interrupt(&mut db, clock.now()).map_err(io::Error::other)?;
        let unheard = unheard(&db).map_err(io::Error::other)?;
        let listed = list(&db).map_err(io::Error::other)?;
        attention.publish(Source::Automations, needing(&db).map_err(io::Error::other)?);
        let unfinished = delivery::unfinished(&db).map_err(io::Error::other)?;
        let automations = Arc::new(Self { db: Arc::new(Mutex::new(db)), listed: watch::Sender::new(Arc::new(listed)), clock, attention, push, conversations, deciding: Semaphore::new(DECIDING), epics });
        for report in unfinished { automations.perform(Claimed::Report(report)); }
        for occurrence in unheard { automations.perform(Claimed::Step(occurrence)); }
        automations.follow();
        automations.watch();
        automations.listen(lifecycle);
        let db = Arc::clone(&automations.db);
        automations.conversations.assistants.follow_rules(move |rule| stands(&db.lock().unwrap(), rule).unwrap_or_else(|error| { eprintln!("cannot check an Automation: {error}"); false }));
        Ok(automations)
    }

    /// The time as this Host's schedules see it.
    pub fn now(&self) -> i64 {
        self.clock.now()
    }

    /// Waits until its schedules see `deadline`, or forever without one.
    pub async fn until(&self, deadline: Option<i64>) {
        self.clock.until(deadline).await
    }

    /// Whether the user paused every new start on this Host.
    pub fn paused(&self) -> bool {
        self.listed.borrow().paused
    }

    pub fn subscribe(&self) -> watch::Receiver<Arc<Listed>> {
        self.listed.subscribe()
    }

    pub fn list(&self) -> Arc<Listed> {
        self.listed.borrow().clone()
    }

    /// Starts each Automation as it comes due, waking for the next deadline or any change.
    fn follow(self: &Arc<Self>) {
        let (automations, mut changed) = (Arc::clone(self), self.subscribe());
        tokio::spawn(async move {
            loop {
                changed.mark_unchanged();
                let next = automations.start_due().await.unwrap_or_else(|(_, error)| {
                    eprintln!("cannot start Automations: {error}");
                    Some(automations.clock.now() + RECHECK.as_millis() as i64)
                });
                tokio::select! {
                    () = automations.clock.until(next) => {}
                    changed = changed.changed() => if changed.is_err() { break },
                }
            }
        });
    }

    /// Holds what an integration, an exclusion, a Thread or an Assistant the user changed no longer allows, as soon as they change it.
    fn watch(self: &Arc<Self>) {
        let (automations, mut changed, mut projects) = (Arc::clone(self), self.conversations.assistants.subscribe(), self.conversations.sessions.opened());
        tokio::spawn(async move {
            let mut seen = None;
            loop {
                let now = changed.borrow_and_update().iter().map(|assistant| {
                    let threads = assistant.threads.iter().map(|thread| (thread.id.clone(), thread.target.clone())).collect::<Vec<_>>();
                    (assistant.id.clone(), assistant.integrated, assistant.scope_revision, threads)
                }).collect::<Vec<_>>();
                if seen.as_ref() != Some(&now) {
                    match automations.audit().await {
                        Ok(()) => seen = Some(now),
                        Err((_, error)) => eprintln!("cannot check what Automations depend on: {error}"),
                    }
                }
                tokio::select! {
                    changed = changed.changed() => if changed.is_err() { break },
                    // Opening or deleting a Project can show that a checkout a call concerns changed.
                    changed = projects.changed() => {
                        if changed.is_err() { break }
                        seen = None;
                    }
                }
            }
        });
    }

    async fn audit(&self) -> Result<(), Failure> {
        let depends = |automation: &Automation| automation.works() || matches!(automation.trigger, Trigger::Event(_)) || matches!(automation.belongs, Belongs::Assistant(_)) || matches!(automation.delivery, Delivery::Report { .. });
        if !self.list().automations.iter().any(|automation| depends(automation) && !automation.settled()) { return Ok(()); }
        let (known, assistants) = (self.conversations.known().await.map_err(broken)?, Arc::clone(&self.conversations.assistants));
        let now = self.clock.now();
        self.write(move |db| Ok(sweep(db, &assistants, &known, now)?)).await
    }

    /// The unfinished Automations that would call an integration.
    pub async fn dependents(&self, integration: String) -> Result<Vec<Dependent>, Failure> {
        self.read(move |db| {
            let live = select(db, "a.status NOT IN ('finished', 'cancelled') ORDER BY a.next_due IS NULL, a.next_due, a.created", [])?;
            Ok(live.into_iter().filter(|automation| automation.steps.iter().filter_map(Step::call).any(|call| call.integration == integration))
                .map(|automation| Dependent { label: automation.label(), id: automation.id, status: automation.status, held: automation.held }).collect())
        }).await
    }

    /// Claims and performs what is due, returning when the next one is.
    async fn start_due(self: &Arc<Self>) -> Result<Option<i64>, Failure> {
        let listed = self.list();
        let waiting = listed.automations.iter().any(|automation| automation.latest.as_ref().is_some_and(|latest| latest.next_at.is_some()));
        let listening = self.listening();
        if !waiting && (listed.paused || !listening && listed.automations.iter().all(|automation| automation.next_due.is_none())) { return Ok(None); }
        let known = if listening { self.conversations.known().await.map_err(broken)? } else { Vec::new() };
        let (assistants, push) = (Arc::clone(&self.conversations.assistants), Arc::clone(&self.push));
        let (now, browsers) = (self.clock.now(), self.push.browsers());
        let (claimed, next) = self.write(move |db| {
            // A step due while everything is paused is refused there and then, not left to surprise anyone later.
            let mut claimed = db.prepare("UPDATE occurrences SET wake = NULL WHERE wake <= ? RETURNING id")?.query_map([now], |row| row.get(0).map(Claimed::Step))?.collect::<rusqlite::Result<Vec<_>>>()?;
            let waking: Option<i64> = db.query_row("SELECT MIN(wake) FROM occurrences WHERE wake IS NOT NULL", [], |row| row.get(0))?;
            if paused(db)? { return Ok((claimed, waking)); }
            for automation in select(db, "a.status = 'scheduled' AND a.next_due <= ? AND a.revision = a.approved_revision ORDER BY a.next_due", [now])? {
                // Recording the end of the occurrence in flight wakes this again.
                if automation.running() { continue; }
                let Some(first) = automation.next_due else { continue };
                if let Some(barred) = automation.parted(&assistants) {
                    hold(db, &automation, &barred)?;
                    continue;
                }
                // However many times passed, only the latest can still start.
                let (at, skipped) = automation.trigger.latest(first, now);
                let outcome = if now > at + automation.grace { Outcome::Missed } else { Outcome::Running };
                let key = format!("{}:at:{at}", automation.revision);
                claimed.extend(claim(db, &automation, Start { key: &key, cause: Cause::Scheduled, due: Some(at), outcome, event: None, skipped }, &browsers, now)?);
                // A call can still be cancelled until it is sent, so it isn't finished until it settles.
                let status = if !automation.trigger.once() || automation.works() && outcome == Outcome::Running { Status::Scheduled } else { Status::Finished };
                let next = automation.trigger.next(now);
                db.execute("UPDATE automations SET status = ?, next_due = ?, updated = ? WHERE id = ?", params![text(&status), next, now, automation.id])?;
                if automation.trigger.repeats() && next.is_none() { hold(db, &automation, &Barred { reason: automation.trigger.lost(), stale: false })?; }
            }
            claimed.extend(events::start(db, &assistants, &known, &push, now)?);
            let next: Option<i64> = db.query_row("SELECT MIN(next_due) FROM automations WHERE status = 'scheduled' AND next_due > ?", [now], |row| row.get(0))?;
            Ok((claimed, next.into_iter().chain(waking).min()))
        }).await?;
        for claimed in claimed { self.perform(claimed); }
        Ok(next)
    }

    fn perform(self: &Arc<Self>, claimed: Claimed) {
        let automations = Arc::clone(self);
        tokio::spawn(async move {
            let performed = match claimed {
                Claimed::Push { occurrence, item, browsers } => automations.announce(occurrence, item, browsers).await,
                Claimed::Report(report) => automations.report(report).await,
                Claimed::Step(occurrence) => automations.carry_out(occurrence).await,
            };
            if let Err((_, error)) = performed { eprintln!("cannot record an Automation's outcome: {error}"); }
        });
    }

    /// Pushes to browsers and records what became of it.
    async fn announce(&self, occurrence: i64, item: Attention, browsers: Vec<String>) -> Result<(), Failure> {
        let sent = futures_util::future::join_all(browsers.iter().map(|browser| self.push.deliver(&item, browser))).await;
        let now = self.clock.now();
        self.write(move |db| {
            let mut outcome = Outcome::Succeeded;
            for (browser, sent) in browsers.iter().zip(sent) {
                let (delivered, error) = match sent {
                    Ok(()) => (Outcome::Succeeded, None),
                    Err(Undelivered::Refused(error)) => (Outcome::Failed, Some(error)),
                    Err(Undelivered::Unknown(error)) => (Outcome::Uncertain, Some(error)),
                };
                if delivered == Outcome::Uncertain { outcome = delivered; }
                db.execute("UPDATE deliveries SET outcome = ?, error = ?, finished = ? WHERE occurrence = ? AND destination = 'browser:' || ?", params![text(&delivered), error, now, occurrence, browser])?;
            }
            // The notification itself was recorded with the claim, so only its pushes can fail.
            db.execute("UPDATE attempts SET outcome = 'succeeded', finished = ? WHERE occurrence = ? AND outcome = 'running'", params![now, occurrence])?;
            db.execute("UPDATE occurrences SET outcome = ?, finished = ? WHERE id = ? AND outcome = 'running'", params![text(&outcome), now, occurrence])?;
            Ok(())
        }).await
    }

    /// Takes an occurrence as far as it can go now, recording what came of each approved call, with no Chat, Agent or Device needed.
    async fn carry_out(self: &Arc<Self>, occurrence: i64) -> Result<(), Failure> {
        while let Some(pending) = self.read(move |db| pending(db, occurrence)).await? {
            let settled = self.attempt(occurrence, &pending).await?;
            if matches!(settled, Settled::Early) { return Ok(()); }
            let (now, browsers) = (self.clock.now(), self.push.browsers());
            if let Some(claimed) = self.write(move |db| settle(db, occurrence, settled, &browsers, now)).await? { self.perform(claimed); }
        }
        // What changed while it was under way was left for now.
        self.audit().await
    }

    async fn attempt(&self, occurrence: i64, pending: &Pending) -> Result<Settled, Failure> {
        if pending.sent { return self.recover(occurrence, pending, pending.asked, UNHEARD.to_owned()).await; }
        if let Step::Prompt(prompt) = &pending.steps[pending.step] { return self.prompt(occurrence, &pending.belongs, prompt).await; }
        let Belongs::Assistant(assistant) = &pending.belongs else { return Ok(Settled::failed(UNCONNECTED)) };
        match &pending.steps[pending.step] {
            Step::Call(call) => self.call(occurrence, assistant, pending, call).await,
            Step::Logic(logic) => self.decide(occurrence, assistant, pending, logic).await,
            Step::Program(program) => self.run(occurrence, assistant, program).await,
            Step::Analysis(analysis) => self.analyse(occurrence, assistant, analysis).await,
            Step::Notify { .. } | Step::Prompt(_) => Ok(Settled::failed(GONE)),
        }
    }

    /// Reaches what a call is for, refusing before waiting for that server and before starting or contacting it.
    async fn reach(&self, occurrence: i64, assistant: &str, call: &Call) -> Result<Result<Line, Settled>, Failure> {
        if let Some(refused) = self.admit(occurrence, Go::Check).await? { return Ok(Err(refused)); }
        let mut line = match self.conversations.assistants.line(assistant, call).await {
            Ok(line) => line,
            Err(reason) => return Ok(Err(Settled::failed(reason))),
        };
        if let Some(refused) = self.admit(occurrence, Go::Check).await? { return Ok(Err(refused)); }
        if let Err(fault) = line.open().await {
            // A decision that ended the connection explains it better than the connection does.
            if let Some(refused) = self.admit(occurrence, Go::Check).await? { return Ok(Err(refused)); }
            return Ok(Err(if fault.altered { Settled::Blocked { reason: fault.reason, ended: true } } else { Settled::failed(fault.reason) }));
        }
        Ok(Ok(line))
    }

    async fn call(&self, occurrence: i64, assistant: &str, pending: &Pending, call: &Call) -> Result<Settled, Failure> {
        let mut line = match self.reach(occurrence, assistant, call).await? {
            Ok(line) => line,
            Err(settled) => return Ok(settled),
        };
        let seen = match call.role {
            Some(_) => match pending.find(&mut line).await {
                Ok(seen) => Some(seen),
                Err(settled) => return Ok(settled),
            },
            None => None,
        };
        let dispatch = seen.as_ref().map(|seen| (seen.login.clone(), seen.receipt.clone()));
        if let Some(refused) = self.admit(occurrence, Go::Send(seen)).await? { return Ok(refused); }
        let asked = self.clock.now();
        let answer = line.call(call, dispatch.as_ref().map(|(login, receipt)| (login.as_str(), receipt.as_str()))).await;
        drop(line);
        let Some((role, (login, receipt))) = call.role.zip(dispatch) else { return Ok(Settled::answered(call, answer)) };
        Ok(match answer {
            Answer::Done(evidence, data) => match proof(role, &data, &login, asked, self.clock.now()) {
                Some(at) => Settled::Done { evidence, at: Some(at) },
                None => Settled::Uncertain { reason: pending.unproven(call), evidence: Some(evidence) },
            },
            Answer::Silent => Settled::Uncertain { reason: pending.unproven(call), evidence: None },
            Answer::Lost(fault) if fault.uncertain => self.recover(occurrence, &Pending { login: Some(login), receipt: Some(receipt), ..pending.clone() }, asked, unsure(&fault.reason)).await?,
            answer => Settled::answered(call, answer),
        })
    }

    /// Reads what logic decides on, evaluates it, and makes each approved call it asks for at most once in this occurrence.
    async fn decide(&self, occurrence: i64, assistant: &str, pending: &Pending, logic: &Logic) -> Result<Settled, Failure> {
        let _turn = self.deciding.acquire().await.map_err(broken)?;
        let mut inputs = Map::new();
        for (index, name) in logic.inputs.iter().enumerate() {
            let step = 1 + index;
            let Some(call) = pending.steps.get(step).and_then(Step::call) else { return Ok(Settled::failed(GONE)) };
            let mut line = match self.reach(occurrence, assistant, call).await? {
                Ok(line) => line,
                Err(settled) => return Ok(settled),
            };
            if let Some(refused) = self.admit(occurrence, Go::Check).await? { return Ok(refused); }
            let (evidence, data) = match line.call(call, None).await {
                Answer::Done(evidence, data) => (evidence, data),
                Answer::Silent => return Ok(Settled::failed(format!("{} answered nothing for {name}.", call.name))),
                Answer::Failed(evidence) => return Ok(Settled::failed(format!("{} couldn't answer for {name}: {evidence}", call.name))),
                Answer::Lost(fault) => return Ok(Settled::failed(fault.reason)),
            };
            if data.to_string().len() > logic::INPUT_BYTES { return Ok(Settled::failed(format!("{} answered more than 64 KiB for {name}.", call.name))); }
            let now = self.clock.now();
            self.write(move |db| Ok(db.execute("INSERT INTO attempts(occurrence, step, attempt, started, finished, outcome, sent, evidence)
                SELECT ?1, ?2, COUNT(*) + 1, ?3, ?3, 'succeeded', 1, ?4 FROM attempts WHERE occurrence = ?1 AND step = ?2", params![occurrence, step as i64, now, evidence])?)).await?;
            inputs.insert(name.clone(), data);
        }
        if let Some(refused) = self.admit(occurrence, Go::Check).await? { return Ok(refused); }
        let first = 1 + logic.inputs.len();
        // A stopped Host may have made some of its calls already.
        let (state, offset, mut made) = self.read(move |db| {
            let (state, trigger) = db.query_row("SELECT a.state, r.trigger FROM occurrences o JOIN automations a ON a.id = o.automation JOIN revisions r ON r.automation = a.id AND r.revision = o.revision WHERE o.id = ?", [occurrence],
                |row| Ok((row.get::<_, Option<String>>("state")?, stored::<Trigger>(row, "trigger")?)))?;
            let made = db.prepare("SELECT step FROM attempts WHERE occurrence = ? AND step >= ? AND outcome = 'succeeded'")?.query_map(params![occurrence, first as i64], |row| Ok(row.get::<_, u32>(0)? as usize))?.collect::<rusqlite::Result<BTreeSet<_>>>()?;
            Ok((state.and_then(|state| serde_json::from_str(&state).ok()).unwrap_or_default(), trigger, made))
        }).await.map(|(state, trigger, made)| (state, offset(trigger.zone(), self.clock.now()), made))?;
        let job = Job { code: logic.code.clone(), inputs, state, actions: logic.actions.clone(), now: self.clock.now().div_euclid(1000), offset };
        let mut worker = match Worker::start(&job).await {
            Ok(worker) => worker,
            Err(reason) => return Ok(Settled::failed(reason)),
        };
        loop {
            let name = match worker.next().await {
                Ok(Next::Use(name)) => name,
                Ok(Next::Done { state, notice }) => {
                    if made.is_empty() && let Some(refused) = self.admit(occurrence, Go::Check).await? { return Ok(refused); }
                    return Ok(Settled::Decided { state, notice });
                }
                Err(reason) => return Ok(Settled::failed(reason)),
            };
            let step = logic.actions.iter().position(|action| *action == name).map(|index| first + index);
            let Some((step, call)) = step.and_then(|step| Some((step, pending.steps.get(step)?.call()?))) else { return Ok(Settled::failed(format!("It asked for {name}, which wasn't approved."))) };
            if made.insert(step) && let Some(settled) = self.make(occurrence, assistant, step, call).await? { return Ok(settled); }
            if let Err(reason) = worker.go_on().await { return Ok(Settled::failed(reason)); }
        }
    }

    /// Makes one call logic asked for, or says why the occurrence ends there.
    async fn make(&self, occurrence: i64, assistant: &str, step: usize, call: &Call) -> Result<Option<Settled>, Failure> {
        let mut line = match self.reach(occurrence, assistant, call).await? {
            Ok(line) => line,
            Err(settled) => return Ok(Some(settled)),
        };
        if let Some(refused) = self.admit(occurrence, Go::Use(step)).await? { return Ok(Some(refused)); }
        let answer = line.call(call, None).await;
        drop(line);
        let evidence = match Settled::answered(call, answer) {
            Settled::Done { evidence, .. } => evidence,
            settled => return Ok(Some(settled)),
        };
        let now = self.clock.now();
        self.write(move |db| Ok(db.execute("UPDATE attempts SET outcome = 'succeeded', evidence = ?, finished = ? WHERE occurrence = ? AND step = ? AND outcome = 'running'", params![evidence, now, occurrence, step as i64])?)).await?;
        Ok(None)
    }

    async fn run(&self, occurrence: i64, assistant: &str, program: &Program) -> Result<Settled, Failure> {
        if let Some(refused) = self.admit(occurrence, Go::Check).await? { return Ok(refused); }
        if let Err(Barred { reason, stale }) = program.verify().await { return Ok(if stale { Settled::Blocked { reason, ended: true } } else { Settled::failed(reason) }); }
        if let Some(refused) = self.admit(occurrence, Go::Send(None)).await? { return Ok(refused); }
        let ran = match self.conversations.assistants.run(assistant, program).await {
            Ok(ran) => ran,
            Err(reason) => return Ok(Settled::failed(reason)),
        };
        Ok(match ran.failed {
            None => Settled::Done { evidence: ran.printed, at: None },
            Some(reason) if ran.uncertain => Settled::Uncertain { reason, evidence: Some(ran.printed) },
            Some(reason) => Settled::Failed { reason, evidence: Some(ran.printed) },
        })
    }

    /// Has what changed since the last delivered report written up, or ends there if nothing did.
    async fn analyse(&self, occurrence: i64, assistant: &str, analysis: &Analysis) -> Result<Settled, Failure> {
        if let Some(refused) = self.admit(occurrence, Go::Check).await? { return Ok(refused); }
        let blocked = |reason: String| Ok(Settled::Blocked { reason, ended: false });
        if let Some(reason) = self.outstanding(occurrence).await? { return blocked(reason); }
        let host = &self.conversations;
        let Some(revision) = host.assistants.list().iter().find(|other| other.id == assistant).map(|assistant| assistant.scope_revision) else { return Ok(Settled::failed(GONE)) };
        let errand = Errand { revision, project: analysis.only().map(str::to_owned), alone: false };
        let scope = match Scope::errand(host, assistant, &errand).await {
            Ok(scope) => scope,
            Err(reason) => return Ok(Settled::failed(reason)),
        };
        let now = self.clock.now();
        let starting = text(&Covered::starting(now));
        let (automation, covered) = self.write(move |db| Ok(db.query_row("UPDATE automations SET covered = ifnull(covered, ?) WHERE id = (SELECT automation FROM occurrences WHERE id = ?) RETURNING id, covered", params![starting, occurrence],
            |row| Ok((row.get::<_, String>("id")?, stored::<Covered>(row, "covered")?)))?)).await?;
        let Selected { window, covers, text: activity, supplied } = match analysis::select(host, &scope, covered, now).await {
            Ok(selected) => selected,
            Err(error) => return Ok(Settled::failed(error.to_string())),
        };
        let shown = text(&window);
        let covers = (window.count > 0).then(|| text(&covers));
        self.write(move |db| Ok(db.execute("UPDATE occurrences SET window = ?, covers = ? WHERE id = ?", params![shown, covers, occurrence])?)).await?;
        if window.count == 0 { return Ok(Settled::Decided { state: None, notice: None }); }

        if !host.assistants.supply(&scope, supplied).await.map_err(broken)? { return blocked(NARROWED.to_owned()); }
        let known = host.known().await.map_err(broken)?;
        let rig = match host.assistants.analyses(assistant, analysis, &known) {
            Ok(rig) => rig,
            Err(Barred { reason, stale }) => return Ok(Settled::Blocked { reason, ended: stale }),
        };
        let directory = host.assistants.errand_directory(assistant, &errand).map_err(broken)?;
        let chat = match host.chats.start_errand(Owner::Assistant(assistant.to_owned()), &directory, &rig, &automation, errand).await {
            Ok(chat) => Closing { chats: Arc::clone(&host.chats), id: chat.id },
            Err(error) => return Ok(Settled::failed(format!("{} couldn't start: {error}", rig.name))),
        };
        if let Some(refused) = self.admit(occurrence, Go::Send(None)).await? { return Ok(refused); }
        let prompt = window.prompt(&analysis.instructions, &activity);
        let ended = tokio::select! {
            biased;
            reason = self.overtaken(occurrence, assistant, revision) => return blocked(reason),
            ended = tokio::time::timeout(WRITING, host.chats.answer_errand(&chat.id, &prompt)) => ended,
        };
        Ok(match ended {
            Ok(Ended::Answered(report)) => Settled::Done { evidence: cut(&report, REPORT_BYTES), at: None },
            Ok(Ended::Failed(reason)) => Settled::failed(cut(&reason, MESSAGE_CHARS)),
            Ok(Ended::Overstepped(wanted)) => Settled::Blocked { reason: format!("Its Agent wanted to {}, which you didn’t approve, so Stampede stopped it.", cut(&wanted, MESSAGE_CHARS)), ended: false },
            Err(_) => Settled::failed("Its Agent was still writing after 30 minutes, so Stampede stopped it."),
        })
    }

    /// Waits for the user to change something an analysis under way depends on, and says what.
    async fn overtaken(&self, occurrence: i64, assistant: &str, revision: i64) -> String {
        let (mut listed, mut assistants) = (self.subscribe(), self.conversations.assistants.subscribe());
        loop {
            listed.mark_unchanged();
            if !assistants.borrow_and_update().iter().any(|other| other.id == assistant && other.scope_revision == revision) { return self.conversations.assistants.off(assistant).unwrap_or_else(|| NARROWED.to_owned()); }
            let ended = self.read(move |db| db.query_row("SELECT a.status = 'cancelled' OR a.approved_revision IS NOT o.revision FROM occurrences o JOIN automations a ON a.id = o.automation WHERE o.id = ?", [occurrence], |row| row.get(0))).await;
            if ended.unwrap_or(true) { return "You changed or cancelled this while it was being written, so Stampede stopped it.".to_owned(); }
            tokio::select! {
                changed = listed.changed() => if changed.is_err() { return std::future::pending().await },
                changed = assistants.changed() => if changed.is_err() { return std::future::pending().await },
            }
        }
    }

    /// Why an analysis should wait, as its report couldn't arrive or an earlier one still hasn't. That one is tried again first, so nothing
    /// is written up twice and nothing is skipped.
    async fn outstanding(&self, occurrence: i64) -> Result<Option<String>, Failure> {
        let Some(automation) = self.read(move |db| {
            let id: String = db.query_row("SELECT automation FROM occurrences WHERE id = ?", [occurrence], |row| row.get(0))?;
            find(db, &id)
        }).await? else { return Ok(Some(GONE.to_owned())) };
        let to = match self.conversations.reverify(&automation.belongs, automation.delivery).await {
            Ok(Delivery::Report { to, .. }) => to,
            Ok(_) => return Ok(None),
            Err(reason) => return Ok(Some(format!("{reason} Choose where to deliver."))),
        };
        let (id, now) = (automation.id, self.clock.now());
        let automation = id.clone();
        let again = self.write(move |db| match delivery::outstanding(db, &automation)? {
            Some((held, _)) => delivery::retry(db, &automation, held, Some(&to), now),
            None => Ok(Vec::new()),
        }).await?;
        for report in again { self.report(report).await?; }
        Ok(self.read(move |db| delivery::outstanding(db, &id)).await?.map(|(_, error)| format!("Its last report hasn’t been delivered yet. {}", error.unwrap_or_default()).trim_end().to_owned()))
    }

    /// Sends a conversation its approved message, once.
    async fn prompt(&self, occurrence: i64, belongs: &Belongs, prompt: &Prompt) -> Result<Settled, Failure> {
        if let Some(refused) = self.admit(occurrence, Go::Check).await? { return Ok(refused); }
        if prompt.to.kind() == delivery::Kind::Linked { return self.instruct(occurrence, belongs, prompt).await; }
        let chat = match self.conversations.addressed(belongs, &prompt.to, prompt.reopen).await {
            Ok(chat) => chat,
            Err(reason) => return Ok(Settled::Blocked { reason, ended: false }),
        };
        if let Some(refused) = self.admit(occurrence, Go::Send(None)).await? { return Ok(refused); }
        let directed = (prompt.to.kind() == delivery::Kind::Thread).then(|| crate::templates::directed("an Automation", &prompt.text));
        self.conversations.chats.send(&chat, directed.as_deref().unwrap_or(&prompt.text), true, &[]);
        Ok(Settled::Done { evidence: String::new(), at: None })
    }

    /// Hands a Linked Chat its approved message, which waits there behind whatever that Chat has to do first.
    async fn instruct(&self, occurrence: i64, belongs: &Belongs, prompt: &Prompt) -> Result<Settled, Failure> {
        let blocked = |reason| Ok(Settled::Blocked { reason, ended: false });
        if let Err(reason) = self.conversations.directs(belongs, &prompt.to, prompt.reopen).await { return blocked(reason); }
        if let Some(refused) = self.admit(occurrence, Go::Send(None)).await? { return Ok(refused); }
        let (automation, revision) = self.read(move |db| db.query_row("SELECT automation, revision FROM occurrences WHERE id = ?", [occurrence], |row| Ok((row.get(0)?, row.get(1)?)))).await?;
        match self.conversations.assistants.schedule(prompt.to.id(), Rule { automation, revision }, &prompt.text, prompt.reopen).await {
            Ok(evidence) => Ok(Settled::Done { evidence, at: None }),
            Err(reason) => blocked(reason),
        }
    }

    /// Looks for proof of a call whose answer never came, without making it again.
    async fn recover(&self, occurrence: i64, pending: &Pending, asked: i64, reason: String) -> Result<Settled, Failure> {
        let lost = Settled::Uncertain { reason, evidence: None };
        let (Belongs::Assistant(assistant), Some(role), Some(login), Some(id)) = (&pending.belongs, pending.steps[pending.step].role(), &pending.login, &pending.receipt) else { return Ok(lost) };
        let Some(find) = pending.steps[0].call() else { return Ok(lost) };
        let (known, assistants) = (self.conversations.known().await.map_err(broken)?, Arc::clone(&self.conversations.assistants));
        let approved = self.read(move |db| {
            let (automation, revision): (String, i64) = db.query_row("SELECT automation, revision FROM occurrences WHERE id = ?", [occurrence], |row| Ok((row.get(0)?, row.get(1)?)))?;
            Ok(self::find(db, &automation)?.is_some_and(|automation| automation.revision == revision && automation.approved_at.is_some() && automation.standing(&assistants, &known).is_ok()))
        }).await?;
        if !approved { return Ok(lost); }
        let Ok(mut line) = self.conversations.assistants.line(assistant, find).await else { return Ok(lost) };
        if line.open().await.is_err() { return Ok(lost); }
        let Answer::Done(evidence, data) = line.call(find, None).await else { return Ok(lost) };
        Ok(match receipt(role, &data, login, id, asked, self.clock.now()) {
            Some(at) => Settled::Done { evidence, at: Some(at) },
            None => lost,
        })
    }

    /// Why an occurrence may not go on, if it may not. What it is about to do is recorded as sent in the same step, so whatever the
    /// user changes either comes first and stops it, or comes after it left.
    async fn admit(&self, occurrence: i64, go: Go) -> Result<Option<Settled>, Failure> {
        let (known, assistants) = (self.conversations.known().await.map_err(broken)?, Arc::clone(&self.conversations.assistants));
        let now = self.clock.now();
        self.write(move |db| {
            let refused = refusal(db, occurrence, &assistants, &known, now)?;
            if refused.is_some() { return Ok(refused); }
            let seen = match go {
                Go::Check => return Ok(None),
                Go::Use(step) => {
                    db.execute("INSERT INTO attempts(occurrence, step, attempt, started, outcome, sent) VALUES (?, ?, 1, ?, 'running', 1)", params![occurrence, step as i64, now])?;
                    return Ok(None);
                }
                Go::Send(seen) => seen,
            };
            db.execute("UPDATE attempts SET sent = 1, started = ?, login = ?, receipt = ? WHERE occurrence = ? AND outcome = 'running'",
                params![now, seen.as_ref().map(|seen| &seen.login), seen.as_ref().map(|seen| &seen.receipt), occurrence])?;
            if let Some(seen) = seen {
                db.execute("INSERT INTO attempts(occurrence, step, attempt, started, finished, outcome, sent, login, evidence)
                    SELECT ?1, 0, COUNT(*) + 1, ?2, ?2, 'succeeded', 1, ?3, ?4 FROM attempts WHERE occurrence = ?1 AND step = 0", params![occurrence, now, seen.login, seen.evidence])?;
            }
            Ok(None)
        }).await
    }

    /// Delivers a report whose attempt was claimed, then announces it if the rule asks for that.
    async fn report(&self, report: i64) -> Result<(), Failure> {
        let Some(pending) = self.read(move |db| delivery::pending(db, report)).await? else { return Ok(()) };
        let settled = pending.settle(&self.conversations).await;
        let (now, browsers) = (self.clock.now(), self.push.browsers());
        let announced = self.write(move |db| {
            let Some(news) = pending.record(db, report, settled, now)? else { return Ok(None) };
            let item = Attention { failed: matches!(news, News::Failed), ..pending.automation.attention(pending.occurrence, now, None, news.text()) };
            claim_pushes(db, pending.occurrence, &browsers, now)?;
            Ok(Some((pending.occurrence, item, browsers)))
        }).await?;
        match announced {
            Some((occurrence, item, browsers)) => self.announce(occurrence, item, browsers).await,
            None => Ok(()),
        }
    }

    /// Records an Agent's proposal, or its change to an earlier one, for the user to review.
    async fn propose(&self, belongs: Belongs, origin: Origin, here: Target, mut request: Proposal) -> Result<Automation, Failure> {
        let now = self.clock.now();
        let current = match request.automation.clone() {
            Some(id) => self.read(move |db| find(db, &id)).await?.filter(|automation| automation.same(&belongs)),
            None => None,
        };
        let reviewed = current.as_ref().map(|automation| automation.revision);
        let work = self.asked(&belongs, &here, current.as_ref().map_or(&[], |automation| &automation.steps), &mut request).await?;
        let watch = match request.when.take() {
            Some(_) if request.at.is_some() || request.in_minutes.is_some() || request.repeat.is_some() => return Err((StatusCode::CONFLICT, "Provide either `when` or a time, not both.".to_owned())),
            Some(when) => Some(self.watch_for(&belongs, &origin.chat_id, when, request.time_zone.as_deref()).await?),
            None => None,
        };
        let analysed = matches!(work.as_deref(), Some([Step::Analysis(_)]));
        self.write(move |db| {
            let current = match &request.automation {
                Some(id) => match find(db, id)?.filter(|automation| automation.same(&belongs)) {
                    Some(automation) if Some(automation.revision) != reviewed => return refuse(CHANGED),
                    Some(automation) if automation.settled() => return refuse("That Automation is over. Propose a new one without `automation`."),
                    Some(automation) => Some(automation),
                    None => return refuse("There is no Automation with that id here."),
                },
                None => None,
            };
            let steps = match (work, &request.message, &current) {
                (Some(work), ..) => work,
                (None, Some(message), _) => vec![Step::Notify { message: valid(message)? }],
                (None, None, Some(automation)) => automation.steps.clone(),
                (None, None, None) => return refuse("Provide the reminder's `message`."),
            };
            let trigger = match watch {
                Some(watch) => Trigger::Event(watch),
                None => timed(current.as_ref().map(|automation| &automation.trigger), request.at, request.in_minutes, request.repeat, request.time_zone, now)?,
            };
            if matches!(steps[0], Step::Prompt(_)) && matches!(&trigger, Trigger::Event(watch) if watch.chats()) {
                return refuse("A Chat's events can't send a message to a Chat, as that could set itself off. Use a time, or leave a report instead.");
            }
            let grace = grace(&trigger, &steps, request.late_minutes, current.as_ref())?;
            let quiet = matches!(steps[0], Step::Call(_) | Step::Program(_) | Step::Prompt(_));
            let delivery = match (request.deliver_to, &current) {
                (Some(DeliverTo::ThisChat), _) => Delivery::Report { to: here, push: false },
                (None, Some(automation)) if !(steps[0].tells() && automation.delivery == Delivery::Quiet) => automation.delivery.clone(),
                (None, _) if analysed => Delivery::Report { to: here, push: false },
                (Some(DeliverTo::Nowhere), _) if steps[0].tells() => return refuse("A reminder or a report has to go somewhere."),
                (Some(DeliverTo::Nowhere), _) => Delivery::Quiet,
                (None, _) if quiet => Delivery::Quiet,
                (Some(DeliverTo::Devices), _) | (None, _) => Delivery::Devices,
            };
            let id = current.as_ref().map_or_else(new_id, |automation| automation.id.clone());
            if current.is_none() { create(db, &id, &belongs, &origin, now)?; }
            revise(db, &id, &trigger, &steps, &delivery, grace, now)?;
            db.execute("UPDATE automations SET status = 'proposed', next_due = NULL WHERE id = ?", [&id])?;
            find(db, &id)?.ok_or(Error::Broken(rusqlite::Error::QueryReturnedNoRows))
        }).await
    }

    /// Proposes a reminder the user accepted from a Temporary Thread, which it doesn't name.
    pub async fn keep(&self, id: String, assistant: &Assistant, message: String, trigger: Trigger, to: Option<Place>) -> Result<(), Failure> {
        let belongs = Belongs::Assistant(assistant.id.clone());
        let delivery = delivery::verified(self.conversations.verify(&belongs, Wanted::at(to, false)).await)?;
        let origin = Origin { chat_id: String::new(), title: assistant.called() };
        let now = self.clock.now();
        self.write(move |db| {
            if find(db, &id)?.is_some() { return refuse(copies::KEPT); }
            let (trigger, steps) = (trigger.checked(now)?, [Step::Notify { message: valid(&message)? }]);
            create(db, &id, &belongs, &origin, now)?;
            revise(db, &id, &trigger, &steps, &delivery, grace(&trigger, &steps, None, None)?, now)?;
            Ok(())
        }).await
    }

    pub async fn keeps(&self, id: String) -> Result<bool, Failure> {
        self.read(move |db| Ok(find(db, &id)?.is_some())).await
    }

    /// The work a proposal asks for, bound to what would do it, or nothing if it asks for a reminder. What it leaves out of a change
    /// stays the same.
    async fn asked(&self, belongs: &Belongs, here: &Target, current: &[Step], request: &mut Proposal) -> Result<Option<Vec<Step>>, Failure> {
        let works = current.first().is_some_and(|step| !matches!(step, Step::Notify { .. }));
        let changed = request.integration.is_some() || request.tool.is_some() || request.arguments.is_some() || request.target.is_some() || request.warning.is_some();
        let kinds = [changed, request.logic.is_some(), request.program.is_some(), request.analysis.is_some(), request.send.is_some()].into_iter().filter(|given| *given).count();
        if kinds == 0 && request.project.is_none() && (!works || request.message.is_some()) { return Ok(None); }
        let refuse = |reason: &str| Err((StatusCode::CONFLICT, reason.to_owned()));
        if request.send.is_some() && kinds == 1 && request.message.is_none() && request.project.is_none() { return self.sent(belongs, here, request.send.take()).await; }
        if kinds == 0 && request.project.is_none() && matches!(current, [Step::Prompt(_)]) { return Ok(None); }
        let Belongs::Assistant(assistant) = belongs else { return refuse(UNCONNECTED) };
        if request.message.is_some() { return refuse("Provide either a reminder's `message` or an `integration` and what to call."); }
        if kinds > 1 || request.send.is_some() { return refuse("Provide only one of an `integration` to call, `logic`, `program`, `analysis` and `send`, which takes no `project`."); }
        let thread = here.held().map(str::to_owned);
        let project = request.project.take();
        if let Some(rules) = request.logic.take() { return self.ruled(assistant, rules, project, thread).await.map(Some); }
        if let Some(wanted) = request.analysis.take() { return self.bind(assistant, vec![Work::Analyse(wanted, project, thread)]).await.map(Some); }
        if let Some(program) = request.program.take() { return self.bind(assistant, vec![Work::Run(program, project, thread)]).await.map(Some); }
        if kinds == 0 && works { return self.bind(assistant, again(current, project, thread)).await.map(Some); }
        if let Some(Warning { find, warn, sign_out }) = request.warning.take() {
            if request.tool.is_some() || request.arguments.is_some() { return refuse("Put each tool and its arguments inside `warning`."); }
            let (Some(integration), Some(target)) = (request.integration.take(), request.target.take()) else { return refuse("Provide the `integration` and `target` along with a `warning`.") };
            let parts = [(Role::Find, Some(find), Some(target)), (Role::Warn, Some(warn), None), (Role::SignOut, sign_out, None)];
            let wanted = parts.into_iter().filter_map(|(role, part, target)| part.map(|part| Asked {
                role: Some(role), integration: integration.clone(), tool: part.tool, arguments: part.arguments, target, project: project.clone(), thread: thread.clone(),
            }).map(Work::Call));
            return self.bind(assistant, wanted.collect()).await.map(Some);
        }
        let current = current.first().and_then(Step::call);
        if current.is_some_and(|call| call.role.is_some()) && request.tool.is_none() { return refuse("Provide the whole `warning` again to change what it calls."); }
        let (integration, tool) = (request.integration.take(), request.tool.take());
        // What was meant for one tool says nothing of another.
        let kept = current.filter(|call| call.role.is_none() && integration.as_ref().is_none_or(|id| *id == call.integration) && tool.as_ref().is_none_or(|tool| *tool == call.tool)).map(Call::wanted);
        let wanted = match (kept, integration, tool) {
            (Some(kept), ..) => Asked {
                arguments: request.arguments.take().unwrap_or(kept.arguments), target: request.target.take().or(kept.target), project: project.or(kept.project), thread, ..kept
            },
            (None, Some(integration), Some(tool)) => Asked { role: None, integration, tool, arguments: request.arguments.take().unwrap_or_default(), target: request.target.take(), project, thread },
            _ => return refuse("Provide both the `integration` and the `tool` to call."),
        };
        self.bind(assistant, vec![Work::Call(wanted)]).await.map(Some)
    }

    /// A message to one conversation of its owner's, for the user to approve.
    async fn sent(&self, belongs: &Belongs, here: &Target, send: Option<Message>) -> Result<Option<Vec<Step>>, Failure> {
        let refuse = |reason: String| (StatusCode::CONFLICT, reason);
        let Some(Message { to, text, reopen }) = send else { return Ok(None) };
        let text = text.trim().to_owned();
        if text.is_empty() || text.chars().count() > PROMPT_CHARS { return Err(refuse(format!("Provide `text` of 1–{PROMPT_CHARS} characters."))); }
        if text.chars().any(deceptive) { return Err(refuse("The `text` contains hidden or direction-changing characters. Remove them.".to_owned())); }
        let to = if to == "this" { here.clone() } else {
            self.conversations.target(belongs, &self.conversations.place(here, to), None).await.map_err(refuse)?
        };
        Ok(Some(vec![Step::Prompt(Box::new(Prompt { to, text, reopen }))]))
    }

    /// Checks logic an Agent wrote as far as that can be done without running it for the user.
    async fn ruled(&self, assistant: &str, rules: Rules, project: Option<String>, thread: Option<String>) -> Result<Vec<Step>, Failure> {
        let Rules { name, code, inputs, actions } = rules;
        let (reads, uses) = (inputs.iter().map(|input| input.name.clone()).collect(), actions.iter().map(|action| action.name.clone()).collect());
        let logic = Logic::new(&name, code, reads, uses).map_err(|reason| (StatusCode::CONFLICT, reason))?;
        {
            let _turn = self.deciding.acquire().await.map_err(broken)?;
            let job = Job { code: logic.code.clone(), inputs: logic.inputs.iter().map(|name| (name.clone(), Value::Null)).collect(), state: Value::Null, actions: logic.actions.clone(), now: 0, offset: 0 };
            Worker::start(&job).await.map_err(|reason| (StatusCode::CONFLICT, format!("The `code` can't be used. {reason}")))?;
        }
        let part = |role: Option<Role>| { let (project, thread) = (project.clone(), thread.clone()); move |part: Named| Work::Call(Asked { role, integration: part.integration, tool: part.tool, arguments: part.arguments, target: part.target, project: project.clone(), thread: thread.clone() }) };
        let work = std::iter::once(Work::Decide(logic)).chain(inputs.into_iter().map(part(Some(Role::Read)))).chain(actions.into_iter().map(part(None)));
        self.bind(assistant, work.collect()).await
    }

    async fn bind(&self, assistant: &str, work: Vec<Work>) -> Result<Vec<Step>, Failure> {
        let known = self.conversations.known().await.map_err(broken)?;
        let conflict = |reason| (StatusCode::CONFLICT, reason);
        let mut steps = Vec::new();
        for work in work {
            steps.push(match work {
                Work::Decide(logic) => Step::Logic(Box::new(logic)),
                Work::Call(wanted) => Step::Call(Box::new(self.conversations.assistants.pin(assistant, wanted, &known).await.map_err(conflict)?)),
                Work::Analyse(wanted, project, thread) => Step::Analysis(Box::new(self.conversations.assistants.pin_analysis(assistant, wanted, project, thread, &known).await.map_err(conflict)?)),
                Work::Send(mut prompt) => {
                    if prompt.to.kind() == delivery::Kind::Thread {
                        let (_, thread) = self.conversations.assistants.thread(prompt.to.id()).ok_or_else(|| conflict(CHANGED.to_owned()))?;
                        self.conversations.assistants.steady(&thread).map_err(conflict)?;
                        prompt.to = Target::thread(&thread);
                    }
                    Step::Prompt(prompt)
                }
                Work::Run(wanted, project, thread) => Step::Program(Box::new(self.conversations.assistants.pin_program(assistant, wanted, project, thread, &known).await.map_err(conflict)?)),
            });
        }
        Ok(steps)
    }

    /// Proposes the work of `revision` again, bound to what would do it now.
    async fn rebind(&self, id: String, revision: i64) -> Result<(), Failure> {
        let conflict = |reason: &str| (StatusCode::CONFLICT, reason.to_owned());
        let named = id.clone();
        let automation = self.read(move |db| find(db, &named)).await?.ok_or_else(|| conflict(GONE))?;
        if automation.revision != revision { return Err(conflict(CHANGED)); }
        let Belongs::Assistant(assistant) = &automation.belongs else { return Err(conflict(NOTHING_BOUND)) };
        if !automation.works() { return Err(conflict(NOTHING_BOUND)); }
        let steps = self.bind(assistant, again(&automation.steps, None, None)).await?;
        let now = self.clock.now();
        self.write(move |db| {
            let Some(automation) = find(db, &id)? else { return refuse(GONE) };
            if automation.revision != revision || automation.settled() { return refuse(CHANGED); }
            revise(db, &id, &automation.trigger, &steps, &automation.delivery, automation.grace, now)?;
            db.execute("UPDATE automations SET status = 'proposed', next_due = NULL WHERE id = ?", [&id])?;
            Ok(())
        }).await
    }

    async fn act(self: &Arc<Self>, id: String, action: Action) -> Result<(), Failure> {
        let (now, browsers) = (self.clock.now(), self.push.browsers());
        let action = match action {
            Action::Deliver { occurrence, to } => return self.redeliver(id, occurrence, to).await,
            Action::Rebind { revision } => return self.rebind(id, revision).await,
            action => action,
        };
        let known = match action {
            Action::Approve { .. } | Action::Edit { .. } | Action::Resume { .. } | Action::Run { .. } | Action::Warn { .. } => self.conversations.known().await,
            _ => Ok(Vec::new()),
        };
        let (assistants, epics) = (Arc::clone(&self.conversations.assistants), Arc::clone(&self.epics));
        let (action, aimed) = self.aim(&id, action).await?;
        let claimed = self.write(move |db| {
            let Some(automation) = find(db, &id)? else { return refuse(GONE) };
            let revision = match action {
                Action::Seen => {
                    db.execute("UPDATE occurrences SET unseen = 0 WHERE automation = ?", [&id])?;
                    db.execute("UPDATE automations SET held_unseen = 0 WHERE id = ?", [&id])?;
                    return Ok(None);
                }
                Action::Dismiss { occurrence } => {
                    delivery::dismiss(db, &id, occurrence, now)?;
                    return Ok(None);
                }
                Action::Deliver { .. } | Action::Rebind { .. } => return Ok(None),
                Action::Approve { revision } | Action::Edit { revision, .. } | Action::Pause { revision } | Action::Resume { revision } | Action::Cancel { revision } | Action::Revoke { revision } | Action::Run { revision } | Action::Warn { revision } => revision,
            };
            if revision != automation.revision { return refuse(CHANGED); }
            let become_ = |status: Status, due: Option<i64>| db.execute("UPDATE automations SET status = ?, next_due = ?, updated = ? WHERE id = ?", params![text(&status), due, now, id]);
            let standing = |automation: &Automation| match (automation.works() || matches!(automation.trigger, Trigger::Event(_)), &known) {
                (true, Err(error)) => refuse(error.clone()),
                (_, known) => automation.standing(&assistants, known.as_deref().unwrap_or_default()).or_else(|barred| refuse(barred.reason)),
            };
            match (action, automation.status) {
                // The same request from a second Device changes nothing.
                (Action::Approve { .. }, Status::Scheduled | Status::Paused | Status::Finished)
                | (Action::Pause { .. }, Status::Paused)
                | (Action::Resume { .. }, Status::Scheduled)
                | (Action::Revoke { .. }, Status::Proposed)
                | (Action::Cancel { .. }, Status::Cancelled) => {}
                (_, Status::Finished) => return refuse("This Automation has finished."),
                (_, Status::Cancelled) => return refuse("This Automation was cancelled."),
                (Action::Approve { .. }, Status::Proposed) => {
                    let due = automation.trigger.due(now)?;
                    if let Some(aimed) = aimed { delivery::verified(aimed)?; }
                    standing(&automation)?;
                    approve(db, &id, revision, now)?;
                    arm(db, &id, &automation.trigger, &epics)?;
                    become_(Status::Scheduled, due)?;
                }
                (Action::Edit { message, at, repeat, late_minutes, later, .. }, status) => {
                    if signing_out(db, &id)? { return refuse("The sign-out was already sent, so it can't be put off."); }
                    let trigger = match (later, &automation.trigger) {
                        (None, current) => Trigger::draft(Some(current), at.as_deref(), repeat, None, now)?.unwrap_or_else(|| current.clone()),
                        (Some(_), _) if at.is_some() || repeat.is_some() => return refuse("Provide either a time or `later`."),
                        (Some(minutes @ 1..=MAX_MINUTES), Trigger::Once { at, zone }) => Trigger::Once { at: automation.shown().unwrap_or(*at).max(*at) + minutes * MINUTE, zone: zone.clone() },
                        (Some(_), Trigger::Once { .. }) => return refuse("Provide `later` from 1 minute to five years."),
                        (Some(_), _) => return refuse("Only an Automation that happens once can be put off. Pause this one or change its schedule."),
                    };
                    let due = trigger.due(now)?;
                    let delivery = aimed.map(delivery::verified).transpose()?.unwrap_or_else(|| automation.delivery.clone());
                    let steps = match (automation.works(), message) {
                        (false, Some(message)) => vec![Step::Notify { message: valid(&message)? }],
                        (true, Some(_)) => return refuse("Ask its Assistant to change what this Automation does."),
                        (_, None) => automation.steps.clone(),
                    };
                    if steps[0].tells() && delivery == Delivery::Quiet { return refuse("A reminder or a report has to go somewhere."); }
                    standing(&Automation { delivery: delivery.clone(), ..automation.clone() })?;
                    let grace = grace(&trigger, &steps, late_minutes, Some(&automation))?;
                    let revision = revise(db, &id, &trigger, &steps, &delivery, grace, now)?;
                    approve(db, &id, revision, now)?;
                    arm(db, &id, &trigger, &epics)?;
                    become_(if status == Status::Paused { status } else { Status::Scheduled }, due)?;
                }
                (Action::Cancel { .. }, _) => {
                    become_(Status::Cancelled, None)?;
                    release(db, &id, now)?;
                }
                (Action::Revoke { .. }, _) => {
                    become_(Status::Proposed, None)?;
                    release(db, &id, now)?;
                    db.execute("UPDATE automations SET approved_revision = NULL, held = NULL, held_unseen = 0 WHERE id = ?", [&id])?;
                }
                (Action::Warn { .. }, Status::Proposed) if automation.held.is_some() && signs_out(&automation.steps) && automation.trigger.once() => {
                    let warning = Automation { steps: automation.steps.iter().filter(|step| step.role() != Some(Role::SignOut)).cloned().collect(), ..automation.clone() };
                    let delivery = aimed.map(delivery::verified).transpose()?.unwrap_or_else(|| automation.delivery.clone());
                    standing(&warning)?;
                    let revision = revise(db, &id, &Trigger::Once { at: now, zone: automation.trigger.zone().to_owned() }, &warning.steps, &delivery, CALL_LATE, now)?;
                    approve(db, &id, revision, now)?;
                    become_(Status::Scheduled, Some(now))?;
                }
                (Action::Warn { .. }, _) => return refuse("Only a sign-out that Stampede stopped can be left out."),
                (_, Status::Proposed) => return refuse("Approve this Automation first."),
                (Action::Pause { .. }, Status::Scheduled) if automation.trigger.once() && automation.next_due.is_none() => return refuse("This is already under way. Cancel it to stop it if it hasn't been sent."),
                (Action::Pause { .. }, Status::Scheduled) => {
                    become_(Status::Paused, automation.next_due)?;
                    release(db, &id, now)?;
                }
                (Action::Resume { .. }, Status::Paused) => {
                    standing(&automation)?;
                    become_(Status::Scheduled, automation.resumed(now)?)?;
                    arm(db, &id, &automation.trigger, &epics)?;
                    db.execute("UPDATE automations SET held = NULL, held_unseen = 0 WHERE id = ?", [&id])?;
                }
                (Action::Run { .. }, _) => {
                    if paused(db)? { return refuse("Automations are paused on this Host. Resume them first."); }
                    if automation.running() { return refuse("This Automation is already running."); }
                    standing(&automation)?;
                    return claim(db, &automation, Start { key: &format!("{revision}:manual:{}", new_id()), cause: Cause::Manual, due: None, outcome: Outcome::Running, event: None, skipped: 0 }, &browsers, now);
                }
                (Action::Seen | Action::Deliver { .. } | Action::Rebind { .. } | Action::Dismiss { .. }, _) => {}
            }
            Ok(None)
        }).await?;
        if let Some(claimed) = claimed { self.perform(claimed); }
        self.conversations.assistants.admit_or_log().await;
        Ok(())
    }

    /// Where an approval or an edit would have the current revision deliver, or why it can't.
    async fn aim(&self, id: &str, mut action: Action) -> Result<(Action, Option<Result<Delivery, String>>), Failure> {
        let wanted = match &mut action {
            Action::Edit { delivery, .. } => delivery.take(),
            Action::Approve { .. } | Action::Warn { .. } => None,
            _ => return Ok((action, None)),
        };
        let id = id.to_owned();
        let Some(automation) = self.read(move |db| find(db, &id)).await? else { return Ok((action, None)) };
        if let Step::Prompt(prompt) = &automation.steps[0] && let Err(reason) = self.conversations.reaches(&automation.belongs, &prompt.to).await {
            return Ok((action, Some(Err(reason))));
        }
        let aimed = match wanted {
            Some(wanted) => self.conversations.verify(&automation.belongs, wanted).await,
            None => self.conversations.reverify(&automation.belongs, automation.delivery).await,
        };
        Ok((action, Some(aimed)))
    }

    /// Delivers what is held up with an occurrence again, without repeating what the occurrence did.
    async fn redeliver(&self, id: String, occurrence: i64, to: Option<Place>) -> Result<(), Failure> {
        let to = match to {
            Some(place) => {
                let automation = id.clone();
                let automation = self.read(move |db| find(db, &automation)).await?.ok_or_else(|| (StatusCode::CONFLICT, GONE.to_owned()))?;
                Some(delivery::verified(self.conversations.target(&automation.belongs, &place, None).await)?)
            }
            None => None,
        };
        let now = self.clock.now();
        let claimed = self.write(move |db| delivery::retry(db, &id, occurrence, to.as_ref(), now)).await?;
        for report in claimed { self.report(report).await?; }
        Ok(())
    }

    /// Follows a Rig the user renamed, which is still the one they approved.
    pub async fn rename_rig(&self, original: String, name: String) -> Result<(), Failure> {
        self.write(move |db| Ok(db.execute("UPDATE revisions SET steps = json_set(steps, '$[0].rig', ?) WHERE json_extract(steps, '$[0].kind') = 'analysis' AND json_extract(steps, '$[0].rig') = ?", [name, original]).map(|_| ())?)).await
    }

    async fn pause_all(&self, on: bool) -> Result<(), Failure> {
        let (now, epics) = (self.clock.now(), Arc::clone(&self.epics));
        self.write(move |db| {
            if paused(db)? == on { return Ok(()); }
            db.execute("UPDATE host SET paused = ?", [on])?;
            for automation in select(db, "a.status = 'scheduled'", [])? {
                if on { disarm(db, &automation.id)?; continue; }
                arm(db, &automation.id, &automation.trigger, &epics)?;
                if automation.trigger.repeats() { db.execute("UPDATE automations SET next_due = ? WHERE id = ?", params![automation.resumed(now)?, automation.id])?; }
            }
            Ok(())
        }).await?;
        self.conversations.assistants.admit_or_log().await;
        Ok(())
    }

    /// The next times a schedule would come due, before anyone approves it.
    async fn preview(&self, id: String, Draft { at, repeat }: Draft) -> Result<Vec<i64>, Failure> {
        let now = self.clock.now();
        let automation = self.read(move |db| find(db, &id)).await?.ok_or_else(|| (StatusCode::NOT_FOUND, GONE.to_owned()))?;
        let trigger = Trigger::draft(Some(&automation.trigger), at.as_deref(), repeat, None, now)?.unwrap_or(automation.trigger);
        trigger.due(now)?;
        Ok(trigger.upcoming(now))
    }

    /// Commits `change`, then tells every Device and the scheduler.
    async fn write<T: Send + 'static>(&self, change: impl FnOnce(&Transaction) -> Result<T, Error> + Send + 'static) -> Result<T, Failure> {
        let (db, listed, attention) = (Arc::clone(&self.db), self.listed.clone(), Arc::clone(&self.attention));
        tokio::task::spawn_blocking(move || {
            let mut db = db.lock().unwrap();
            let transaction = db.transaction()?;
            let result = change(&transaction)?;
            transaction.commit()?;
            let next = list(&db)?;
            attention.publish(Source::Automations, needing(&db)?);
            listed.send_if_modified(|current| {
                let differs = **current != next;
                if differs { *current = Arc::new(next); }
                differs
            });
            Ok(result)
        }).await.map_err(broken)?.map_err(|error: Error| error.into())
    }

    async fn read<T: Send + 'static>(&self, query: impl FnOnce(&Connection) -> rusqlite::Result<T> + Send + 'static) -> Result<T, Failure> {
        let db = Arc::clone(&self.db);
        tokio::task::spawn_blocking(move || query(&db.lock().unwrap())).await.map_err(broken)?.map_err(broken)
    }
}

impl Occurrence {
    /// How it ended, in the words that introduce why.
    fn verdict(&self) -> &'static str {
        let sign_out = self.steps.iter().find(|attempt| attempt.step.role() == Some(Role::SignOut));
        match (sign_out.map(|attempt| attempt.outcome), self.outcome) {
            (Some(Outcome::Succeeded), _) | (None, Outcome::Succeeded) => "Done",
            (Some(Outcome::Uncertain), _) => "May have been signed out",
            (Some(_), _) => "Not signed out",
            (None, Outcome::Uncertain) => "May not have happened",
            // Only what logic asks for has no role and leaves more of the occurrence to go wrong.
            _ if self.steps.iter().any(|attempt| attempt.outcome == Outcome::Succeeded && attempt.step.call().is_some_and(|call| call.role.is_none())) => "Stopped partway",
            _ => "Not done",
        }
    }

    /// What its logic had to tell the user.
    fn notice(&self) -> Option<&str> {
        self.steps.iter().find(|attempt| attempt.step.logic().is_some())?.evidence.as_deref()
    }
}

impl Automation {
    fn running(&self) -> bool {
        self.latest.as_ref().is_some_and(|latest| latest.outcome == Outcome::Running)
    }

    fn settled(&self) -> bool {
        matches!(self.status, Status::Finished | Status::Cancelled)
    }

    /// Whether it does more than send a message.
    fn works(&self) -> bool {
        !matches!(self.steps[0], Step::Notify { .. })
    }

    fn label(&self) -> String {
        label(&self.steps)
    }

    /// When it is next due once resumed. Times that passed too long ago to catch up on were paused on purpose, so they aren't missed.
    fn resumed(&self, now: i64) -> Result<Option<i64>, Error> {
        if !self.trigger.repeats() { return Ok(self.next_due); }
        match self.next_due {
            Some(due) if due > now || self.trigger.latest(due, now).0 + self.grace >= now => Ok(Some(due)),
            _ => self.trigger.due(now),
        }
    }

    /// When a warning that its current revision still has to act on was proven to be on screen.
    fn shown(&self) -> Option<i64> {
        let latest = self.latest.as_ref().filter(|latest| latest.outcome == Outcome::Running && latest.revision == self.revision)?;
        latest.steps.iter().find_map(|attempt| attempt.confirmed_at.filter(|_| attempt.step.role() == Some(Role::Warn)))
    }

    fn same(&self, belongs: &Belongs) -> bool {
        self.belongs.columns().0 == belongs.columns().0 && self.belongs.columns().2 == belongs.columns().2
    }

    /// Whether everything its approval names is still as the user approved it.
    fn standing(&self, assistants: &Assistants, known: &[Known]) -> Result<(), Barred> {
        if let Some(barred) = self.parted(assistants) { return Err(barred); }
        if let Trigger::Event(watch) = &self.trigger { watch.standing(&self.belongs, assistants, known)?; }
        if !self.works() { return Ok(()); }
        if let Step::Prompt(prompt) = &self.steps[0] { return prompt.to.standing(assistants, known); }
        let Belongs::Assistant(assistant) = &self.belongs else { return Err(Barred { reason: UNCONNECTED.to_owned(), stale: true }) };
        self.steps.iter().try_for_each(|step| match step {
            Step::Call(call) => assistants.standing(assistant, call, known),
            Step::Program(program) => assistants.permits(assistant, program, known),
            Step::Analysis(analysis) => assistants.analyses(assistant, analysis, known).map(|_| ()),
            Step::Notify { .. } | Step::Logic(_) | Step::Prompt(_) => Ok(()),
        })
    }

    fn attention(&self, occurrence: i64, since: i64, why: Option<String>, label: &str) -> Attention {
        Attention {
            project_id: if let Belongs::Project(project) = &self.belongs { Some(project.id.clone()) } else { None },
            assistant_id: if let Belongs::Assistant(id) = &self.belongs { Some(id.clone()) } else { None },
            tab: Tab::Automation { automation_id: self.id.clone(), occurrence },
            label: label.split_whitespace().collect::<Vec<_>>().join(" "),
            status: chats::Status::Done,
            since: Some(since as u64),
            failed: why.is_some(),
            why: why.map(|text| Why { text, code: None }),
        }
    }
}

fn broken(error: impl ToString) -> Failure {
    (StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
}

/// How an enum of plain names is stored, which is how it is sent.
fn text(value: &impl Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(Value::String(text)) => text,
        value => value.unwrap_or_default().to_string(),
    }
}

fn stored<T: DeserializeOwned>(row: &Row, column: &str) -> rusqlite::Result<T> {
    let text: String = row.get(column)?;
    serde_json::from_str(&text).or_else(|_| serde_json::from_value(Value::String(text)))
        .map_err(|error| rusqlite::Error::FromSqlConversionFailure(0, Type::Text, Box::new(error)))
}

fn valid(message: &str) -> Result<String, Error> {
    let message = message.trim();
    if message.is_empty() || message.chars().count() > MESSAGE_CHARS { return refuse(format!("Provide a message of 1–{MESSAGE_CHARS} characters.")); }
    Ok(message.to_owned())
}

/// When a proposal has a rule act, or `current` if it doesn't say.
fn timed(current: Option<&Trigger>, at: Option<String>, minutes: Option<i64>, repeat: Option<Repeat>, name: Option<String>, now: i64) -> Result<Trigger, Error> {
    match minutes {
        Some(minutes @ 1..=MAX_MINUTES) if at.is_none() && repeat.is_none() => Ok(Trigger::Once { at: (now / 1000 + minutes * 60) * 1000, zone: zone(name.as_deref())?.1 }),
        Some(_) => refuse("Provide `in_minutes` from 1 to five years, without another time."),
        None => match Trigger::draft(current, at.as_deref(), repeat, name.as_deref(), now)?.or_else(|| current.cloned()) {
            Some(trigger) => Ok(trigger),
            None => refuse("Provide when to act: `at`, `in_minutes`, `repeat` or `when`."),
        },
    }
}

fn create(db: &Transaction, id: &str, belongs: &Belongs, origin: &Origin, now: i64) -> rusqlite::Result<()> {
    let (project, path, assistant) = belongs.columns();
    db.execute("INSERT INTO automations(id, revision, status, project, project_path, assistant, chat, chat_title, created, updated) VALUES (?, 0, 'proposed', ?, ?, ?, ?, ?, ?, ?)",
        params![id, project, path, assistant, origin.chat_id, origin.title, now, now]).map(|_| ())
}

/// How long past its time a rule may start: as asked, as before, or as usual, but never so late that its next time comes first or a call surprises anyone.
fn grace(trigger: &Trigger, steps: &[Step], minutes: Option<i64>, current: Option<&Automation>) -> Result<i64, Error> {
    let acts = !steps[0].tells();
    let most = if acts { CALL_LATE } else { LATE };
    let wanted = match (minutes, current) {
        (Some(minutes @ 0..=MAX_MINUTES), _) => minutes * MINUTE,
        (Some(_), _) => return refuse("Provide how late it may start as minutes, from 0."),
        (None, Some(current)) if current.trigger.once() == trigger.once() => current.grace,
        _ if trigger.once() || acts => most,
        _ => REPEAT_LATE,
    };
    let most = if let Trigger::Interval { every, .. } = trigger { most.min(every * MINUTE) } else { most };
    // A Host that wakes from sleep needs a moment to notice the time.
    Ok(wanted.clamp(MINUTE, most))
}

/// Whether what a rule sent may still go out.
fn stands(db: &Connection, rule: &Rule) -> rusqlite::Result<bool> {
    if paused(db)? { return Ok(false); }
    let approved = db.query_row("SELECT approved_revision IS ? AND status NOT IN ('proposed', 'paused', 'cancelled') FROM automations WHERE id = ?", params![rule.revision, rule.automation], |row| row.get(0)).optional()?;
    Ok(approved.unwrap_or_default())
}

fn paused(db: &Connection) -> rusqlite::Result<bool> {
    db.query_row("SELECT paused FROM host", [], |row| row.get(0))
}

/// Has an occurrence that waits for its next step look again now, and find that it may not go on, and drops the events that wait to start one.
fn release(db: &Transaction, id: &str, now: i64) -> rusqlite::Result<()> {
    disarm(db, id)?;
    db.execute("UPDATE occurrences SET wake = ? WHERE automation = ? AND wake IS NOT NULL", params![now, id]).map(|_| ())
}

/// Whether a sign-out has left the Host and not been answered.
fn signing_out(db: &Connection, id: &str) -> rusqlite::Result<bool> {
    db.query_row("SELECT EXISTS (SELECT 1 FROM attempts t JOIN occurrences o ON o.id = t.occurrence WHERE o.automation = ? AND t.step = 2 AND t.login IS NOT NULL AND t.sent = 1 AND t.outcome = 'running')", [id], |row| row.get(0))
}

/// Adds the next revision, which nothing has approved, and stops what the last one still had to do.
fn revise(db: &Transaction, id: &str, trigger: &Trigger, steps: &[Step], delivery: &Delivery, grace: i64, now: i64) -> rusqlite::Result<i64> {
    let revision: i64 = db.query_row("UPDATE automations SET revision = revision + 1, approved_revision = NULL, held = NULL, held_unseen = 0, updated = ? WHERE id = ? RETURNING revision", params![now, id], |row| row.get(0))?;
    // What it remembers was meant for the logic that kept it.
    db.execute("UPDATE automations SET state = NULL WHERE id = ?1 AND NOT EXISTS (SELECT 1 FROM revisions WHERE automation = ?1 AND revision = ?2 AND json_extract(steps, '$[0]') = json_extract(?3, '$[0]'))", params![id, revision - 1, text(&steps)])?;
    // Reports on one Project say nothing of what happened in another.
    db.execute("UPDATE automations SET covered = NULL WHERE id = ?1 AND NOT EXISTS (SELECT 1 FROM revisions WHERE automation = ?1 AND revision = ?2
        AND json_extract(steps, '$[0].kind') = json_extract(?3, '$[0].kind') AND json_extract(steps, '$[0].project') IS json_extract(?3, '$[0].project'))", params![id, revision - 1, text(&steps)])?;
    db.execute("INSERT INTO revisions(automation, revision, trigger, steps, delivery, grace, created) VALUES (?, ?, ?, ?, ?, ?, ?)",
        params![id, revision, text(trigger), text(&steps), text(delivery), grace, now])?;
    release(db, id, now)?;
    Ok(revision)
}

fn approve(db: &Transaction, id: &str, revision: i64, now: i64) -> rusqlite::Result<()> {
    db.execute("UPDATE revisions SET approved = ? WHERE automation = ? AND revision = ?", params![now, id, revision])?;
    db.execute("UPDATE automations SET approved_revision = ?, held = NULL, held_unseen = 0 WHERE id = ?", params![revision, id]).map(|_| ())
}

/// Pauses an Automation over what the user can undo, or ends its approval over what they must review again.
fn hold(db: &Transaction, automation: &Automation, barred: &Barred) -> rusqlite::Result<()> {
    if automation.held.as_ref() == Some(&barred.reason) && !barred.stale { return Ok(()); }
    if barred.stale {
        db.execute("UPDATE automations SET status = 'proposed', approved_revision = NULL, next_due = NULL, held = ?, held_unseen = 1 WHERE id = ?", params![barred.reason, automation.id])
    } else {
        db.execute("UPDATE automations SET status = 'paused', held = ?, held_unseen = 1 WHERE id = ?", params![barred.reason, automation.id])
    }.map(|_| ())
}

/// Holds every rule that may not go on as things stand, and forgets why one was held once it may.
fn sweep(db: &Transaction, assistants: &Assistants, known: &[Known], now: i64) -> rusqlite::Result<()> {
    for automation in select(db, "a.status IN ('scheduled', 'paused') ORDER BY a.created", [])? {
        // One under way is checked again just before its call.
        if automation.running() {
            if let Some(barred) = automation.parted(assistants) {
                if !automation.trigger.once() || automation.next_due.is_some() { hold(db, &automation, &barred)?; }
                release(db, &automation.id, now)?;
            }
            continue;
        }
        match automation.standing(assistants, known) {
            Err(barred) if barred.stale || automation.status == Status::Scheduled || automation.held.is_some() => hold(db, &automation, &barred)?,
            Ok(()) if automation.held.as_ref().is_some_and(|held| held != LOOPING && *held != automation.trigger.lost()) => { db.execute("UPDATE automations SET held = NULL, held_unseen = 0 WHERE id = ?", [&automation.id])?; }
            _ => {}
        }
    }
    Ok(())
}

/// The step an occurrence is at.
#[derive(Clone)]
struct Pending {
    belongs: Belongs,
    steps: Vec<Step>,
    step: usize,
    /// Whether it left the Host already, so only proof of it is left to find.
    sent: bool,
    /// The sign-in it was sent for, or that was warned before it.
    login: Option<String>,
    receipt: Option<String>,
    asked: i64,
}

/// A sign-in, as a server found it.
struct Seen {
    login: String,
    receipt: String,
    evidence: String,
}

impl Pending {
    /// Finds the sign-in this step is for, which must be the one that was warned, if any was.
    async fn find(&self, line: &mut Line) -> Result<Seen, Settled> {
        let Some(find) = self.steps[0].call() else { return Err(Settled::failed(GONE)) };
        let blocked = |reason: String, ended: bool| Err(Settled::Blocked { reason, ended });
        let name = find.target.as_ref().and_then(|target| find.arguments.get(target)?.as_str()).unwrap_or_default();
        let unclear = || blocked(format!("{} didn't show which sign-in is {name}'s.", find.name), true);
        match line.call(find, None).await {
            Answer::Done(evidence, data) => match (found(&data), &self.login) {
                (Found::Login { name: other, .. }, _) if other != name => blocked(format!("{} found {other}, not {name}.", find.name), true),
                (Found::Login { id, .. }, Some(warned)) if id != *warned => blocked(format!("{name} signed in again after the warning, and this sign-in wasn't warned."), false),
                (Found::Login { id, .. }, _) => Ok(Seen { login: id, receipt: new_id(), evidence }),
                (Found::Nobody, Some(_)) => blocked(format!("{name} was no longer signed in."), false),
                (Found::Nobody, None) => blocked(format!("{name} wasn't signed in."), false),
                (Found::Unclear, _) => unclear(),
            },
            Answer::Silent => unclear(),
            Answer::Failed(evidence) => Err(Settled::failed(format!("{} couldn't say who is signed in: {evidence}", find.name))),
            Answer::Lost(fault) => Err(Settled::failed(fault.reason)),
        }
    }

    fn unproven(&self, call: &Call) -> String {
        if call.role == Some(Role::Warn) { format!("{} didn't confirm that the warning was on screen.", call.name) } else { format!("{} didn't confirm the sign-out.", call.name) }
    }
}

fn pending(db: &Connection, occurrence: i64) -> rusqlite::Result<Option<Pending>> {
    let row = db.query_row("
        SELECT o.automation, r.steps, t.step, t.sent, t.login, t.receipt, t.started FROM attempts t JOIN occurrences o ON o.id = t.occurrence
        JOIN revisions r ON r.automation = o.automation AND r.revision = o.revision WHERE o.id = ? AND t.outcome = 'running' AND t.sent IS NOT NULL ORDER BY t.step DESC LIMIT 1", [occurrence],
        |row| Ok((row.get::<_, String>("automation")?, stored::<Vec<Step>>(row, "steps")?, row.get::<_, u32>("step")?, row.get("sent")?, row.get("login")?, row.get("receipt")?, row.get("started")?))).optional()?;
    let Some((automation, steps, step, sent, login, receipt, asked)) = row else { return Ok(None) };
    Ok(find(db, &automation)?.map(|automation| Pending { belongs: automation.belongs, steps, step: step as usize, sent, login, receipt, asked }))
}

/// Occurrences a stopped Host left at a step it hadn't sent, or may find proof of, so going on repeats nothing.
fn unheard(db: &Connection) -> rusqlite::Result<Vec<i64>> {
    db.prepare("SELECT DISTINCT o.id FROM attempts t JOIN occurrences o ON o.id = t.occurrence WHERE t.outcome = 'running' AND t.sent IS NOT NULL AND o.wake IS NULL")?.query_map([], |row| row.get(0))?.collect()
}

/// What an occurrence is about to do.
enum Go {
    Check,
    /// The step it is at, for a sign-in if it concerns one.
    Send(Option<Seen>),
    /// A call its logic asked for.
    Use(usize),
}

/// Work to bind to what would do it now.
enum Work {
    Call(Asked),
    Decide(Logic),
    /// With the Project it concerns and the Thread that asks, as for a call.
    Run(Command, Option<String>, Option<String>),
    /// Likewise.
    Analyse(analysis::Wanted, Option<String>, Option<String>),
    Send(Box<Prompt>),
}

/// The work of `steps` again, which concerns `project` and the target of `thread` instead if they are given.
fn again(steps: &[Step], project: Option<String>, thread: Option<String>) -> Vec<Work> {
    steps.iter().filter_map(|step| Some(match step {
        Step::Notify { .. } => return None,
        Step::Call(call) => { let wanted = call.wanted(); Work::Call(Asked { project: project.clone().or(wanted.project), thread: thread.clone().or(wanted.thread), ..wanted }) }
        Step::Logic(logic) => Work::Decide(Logic::clone(logic)),
        Step::Analysis(analysis) => { let (wanted, only, held) = analysis.wanted(); Work::Analyse(wanted, project.clone().or(only), thread.clone().or(held)) }
        Step::Prompt(prompt) => Work::Send(prompt.clone()),
        Step::Program(program) => { let (wanted, concerned, held) = program.wanted(); Work::Run(wanted, project.clone().or(concerned), thread.clone().or(held)) }
    })).collect()
}

fn unsure(reason: &str) -> String {
    format!("{reason} It may have happened, so it wasn't tried again.")
}

/// What became of a claimed step.
enum Settled {
    /// `at` is when a step of a warning says it happened.
    Done { evidence: String, at: Option<i64> },
    /// Logic ended, with what to keep for next time and what to tell the user, if it said. Or an analysis found nothing new.
    Decided { state: Option<Value>, notice: Option<String> },
    Failed { reason: String, evidence: Option<String> },
    Uncertain { reason: String, evidence: Option<String> },
    /// Too late, for a reason other than that the Host was off or paused if it has one.
    Missed(Option<String>),
    /// It isn't due yet, and the occurrence wakes when it is.
    Early,
    /// Nothing was sent. `ended` says the approval is over too, not only this occurrence.
    Blocked { reason: String, ended: bool },
}

impl Settled {
    fn failed(reason: impl Into<String>) -> Self {
        Self::Failed { reason: reason.into(), evidence: None }
    }

    /// What a call that stands alone came to.
    fn answered(call: &Call, answer: Answer) -> Self {
        match answer {
            Answer::Done(evidence, _) => Self::Done { evidence, at: None },
            Answer::Failed(evidence) => Self::failed(format!("{} said it failed: {evidence}", call.name)),
            Answer::Silent => Self::Uncertain { reason: format!("{} answered without showing that anything happened.", call.name), evidence: None },
            Answer::Lost(fault) if fault.uncertain => Self::Uncertain { reason: unsure(&fault.reason), evidence: None },
            Answer::Lost(fault) => Self::failed(fault.reason),
        }
    }
}

/// Why an occurrence's call may not be made now, by everything its approval was for.
fn refusal(db: &Transaction, occurrence: i64, assistants: &Assistants, known: &[Known], now: i64) -> Result<Option<Settled>, Error> {
    let (id, revision, cause, due, started): (String, i64, Cause, Option<i64>, i64) = db.query_row("SELECT automation, revision, cause, due, started FROM occurrences WHERE id = ?", [occurrence],
        |row| Ok((row.get("automation")?, row.get("revision")?, stored(row, "cause")?, row.get("due")?, row.get("started")?)))?;
    let Some(automation) = find(db, &id)? else { return refuse(GONE) };
    let blocked = |reason: &str| Ok(Some(Settled::Blocked { reason: reason.to_owned(), ended: false }));
    if automation.status == Status::Cancelled { return blocked("You cancelled this before it was sent."); }
    if automation.revision != revision { return blocked("This Automation changed before it was sent."); }
    if automation.approved_at.is_none() { return blocked("Its approval ended before it was sent."); }
    if automation.status == Status::Paused && cause != Cause::Manual { return blocked("You paused this before it was sent."); }
    // What stops one of many leaves the rest approved.
    let only = cause == Cause::Scheduled && automation.trigger.once();
    if let Some(Barred { reason, .. }) = automation.parted(assistants) { return Ok(Some(Settled::Blocked { reason, ended: only })); }
    let steps: Vec<Step> = db.query_row("SELECT steps FROM revisions WHERE automation = ? AND revision = ?", params![id, revision], |row| stored(row, "steps"))?;
    let deadline = due.map_or(started + CALL_LATE, |due| due + automation.grace) + if signs_out(&steps) { WARNING } else { 0 };
    let shown: Option<i64> = db.query_row("SELECT MAX(confirmed) FROM attempts WHERE occurrence = ?", [occurrence], |row| row.get(0))?;
    if let Some(due) = shown.map(|shown| shown + WARNING) {
        if due > deadline { return Ok(Some(Settled::Missed(Some("The warning appeared too late to leave five full minutes before this expired.".to_owned())))); }
        if now < due {
            db.execute("UPDATE occurrences SET wake = ? WHERE id = ?", params![due, occurrence])?;
            return Ok(Some(Settled::Early));
        }
    }
    if paused(db)? { return Ok(Some(Settled::Blocked { reason: "You paused all Automations before it was sent.".to_owned(), ended: only })); }
    let leaves = if signs_out(&steps) && shown.is_none() { WARNING } else { 0 };
    if now > deadline - leaves { return Ok(Some(Settled::Missed(None))); }
    Ok(automation.standing(assistants, known).err().map(|barred| Settled::Blocked { reason: barred.reason, ended: barred.stale || only }))
}

/// Records what became of a call before anything is told of it. Unless that leads to another step, claims the delivery the user asked for.
fn settle(db: &Transaction, occurrence: i64, settled: Settled, browsers: &[String], now: i64) -> Result<Option<Claimed>, Error> {
    let Some(Pending { steps, step, login, .. }) = pending(db, occurrence)? else { return Ok(None) };
    let decided = steps[0].logic().is_some();
    let last = decided || step + 1 == steps.len();
    let resolved = matches!(settled, Settled::Decided { .. });
    let mut kept = None;
    let (mut outcome, error, evidence, at, mut ended) = match settled {
        Settled::Done { evidence, at } => (Outcome::Succeeded, None, Some(evidence), at, false),
        Settled::Decided { state, notice } => {
            kept = state;
            (Outcome::Succeeded, None, notice, None, false)
        }
        Settled::Failed { reason, evidence } => (Outcome::Failed, Some(reason), evidence, None, false),
        Settled::Uncertain { reason, evidence } => (Outcome::Uncertain, Some(reason), evidence, None, false),
        Settled::Missed(reason) => (Outcome::Missed, reason, None, None, false),
        Settled::Blocked { reason, ended } => (Outcome::Blocked, Some(reason), None, None, ended),
        Settled::Early => return Ok(None),
    };
    // The wait starts when this Host knows of the warning, so no clock elsewhere can shorten it.
    db.execute("UPDATE attempts SET outcome = ?, error = ?, evidence = ?, confirmed = ?, finished = ? WHERE occurrence = ? AND step = ? AND outcome = 'running'",
        params![text(&outcome), error, evidence.as_ref().filter(|evidence| !evidence.is_empty()), at.map(|at| at.max(now)), now, occurrence, step as i64])?;
    // Logic ends with the call it was waiting for.
    db.execute("UPDATE attempts SET outcome = 'failed', finished = ? WHERE occurrence = ? AND outcome = 'running'", params![now, occurrence])?;
    if !last {
        let goes_on = outcome == Outcome::Succeeded;
        let next = if goes_on { Outcome::Running } else { Outcome::Blocked };
        db.execute("INSERT INTO attempts(occurrence, step, attempt, started, finished, outcome, sent, login) VALUES (?, ?, 1, ?, ?, ?, 0, ?)",
            params![occurrence, step as i64 + 1, now, (!goes_on).then_some(now), text(&next), login])?;
        if goes_on { return Ok(None); }
        // Without proof of a warning, whether to go on is for the user to decide.
        ended |= matches!(outcome, Outcome::Failed | Outcome::Uncertain);
        if outcome != Outcome::Missed { outcome = Outcome::Blocked; }
    }
    let (id, revision, cause, delivery): (String, i64, Cause, Delivery) = db.query_row("
        SELECT o.automation, o.revision, o.cause, r.delivery FROM occurrences o JOIN revisions r ON r.automation = o.automation AND r.revision = o.revision WHERE o.id = ?", [occurrence],
        |row| Ok((row.get("automation")?, row.get("revision")?, stored(row, "cause")?, stored(row, "delivery")?)))?;
    let Some(automation) = find(db, &id)? else { return refuse(GONE) };
    let done = outcome == Outcome::Succeeded;
    if let Some(state) = kept && automation.steps[0] == steps[0] { db.execute("UPDATE automations SET state = ? WHERE id = ?", params![state.to_string(), id])?; }
    // What had nothing to tell the user leaves only its history.
    let told = !resolved || evidence.is_some();
    if done && told && !matches!(delivery, Delivery::Report { .. }) { delivery::cover(db, occurrence)?; }
    db.execute("UPDATE occurrences SET outcome = ?, finished = ?, unseen = ? WHERE id = ?", params![text(&outcome), now, !done || told && delivery == Delivery::Devices, occurrence])?;
    if automation.revision == revision {
        if ended && !automation.settled() {
            db.execute("UPDATE automations SET status = 'proposed', approved_revision = NULL, next_due = NULL, held = ?, updated = ? WHERE id = ?", params![error, now, id])?;
        } else if cause == Cause::Scheduled && automation.status == Status::Scheduled && automation.trigger.once() {
            db.execute("UPDATE automations SET status = 'finished', updated = ? WHERE id = ?", params![now, id])?;
        }
    }
    let pushes = match &delivery {
        _ if !told => false,
        Delivery::Report { to, .. } if done => return Ok(Some(Claimed::Report(delivery::begin(db, occurrence, to, None, now)?))),
        Delivery::Devices => true,
        Delivery::Report { push, .. } => *push,
        Delivery::Quiet => false,
    };
    if !pushes { return Ok(None); }
    claim_pushes(db, occurrence, browsers, now)?;
    let prefix = history(db, &id, occurrence + 1, 1)?.pop().map_or("Not done", |occurrence| occurrence.verdict());
    let item = automation.attention(occurrence, now, error, &label(&steps));
    let label = if resolved { evidence.unwrap_or_default() } else { format!("{prefix}: {}", item.label) };
    Ok(Some(Claimed::Push { occurrence, item: Attention { label, ..item }, browsers: browsers.to_vec() }))
}

/// What an occurrence starts for.
struct Start<'a> {
    key: &'a str,
    cause: Cause,
    due: Option<i64>,
    outcome: Outcome,
    event: Option<&'a Happened>,
    skipped: i64,
}

impl<'a> Start<'a> {
    fn on(key: &'a str, event: &'a Happened, outcome: Outcome) -> Self {
        Self { key, cause: Cause::Event, due: Some(event.at), outcome, event: Some(event), skipped: 0 }
    }
}

/// Records one occurrence of the current revision before anything it does, or nothing if its key was already claimed.
fn claim(db: &Transaction, automation: &Automation, Start { key, cause, due, outcome, event, skipped }: Start, browsers: &[String], now: i64) -> Result<Option<Claimed>, Error> {
    let starting = outcome == Outcome::Running;
    let works = starting && automation.works();
    let to = match &automation.delivery {
        Delivery::Report { to, .. } if starting && !works => Some(to),
        _ => None,
    };
    // A report's message is all its step makes, so the step ends here and only its delivery is left to fail.
    let outcome = if to.is_some() { Outcome::Succeeded } else { outcome };
    let finished = (outcome != Outcome::Running).then_some(now);
    let claimed = db.execute("INSERT INTO occurrences(automation, revision, key, cause, due, started, finished, outcome, unseen, event, skipped) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(automation, key) DO NOTHING",
        params![automation.id, automation.revision, key, text(&cause), due, now, finished, text(&outcome), to.is_none() && !works, event.map(text), skipped])?;
    if claimed == 0 || !starting { return Ok(None); }
    let occurrence = db.last_insert_rowid();
    db.execute("INSERT INTO attempts(occurrence, step, attempt, started, finished, outcome, sent) VALUES (?, ?, 1, ?, ?, ?, ?)", params![occurrence, warned(&automation.steps).is_some(), now, finished, text(&outcome), works.then_some(false)])?;
    if works { return Ok(Some(Claimed::Step(occurrence))); }
    if let Some(to) = to { return Ok(Some(Claimed::Report(delivery::begin(db, occurrence, to, None, now)?))); }
    claim_pushes(db, occurrence, browsers, now)?;
    let mut item = automation.attention(occurrence, now, None, &automation.label());
    if let Some(event) = event { item.label = format!("{}: {}", item.label, event.told()); }
    Ok(Some(Claimed::Push { occurrence, item, browsers: browsers.to_vec() }))
}

fn claim_pushes(db: &Transaction, occurrence: i64, browsers: &[String], now: i64) -> rusqlite::Result<()> {
    for browser in browsers {
        db.execute("INSERT INTO deliveries(occurrence, destination, started, outcome) VALUES (?, 'browser:' || ?, ?, 'running')", params![occurrence, browser, now])?;
    }
    Ok(())
}

/// Settles occurrences that a stopped Host left running as uncertain, since each may already have reached someone.
fn interrupt(db: &mut Connection, now: i64) -> rusqlite::Result<()> {
    let transaction = db.transaction()?;
    for running in ["attempts SET outcome = 'uncertain', error = ?, finished = ? WHERE outcome = 'running' AND sent IS NULL", "deliveries SET outcome = 'uncertain', error = ?, finished = ? WHERE outcome = 'running' AND target IS NULL"] {
        transaction.execute(&format!("UPDATE {running}"), params![INTERRUPTED, now])?;
    }
    transaction.execute("UPDATE attempts SET outcome = 'uncertain', error = ?, finished = ? WHERE outcome = 'running' AND sent = 1 AND step = 0", params![UNHEARD, now])?;
    transaction.execute("UPDATE occurrences SET outcome = 'uncertain', finished = ?, unseen = 1 WHERE outcome = 'running' AND NOT EXISTS (SELECT 1 FROM attempts WHERE occurrence = occurrences.id AND outcome = 'running')", [now])?;
    transaction.execute("UPDATE automations SET status = 'finished' WHERE status = 'scheduled' AND next_due IS NULL AND NOT EXISTS (SELECT 1 FROM occurrences WHERE automation = automations.id AND outcome = 'running')
        AND (SELECT r.trigger->>'kind' FROM revisions r WHERE r.automation = automations.id AND r.revision = automations.revision) = 'once'", [])?;
    transaction.commit()
}

fn connect(path: &Path) -> rusqlite::Result<Connection> {
    let mut db = Connection::open(path)?;
    db.pragma_update(None, "journal_mode", "WAL")?;
    db.pragma_update(None, "synchronous", "FULL")?;
    db.pragma_update(None, "foreign_keys", "ON")?;
    db.busy_timeout(Duration::from_secs(5))?;
    let version: i32 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 0 {
        let transaction = db.transaction()?;
        transaction.execute_batch("
            CREATE TABLE host (paused INTEGER NOT NULL);
            INSERT INTO host VALUES (0);
            CREATE TABLE automations (
                id TEXT PRIMARY KEY, revision INTEGER NOT NULL, approved_revision INTEGER, status TEXT NOT NULL, next_due INTEGER,
                project TEXT NOT NULL, project_path TEXT NOT NULL, chat TEXT NOT NULL, chat_title TEXT NOT NULL,
                created INTEGER NOT NULL, updated INTEGER NOT NULL
            );
            CREATE INDEX due ON automations(next_due) WHERE status = 'scheduled';
            CREATE INDEX recent ON automations(updated, id);
            CREATE TABLE revisions (
                automation TEXT NOT NULL REFERENCES automations(id), revision INTEGER NOT NULL,
                trigger TEXT NOT NULL, steps TEXT NOT NULL, delivery TEXT NOT NULL, expires INTEGER NOT NULL,
                created INTEGER NOT NULL, approved INTEGER,
                PRIMARY KEY (automation, revision)
            );
            CREATE TABLE occurrences (
                id INTEGER PRIMARY KEY AUTOINCREMENT, automation TEXT NOT NULL, revision INTEGER NOT NULL, key TEXT NOT NULL,
                cause TEXT NOT NULL, due INTEGER, started INTEGER NOT NULL, finished INTEGER, outcome TEXT NOT NULL,
                unseen INTEGER NOT NULL DEFAULT 1,
                UNIQUE (automation, key), FOREIGN KEY (automation, revision) REFERENCES revisions(automation, revision)
            );
            CREATE INDEX unseen ON occurrences(automation) WHERE unseen = 1;
            CREATE TABLE attempts (
                occurrence INTEGER NOT NULL REFERENCES occurrences(id), step INTEGER NOT NULL, attempt INTEGER NOT NULL,
                started INTEGER NOT NULL, finished INTEGER, outcome TEXT NOT NULL, error TEXT,
                PRIMARY KEY (occurrence, step, attempt)
            );
            CREATE TABLE deliveries (
                occurrence INTEGER NOT NULL REFERENCES occurrences(id), browser TEXT NOT NULL,
                started INTEGER NOT NULL, finished INTEGER, outcome TEXT NOT NULL, error TEXT,
                PRIMARY KEY (occurrence, browser)
            );
            PRAGMA user_version = 1;")?;
        transaction.commit()?;
    }
    if version < 2 {
        let transaction = db.transaction()?;
        transaction.execute_batch(delivery::TABLES)?;
        transaction.pragma_update(None, "user_version", 2)?;
        transaction.commit()?;
    }
    if version < 3 {
        let transaction = db.transaction()?;
        // An attempt's `sent` is null for a notification, and says whether a call left the Host.
        transaction.execute_batch("
            ALTER TABLE automations ADD COLUMN assistant TEXT;
            ALTER TABLE automations ADD COLUMN held TEXT;
            ALTER TABLE automations ADD COLUMN held_unseen INTEGER NOT NULL DEFAULT 0;
            ALTER TABLE attempts ADD COLUMN sent INTEGER;
            ALTER TABLE attempts ADD COLUMN evidence TEXT;
            PRAGMA user_version = 3;")?;
        transaction.commit()?;
    }
    if version < 4 {
        let transaction = db.transaction()?;
        transaction.execute_batch("
            ALTER TABLE occurrences ADD COLUMN wake INTEGER;
            CREATE INDEX waking ON occurrences(wake) WHERE wake IS NOT NULL;
            ALTER TABLE attempts ADD COLUMN login TEXT;
            ALTER TABLE attempts ADD COLUMN confirmed INTEGER;
            PRAGMA user_version = 4;")?;
        transaction.commit()?;
    }
    if version < 5 {
        db.execute_batch("BEGIN; ALTER TABLE automations ADD COLUMN state TEXT; PRAGMA user_version = 5; COMMIT;")?;
    }
    if version < 6 {
        let transaction = db.transaction()?;
        // An event a rule acted on or passed over is null, so that only its key is left.
        transaction.execute_batch("
            ALTER TABLE revisions ADD COLUMN grace INTEGER NOT NULL DEFAULT 0;
            UPDATE revisions SET grace = expires - (trigger->>'at') - CASE WHEN EXISTS (SELECT 1 FROM json_each(steps) WHERE value->>'role' = 'sign_out') THEN 300000 ELSE 0 END;
            ALTER TABLE revisions DROP COLUMN expires;
            ALTER TABLE occurrences ADD COLUMN event TEXT;
            ALTER TABLE occurrences ADD COLUMN skipped INTEGER NOT NULL DEFAULT 0;
            ALTER TABLE automations ADD COLUMN armed INTEGER;
            ALTER TABLE automations ADD COLUMN marks TEXT;
            CREATE TABLE events (automation TEXT NOT NULL REFERENCES automations(id), key TEXT NOT NULL, event TEXT, PRIMARY KEY (automation, key));
            CREATE INDEX waiting ON events(automation) WHERE event IS NOT NULL;
            PRAGMA user_version = 6;")?;
        transaction.commit()?;
    }
    if version < 7 {
        // `covered` is how far an analysis's delivered reports reach, and `covers` how far they would with this occurrence's.
        db.execute_batch("BEGIN;
            ALTER TABLE automations ADD COLUMN covered TEXT;
            ALTER TABLE occurrences ADD COLUMN covers TEXT;
            ALTER TABLE occurrences ADD COLUMN window TEXT;
            PRAGMA user_version = 7; COMMIT;")?;
    }
    if version < 8 {
        db.execute_batch("BEGIN;
            ALTER TABLE automations ADD COLUMN armed_after INTEGER NOT NULL DEFAULT 0;
            ALTER TABLE attempts ADD COLUMN receipt TEXT;
            PRAGMA user_version = 8; COMMIT;")?;
    }
    Ok(db)
}

/// Automations matching `condition`, which may also order and limit them.
fn select(db: &Connection, condition: &str, values: impl rusqlite::Params) -> rusqlite::Result<Vec<Automation>> {
    let mut query = db.prepare(&format!("
        SELECT a.*, nullif(a.covered->>'until', 0) AS covered_until, r.trigger, r.steps, r.delivery, r.grace, CASE WHEN a.approved_revision = a.revision THEN r.approved END AS approved,
            (SELECT COUNT(*) FROM occurrences WHERE automation = a.id) AS occurrences,
            a.held_unseen OR EXISTS (SELECT 1 FROM occurrences WHERE automation = a.id AND unseen = 1) AS unseen
        FROM automations a JOIN revisions r ON r.automation = a.id AND r.revision = a.revision WHERE {condition}"))?;
    let mut automations = query.query_map(values, |row| Ok(Automation {
        id: row.get("id")?,
        revision: row.get("revision")?,
        status: stored(row, "status")?,
        belongs: match row.get("assistant")? {
            Some(id) => Belongs::Assistant(id),
            None => Belongs::Project(Project { id: row.get("project")?, path: row.get("project_path")? }),
        },
        origin: Origin { chat_id: row.get("chat")?, title: row.get("chat_title")? },
        trigger: stored(row, "trigger")?,
        steps: stored(row, "steps")?,
        delivery: stored(row, "delivery")?,
        state: row.get::<_, Option<String>>("state")?.map(|_| stored(row, "state")).transpose()?,
        covered_until: row.get("covered_until")?,
        grace: row.get("grace")?,
        expires_at: None,
        next_due: row.get("next_due")?,
        sign_out_at: None,
        approved_at: row.get("approved")?,
        held: row.get("held")?,
        updated_at: row.get("updated")?,
        occurrences: row.get("occurrences")?,
        latest: None,
        unseen: row.get("unseen")?,
        undelivered: Vec::new(),
    }))?.collect::<rusqlite::Result<Vec<_>>>()?;
    for automation in &mut automations {
        automation.latest = history(db, &automation.id, i64::MAX, 1)?.pop();
        automation.undelivered = delivery::undelivered(db, &automation.id)?;
        let due = if let Trigger::Once { at, .. } = automation.trigger { Some(at) } else { automation.latest.as_ref().filter(|_| automation.running()).and_then(|latest| latest.due_at).or(automation.next_due) };
        let wait = if signs_out(&automation.steps) { WARNING } else { 0 };
        automation.expires_at = due.map(|due| due + automation.grace + wait);
        automation.sign_out_at = automation.shown().or(due).filter(|_| wait > 0 && !automation.settled()).map(|warned| warned + WARNING);
    }
    Ok(automations)
}

fn find(db: &Connection, id: &str) -> rusqlite::Result<Option<Automation>> {
    Ok(select(db, "a.id = ?", [id])?.pop())
}

fn list(db: &Connection) -> rusqlite::Result<Listed> {
    let mut automations = select(db, "a.status NOT IN ('finished', 'cancelled') ORDER BY a.next_due IS NULL, a.next_due, a.created", [])?;
    automations.extend(select(db, "a.status IN ('finished', 'cancelled') AND (EXISTS (SELECT 1 FROM occurrences WHERE automation = a.id AND outcome = 'running')
        OR EXISTS (SELECT 1 FROM incidents WHERE automation = a.id AND closed IS NULL AND dismissed IS NULL)) ORDER BY a.updated DESC", [])?);
    for automation in finished(db, (i64::MAX, String::new()), PAGE)? {
        if !automations.iter().any(|listed| listed.id == automation.id) { automations.push(automation); }
    }
    Ok(Listed { paused: paused(db)?, automations, reported: delivery::reported(db)? })
}

/// Finished and cancelled Automations that last changed before `cursor`, latest first.
fn finished(db: &Connection, (updated, id): (i64, String), limit: i64) -> rusqlite::Result<Vec<Automation>> {
    select(db, "a.status IN ('finished', 'cancelled') AND (a.updated, a.id) < (?, ?) ORDER BY a.updated DESC, a.id DESC LIMIT ?", params![updated, id, limit])
}

/// An Automation's occurrences before the one with id `before`, latest first.
fn history(db: &Connection, automation: &str, before: i64, limit: i64) -> rusqlite::Result<Vec<Occurrence>> {
    let mut query = db.prepare_cached("
        SELECT o.*, r.steps FROM occurrences o JOIN revisions r ON r.automation = o.automation AND r.revision = o.revision
        WHERE o.automation = ? AND o.id < ? ORDER BY o.id DESC LIMIT ?")?;
    let mut attempts = db.prepare_cached("SELECT step, attempt, outcome, error, evidence, confirmed FROM attempts WHERE occurrence = ? ORDER BY step, attempt")?;
    query.query_map(params![automation, before, limit], |row| {
        let id: i64 = row.get("id")?;
        let steps: Vec<Step> = stored(row, "steps")?;
        let event: Option<Happened> = row.get::<_, Option<String>>("event")?.map(|_| stored(row, "event")).transpose()?;
        Ok(Occurrence {
            id,
            label: label(&steps),
            revision: row.get("revision")?,
            cause: stored(row, "cause")?,
            due_at: row.get("due")?,
            event: event.as_ref().map(Happened::told),
            gap: event.is_some_and(|event| event.gap),
            skipped: row.get("skipped")?,
            started_at: row.get("started")?,
            finished_at: row.get("finished")?,
            next_at: row.get("wake")?,
            outcome: stored(row, "outcome")?,
            window: row.get::<_, Option<String>>("window")?.map(|_| stored(row, "window")).transpose()?,
            unseen: row.get("unseen")?,
            steps: attempts.query_map([id], |row| Ok(Attempt {
                step: steps.get(row.get::<_, u32>("step")? as usize).cloned().ok_or(rusqlite::Error::QueryReturnedNoRows)?,
                attempt: row.get("attempt")?, outcome: stored(row, "outcome")?, error: row.get("error")?, evidence: row.get("evidence")?, confirmed_at: row.get("confirmed")?,
            }))?.collect::<rusqlite::Result<_>>()?,
            deliveries: delivery::receipts(db, id)?,
        })
    })?.collect()
}

/// What needs the user's attention: each Automation with an occurrence or a reason it is held that no Device has shown, and each reason its reports are held up.
fn needing(db: &Connection) -> rusqlite::Result<Vec<Attention>> {
    let automations = select(db, "a.held_unseen = 1 OR a.id IN (SELECT automation FROM occurrences WHERE unseen = 1 UNION SELECT automation FROM incidents WHERE closed IS NULL AND dismissed IS NULL) ORDER BY a.updated, a.id", [])?;
    let mut items = Vec::new();
    for automation in &automations {
        let unseen: Option<i64> = db.query_row("SELECT MAX(id) FROM occurrences WHERE automation = ? AND unseen = 1", [&automation.id], |row| row.get(0))?;
        if let Some(id) = unseen && let Some(occurrence) = history(db, &automation.id, id + 1, 1)?.pop() {
            let error = occurrence.steps.iter().find_map(|attempt| attempt.error.clone());
            let why = match occurrence.outcome {
                Outcome::Missed if occurrence.gap => occurrence.event.clone(),
                Outcome::Missed if !automation.works() => Some("Not sent: the Host was off or paused".to_owned()),
                Outcome::Uncertain if !automation.works() => Some("May not have reached every browser".to_owned()),
                Outcome::Missed => Some(format!("{}: {}", occurrence.verdict(), error.as_deref().unwrap_or("the Host was off or paused"))),
                Outcome::Failed | Outcome::Blocked | Outcome::Uncertain => Some(format!("{}: {}", occurrence.verdict(), error.unwrap_or_default())),
                _ => None,
            };
            let label = occurrence.notice().filter(|_| why.is_none()).unwrap_or(&occurrence.label);
            let item = automation.attention(id, occurrence.started_at, why, label);
            items.push(Attention { why: item.why.or(occurrence.event.map(|text| Why { text, code: None })), ..item });
        } else if automation.unseen && let Some(held) = &automation.held {
            items.push(Attention { status: chats::Status::Waiting, ..automation.attention(automation.latest.as_ref().map_or(0, |latest| latest.id), automation.updated_at, Some(held.clone()), &automation.label()) });
        }
        for held in automation.undelivered.iter().filter(|held| !held.dismissed) {
            let why = if held.reports == 1 { format!("Not delivered: {}", held.error) } else { format!("{} reports not delivered: {}", held.reports, held.error) };
            items.push(Attention { status: chats::Status::Waiting, ..automation.attention(held.occurrence.id, held.since, Some(why), &held.occurrence.label) });
        }
    }
    Ok(items)
}

pub fn tool() -> Value {
    let part = |description: &str| json!({
        "type": "object", "description": description, "required": ["tool"], "additionalProperties": false,
        "properties": { "tool": { "type": "string", "minLength": 1, "maxLength": 128 }, "arguments": { "type": "object" } },
    });
    let named = |description: &str| json!({
        "type": "array", "maxItems": logic::TOOLS, "description": description, "items": {
            "type": "object", "required": ["name", "integration", "tool"], "additionalProperties": false, "properties": {
                "name": { "type": "string", "description": "What `code` calls it, such as porch_light." },
                "integration": { "type": "string", "minLength": 1, "maxLength": 64 }, "tool": { "type": "string", "minLength": 1, "maxLength": 128 },
                "arguments": { "type": "object" }, "target": { "type": "string", "minLength": 1, "maxLength": 128 },
            },
        },
    });
    json!({
        "name": TOOL,
        "description": crate::templates::tools::PROJECT_AUTOMATION,
        "inputSchema": {
            "type": "object", "properties": {
                "action": { "type": "string", "enum": ["propose", "list"] },
                "message": { "type": "string", "minLength": 1, "maxLength": MESSAGE_CHARS, "description": "What it says, addressed to the user." },
                "deliver_to": { "type": "string", "enum": ["devices", "this_chat", "nowhere"], "description": "`devices` notifies the user. `this_chat` leaves the message, or what the tool answered, in this Chat for them to find, without prompting you. `nowhere` keeps what a tool answered in the Automation's history, and only a failure asks for attention. Defaults to `devices` for a message or `logic`, `this_chat` for an `analysis` and `nowhere` for the rest." },
                "at": { "type": "string", "description": "Wall-clock time such as 2026-03-09T09:00, or RFC 3339 with an offset." },
                "integration": { "type": "string", "minLength": 1, "maxLength": 64, "description": "In Home, instead of `message`: the id of the MCP server to call then." },
                "tool": { "type": "string", "minLength": 1, "maxLength": 128, "description": "With `integration`: its tool, turned on for Home." },
                "arguments": { "type": "object", "description": "With `tool`: exactly what it will be called with. The user approves these and nothing else. Never include a secret." },
                "target": { "type": "string", "minLength": 1, "maxLength": 128, "description": "With `arguments`: the name of the one that says what the call acts on, such as the computer or light." },
                "warning": {
                    "type": "object", "description": "In Home, with `integration` and `target` instead of `tool`: warn one sign-in then, and sign it out five full minutes after the warning is on its screen. `target` names the argument of `find` that holds the person's name.",
                    "properties": {
                        "find": part("Its read-only tool that finds who is signed in."), "warn": part("Its tool that shows a warning to a sign-in."),
                        "sign_out": part("Its tool that signs a sign-in out. Leave it out to only warn."),
                    }, "required": ["find", "warn"], "additionalProperties": false,
                },
                "logic": {
                    "type": "object", "description": "In Home, instead of `integration`: short Python that Stampede evaluates within fixed limits.",
                    "properties": {
                        "name": { "type": "string", "minLength": 1, "maxLength": logic::TITLE_CHARS, "description": "What the user will know it by." },
                        "code": { "type": "string", "minLength": 1, "maxLength": logic::CODE_BYTES, "description": "Each input is a variable, each action a function without arguments. Also given: `state`, `save(value)` and `notify(text)`." },
                        "inputs": named("The read-only tools whose answers it decides on."), "actions": named("The tools it may call, each at most once and only with these `arguments`."),
                    }, "required": ["name", "code"], "additionalProperties": false,
                },
                "program": {
                    "type": "object", "description": "In Home, instead of `integration` or `logic`, and only when the user asked for a program on this Host: one to run then, with the user's own access.",
                    "properties": {
                        "path": { "type": "string", "minLength": 1, "description": "Its name on PATH, such as python3 or pwsh, or its absolute path." },
                        "arguments": { "type": "array", "items": { "type": "string" }, "maxItems": 64, "description": "Exactly what it gets, without a shell. Give a script by its absolute path. Never include a secret." },
                        "requires": { "type": "array", "items": { "type": "string" }, "maxItems": 12, "description": "The names on PATH of other programs it can't work without." },
                    }, "required": ["path"], "additionalProperties": false,
                },
                "analysis": {
                    "type": "object", "description": "In Home, instead of `integration`: have a new Chat report on what changed since the last report that reached the user. It can only read, and nothing runs when nothing changed.",
                    "properties": {
                        "name": { "type": "string", "minLength": 1, "description": "What the user will know it by, such as Weekday briefing." },
                        "instructions": { "type": "string", "minLength": 1, "maxLength": PROMPT_CHARS, "description": "What to report on and how, in full. The Chat sees nothing of this conversation. Stampede adds what changed." },
                        "rig": { "type": "string", "minLength": 1, "description": "Only if the user named one. Otherwise it is the one your Assistant starts Threads on." },
                    }, "required": ["name", "instructions"], "additionalProperties": false,
                },
                "send": {
                    "type": "object", "description": "Instead of `message`, which only the user reads: prompt an Agent, which costs a turn and can act. Use it only when the user asked for that.",
                    "properties": {
                        "to": { "type": "string", "minLength": 1, "maxLength": 64, "description": "`this`, or the id of another open Chat of this Project's. In an Assistant's Thread, `this`, another Thread or one of its Linked Chats." },
                        "text": { "type": "string", "minLength": 1, "maxLength": PROMPT_CHARS },
                        "reopen": { "type": "boolean", "description": "Whether it may start that Chat's Agent when it isn't running, and reopen a closed Linked Chat. Defaults to false, and the message then isn't sent." },
                    }, "required": ["to", "text"], "additionalProperties": false,
                },
                "project": { "type": "string", "minLength": 1, "maxLength": 64, "description": "With `tool`, `logic`, `program` or `analysis`: the id of the Project it concerns, if any." },
                "in_minutes": { "type": "integer", "minimum": 1, "description": "Minutes from now, instead of `at`." },
                "repeat": {
                    "type": "object", "description": "Instead of happening once: either `every_minutes`, counted from `at` if you give it, or a wall-clock `time` on some `days`.",
                    "properties": {
                        "every_minutes": { "type": "integer", "minimum": 5 },
                        "time": { "type": "string", "description": "HH:MM on a 24-hour clock in `time_zone`." },
                        "days": { "type": "array", "items": { "type": "string", "enum": ["mon", "tue", "wed", "thu", "fri", "sat", "sun"] }, "description": "Defaults to every day." },
                    }, "additionalProperties": false,
                },
                "when": {
                    "type": "object", "description": "Instead of a time: act each time something happens in Stampede. Without a `chat`, `epic` or `project` it covers all of this Project's, or in Home all the user lets it read.",
                    "properties": {
                        "event": { "type": "string", "enum": ["chat_waiting", "turn_finished", "run_finished", "ticket_merged"], "description": "`turn_finished` means only that a Chat's turn ended, not that its task is done or went well." },
                        "chat": { "type": "string", "minLength": 1, "maxLength": 64, "description": "For a Chat's events: the id of one open Chat, or `this`." },
                        "epic": { "type": "string", "minLength": 1, "maxLength": 128, "description": "For a Run's or a Ticket's: the slug of one Epic." },
                        "ticket": { "type": "integer", "minimum": 1, "description": "For `ticket_merged` with an `epic`: one Ticket's number." },
                        "project": { "type": "string", "minLength": 1, "maxLength": 64, "description": "In Home: the id of one Project." },
                    }, "required": ["event"], "additionalProperties": false,
                },
                "late_minutes": { "type": "integer", "minimum": 0, "description": "How many minutes past its time it may still start if the Host was off, paused or busy with it. 0 skips it. A tool, `logic`, `program` or `send` never starts more than 15 minutes late." },
                "time_zone": { "type": "string", "description": "IANA name. Defaults to the Host's." },
                "automation": { "type": "string", "description": "id of an Automation to change. What you leave out stays the same." },
            }, "required": ["action"], "additionalProperties": false,
        },
        "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": false },
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    message: Option<String>,
    at: Option<String>,
    in_minutes: Option<i64>,
    repeat: Option<Repeat>,
    when: Option<When>,
    late_minutes: Option<i64>,
    time_zone: Option<String>,
    automation: Option<String>,
    deliver_to: Option<DeliverTo>,
    integration: Option<String>,
    tool: Option<String>,
    arguments: Option<Map<String, Value>>,
    target: Option<String>,
    project: Option<String>,
    warning: Option<Warning>,
    logic: Option<Rules>,
    program: Option<Command>,
    analysis: Option<analysis::Wanted>,
    send: Option<Message>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Message {
    /// A conversation's id, or `this`.
    to: String,
    text: String,
    #[serde(default)]
    reopen: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rules {
    name: String,
    code: String,
    #[serde(default)]
    inputs: Vec<Named>,
    #[serde(default)]
    actions: Vec<Named>,
}

/// A tool, and what logic calls it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Named {
    name: String,
    integration: String,
    tool: String,
    #[serde(default)]
    arguments: Map<String, Value>,
    target: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Warning {
    find: Part,
    warn: Part,
    sign_out: Option<Part>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Part {
    tool: String,
    #[serde(default)]
    arguments: Map<String, Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum DeliverTo {
    Devices,
    ThisChat,
    Nowhere,
}

/// An Automation as its Agent sees it.
fn described(automation: &Automation, now: i64) -> Value {
    let local = |at: i64| Timestamp::from_millisecond(at).and_then(|at| at.in_tz(automation.trigger.zone())).map_or_else(|_| at.to_string(), |at| at.to_string());
    // A Project's Chat learns that Home is the destination, but nothing about Home.
    let delivers_to = match &automation.delivery {
        Delivery::Devices => "devices",
        Delivery::Quiet => "nowhere",
        Delivery::Report { to, .. } if to.kind() == delivery::Kind::Chat => "chat",
        Delivery::Report { .. } if matches!(automation.belongs, Belongs::Assistant(_)) => "thread",
        Delivery::Report { .. } => "home",
    };
    let (at, repeats, when) = match &automation.trigger {
        Trigger::Once { at, .. } => (Some(local(*at)), None, None),
        Trigger::Interval { from, every, .. } => (None, Some(json!({ "every_minutes": every, "from": local(*from) })), None),
        Trigger::Weekly { time, days, zone } => (None, Some(json!({ "time": time, "days": days, "time_zone": zone })), None),
        Trigger::Event(watch) => (None, None, Some(watch.described())),
    };
    let next = if automation.settled() { Vec::new() } else { automation.trigger.upcoming(now) };
    json!({
        "delivers_to": delivers_to, "repeats": repeats, "when": when, "next": next.into_iter().map(local).collect::<Vec<_>>(), "late_minutes": automation.grace / MINUTE, "undelivered_reports": automation.undelivered.iter().map(|held| held.reports).sum::<i64>(),
        "automation": automation.id, "status": automation.status, "message": automation.label(), "at": at,
        "calls": automation.steps.iter().filter_map(Step::call).map(|call| json!({ "integration": call.integration, "tool": call.tool, "arguments": call.arguments })).collect::<Vec<_>>(),
        "logic": automation.steps[0].logic(), "state": automation.state,
        "program": if let Step::Program(program) = &automation.steps[0] { Some(program) } else { None },
        "analysis": if let Step::Analysis(analysis) = &automation.steps[0] { Some(json!({ "name": analysis.name, "instructions": analysis.instructions, "rig": analysis.rig, "project": analysis.only(), "reported_until": automation.covered_until.map(local) })) } else { None },
        "sends": if let Step::Prompt(prompt) = &automation.steps[0] { Some(json!({ "to": prompt.to.id(), "text": prompt.text, "reopen": prompt.reopen })) } else { None },
        "signs_out_from": automation.sign_out_at.map(local), "expires": automation.expires_at.map(local), "stopped": automation.held,
        "last": automation.latest.as_ref().map(|latest| json!({ "cause": latest.cause, "event": latest.event, "stands_for_others": latest.skipped, "outcome": latest.outcome, "at": local(latest.started_at), "error": latest.steps.iter().find_map(|attempt| attempt.error.as_ref()), "answer": latest.steps.iter().rev().filter(|attempt| !matches!(attempt.step, Step::Analysis(_))).find_map(|attempt| attempt.evidence.as_ref()),
            "steps": latest.steps.iter().map(|attempt| json!({ "tool": attempt.step.call().map(|call| &call.tool), "outcome": attempt.outcome, "confirmed": attempt.confirmed_at.map(local) })).collect::<Vec<_>>() })),
    })
}

/// Whose Automations a Chat may propose and see, by the Host's own record of it, and where its reports go.
fn scope(state: &AppState, chat: &Chat) -> Result<(Belongs, Target), &'static str> {
    if let Owner::Assistant(owner) = &chat.owner {
        let (home, thread) = state.assistants.holding(&chat.id).filter(|(home, _)| home.id == *owner).ok_or("This Chat no longer holds one of its Assistant's Threads.")?;
        return if thread.temporary { Err(TEMPORARY) } else { Ok((Belongs::Assistant(home.id), Target::thread(&thread))) };
    }
    let project = state.projects.list().iter().find(|open| Some(open.id.as_str()) == chats::project(chat)).map(|open| Project { id: open.id.clone(), path: open.path.clone() });
    Ok((Belongs::Project(project.ok_or("This Chat's Project is not open.")?), Target::chat(chat)))
}

/// Offers the reminder a Temporary Thread proposes for the user to review. Anything else it asks for would need what that Thread doesn't get.
fn offered(proposal: Proposal, now: i64) -> Result<Value, Error> {
    let Proposal { message: Some(message), at, in_minutes, repeat, time_zone, deliver_to: None | Some(DeliverTo::Devices), when: None, late_minutes: None, automation: None, integration: None, tool: None,
        arguments: None, target: None, project: None, warning: None, logic: None, program: None, analysis: None, send: None } = proposal else { return refuse(TEMPORARY) };
    let trigger = timed(None, at, in_minutes, repeat, time_zone, now)?.checked(now)?;
    Ok(copies::offer(&copies::Task::Reminder { message: valid(&message)?, trigger }))
}

/// Answers a Chat's call for its own Project, or for Home.
pub async fn call(state: &AppState, chat: Chat, arguments: Value) -> Value {
    match answer(state, chat, arguments).await {
        Ok(value) => json!({ "content": [{ "type": "text", "text": value.to_string() }], "structuredContent": value, "isError": false }),
        Err((_, reason)) => tool_reply(reason, true),
    }
}

async fn answer(state: &AppState, chat: Chat, mut arguments: Value) -> Result<Value, Failure> {
    let action = arguments.as_object_mut().and_then(|arguments| arguments.remove("action"));
    let action = action.as_ref().and_then(Value::as_str);
    let proposal = || serde_json::from_value::<Proposal>(arguments).map_err(|error| (StatusCode::BAD_REQUEST, format!("Invalid proposal: {error}")));
    let now = state.automations.now();
    let (belongs, here) = match scope(state, &chat) {
        Err(TEMPORARY) if action == Some("propose") => return Ok(offered(proposal()?, now)?),
        found => found.map_err(|reason| (StatusCode::CONFLICT, reason.to_owned()))?,
    };
    match action {
        Some("list") => state.automations.read(move |db| {
            let (project, _, assistant) = belongs.columns();
            Ok(json!({ "automations": select(db, "a.project = ? AND a.assistant IS ? ORDER BY a.updated DESC LIMIT ?", params![project, assistant, PAGE])?.iter().map(|automation| described(automation, now)).collect::<Vec<_>>() }))
        }).await,
        Some("propose") => {
            let origin = Origin { chat_id: chat.id, title: chat.title.unwrap_or(chat.rig) };
            let proposed = state.automations.propose(belongs, origin, here, proposal()?).await;
            state.assistants.admit_or_log().await;
            proposed.map(|automation| described(&automation, now))
        }
        _ => Err((StatusCode::BAD_REQUEST, "Provide an `action`: propose or list.".to_owned())),
    }
}

/// The card a proposal's result shows in its transcript.
pub fn item(result: &Value) -> Option<Item> {
    #[derive(Deserialize)]
    struct Proposed { automation: String, message: String }
    let Some(Proposed { automation: id, message }) = chats::structured(result) else { return copies::item(result) };
    (id.len() == 16 && id.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(Item::Automation { id, message })
}

#[derive(Deserialize)]
pub struct Before {
    before: Option<String>,
}

impl Before {
    /// The cursor's parts, or `None` for the first page.
    fn parse<T>(self, read: impl FnOnce(&str) -> Option<T>) -> Result<Option<T>, Failure> {
        self.before.map(|before| read(&before).ok_or((StatusCode::BAD_REQUEST, "Unknown page.".to_owned()))).transpose()
    }
}

/// Splits a page from the extra row that shows another follows.
fn page<T>(mut items: Vec<T>, cursor: impl FnOnce(&T) -> String) -> Json<Page<T>> {
    let more = items.len() > PAGE as usize;
    items.truncate(PAGE as usize);
    let next = items.last().filter(|_| more).map(cursor);
    Json(Page { items, next })
}

/// Finished Automations, a page at a time.
pub async fn earlier(State(state): State<AppState>, Query(before): Query<Before>) -> Result<Json<Page<Automation>>, Failure> {
    let before = before.parse(|before| before.split_once(':').and_then(|(updated, id)| Some((updated.parse().ok()?, id.to_owned()))))?.unwrap_or((i64::MAX, String::new()));
    let items = state.automations.read(move |db| finished(db, before, PAGE + 1)).await?;
    Ok(page(items, |last| format!("{}:{}", last.updated_at, last.id)))
}

pub async fn inspect(State(state): State<AppState>, Param(id): Param<String>) -> Result<Json<Automation>, Failure> {
    state.automations.read(move |db| find(db, &id)).await?.map(Json).ok_or_else(|| (StatusCode::NOT_FOUND, "This Automation no longer exists.".to_owned()))
}

/// A schedule a Device considers, of which it leaves out what stays the same.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    at: Option<String>,
    repeat: Option<Repeat>,
}

pub async fn preview(State(state): State<AppState>, Param(id): Param<String>, Json(draft): Json<Draft>) -> Result<Json<Vec<i64>>, Failure> {
    state.automations.preview(id, draft).await.map(Json)
}

pub async fn occurrences(State(state): State<AppState>, Param(id): Param<String>, Query(before): Query<Before>) -> Result<Json<Page<Occurrence>>, Failure> {
    let before = before.parse(|before| before.parse().ok())?.unwrap_or(i64::MAX);
    let items = state.automations.read(move |db| history(db, &id, before, PAGE + 1)).await?;
    Ok(page(items, |last| last.id.to_string()))
}

pub async fn act(State(state): State<AppState>, Param(id): Param<String>, Json(action): Json<Action>) -> Result<StatusCode, Failure> {
    state.automations.act(id, action).await.map(|()| StatusCode::NO_CONTENT)
}

pub async fn pause_all(State(state): State<AppState>, Json(on): Json<bool>) -> Result<StatusCode, Failure> {
    state.automations.pause_all(on).await.map(|()| StatusCode::NO_CONTENT)
}
