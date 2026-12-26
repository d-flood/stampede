//! What happens in Stampede that an Automation may wait for, and hearing of each once. Broadcasts only say that something may
//! have changed: an Epic's log and the last thing each Chat announced are what a rule is checked against after one goes missing.

use std::{collections::BTreeMap, sync::Arc};

use rusqlite::{Transaction, params};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast::{self, error::RecvError};

use super::{Automation, Automations, Belongs, Error, MINUTE, Outcome, Project, RECHECK, Start, Status, broken, claim, delivery::{Target, family}, hold, schedule::{self, Trigger}, select, stored, text};
use crate::{
    assistants::{Assistants, calls::{Barred, excluded_from_home}, now},
    chats::{self, Chat, Lifecycle, sessions::Known},
    epics,
    files::Failure,
    holder::Owner,
    push::Push,
};

/// How often within an hour something may set off a call before Stampede suspects the calls themselves cause it.
const BURST: i64 = 10;
pub const LOOPING: &str = "This started 10 times within an hour, so what it does may be setting it off.";

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum On {
    ChatWaiting,
    /// A Chat's turn ended, which says nothing of whether its task is done.
    TurnFinished,
    RunFinished,
    TicketMerged,
}

impl On {
    fn chats(self) -> bool {
        matches!(self, Self::ChatWaiting | Self::TurnFinished)
    }
}

/// What a rule waits for: any such event its owner may learn of, or only those of what it names.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Watch {
    on: On,
    /// Where its times are shown.
    pub zone: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project: Option<Project>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    chat: Option<Target>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    epic: Option<Named>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ticket: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Named {
    slug: String,
    title: String,
}

/// What an Agent asks a rule to wait for.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct When {
    event: On,
    project: Option<String>,
    chat: Option<String>,
    epic: Option<String>,
    ticket: Option<u32>,
}

/// One event, as its source recorded it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Happened {
    on: On,
    /// The same however often Stampede hears of it.
    pub key: String,
    pub at: i64,
    owner: Owner,
    #[serde(default)]
    chat: Option<Target>,
    #[serde(default)]
    epic: Option<Named>,
    #[serde(default)]
    ticket: Option<(u32, String)>,
    #[serde(default)]
    failed: bool,
    /// Not an event, but a time Stampede can't account for, in which some may have happened.
    #[serde(default)]
    pub gap: bool,
}

impl Happened {
    /// What a Chat last told the user of, if anything.
    fn of(chat: &Chat) -> Option<Self> {
        let (status, since) = chat.called?;
        let on = if status == chats::Status::Waiting { On::ChatWaiting } else { On::TurnFinished };
        Some(Self { on, key: format!("chat:{}:{}:{since}", chat.id, text(&status)), at: since as i64, owner: chat.owner.clone(), chat: Some(Target::chat(chat)), epic: None, ticket: None, failed: chat.failed(), gap: false })
    }

    fn recorded(epic: &epics::Epic, project: &str, position: u64, entry: &epics::Entry) -> Option<Self> {
        let (on, ticket) = match entry.event {
            epics::Event::RunFinished => (On::RunFinished, None),
            epics::Event::Merged { ticket } | epics::Event::MergeResolved { ticket } => (On::TicketMerged, Some(ticket)),
            _ => return None,
        };
        let ticket = ticket.map(|number| (number, epic.tickets.get(&number).map(|ticket| ticket.title.clone()).unwrap_or_default()));
        Some(Self { on, key: format!("epic:{}:{position}", epic.slug), at: entry.at as i64, owner: Owner::Project(project.to_owned()), chat: None, epic: Some(Named { slug: epic.slug.clone(), title: epic.title.clone() }), ticket, failed: false, gap: false })
    }

    fn gap(on: On) -> Self {
        let at = now();
        Self { on, key: format!("gap:{at}"), at, owner: Owner::Drawer, chat: None, epic: None, ticket: None, failed: false, gap: true }
    }

    /// What happened, as the user reads it.
    pub fn told(&self) -> String {
        if self.gap { return format!("Stampede lost track of some {} for a moment, so this may have missed one.", if self.on.chats() { "Chats" } else { "Epics" }); }
        let chat = self.chat.as_ref().map_or("A Chat", Target::title);
        let (slug, title) = self.epic.as_ref().map_or(("", ""), |epic| (&epic.slug, &epic.title));
        match self.on {
            On::ChatWaiting => format!("“{chat}” is waiting for you"),
            On::TurnFinished if self.failed => format!("“{chat}” ended a turn with an error"),
            On::TurnFinished => format!("“{chat}” finished a turn"),
            On::RunFinished => format!("The Run of “{title}” finished"),
            On::TicketMerged => { let (number, ticket) = self.ticket.clone().unwrap_or_default(); format!("{slug}/{number} merged: {ticket}") }
        }
    }
}

impl Watch {
    /// Whether what Chats do sets it off.
    pub fn chats(&self) -> bool {
        self.on.chats()
    }

    pub fn chat(&self) -> Option<&Target> {
        self.chat.as_ref()
    }

    fn covers(&self, event: &Happened, known: &[Known]) -> bool {
        self.on == event.on
            && self.project.as_ref().is_none_or(|project| matches!(&event.owner, Owner::Project(id) if family(known, project, id)))
            && self.chat.as_ref().is_none_or(|chat| event.chat.as_ref().is_some_and(|other| chat.same(other)))
            && self.epic.as_ref().is_none_or(|epic| event.epic.as_ref().is_some_and(|other| other.slug == epic.slug))
            && self.ticket.is_none_or(|ticket| event.gap || event.ticket.as_ref().is_some_and(|(number, _)| *number == ticket))
    }

    /// Why it may not watch what it names, if the user keeps that from its owner now.
    pub fn standing(&self, belongs: &Belongs, assistants: &Assistants, known: &[Known]) -> Result<(), Barred> {
        let (Belongs::Assistant(id), Some(project)) = (belongs, &self.project) else { return Ok(()) };
        let excluded = known.iter().find(|known| known.id == project.id).filter(|known| assistants.list().iter().any(|assistant| assistant.id == *id && assistant.excludes(known)));
        excluded.map_or(Ok(()), |project| Err(excluded_from_home(project)))
    }

    /// The rule as its Agent sees it.
    pub fn described(&self) -> serde_json::Value {
        serde_json::json!({ "event": self.on, "project": self.project.as_ref().map(|project| &project.id), "chat": self.chat.as_ref().map(Target::id), "epic": self.epic.as_ref().map(|epic| &epic.slug), "ticket": self.ticket })
    }
}

/// Whether a rule's owner may learn of an event now.
fn admits(assistants: &Assistants, known: &[Known], belongs: &Belongs, event: &Happened) -> bool {
    match (belongs, &event.owner) {
        (Belongs::Project(project), Owner::Project(id)) => family(known, project, id),
        (Belongs::Project(_), _) => false,
        (Belongs::Assistant(own), owner) => assistants.list().iter().find(|assistant| assistant.id == *own).is_some_and(|assistant| match owner {
            Owner::Project(id) => known.iter().find(|project| project.id == *id).is_some_and(|project| assistants.reads(assistant, project, known)),
            Owner::Drawer => assistant.is_home(),
            Owner::Assistant(id) => id == own && event.chat.as_ref().is_some_and(|chat| assistant.threads.iter().any(|thread| thread.chat_id.as_deref() == Some(chat.id()) && !thread.temporary)),
        }),
    }
}

/// Has a rule that waits for events start from now on, whatever happened before.
pub fn arm(db: &Transaction, id: &str, trigger: &Trigger, epics: &epics::Epics) -> rusqlite::Result<()> {
    let (armed, marks) = match trigger {
        Trigger::Event(watch) => (Some(now()), (!watch.on.chats()).then(|| text(&epics.ends()))),
        _ => (None, None),
    };
    disarm(db, id)?;
    db.execute("UPDATE automations SET armed = ?, marks = ?, armed_after = (SELECT COALESCE(MAX(id), 0) FROM occurrences) WHERE id = ?", params![armed, marks, id]).map(|_| ())
}

/// Forgets the events a rule heard of and hasn't acted on.
pub fn disarm(db: &Transaction, id: &str) -> rusqlite::Result<()> {
    db.execute("DELETE FROM events WHERE automation = ?", [id]).map(|_| ())
}

/// What a round of listening learned.
#[derive(Default)]
struct Heard {
    chats: Vec<Happened>,
    epics: Vec<String>,
    /// Whether `chats` is what they last announced, which a rule may have heard or been approved after.
    again: bool,
    /// Whether some of what Chats announced is gone.
    lost: bool,
}

impl Automations {
    /// Whether any rule waits for events.
    pub(super) fn listening(&self) -> bool {
        let listed = self.list();
        !listed.paused && listed.automations.iter().any(|automation| automation.status == Status::Scheduled && matches!(automation.trigger, Trigger::Event(_)))
    }

    pub(super) fn listen(self: &Arc<Self>, mut lifecycle: broadcast::Receiver<Lifecycle>) {
        let (automations, mut changed) = (Arc::clone(self), self.epics.subscribe());
        tokio::spawn(async move {
            let mut heard = automations.catch_up(false);
            loop {
                if let Err((_, error)) = automations.hear(heard).await {
                    eprintln!("cannot tell Automations what happened: {error}");
                    tokio::time::sleep(RECHECK).await;
                    heard = automations.catch_up(true);
                    continue;
                }
                heard = tokio::select! {
                    event = lifecycle.recv() => match event {
                        Ok(Lifecycle::Called(chat)) => Heard { chats: Happened::of(&chat).into_iter().collect(), ..Heard::default() },
                        Ok(_) => Heard::default(),
                        Err(RecvError::Lagged(_)) => automations.catch_up(true),
                        Err(RecvError::Closed) => break,
                    },
                    epic = changed.recv() => match epic {
                        Ok(slug) => Heard { epics: vec![slug], ..Heard::default() },
                        Err(RecvError::Lagged(_)) => automations.catch_up(false),
                        Err(RecvError::Closed) => break,
                    },
                };
            }
        });
    }

    /// Everything the sources can still tell.
    fn catch_up(&self, lost: bool) -> Heard {
        Heard { chats: self.conversations.chats.list().iter().filter_map(Happened::of).collect(), epics: self.epics.slugs(), again: true, lost }
    }

    /// Keeps what happened for each rule that waits for it, then starts those that can start.
    async fn hear(self: &Arc<Self>, Heard { chats, epics: slugs, again, lost }: Heard) -> Result<(), Failure> {
        if (chats.is_empty() && slugs.is_empty() && !lost) || !self.listening() { return Ok(()); }
        let known = self.conversations.known().await.map_err(broken)?;
        let mut homes = Vec::new();
        for slug in slugs {
            let Ok(epic) = self.epics.get(&slug) else { continue };
            if let Some(project) = self.conversations.sessions.repository(epic.project.clone()).await.map_err(broken)? { homes.push((epic, project.id)); }
        }
        let (epics, assistants) = (Arc::clone(&self.epics), Arc::clone(&self.conversations.assistants));
        self.write(move |db| {
            if super::paused(db)? { return Ok(()); }
            for rule in select(db, "a.status = 'scheduled' AND a.armed IS NOT NULL AND a.revision = a.approved_revision", [])? {
                let Trigger::Event(watch) = &rule.trigger else { continue };
                let mut found = if watch.on.chats() {
                    let armed: i64 = db.query_row("SELECT armed FROM automations WHERE id = ?", [&rule.id], |row| row.get(0))?;
                    chats.iter().filter(|event| !again || event.at >= armed).cloned().chain(lost.then(|| Happened::gap(watch.on))).collect()
                } else {
                    logged(db, &rule, watch, &epics, &homes)?
                };
                found.retain(|event| event.gap && event.epic.is_none() || watch.covers(event, &known) && admits(&assistants, &known, &rule.belongs, event));
                for event in found { keep(db, &rule, &event)?; }
            }
            Ok(())
        }).await?;
        self.start_due().await.map(|_| ())
    }
}

/// What the logs of these Epics gained since the rule last read them, and moves it on past that.
fn logged(db: &Transaction, rule: &Automation, watch: &Watch, epics: &epics::Epics, homes: &[(epics::Epic, String)]) -> Result<Vec<Happened>, Error> {
    let marks: Option<String> = db.query_row("SELECT marks FROM automations WHERE id = ?", [&rule.id], |row| row.get(0))?;
    let mut marks: BTreeMap<String, u64> = marks.and_then(|marks| serde_json::from_str(&marks).ok()).unwrap_or_default();
    let mut found = Vec::new();
    for (epic, project) in homes {
        let from = marks.get(&epic.slug).copied().unwrap_or_default();
        let end = match epics.since(&epic.slug, from) {
            Ok(Some((entries, end))) => {
                found.extend(entries.iter().filter_map(|(at, entry)| Happened::recorded(epic, project, *at, entry)));
                end
            }
            Ok(None) => {
                found.push(Happened { owner: Owner::Project(project.clone()), epic: Some(Named { slug: epic.slug.clone(), title: epic.title.clone() }), ..Happened::gap(watch.on) });
                epics.ends().get(&epic.slug).copied().unwrap_or_default()
            }
            Err(error) => return super::refuse(format!("cannot read Epic {}: {error}", epic.slug)),
        };
        marks.insert(epic.slug.clone(), end);
    }
    db.execute("UPDATE automations SET marks = ? WHERE id = ?", params![text(&marks), rule.id])?;
    Ok(found)
}

fn key(rule: &Automation, event: &Happened) -> String {
    format!("{}:on:{}", rule.revision, event.key)
}

/// Keeps an event for a rule, once however often it is heard. One that comes while the rule's own call is under way may be that call's doing, so it starts nothing.
fn keep(db: &Transaction, rule: &Automation, event: &Happened) -> rusqlite::Result<()> {
    let own = !event.gap && rule.running() && rule.works();
    let kept = db.execute("INSERT OR IGNORE INTO events(automation, key, event) VALUES (?, ?, ?)", params![rule.id, key(rule, event), (!own).then(|| text(event))])?;
    if let Some(latest) = rule.latest.as_ref().filter(|_| own && kept > 0) {
        db.execute("UPDATE occurrences SET skipped = skipped + 1 WHERE id = ?", [latest.id])?;
    }
    Ok(())
}

/// Starts each rule that heard of something and isn't at it already: once, for the latest, however many events waited.
pub fn start(db: &Transaction, assistants: &Assistants, known: &[Known], push: &Push, now: i64) -> Result<Vec<super::Claimed>, Error> {
    let browsers = push.browsers();
    let mut claimed = Vec::new();
    for rule in select(db, "a.status = 'scheduled' AND a.revision = a.approved_revision AND a.id IN (SELECT automation FROM events WHERE event IS NOT NULL)", [])? {
        if rule.running() { continue; }
        if let Some(barred) = rule.parted(assistants) {
            hold(db, &rule, &barred)?;
            continue;
        }
        let mut waiting = db.prepare("SELECT event FROM events WHERE automation = ? AND event IS NOT NULL ORDER BY rowid")?
            .query_map([&rule.id], |row| stored::<Happened>(row, "event"))?.collect::<rusqlite::Result<Vec<_>>>()?;
        // The keys stay, so that hearing of one again starts nothing.
        db.execute("UPDATE events SET event = NULL WHERE automation = ?", [&rule.id])?;
        if let Some(gap) = waiting.iter().rfind(|event| event.gap) {
            claim(db, &rule, Start::on(&key(&rule, gap), gap, Outcome::Missed), &browsers, now)?;
        }
        waiting.retain(|event| !event.gap && admits(assistants, known, &rule.belongs, event));
        let Some(event) = waiting.pop() else { continue };
        if rule.works() {
            let recent: i64 = db.query_row("SELECT COUNT(*) FROM occurrences WHERE automation = ?1 AND cause = 'event' AND outcome != 'missed'
                AND started > ?2 AND id > (SELECT armed_after FROM automations WHERE id = ?1)", params![rule.id, now - 60 * MINUTE], |row| row.get(0))?;
            if recent >= BURST {
                hold(db, &rule, &Barred { reason: LOOPING.to_owned(), stale: false })?;
                continue;
            }
        }
        let outcome = if now > event.at + rule.grace { Outcome::Missed } else { Outcome::Running };
        claimed.extend(claim(db, &rule, Start { skipped: waiting.len() as i64, ..Start::on(&key(&rule, &event), &event, outcome) }, &browsers, now)?);
    }
    Ok(claimed)
}

impl Automations {
    /// Resolves what an Agent asks a rule to wait for, among what its owner may learn of.
    pub(super) async fn watch_for(&self, belongs: &Belongs, asking: &str, when: When, zone: Option<&str>) -> Result<Watch, Failure> {
        let refuse = |reason: &str| Failure::from(Error::Refused(reason.to_owned()));
        let When { event: on, project, chat, epic, ticket } = when;
        if on.chats() && (epic.is_some() || ticket.is_some()) || !on.chats() && chat.is_some() || on != On::TicketMerged && ticket.is_some() || ticket.is_some() && epic.is_none() {
            return Err(refuse("Name a `chat` for a Chat's events, an `epic` for a Run's or a Ticket's, and a `ticket` only with its `epic`."));
        }
        let (known, assistants) = (self.conversations.known().await.map_err(broken)?, &self.conversations.assistants);
        let project = match (project, belongs) {
            (None, _) => None,
            (Some(_), Belongs::Project(_)) => return Err(refuse("Only Home can choose a Project. This Chat's Automations watch its own.")),
            (Some(id), Belongs::Assistant(own)) => Some(known.iter().find(|project| project.id == id)
                .filter(|project| assistants.list().iter().any(|assistant| assistant.id == *own && (assistant.is_home() || assistants.reads(assistant, project, &known))))
                .map(|project| Project { id: project.id.clone(), path: project.path.clone() }).ok_or_else(|| refuse("This Host knows no Project with that id."))?),
        };
        let probe = |owner: Owner, chat: Option<Target>| admits(assistants, &known, belongs, &Happened { owner, chat, ..Happened::gap(on) });
        let chat = match chat.as_deref().map(|id| if id == "this" { asking } else { id }) {
            None => None,
            Some(id) => {
                let chat = self.conversations.chats.session_chat(id).filter(|chat| !chat.closing && chat.parent.is_none());
                let found = chat.map(|chat| (chat.owner.clone(), Target::chat(&chat))).filter(|(owner, target)| probe(owner.clone(), Some(target.clone())));
                Some(found.ok_or_else(|| refuse("There is no open Chat with that id here."))?.1)
            }
        };
        let epic = match epic {
            None => None,
            Some(slug) => {
                let missing = || refuse("There is no Epic with that slug here.");
                let epic = self.epics.get(&slug).map_err(|_| missing())?;
                if ticket.is_some_and(|ticket| !epic.tickets.contains_key(&ticket)) { return Err(refuse("That Epic has no such Ticket.")); }
                let home = self.conversations.sessions.repository(epic.project.clone()).await.map_err(broken)?;
                if !home.is_some_and(|home| probe(Owner::Project(home.id), None)) { return Err(missing()); }
                Some(Named { slug, title: epic.title })
            }
        };
        let watch = Watch { on, zone: schedule::zone(zone)?.1, project, chat, epic, ticket };
        watch.standing(belongs, assistants, &known).map_err(|barred| refuse(&barred.reason))?;
        Ok(watch)
    }
}
