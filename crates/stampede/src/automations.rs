//! Automations: standing instructions the Host carries out once the user approves them, whether or not the Chat that proposed them is still open.

use std::{io, path::{Path, PathBuf}, sync::{Arc, Mutex}, time::Duration};

use axum::{Json, extract::{Path as Param, Query, State}, http::StatusCode};
use jiff::{Timestamp, civil::DateTime, tz::{AmbiguousOffset, TimeZone}};
use rusqlite::{Connection, Row, Transaction, params, types::Type};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::{
    AppState,
    assistants::{new_id, now, private_dir},
    attention::{Attention, Feed, Source, Tab, Why},
    chats::{self, Chat, Item, tool_reply},
    files::Failure,
    push::{Push, Undelivered},
};

pub const TOOL: &str = "project_automation";
pub const CLAUDE_TOOL: &str = "mcp__stampede_chat__project_automation";
const MESSAGE_CHARS: usize = 500;
const MAX_MINUTES: i64 = 5 * 366 * 24 * 60;
/// How long past its time a notification is still worth sending, once the Host is back or the user resumes it.
const LATE: i64 = 24 * 60 * 60 * 1000;
const PAGE: i64 = 20;
/// Timers stand still while a computer sleeps, so a long wait rereads the clock this often.
const RECHECK: Duration = Duration::from_secs(30);
const CHANGED: &str = "This Automation changed since you last saw it. Review it again.";
const PASSED: &str = "That time has passed. Choose a later one.";
const INTERRUPTED: &str = "Stampede stopped while sending this, and didn't send it again.";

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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Trigger {
    /// Once, at an instant chosen as wall-clock time in `zone`.
    Once { at: i64, zone: String },
}

/// Everything an approval can authorize; a new kind of action is a new variant with its own review.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Step {
    Notify { message: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Delivery {
    /// The Attention list on every Device, and a push to each browser with notifications on.
    Devices,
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
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Outcome {
    Running,
    Succeeded,
    Failed,
    /// It may or may not have happened, so Stampede never repeats it.
    Uncertain,
    /// Its time passed, and its expiry with it, before it could start.
    Missed,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Project {
    id: String,
    path: String,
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
    project: Project,
    origin: Origin,
    trigger: Trigger,
    steps: Vec<Step>,
    delivery: Delivery,
    expires_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_due: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    approved_at: Option<i64>,
    updated_at: i64,
    occurrences: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    latest: Option<Occurrence>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Occurrence {
    id: i64,
    revision: i64,
    cause: Cause,
    #[serde(skip_serializing_if = "Option::is_none")]
    due_at: Option<i64>,
    started_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    finished_at: Option<i64>,
    outcome: Outcome,
    /// Whether no Device has shown it yet.
    unseen: bool,
    steps: Vec<Attempt>,
    deliveries: Vec<Receipt>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct Attempt {
    step: Step,
    attempt: i64,
    outcome: Outcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct Receipt {
    outcome: Outcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Listed {
    /// Whether the user paused every new start on this Host.
    paused: bool,
    /// Every unfinished Automation, then the latest finished ones.
    automations: Vec<Automation>,
}

#[derive(Serialize)]
pub struct Page<T> {
    items: Vec<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<String>,
}

/// An occurrence this process claimed, which nothing else may perform.
struct Claimed {
    occurrence: i64,
    item: Attention,
    browsers: Vec<String>,
}

enum Error {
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
    /// Replaces the revision with one the user wrote, which approves it.
    Edit { revision: i64, message: String, at: Option<String> },
    Pause { revision: i64 },
    Resume { revision: i64 },
    Cancel { revision: i64 },
    Run { revision: i64 },
    /// Records that a Device showed the user its occurrences.
    Seen,
}

pub struct Automations {
    db: Arc<Mutex<Connection>>,
    listed: watch::Sender<Arc<Listed>>,
    clock: Clock,
    attention: Arc<Feed>,
    push: Arc<Push>,
}

impl Automations {
    /// Opens the saved Automations, settles what an earlier run of this Host left unfinished, and starts what is due.
    pub fn load(data_dir: &Path, clock: Clock, attention: Arc<Feed>, push: Arc<Push>) -> io::Result<Arc<Self>> {
        let dir = data_dir.join("automations");
        private_dir(&dir)?;
        let mut db = connect(&dir.join("automations.sqlite")).map_err(io::Error::other)?;
        interrupt(&mut db, clock.now()).map_err(io::Error::other)?;
        let listed = list(&db).map_err(io::Error::other)?;
        attention.publish(Source::Automations, unseen(&db).map_err(io::Error::other)?);
        let automations = Arc::new(Self { db: Arc::new(Mutex::new(db)), listed: watch::Sender::new(Arc::new(listed)), clock, attention, push });
        automations.follow();
        Ok(automations)
    }

    /// The time as this Host's schedules see it.
    pub fn now(&self) -> i64 {
        self.clock.now()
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

    /// Claims and performs what is due, returning when the next one is.
    async fn start_due(self: &Arc<Self>) -> Result<Option<i64>, Failure> {
        if self.list().paused || self.list().automations.iter().all(|automation| automation.next_due.is_none()) { return Ok(None); }
        let (now, browsers) = (self.clock.now(), self.push.browsers());
        let (claimed, next) = self.write(move |db| {
            if paused(db)? { return Ok((Vec::new(), None)); }
            let mut claimed = Vec::new();
            for automation in select(db, "a.status = 'scheduled' AND a.next_due <= ? AND a.revision = a.approved_revision ORDER BY a.next_due", [now])? {
                // Recording the end of the occurrence in flight wakes this again.
                if automation.running() { continue; }
                let at = automation.next_due;
                let key = format!("{}:at:{}", automation.revision, at.unwrap_or_default());
                let outcome = if now > automation.expires_at { Outcome::Missed } else { Outcome::Running };
                claimed.extend(claim(db, &automation, &key, Cause::Scheduled, at, outcome, &browsers, now)?);
                db.execute("UPDATE automations SET status = 'finished', next_due = NULL, updated = ? WHERE id = ?", params![now, automation.id])?;
            }
            let next = db.query_row("SELECT MIN(next_due) FROM automations WHERE status = 'scheduled' AND next_due > ?", [now], |row| row.get(0))?;
            Ok((claimed, next))
        }).await?;
        for claimed in claimed { self.perform(claimed); }
        Ok(next)
    }

    /// Sends a claimed notification and records what became of it.
    fn perform(self: &Arc<Self>, Claimed { occurrence, item, browsers }: Claimed) {
        let automations = Arc::clone(self);
        tokio::spawn(async move {
            let sent = futures_util::future::join_all(browsers.iter().map(|browser| automations.push.deliver(&item, browser))).await;
            let now = automations.clock.now();
            let recorded = automations.write(move |db| {
                let mut outcome = Outcome::Succeeded;
                for (browser, sent) in browsers.iter().zip(sent) {
                    let (delivered, error) = match sent {
                        Ok(()) => (Outcome::Succeeded, None),
                        Err(Undelivered::Refused(error)) => (Outcome::Failed, Some(error)),
                        Err(Undelivered::Unknown(error)) => (Outcome::Uncertain, Some(error)),
                    };
                    if delivered == Outcome::Uncertain { outcome = delivered; }
                    db.execute("UPDATE deliveries SET outcome = ?, error = ?, finished = ? WHERE occurrence = ? AND browser = ?", params![text(&delivered), error, now, occurrence, browser])?;
                }
                // The notification itself was recorded with the claim, so only its pushes can fail.
                db.execute("UPDATE attempts SET outcome = 'succeeded', finished = ? WHERE occurrence = ?", params![now, occurrence])?;
                db.execute("UPDATE occurrences SET outcome = ?, finished = ? WHERE id = ?", params![text(&outcome), now, occurrence])?;
                Ok(())
            }).await;
            if let Err((_, error)) = recorded { eprintln!("cannot record an Automation's outcome: {error}"); }
        });
    }

    /// Records an Agent's proposal, or its change to an earlier one, for the user to review.
    async fn propose(&self, project: Project, origin: Origin, request: Proposal) -> Result<Automation, Failure> {
        let now = self.clock.now();
        self.write(move |db| {
            let current = match &request.automation {
                Some(id) => match find(db, id)?.filter(|automation| automation.project.id == project.id) {
                    Some(automation) if automation.settled() => return refuse("That Automation is over. Propose a new one without `automation`."),
                    Some(automation) => Some(automation),
                    None => return refuse("This Project has no Automation with that id."),
                },
                None => None,
            };
            let message = match (&request.message, &current) {
                (Some(message), _) => valid(message)?,
                (None, Some(automation)) => automation.message().to_owned(),
                (None, None) => return refuse("Provide the reminder's `message`."),
            };
            let trigger = match (&request.at, request.in_minutes, &current) {
                (Some(at), None, _) => resolve(at, request.time_zone.as_deref())?,
                (None, Some(minutes @ 1..=MAX_MINUTES), _) => {
                    let (_, zone) = zone(request.time_zone.as_deref())?;
                    Trigger::Once { at: (now / 1000 + minutes * 60) * 1000, zone }
                }
                (None, None, Some(automation)) => automation.trigger.clone(),
                _ => return refuse("Provide either `at` or `in_minutes` from 1 to five years."),
            };
            let id = current.as_ref().map_or_else(new_id, |automation| automation.id.clone());
            if current.is_none() {
                db.execute("INSERT INTO automations(id, revision, status, project, project_path, chat, chat_title, created, updated) VALUES (?, 0, 'proposed', ?, ?, ?, ?, ?, ?)",
                    params![id, project.id, project.path, origin.chat_id, origin.title, now, now])?;
            }
            revise(db, &id, &trigger, message, now)?;
            db.execute("UPDATE automations SET status = 'proposed', next_due = NULL WHERE id = ?", [&id])?;
            find(db, &id)?.ok_or(Error::Broken(rusqlite::Error::QueryReturnedNoRows))
        }).await
    }

    async fn act(self: &Arc<Self>, id: String, action: Action) -> Result<(), Failure> {
        let (now, browsers) = (self.clock.now(), self.push.browsers());
        let claimed = self.write(move |db| {
            let Some(automation) = find(db, &id)? else { return refuse("This Automation no longer exists.") };
            let revision = match action {
                Action::Seen => {
                    db.execute("UPDATE occurrences SET unseen = 0 WHERE automation = ?", [&id])?;
                    return Ok(None);
                }
                Action::Approve { revision } | Action::Edit { revision, .. } | Action::Pause { revision } | Action::Resume { revision } | Action::Cancel { revision } | Action::Run { revision } => revision,
            };
            if revision != automation.revision { return refuse(CHANGED); }
            let become_ = |status: Status, due: Option<i64>| db.execute("UPDATE automations SET status = ?, next_due = ?, updated = ? WHERE id = ?", params![text(&status), due, now, id]);
            let Trigger::Once { at, zone } = &automation.trigger;
            match (action, automation.status) {
                // The same request from a second Device changes nothing.
                (Action::Approve { .. }, Status::Scheduled | Status::Paused | Status::Finished)
                | (Action::Pause { .. }, Status::Paused)
                | (Action::Resume { .. }, Status::Scheduled)
                | (Action::Cancel { .. }, Status::Cancelled) => {}
                (_, Status::Finished) => return refuse("This Automation has finished."),
                (_, Status::Cancelled) => return refuse("This Automation was cancelled."),
                (Action::Approve { .. }, Status::Proposed) => {
                    if *at <= now { return refuse(PASSED); }
                    approve(db, &id, revision, now)?;
                    become_(Status::Scheduled, Some(*at))?;
                }
                (Action::Edit { message, at: wall, .. }, status) => {
                    let trigger = wall.map_or_else(|| Ok(automation.trigger.clone()), |wall| resolve(&wall, Some(zone)))?;
                    let Trigger::Once { at, .. } = trigger;
                    if at <= now { return refuse(PASSED); }
                    let revision = revise(db, &id, &trigger, valid(&message)?, now)?;
                    approve(db, &id, revision, now)?;
                    become_(if status == Status::Paused { status } else { Status::Scheduled }, Some(at))?;
                }
                (Action::Cancel { .. }, _) => { become_(Status::Cancelled, None)?; }
                (_, Status::Proposed) => return refuse("Approve this Automation first."),
                (Action::Pause { .. }, Status::Scheduled) => { become_(Status::Paused, automation.next_due)?; }
                (Action::Resume { .. }, Status::Paused) => { become_(Status::Scheduled, automation.next_due)?; }
                (Action::Run { .. }, _) => {
                    if paused(db)? { return refuse("Automations are paused on this Host. Resume them first."); }
                    if automation.running() { return refuse("This Automation is already running."); }
                    return claim(db, &automation, &format!("{revision}:manual:{}", new_id()), Cause::Manual, None, Outcome::Running, &browsers, now);
                }
                (Action::Seen, _) => {}
            }
            Ok(None)
        }).await?;
        if let Some(claimed) = claimed { self.perform(claimed); }
        Ok(())
    }

    async fn pause_all(&self, on: bool) -> Result<(), Failure> {
        self.write(move |db| Ok(db.execute("UPDATE host SET paused = ?", [on]).map(|_| ())?)).await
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
            attention.publish(Source::Automations, unseen(&db)?);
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

impl Automation {
    fn running(&self) -> bool {
        self.latest.as_ref().is_some_and(|latest| latest.outcome == Outcome::Running)
    }

    fn settled(&self) -> bool {
        matches!(self.status, Status::Finished | Status::Cancelled)
    }

    fn message(&self) -> &str {
        self.steps.iter().map(|Step::Notify { message }| message.as_str()).next().unwrap_or_default()
    }

    fn attention(&self, since: i64, why: Option<&str>) -> Attention {
        Attention {
            project_id: Some(self.project.id.clone()),
            assistant_id: None,
            tab: Tab::Automation { automation_id: self.id.clone() },
            label: self.message().split_whitespace().collect::<Vec<_>>().join(" "),
            status: chats::Status::Done,
            since: Some(since as u64),
            why: why.map(|text| Why { text: text.to_owned(), code: None }),
            failed: why.is_some(),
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

/// A named time zone, this Host's unless one is asked for.
fn zone(name: Option<&str>) -> Result<(TimeZone, String), Error> {
    let zone = match name {
        Some(name) => TimeZone::get(name).or_else(|_| refuse(format!("{name} is not an IANA time zone, such as America/New_York.")))?,
        None => TimeZone::system(),
    };
    match zone.iana_name().map(str::to_owned) {
        Some(name) if name != "Etc/Unknown" => Ok((zone, name)),
        _ => Ok((TimeZone::UTC, "UTC".to_owned())),
    }
}

/// The instant a wall-clock time in a zone names, or one with its own offset.
fn resolve(at: &str, name: Option<&str>) -> Result<Trigger, Error> {
    let (tz, zone) = zone(name)?;
    let instant = match at.parse::<Timestamp>() {
        Ok(instant) => instant,
        Err(_) => {
            let Ok(wall) = at.parse::<DateTime>() else { return refuse("Provide the time as YYYY-MM-DDTHH:MM.") };
            let resolved = tz.to_ambiguous_timestamp(wall);
            if matches!(resolved.offset(), AmbiguousOffset::Gap { .. }) { return refuse(format!("The clocks in {zone} skip that time. Choose another.")); }
            match resolved.compatible() {
                Ok(instant) => instant,
                Err(_) => return refuse("That time is out of range."),
            }
        }
    };
    Ok(Trigger::Once { at: instant.as_millisecond(), zone })
}

fn paused(db: &Connection) -> rusqlite::Result<bool> {
    db.query_row("SELECT paused FROM host", [], |row| row.get(0))
}

/// Adds the next revision, which nothing has approved.
fn revise(db: &Transaction, id: &str, trigger: &Trigger, message: String, now: i64) -> rusqlite::Result<i64> {
    let Trigger::Once { at, .. } = trigger;
    let revision = db.query_row("UPDATE automations SET revision = revision + 1, approved_revision = NULL, updated = ? WHERE id = ? RETURNING revision", params![now, id], |row| row.get(0))?;
    db.execute("INSERT INTO revisions(automation, revision, trigger, steps, delivery, expires, created) VALUES (?, ?, ?, ?, ?, ?, ?)",
        params![id, revision, text(trigger), text(&[Step::Notify { message }]), text(&Delivery::Devices), at + LATE, now])?;
    Ok(revision)
}

fn approve(db: &Transaction, id: &str, revision: i64, now: i64) -> rusqlite::Result<()> {
    db.execute("UPDATE revisions SET approved = ? WHERE automation = ? AND revision = ?", params![now, id, revision])?;
    db.execute("UPDATE automations SET approved_revision = ? WHERE id = ?", params![revision, id]).map(|_| ())
}

/// Records one occurrence of the current revision before anything it does, or nothing if its key was already claimed.
#[allow(clippy::too_many_arguments)]
fn claim(db: &Transaction, automation: &Automation, key: &str, cause: Cause, due: Option<i64>, outcome: Outcome, browsers: &[String], now: i64) -> Result<Option<Claimed>, Error> {
    let running = outcome == Outcome::Running;
    let claimed = db.execute("INSERT INTO occurrences(automation, revision, key, cause, due, started, finished, outcome) VALUES (?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(automation, key) DO NOTHING",
        params![automation.id, automation.revision, key, text(&cause), due, now, (!running).then_some(now), text(&outcome)])?;
    if claimed == 0 || !running { return Ok(None); }
    let occurrence = db.last_insert_rowid();
    db.execute("INSERT INTO attempts(occurrence, step, attempt, started, outcome) VALUES (?, 0, 1, ?, 'running')", params![occurrence, now])?;
    for browser in browsers {
        db.execute("INSERT INTO deliveries(occurrence, browser, started, outcome) VALUES (?, ?, ?, 'running')", params![occurrence, browser, now])?;
    }
    Ok(Some(Claimed { occurrence, item: automation.attention(now, None), browsers: browsers.to_vec() }))
}

/// Settles occurrences that a stopped Host left running as uncertain, since each may already have reached someone.
fn interrupt(db: &mut Connection, now: i64) -> rusqlite::Result<()> {
    let transaction = db.transaction()?;
    for table in ["attempts", "deliveries"] {
        transaction.execute(&format!("UPDATE {table} SET outcome = 'uncertain', error = ?, finished = ? WHERE outcome = 'running'"), params![INTERRUPTED, now])?;
    }
    transaction.execute("UPDATE occurrences SET outcome = 'uncertain', finished = ? WHERE outcome = 'running'", [now])?;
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
    Ok(db)
}

/// Automations matching `condition`, which may also order and limit them.
fn select(db: &Connection, condition: &str, values: impl rusqlite::Params) -> rusqlite::Result<Vec<Automation>> {
    let mut query = db.prepare(&format!("
        SELECT a.*, r.trigger, r.steps, r.delivery, r.expires, r.approved,
            (SELECT COUNT(*) FROM occurrences WHERE automation = a.id) AS occurrences
        FROM automations a JOIN revisions r ON r.automation = a.id AND r.revision = a.revision WHERE {condition}"))?;
    let mut automations = query.query_map(values, |row| Ok(Automation {
        id: row.get("id")?,
        revision: row.get("revision")?,
        status: stored(row, "status")?,
        project: Project { id: row.get("project")?, path: row.get("project_path")? },
        origin: Origin { chat_id: row.get("chat")?, title: row.get("chat_title")? },
        trigger: stored(row, "trigger")?,
        steps: stored(row, "steps")?,
        delivery: stored(row, "delivery")?,
        expires_at: row.get("expires")?,
        next_due: row.get("next_due")?,
        approved_at: row.get("approved")?,
        updated_at: row.get("updated")?,
        occurrences: row.get("occurrences")?,
        latest: None,
    }))?.collect::<rusqlite::Result<Vec<_>>>()?;
    for automation in &mut automations {
        automation.latest = history(db, &automation.id, i64::MAX, 1)?.pop();
    }
    Ok(automations)
}

fn find(db: &Connection, id: &str) -> rusqlite::Result<Option<Automation>> {
    Ok(select(db, "a.id = ?", [id])?.pop())
}

fn list(db: &Connection) -> rusqlite::Result<Listed> {
    let mut automations = select(db, "a.status NOT IN ('finished', 'cancelled') ORDER BY a.next_due IS NULL, a.next_due, a.created", [])?;
    automations.extend(select(db, "a.status IN ('finished', 'cancelled') AND EXISTS (SELECT 1 FROM occurrences WHERE automation = a.id AND outcome = 'running') ORDER BY a.updated DESC", [])?);
    for automation in finished(db, (i64::MAX, String::new()), PAGE)? {
        if !automation.running() { automations.push(automation); }
    }
    Ok(Listed { paused: paused(db)?, automations })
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
    let mut attempts = db.prepare_cached("SELECT step, attempt, outcome, error FROM attempts WHERE occurrence = ? ORDER BY step, attempt")?;
    let mut deliveries = db.prepare_cached("SELECT outcome, error FROM deliveries WHERE occurrence = ? ORDER BY browser")?;
    query.query_map(params![automation, before, limit], |row| {
        let id: i64 = row.get("id")?;
        let steps: Vec<Step> = stored(row, "steps")?;
        Ok(Occurrence {
            id,
            revision: row.get("revision")?,
            cause: stored(row, "cause")?,
            due_at: row.get("due")?,
            started_at: row.get("started")?,
            finished_at: row.get("finished")?,
            outcome: stored(row, "outcome")?,
            unseen: row.get("unseen")?,
            steps: attempts.query_map([id], |row| Ok(Attempt {
                step: steps.get(row.get::<_, u32>("step")? as usize).cloned().ok_or(rusqlite::Error::QueryReturnedNoRows)?,
                attempt: row.get("attempt")?, outcome: stored(row, "outcome")?, error: row.get("error")?,
            }))?.collect::<rusqlite::Result<_>>()?,
            deliveries: deliveries.query_map([id], |row| Ok(Receipt { outcome: stored(row, "outcome")?, error: row.get("error")? }))?.collect::<rusqlite::Result<_>>()?,
        })
    })?.collect()
}

/// What needs the user's attention: each Automation with an occurrence no Device has shown.
fn unseen(db: &Connection) -> rusqlite::Result<Vec<Attention>> {
    let automations = select(db, "a.id IN (SELECT automation FROM occurrences WHERE unseen = 1) ORDER BY a.updated, a.id", [])?;
    Ok(automations.iter().filter_map(|automation| {
        let latest = automation.latest.as_ref()?;
        let why = match latest.outcome {
            Outcome::Missed => Some("Not sent: the Host was off or paused"),
            Outcome::Uncertain => Some("May not have reached every browser"),
            _ => None,
        };
        Some(automation.attention(latest.started_at, why))
    }).collect())
}

pub fn tool() -> Value {
    json!({
        "name": TOOL,
        "description": crate::templates::tools::PROJECT_AUTOMATION,
        "inputSchema": {
            "type": "object", "properties": {
                "action": { "type": "string", "enum": ["propose", "list"] },
                "message": { "type": "string", "minLength": 1, "maxLength": MESSAGE_CHARS, "description": "What the notification says, addressed to the user." },
                "at": { "type": "string", "description": "Wall-clock time such as 2026-03-09T09:00, or RFC 3339 with an offset." },
                "in_minutes": { "type": "integer", "minimum": 1, "description": "Minutes from now, instead of `at`." },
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
    time_zone: Option<String>,
    automation: Option<String>,
}

/// An Automation as its Agent sees it.
fn described(automation: &Automation) -> Value {
    let Trigger::Once { at, zone } = &automation.trigger;
    let local = |at: i64| Timestamp::from_millisecond(at).and_then(|at| at.in_tz(zone)).map_or_else(|_| at.to_string(), |at| at.to_string());
    json!({
        "automation": automation.id, "status": automation.status, "message": automation.message(), "at": local(*at),
        "last": automation.latest.as_ref().map(|latest| json!({ "cause": latest.cause, "outcome": latest.outcome, "at": local(latest.started_at) })),
    })
}

/// Answers a Chat's call for its own Project.
pub async fn call(state: &AppState, chat: Chat, mut arguments: Value) -> Value {
    let action = arguments.as_object_mut().and_then(|arguments| arguments.remove("action"));
    let Some(project) = state.projects.list().iter().find(|open| Some(open.id.as_str()) == chats::project(&chat)).map(|open| Project { id: open.id.clone(), path: open.path.clone() }) else {
        return tool_reply("This Chat's Project is not open.", true);
    };
    let answered = match action.as_ref().and_then(Value::as_str) {
        Some("list") => state.automations.read(move |db| {
            Ok(json!({ "automations": select(db, "a.project = ? ORDER BY a.updated DESC LIMIT ?", params![project.id, PAGE])?.iter().map(described).collect::<Vec<_>>() }))
        }).await,
        Some("propose") => match serde_json::from_value::<Proposal>(arguments) {
            Ok(proposal) => {
                let origin = Origin { chat_id: chat.id, title: chat.title.unwrap_or(chat.rig) };
                state.automations.propose(project, origin, proposal).await.map(|automation| described(&automation))
            }
            Err(error) => Err((StatusCode::BAD_REQUEST, format!("Invalid proposal: {error}"))),
        },
        _ => Err((StatusCode::BAD_REQUEST, "Provide an `action`: propose or list.".to_owned())),
    };
    match answered {
        Ok(value) => json!({ "content": [{ "type": "text", "text": value.to_string() }], "structuredContent": value, "isError": false }),
        Err((_, reason)) => tool_reply(reason, true),
    }
}

/// The card a proposal's result shows in its transcript.
pub fn item(result: &Value) -> Option<Item> {
    #[derive(Deserialize)]
    struct Proposed { automation: String, message: String }
    let Proposed { automation: id, message } = chats::structured(result)?;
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
