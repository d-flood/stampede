//! Where an Automation's output goes, apart from whether what it did succeeded.

use std::sync::Arc;

use axum::{Json, extract::{Path as Param, State}, http::StatusCode};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

use super::{Automation, Belongs, Error, Happened, Occurrence, Outcome, Project, Step, broken, find, history, label, refuse, stored, text};
use crate::{
    AppState,
    assistants::{Assistants, Thread, calls::Barred, linked::Linked},
    chats::{Chat, Chats, sessions::{Known, Proof, SessionKey, Sessions}},
    files::Failure,
    holder::Owner,
};

const REPORTS: i64 = 100;
const CLOSED: &str = "That Chat is closed.";
const REPORTLESS: &str = "A Linked Chat takes instructions, not reports.";
const ASLEEP: &str = "Its Agent isn’t running, and you didn’t let this Automation start it.";

pub const TABLES: &str = "
    CREATE TABLE incidents (
        id INTEGER PRIMARY KEY AUTOINCREMENT, automation TEXT NOT NULL REFERENCES automations(id), destination TEXT NOT NULL, error TEXT NOT NULL,
        opened INTEGER NOT NULL, dismissed INTEGER, recovered INTEGER, closed INTEGER
    );
    CREATE INDEX open_incidents ON incidents(automation) WHERE closed IS NULL;
    ALTER TABLE deliveries RENAME TO pushes;
    CREATE TABLE deliveries (
        id INTEGER PRIMARY KEY, occurrence INTEGER NOT NULL REFERENCES occurrences(id), destination TEXT NOT NULL, target TEXT,
        attempt INTEGER NOT NULL DEFAULT 1, started INTEGER NOT NULL, finished INTEGER, outcome TEXT NOT NULL, error TEXT,
        incident INTEGER REFERENCES incidents(id), session TEXT, after INTEGER,
        UNIQUE (occurrence, destination)
    );
    INSERT INTO deliveries(occurrence, destination, started, finished, outcome, error)
        SELECT occurrence, 'browser:' || browser, started, finished, outcome, error FROM pushes;
    DROP TABLE pushes;
    CREATE INDEX undelivered ON deliveries(incident) WHERE incident IS NOT NULL;
    CREATE INDEX reports ON deliveries(destination) WHERE target IS NOT NULL AND outcome = 'succeeded';
    CREATE INDEX reported ON deliveries(session) WHERE target IS NOT NULL AND outcome = 'succeeded';
    UPDATE revisions SET delivery = '{\"kind\":\"devices\"}';";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Delivery {
    /// The Attention list on every Device, and a push to each browser with notifications on.
    Devices,
    /// A conversation, which shows it to the user and never to its Agent. With `push`, browsers hear that it arrived or couldn't.
    Report { to: Target, push: bool },
    /// Nowhere but the Automation's own history, for an action. A failure still needs attention.
    Quiet,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Chat,
    Thread,
    /// One of an Assistant's Linked Chats, wherever its Chat went.
    Linked,
}

/// A conversation a Device names.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Place {
    kind: Kind,
    id: String,
}

impl Wanted {
    pub fn at(to: Option<Place>, push: bool) -> Self {
        Self { to, push, quiet: false }
    }
}

impl Place {
    pub fn new(kind: Kind, id: String) -> Self {
        Self { kind, id }
    }
}

/// A conversation the Host verified.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Target {
    #[serde(flatten)]
    place: Place,
    title: String,
    /// What finds a Chat again once it is reopened under another id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session: Option<SessionKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    checkout: Option<Proof>,
}

impl Target {
    /// The Thread it is, if that works in a checkout of its own.
    pub fn held(&self) -> Option<&str> {
        self.checkout.as_ref().map(|_| self.place.id.as_str())
    }

    pub fn standing(&self, assistants: &Assistants, known: &[Known]) -> Result<(), Barred> {
        if self.kind() != Kind::Thread { return Ok(()); }
        let (assistant, thread) = assistants.thread(self.id()).ok_or_else(|| Barred { reason: assistants.missing(self.id()), stale: false })?;
        if thread.target.as_ref().map(|target| &target.proof) != self.checkout.as_ref() {
            return Err(Barred { reason: "This Thread has a different target. Review it before sending the message there.".to_owned(), stale: true });
        }
        assistants.stands(&assistant.id, None, self.checkout.as_slice(), known)
    }

    fn key(&self) -> String {
        format!("{}:{}", text(&self.place.kind), self.place.id)
    }

    /// Whether both name one conversation, which a reopened Chat continues under another id.
    pub fn same(&self, other: &Self) -> bool {
        self.place == other.place || self.session.is_some() && self.session == other.session
    }

    pub fn id(&self) -> &str {
        &self.place.id
    }

    /// What finds it among an Assistant's conversations.
    pub fn named(&self) -> (&str, Option<&SessionKey>) {
        (&self.place.id, self.session.as_ref())
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn kind(&self) -> Kind {
        self.place.kind
    }

    pub fn chat(chat: &Chat) -> Self {
        Self { place: Place { kind: Kind::Chat, id: chat.id.clone() }, title: chat.title.clone().unwrap_or_else(|| chat.rig.clone()), session: chat.session_key(), checkout: None }
    }

    pub fn thread(thread: &Thread) -> Self {
        Self { place: Place { kind: Kind::Thread, id: thread.id.clone() }, title: thread.title.clone(), session: None, checkout: thread.target.as_ref().map(|target| target.proof.clone()) }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wanted {
    /// The Devices without one.
    to: Option<Place>,
    #[serde(default)]
    push: bool,
    /// Nowhere at all.
    #[serde(default)]
    quiet: bool,
}

/// Where in a conversation a report belongs: after so many of a Session's items, or at its end if they can't be counted.
struct Spot {
    session: Option<SessionKey>,
    after: Option<usize>,
}

/// The conversations an Automation may deliver to, looked up without opening one or starting its Agent.
pub struct Conversations {
    pub chats: Arc<Chats>,
    pub assistants: Arc<Assistants>,
    pub sessions: Arc<Sessions>,
}

enum Found {
    Chat(Box<Chat>),
    Thread(Thread),
    Linked(Box<Linked>),
}

impl Conversations {
    /// Which of these ids names a conversation of the kind that `here` is, or one of its Assistant's Linked Chats.
    pub fn place(&self, here: &Target, id: String) -> Place {
        Place::new(if here.kind() == Kind::Thread && self.assistants.linked(&id).is_some() { Kind::Linked } else { here.kind() }, id)
    }

    pub async fn known(&self) -> Result<Vec<Known>, String> {
        self.sessions.known().await.map_err(|error| error.to_string())
    }

    /// The conversation a target names now, or why the Automation can't reach it.
    async fn find(&self, belongs: &Belongs, Place { kind, id }: &Place, session: Option<&SessionKey>) -> Result<Found, String> {
        let known = self.known().await?;
        match kind {
            Kind::Chat => {
                let Belongs::Project(project) = belongs else { return Err("An Assistant's Automations deliver only to its own Threads.".to_owned()) };
                let chat = self.chats.session_chat(id).or_else(|| session.and_then(|key| self.chats.driving(key)));
                let chat = chat.filter(|chat| !chat.closing && chat.parent.is_none()).ok_or(CLOSED)?;
                if !shares(&known, project, &chat) { return Err("That Chat belongs to another Project.".to_owned()); }
                Ok(Found::Chat(Box::new(chat)))
            }
            Kind::Thread => {
                let (assistant, thread) = self.assistants.thread(id).ok_or_else(|| self.assistants.missing(id))?;
                if thread.temporary { return Err("A Temporary Thread can't take reports.".to_owned()); }
                match belongs {
                    Belongs::Project(project) if assistant.excludes(&own(&known, project)) => return Err("You excluded this Project from Home.".to_owned()),
                    Belongs::Project(_) if !assistant.is_home() => return Err("That Thread belongs to another Assistant.".to_owned()),
                    Belongs::Assistant(id) if *id != assistant.id => return Err("That Thread belongs to another Assistant.".to_owned()),
                    _ => {}
                }
                Ok(Found::Thread(thread))
            }
            Kind::Linked => {
                let (assistant, linked) = self.assistants.linked(id).ok_or_else(|| self.assistants.parted(id, None).unwrap_or_else(|| "That Linked Chat is no longer recorded.".to_owned()))?;
                if !matches!(belongs, Belongs::Assistant(id) if *id == assistant.id) { return Err("That Linked Chat belongs to another Assistant.".to_owned()); }
                Ok(Found::Linked(Box::new(linked)))
            }
        }
    }

    pub async fn verify(&self, belongs: &Belongs, wanted: Wanted) -> Result<Delivery, String> {
        if wanted.quiet { return Ok(Delivery::Quiet); }
        let Some(place) = wanted.to else { return Ok(Delivery::Devices) };
        if place.kind == Kind::Linked { return Err(REPORTLESS.to_owned()); }
        Ok(Delivery::Report { to: self.target(belongs, &place, None).await?, push: wanted.push })
    }

    pub async fn target(&self, belongs: &Belongs, place: &Place, session: Option<&SessionKey>) -> Result<Target, String> {
        Ok(match self.find(belongs, place, session).await? {
            Found::Chat(chat) => Target::chat(&chat),
            Found::Thread(thread) => Target::thread(&thread),
            Found::Linked(linked) => Target { place: place.clone(), title: linked.title, session: None, checkout: None },
        })
    }

    /// Checks that a rule's destination can still be reached, before the user approves it.
    pub async fn reverify(&self, belongs: &Belongs, delivery: Delivery) -> Result<Delivery, String> {
        match delivery {
            Delivery::Report { to, push } => Ok(Delivery::Report { to: self.target(belongs, &to.place, to.session.as_ref()).await?, push }),
            other => Ok(other),
        }
    }

    /// Checks that a message could still go to a conversation, before the user approves it.
    pub async fn reaches(&self, belongs: &Belongs, to: &Target) -> Result<(), String> {
        self.target(belongs, &to.place, to.session.as_ref()).await.map(|_| ())
    }

    /// Checks that a message to a Linked Chat may go out now, before it counts as sent.
    pub async fn directs(&self, belongs: &Belongs, to: &Target, reopen: bool) -> Result<(), String> {
        match self.find(belongs, &to.place, None).await? {
            Found::Linked(linked) => self.assistants.reachable(&linked, reopen).await,
            _ => Ok(()),
        }
    }

    /// The Chat that would answer a message to a conversation, opened again only if the user allowed that. Its Agent isn't started yet.
    pub async fn addressed(&self, belongs: &Belongs, to: &Target, reopen: bool) -> Result<String, String> {
        let chat = match self.find(belongs, &to.place, to.session.as_ref()).await? {
            Found::Chat(chat) => *chat,
            Found::Thread(thread) => {
                self.assistants.steady(&thread)?;
                match thread.chat_id.as_ref().and_then(|id| self.chats.session_chat(id)) {
                    Some(chat) => chat,
                    None if reopen => self.assistants.open(&thread.id).await.map_err(|error| error.to_string())?,
                    None => return Err(ASLEEP.to_owned()),
                }
            }
            Found::Linked(_) => return Err(REPORTLESS.to_owned()),
        };
        if chat.closing { return Err(CLOSED.to_owned()); }
        if chat.dormant && !reopen { return Err(ASLEEP.to_owned()); }
        if let Some(error) = chat.location_error { return Err(error); }
        if chat.ended.is_some() || chat.gone { return Err("That conversation can’t be continued.".to_owned()); }
        self.assistants.rig(&chat.rig).map_err(|error| error.to_string())?;
        Ok(chat.id)
    }

    async fn spot(&self, belongs: &Belongs, target: &Target) -> Result<Spot, String> {
        let (chat, last) = match self.find(belongs, &target.place, target.session.as_ref()).await? {
            Found::Chat(chat) => (Some(*chat), None),
            Found::Thread(thread) => (thread.chat_id.and_then(|id| self.chats.session_chat(&id)), thread.sessions.last().map(|link| link.key.clone())),
            Found::Linked(_) => return Err(REPORTLESS.to_owned()),
        };
        let session = chat.as_ref().and_then(Chat::session_key).or(last);
        let shown = chat.and_then(|chat| self.chats.length(&chat.id)).filter(|shown| *shown > 0);
        let after = match (&session, shown) {
            (_, Some(shown)) => Some(shown),
            (Some(key), None) => self.sessions.history(key).await.ok().map(|(items, _)| items.len()),
            (None, None) => Some(0),
        };
        Ok(Spot { session, after })
    }

    async fn options(&self, belongs: &Belongs) -> Result<Vec<Target>, String> {
        let known = self.known().await?;
        let project = if let Belongs::Project(project) = belongs { Some(project) } else { None };
        let chats = self.chats.list().into_iter().filter(|chat| !chat.closing && project.is_some_and(|project| shares(&known, project, chat))).map(|chat| Target::chat(&chat));
        let assistant = match belongs {
            Belongs::Project(project) => self.assistants.home().filter(|home| !home.excludes(&own(&known, project))),
            Belongs::Assistant(id) => self.assistants.list().iter().find(|assistant| assistant.id == *id).cloned(),
        };
        let threads = assistant.iter().flat_map(|assistant| &assistant.threads).filter(|thread| !thread.temporary).map(Target::thread);
        Ok(chats.chain(threads).collect())
    }
}

/// An Automation's Project as the Host knows it, even once closed.
fn own(known: &[Known], project: &Project) -> Known {
    known.iter().find(|known| known.id == project.id).cloned().unwrap_or_else(|| Known { id: project.id.clone(), path: project.path.clone(), parent: None })
}

/// Whether a Chat is in the Automation's repository, whose worktrees its Main may move between.
fn shares(known: &[Known], project: &Project, chat: &Chat) -> bool {
    matches!(&chat.owner, Owner::Project(id) if family(known, project, id))
}

/// Whether the Project with this id is an Automation's own or shares its repository.
pub fn family(known: &[Known], project: &Project, id: &str) -> bool {
    *id == project.id || known.iter().find(|known| known.id == *id).is_some_and(|other| other.owner() == own(known, project).owner())
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Receipt {
    /// Absent for a push to a browser.
    #[serde(skip_serializing_if = "Option::is_none")]
    to: Option<Target>,
    attempt: i64,
    outcome: Outcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

pub fn receipts(db: &Connection, occurrence: i64) -> rusqlite::Result<Vec<Receipt>> {
    let mut receipts = db.prepare_cached("SELECT target, attempt, outcome, error FROM deliveries WHERE occurrence = ? ORDER BY target IS NULL, id")?;
    receipts.query_map([occurrence], |row| Ok(Receipt {
        to: row.get::<_, Option<String>>("target")?.map(|_| stored(row, "target")).transpose()?,
        attempt: row.get("attempt")?, outcome: stored(row, "outcome")?, error: row.get("error")?,
    }))?.collect()
}

/// One reason an Automation's reports can't reach one conversation, however many it holds up.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Undelivered {
    /// The first it holds up, which stands for the rest.
    pub occurrence: Occurrence,
    pub reports: i64,
    pub error: String,
    pub since: i64,
    pub dismissed: bool,
}

pub fn undelivered(db: &Connection, automation: &str) -> rusqlite::Result<Vec<Undelivered>> {
    let mut incidents = db.prepare_cached("
        SELECT MIN(d.occurrence), COUNT(*), i.error, i.opened, i.dismissed IS NOT NULL FROM incidents i JOIN deliveries d ON d.incident = i.id
        WHERE i.automation = ? AND i.closed IS NULL AND d.outcome IN ('failed', 'running') GROUP BY i.id ORDER BY i.opened, i.id")?;
    let rows = incidents.query_map([automation], |row| Ok((row.get::<_, i64>(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    rows.into_iter().map(|(first, reports, error, since, dismissed)| {
        let occurrence = history(db, automation, first + 1, 1)?.pop().ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        Ok(Undelivered { occurrence, reports, error, since, dismissed })
    }).collect()
}

pub fn begin(db: &Transaction, occurrence: i64, to: &Target, incident: Option<i64>, now: i64) -> rusqlite::Result<i64> {
    db.query_row("
        INSERT INTO deliveries(occurrence, destination, target, started, outcome, incident) VALUES (?, ?, ?, ?, 'running', ?)
        ON CONFLICT(occurrence, destination) DO UPDATE SET attempt = attempt + 1, target = excluded.target, started = excluded.started, finished = NULL, outcome = 'running', error = NULL, incident = excluded.incident
        RETURNING id", params![occurrence, to.key(), text(to), now, incident], |row| row.get(0))
}

/// Starts another attempt at every report held up for the same reason as this occurrence's, all to `redirect` if given.
/// Nothing is left to start once another Device has.
pub fn retry(db: &Transaction, automation: &str, occurrence: i64, redirect: Option<&Target>, now: i64) -> Result<Vec<i64>, Error> {
    let mut held = db.prepare("
        SELECT d.id, d.occurrence, d.target, d.incident FROM deliveries d WHERE d.outcome = 'failed' AND d.incident =
            (SELECT f.incident FROM deliveries f JOIN occurrences o ON o.id = f.occurrence WHERE o.automation = ? AND o.id = ? AND f.outcome = 'failed' AND f.incident IS NOT NULL)
        ORDER BY d.occurrence")?;
    let held = held.query_map(params![automation, occurrence], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?, stored::<Target>(row, "target")?, row.get(3)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    held.into_iter().map(|(delivery, occurrence, target, incident)| {
        let to = redirect.unwrap_or(&target);
        if to.key() != target.key() { db.execute("UPDATE deliveries SET outcome = 'redirected' WHERE id = ?", [delivery])?; }
        Ok(begin(db, occurrence, to, incident, now)?)
    }).collect()
}

/// The first analysis whose report was written but never reached the user, and why. One that a later report already covers no longer counts.
pub fn outstanding(db: &Connection, automation: &str) -> rusqlite::Result<Option<(i64, Option<String>)>> {
    db.query_row("
        SELECT o.id, d.error FROM occurrences o JOIN automations a ON a.id = o.automation JOIN deliveries d ON d.occurrence = o.id
        WHERE a.id = ? AND o.covers IS NOT NULL AND d.target IS NOT NULL AND d.outcome IN ('failed', 'running') AND (a.covered IS NULL OR a.covered->>'until' < o.covers->>'until')
        ORDER BY o.id LIMIT 1", [automation], |row| Ok((row.get(0)?, row.get(1)?))).optional()
}

/// Has an analysis's next report start after this occurrence's, now that the user got it. One delivered late never takes that back.
pub fn cover(db: &Transaction, occurrence: i64) -> rusqlite::Result<()> {
    db.execute("
        UPDATE automations SET covered = o.covers FROM occurrences o JOIN revisions was ON was.automation = o.automation AND was.revision = o.revision
            JOIN revisions r ON r.automation = o.automation
        WHERE o.id = ? AND automations.id = o.automation AND r.revision = automations.revision AND o.covers IS NOT NULL
            AND (automations.covered IS NULL OR automations.covered->>'until' < o.covers->>'until')
            AND json_extract(was.steps, '$[0].project') IS json_extract(r.steps, '$[0].project')", [occurrence]).map(|_| ())
}

/// Keeps a reason out of the Attention list until a report gets through.
pub fn dismiss(db: &Transaction, automation: &str, occurrence: i64, now: i64) -> rusqlite::Result<()> {
    db.execute("UPDATE incidents SET dismissed = ? WHERE dismissed IS NULL AND automation = ? AND id IN (SELECT incident FROM deliveries WHERE occurrence = ?)", params![now, automation, occurrence]).map(|_| ())
}

/// Reports a stopped Host left unplaced. Placing one commits with its receipt, so none of these has arrived.
pub fn unfinished(db: &Connection) -> rusqlite::Result<Vec<i64>> {
    db.prepare("SELECT id FROM deliveries WHERE target IS NOT NULL AND outcome = 'running'")?.query_map([], |row| row.get(0))?.collect()
}

/// What a report's delivery needs to know, unless it already ended.
pub struct Pending {
    pub automation: Automation,
    pub occurrence: i64,
    target: Target,
    attempt: i64,
    push: bool,
}

pub fn pending(db: &Connection, delivery: i64) -> rusqlite::Result<Option<Pending>> {
    let row = db.query_row("
        SELECT o.automation, o.id AS occurrence, d.target, d.attempt, d.incident, r.delivery FROM deliveries d JOIN occurrences o ON o.id = d.occurrence
        JOIN revisions r ON r.automation = o.automation AND r.revision = o.revision WHERE d.id = ? AND d.outcome = 'running'", [delivery], |row| {
        let push = matches!(stored(row, "delivery")?, Delivery::Report { push: true, .. }) && row.get::<_, Option<i64>>("incident")?.is_none();
        Ok((row.get::<_, String>("automation")?, row.get("occurrence")?, stored(row, "target")?, row.get("attempt")?, push))
    }).optional()?;
    let Some((automation, occurrence, target, attempt, push)) = row else { return Ok(None) };
    Ok(find(db, &automation)?.map(|automation| Pending { automation, occurrence, target, attempt, push }))
}

/// What browsers hear of a report, which names neither it nor where it went.
pub enum News {
    Arrived,
    Failed,
}

impl News {
    pub fn text(&self) -> &'static str {
        match self {
            Self::Arrived => "An Automation sent you a report",
            Self::Failed => "An Automation couldn’t deliver its report",
        }
    }
}

pub struct Settled(Result<Spot, String>);

impl Pending {
    pub async fn settle(&self, conversations: &Conversations) -> Settled {
        Settled(conversations.spot(&self.automation.belongs, &self.target).await)
    }

    /// Places the report or records why it can't be, along with what browsers should hear about it.
    pub fn record(&self, db: &Transaction, delivery: i64, Settled(settled): Settled, now: i64) -> rusqlite::Result<Option<News>> {
        let (automation, destination) = (&self.automation.id, self.target.key());
        let first = self.push && self.attempt == 1;
        let news = match settled {
            Ok(Spot { session, after }) => {
                let placed = db.execute("UPDATE deliveries SET outcome = 'succeeded', finished = ?, session = ?, after = ? WHERE id = ? AND outcome = 'running'",
                    params![now, session.as_ref().map(text), after.map(|after| after as i64), delivery])?;
                db.execute("UPDATE incidents SET recovered = ? WHERE automation = ? AND destination = ? AND recovered IS NULL", params![now, automation, destination])?;
                if placed > 0 { cover(db, self.occurrence)?; }
                (placed > 0 && first).then_some(News::Arrived)
            }
            Err(error) => {
                let joined: Option<i64> = db.query_row("SELECT id FROM incidents WHERE automation = ? AND destination = ? AND error = ? AND recovered IS NULL AND closed IS NULL",
                    params![automation, destination, error], |row| row.get(0)).optional()?;
                let incident = match joined {
                    Some(incident) => incident,
                    None => db.query_row("INSERT INTO incidents(automation, destination, error, opened) VALUES (?, ?, ?, ?) RETURNING id", params![automation, destination, error, now], |row| row.get(0))?,
                };
                db.execute("UPDATE deliveries SET outcome = 'failed', error = ?, finished = ?, incident = ? WHERE id = ? AND outcome = 'running'", params![error, now, incident, delivery])?;
                (joined.is_none() && first).then_some(News::Failed)
            }
        };
        db.execute("UPDATE incidents SET closed = ? WHERE automation = ? AND closed IS NULL AND NOT EXISTS (SELECT 1 FROM deliveries WHERE incident = incidents.id AND outcome IN ('failed', 'running'))", params![now, automation])?;
        Ok(news)
    }
}

pub fn reported(db: &Connection) -> rusqlite::Result<i64> {
    db.query_row("SELECT COUNT(*) FROM deliveries WHERE target IS NOT NULL AND outcome = 'succeeded'", [], |row| row.get(0))
}

/// An Automation's output as its conversation shows it.
#[derive(Serialize)]
pub struct Report {
    automation: String,
    occurrence: i64,
    /// What an analysis is called. Its `text` is then an Agent's Markdown.
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    text: String,
    at: i64,
    /// The Session it arrived in, absent before the conversation had one.
    #[serde(skip_serializing_if = "Option::is_none")]
    session: Option<SessionKey>,
    /// How many of that Session's items come before it.
    #[serde(skip_serializing_if = "Option::is_none")]
    after: Option<i64>,
}

/// The latest reports in the conversation a Chat holds: its whole Thread's, or else its Session's.
pub async fn reports(State(state): State<AppState>, Param(chat): Param<String>) -> Result<Json<Vec<Report>>, Failure> {
    let chat = state.chats.session_chat(&chat).ok_or_else(|| (StatusCode::NOT_FOUND, CLOSED.to_owned()))?;
    let thread = state.assistants.holding(&chat.id).map(|(_, thread)| thread.id);
    let session = chat.session_key().filter(|_| thread.is_none()).as_ref().map(text);
    let destination = Place { kind: if thread.is_some() { Kind::Thread } else { Kind::Chat }, id: thread.clone().unwrap_or(chat.id) };
    let destination = format!("{}:{}", text(&destination.kind), destination.id);
    let mut reports = state.automations.read(move |db| {
        let mut reports = db.prepare_cached("
            SELECT o.automation, o.id AS occurrence, o.event, r.steps, d.finished, d.session, d.after,
                (SELECT evidence FROM attempts WHERE occurrence = o.id AND evidence IS NOT NULL ORDER BY step = 0 AND json_extract(r.steps, '$[0].kind') = 'logic' DESC, step DESC LIMIT 1) AS evidence FROM deliveries d JOIN occurrences o ON o.id = d.occurrence
            JOIN revisions r ON r.automation = o.automation AND r.revision = o.revision
            WHERE d.target IS NOT NULL AND d.outcome = 'succeeded' AND (d.destination = ?1 AND (?2 OR d.session IS NULL) OR d.session = ?3 AND d.destination LIKE 'chat:%')
            ORDER BY d.finished DESC, d.id DESC LIMIT ?4")?;
        reports.query_map(params![destination, thread.is_some(), session, REPORTS], |row| {
            let steps: Vec<Step> = stored(row, "steps")?;
            let evidence: Option<String> = row.get("evidence")?;
            let mut name = label(&steps);
            if let Some(event) = row.get::<_, Option<String>>("event")?.map(|_| stored::<Happened>(row, "event")).transpose()? { name = format!("{name}: {}", event.told()); }
            let (title, text) = if matches!(steps[0], Step::Analysis(_)) {
                (Some(name), evidence.unwrap_or_default())
            } else {
                (None, std::iter::once(name).chain(evidence).collect::<Vec<_>>().join("\n\n"))
            };
            Ok(Report {
                automation: row.get("automation")?, occurrence: row.get("occurrence")?, at: row.get("finished")?, after: row.get("after")?,
                title, text,
                session: row.get::<_, Option<String>>("session")?.map(|_| stored(row, "session")).transpose()?,
            })
        })?.collect::<rusqlite::Result<Vec<_>>>()
    }).await?;
    reports.reverse();
    Ok(Json(reports))
}

/// Where the user may send an Automation's output, besides the Devices.
pub async fn destinations(State(state): State<AppState>, Param(id): Param<String>) -> Result<Json<Vec<Target>>, Failure> {
    let automation = state.automations.read(move |db| find(db, &id)).await?;
    let automation = automation.ok_or_else(|| (StatusCode::NOT_FOUND, "This Automation no longer exists.".to_owned()))?;
    state.automations.conversations.options(&automation.belongs).await.map(Json).map_err(broken)
}

/// Refuses a change that would aim an Automation where it can't deliver.
pub fn verified<T>(found: Result<T, String>) -> Result<T, Error> {
    found.or_else(|reason| refuse(format!("{reason} Choose where to deliver.")))
}
