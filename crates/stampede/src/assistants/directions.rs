//! Who directs a Linked Chat, and what its Assistant or an approved Automation asks of it next, one message a turn.

use std::{io, path::PathBuf, sync::Arc};

use axum::http::StatusCode;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use serde::{Deserialize, Serialize};
use tokio::sync::MutexGuard;

use super::{Assistant, Assistants, linked::{LIMIT, Linked, State}, new_id, now, scope::{self, Scope}};
use crate::{automations::delivery::Conversations, chats::{Chat, errand::Errand, project}, files::{self, Failure}, holder::Owner, templates};

/// How many follow-ups may wait for one Linked Chat.
const PENDING: i64 = 5;
const TAKEN: &str = "The user directs this Linked Chat now, so it takes nothing from its Assistant until they hand it back.";
const CLOSED: &str = "That Linked Chat is closed. Use `resume` to ask the user to reopen it with your message.";
const ENDED: &str = "Its Session can’t resume, so it takes no more messages.";
const ASLEEP: &str = "Its Agent isn’t running, and you didn’t let this Automation start it.";
const FULL: &str = "Too many messages already wait for this Linked Chat.";
const UNCERTAIN: &str = "Stampede restarted while sending this and won’t send it twice. Check whether it arrived.";
const GONE: &str = "This message no longer waits.";

pub(super) const TABLES: &str = "
    ALTER TABLE linked_chats ADD COLUMN authority INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE linked_chats ADD COLUMN unfinished TEXT;
    CREATE TABLE directions (
        id TEXT PRIMARY KEY, linked TEXT NOT NULL REFERENCES linked_chats(id), sender TEXT NOT NULL, thread TEXT REFERENCES threads(id),
        automation TEXT, revision INTEGER, reopens INTEGER NOT NULL, text TEXT NOT NULL, authority INTEGER NOT NULL,
        state TEXT NOT NULL, problem TEXT, created INTEGER NOT NULL
    );
    CREATE INDEX linked_directions ON directions(linked);";

/// Who may send a Linked Chat its next instruction.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Assistant,
    User,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Progress {
    /// It would reopen a closed Chat, which only the user can allow.
    Asking,
    Queued,
    /// It may have reached its Agent, so it is never sent again.
    Uncertain,
}

/// The approved Automation that sends a message.
#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub automation: String,
    pub revision: i64,
}

/// A message for a Linked Chat that hasn't certainly reached it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Directed {
    pub id: String,
    /// The Assistant and its Thread or Automation.
    pub from: String,
    pub text: String,
    pub state: Progress,
    /// What holds it up besides the turn it waits for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    pub created: i64,
    #[serde(skip)]
    rule: Option<Rule>,
    /// Whether it may start an Agent that isn't running.
    #[serde(skip)]
    reopens: bool,
}

/// What a message still waits for, oldest first, and why the latest never got through.
pub(super) fn of(db: &Connection, linked: &str) -> rusqlite::Result<(Vec<Directed>, Option<String>)> {
    let mut waiting = db.prepare_cached("SELECT id, sender, text, state, problem, created, automation, revision, reopens FROM directions WHERE linked = ? AND state IN ('asking', 'queued', 'sending', 'uncertain') ORDER BY rowid")?;
    let waiting = waiting.query_map([linked], |row: &Row| Ok(Directed {
        id: row.get(0)?, from: row.get(1)?, text: row.get(2)?, problem: row.get(4)?, created: row.get(5)?, reopens: row.get(8)?,
        state: match row.get::<_, String>(3)?.as_str() { "asking" => Progress::Asking, "uncertain" => Progress::Uncertain, _ => Progress::Queued },
        rule: row.get::<_, Option<String>>(6)?.zip(row.get(7)?).map(|(automation, revision)| Rule { automation, revision }),
    }))?.collect::<rusqlite::Result<_>>()?;
    let latest = db.prepare_cached("SELECT state, problem FROM directions WHERE linked = ? ORDER BY rowid DESC LIMIT 1")?
        .query_row([linked], |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))).optional()?;
    Ok((waiting, latest.filter(|(state, _)| state == "withdrawn").and_then(|(_, problem)| problem)))
}

/// Drops the waiting messages that `among` selects by `id`.
pub(super) fn withdraw(db: &Transaction, among: &str, id: &str, why: &str) -> rusqlite::Result<()> {
    db.execute(&format!("UPDATE directions SET state = 'withdrawn', problem = ?2 WHERE state IN ('asking', 'queued') AND {among}"), [id, why]).map(|_| ())
}

/// Hands a Linked Chat over, ending every message accepted under whoever directed it before.
fn transfer(db: &Transaction, linked: &str, to: Direction) -> rusqlite::Result<bool> {
    let (from, to, why) = match to {
        Direction::User => ("assistant", "user", "the user took over"),
        Direction::Assistant => ("user", "assistant", "the user handed the Chat back"),
    };
    // A Chat taken over before its opening message goes without it.
    let changed = db.execute("UPDATE linked_chats SET direction = ?, authority = authority + 1, state = CASE state WHEN 'starting' THEN 'started' ELSE state END WHERE id = ? AND direction = ? AND state IN ('starting', 'opening', 'started')", params![to, linked, from])? > 0;
    if changed { withdraw(db, "linked = ?1", linked, why)?; }
    Ok(changed)
}

impl Assistants {
    /// Lets the user direct a Chat, ahead of anything its Assistant has waiting for it. Whoever holds the answer sends before letting go of it.
    pub async fn instruct(&self, chat: &str) -> Option<MutexGuard<'_, ()>> {
        self.linked_to(chat)?;
        let directing = self.directing.lock().await;
        if let Some(linked) = self.linked_to(chat).filter(|linked| linked.direction == Direction::Assistant)
            && let Err(error) = self.write(move |db| transfer(db, &linked.id, Direction::User)).await {
            eprintln!("cannot record a Takeover: {error}");
        }
        Some(directing)
    }

    /// Drops what waits for a Chat the user is about to stop, without taking it over.
    pub async fn halt(&self, chat: &str) -> Option<MutexGuard<'_, ()>> {
        self.linked_to(chat)?;
        let directing = self.directing.lock().await;
        if let Some(linked) = self.linked_to(chat).filter(|linked| !linked.directions.is_empty())
            && let Err(error) = self.write(move |db| withdraw(db, "linked = ?1", &linked.id, "the user stopped the Chat")).await {
            eprintln!("cannot withdraw what waits for a Linked Chat: {error}");
        }
        Some(directing)
    }

    /// Whether an Assistant has a message waiting for a Chat.
    pub fn awaited(&self, chat: &str) -> bool {
        self.linked_to(chat).is_some_and(|linked| linked.directions.iter().any(|direction| direction.state == Progress::Queued))
    }

    fn linked_to(&self, chat: &str) -> Option<Linked> {
        let chat = self.chats.session_chat(chat)?;
        self.list().iter().flat_map(|assistant| &assistant.threads).flat_map(|thread| &thread.linked).find(|linked| linked.holds(&chat)).cloned()
    }

    pub(super) async fn hand(&self, id: &str, to: Direction) -> Result<(), Failure> {
        let _directing = self.directing.lock().await;
        let (linked, wanted) = (id.to_owned(), to);
        if self.write(move |db| transfer(db, &linked, to)).await.map_err(files::failure)? { return Ok(()); }
        if self.linked(id).is_some_and(|(_, linked)| linked.direction == wanted) { return Ok(()); }
        Err((StatusCode::CONFLICT, "This Linked Chat hasn’t started, so there is nothing to direct.".to_owned()))
    }

    /// Takes a Thread's message for a Linked Chat: to wait for its turn, or, for a closed one, for the user to reopen it.
    pub(super) async fn follow_up(self: &Arc<Self>, scope: &Scope, linked: &Linked, text: String, resume: bool) -> Result<(), String> {
        let (thread, revision) = scope.asker().ok_or(scope::UNHELD)?;
        if linked.state != State::Started { return Err("That Linked Chat hasn't started.".to_owned()); }
        if linked.direction == Direction::User { return Err(TAKEN.to_owned()); }
        let open = self.current(linked);
        if open.is_none() && !resume { return Err(CLOSED.to_owned()); }
        if open.is_some_and(|chat| chat.ended.is_some() || chat.gone) { return Err(ENDED.to_owned()); }
        let state = if self.current(linked).is_some() { "queued" } else {
            self.resumable(linked).await?;
            "asking"
        };
        let (assistant, asking) = self.thread(thread).ok_or(scope::UNHELD)?;
        let from = format!("{} · {}", sender(&assistant), asking.title);
        let (thread, id, authority) = (thread.to_owned(), linked.id.clone(), linked.authority);
        self.write(move |db| {
            if !scope::unchanged(db, &thread, revision)? { return Ok(Err(super::home::CHANGED)); }
            accept(db, &id, authority, &from, Some(&thread), None, true, &text, state)
        }).await.map_err(|error| error.to_string())??;
        self.admit().await.map_err(|error| error.to_string())
    }

    /// Takes an approved Automation's message, first reopening the Chat if that was approved too.
    pub async fn schedule(self: &Arc<Self>, id: &str, rule: Rule, text: &str, reopen: bool) -> Result<String, String> {
        let (assistant, linked) = self.linked(id).ok_or("That Linked Chat is no longer recorded.")?;
        self.reachable(&linked, reopen).await?;
        if self.current(&linked).is_none() { self.reopen(&assistant, &linked).await?; }
        let (from, linked, text, authority) = (format!("{} · Automation", sender(&assistant)), id.to_owned(), text.to_owned(), linked.authority);
        self.write(move |db| accept(db, &linked, authority, &from, None, Some(&rule), reopen, &text, "queued")).await.map_err(|error| error.to_string())??;
        self.admit().await.map_err(|error| error.to_string())?;
        let waits = self.linked(id).is_some_and(|(_, linked)| linked.directions.iter().any(|direction| direction.state == Progress::Queued));
        Ok(if waits { "Waits for the Linked Chat’s turn.".to_owned() } else { String::new() })
    }

    /// Whether an Automation may address a Linked Chat as it stands.
    pub async fn reachable(&self, linked: &Linked, reopen: bool) -> Result<(), String> {
        if linked.state != State::Started { return Err("That Linked Chat hasn’t started.".to_owned()); }
        if linked.direction == Direction::User { return Err("You took over that Linked Chat. Hand it back to let its Assistant send it messages.".to_owned()); }
        match self.current(linked) {
            Some(chat) if chat.ended.is_some() || chat.gone => Err(ENDED.to_owned()),
            Some(chat) if chat.dormant && !reopen => Err(ASLEEP.to_owned()),
            Some(_) => Ok(()),
            None if !reopen => Err("That Linked Chat is closed, and you didn’t let this Automation reopen it.".to_owned()),
            None => self.resumable(linked).await.map(|_| ()),
        }
    }

    /// The open Project a closed Linked Chat's last Session belongs to, if that can resume.
    async fn resumable(&self, linked: &Linked) -> Result<String, String> {
        let key = linked.sessions.last().ok_or("It closed before its Agent kept a Session, so it can’t be reopened.")?;
        let session = self.sessions.listed(key).await.map_err(|error| error.to_string())?.ok_or("Its Session is no longer on this Host.")?;
        if session.has_ended() { return Err(ENDED.to_owned()); }
        session.project_id().map(str::to_owned).ok_or_else(|| "Its Project is no longer known.".to_owned())
    }

    async fn reopen(self: &Arc<Self>, assistant: &Assistant, linked: &Linked) -> Result<Chat, String> {
        let project = self.resumable(linked).await?;
        let scope = self.whole(assistant).await?;
        let place = scope.projects.iter().find(|known| known.id == project).map(|known| PathBuf::from(&known.path)).filter(|path| !scope.bars(path));
        let place = place.ok_or_else(|| outside(assistant, linked.checkout.as_deref().unwrap_or(&linked.path)))?;
        self.sessions.projects.open(&place.to_string_lossy()).map(|_| ())?;
        let key = linked.sessions.last().cloned().ok_or(ENDED)?;
        let chat = self.sessions.open(key, Owner::Project(project), None, Arc::clone(&self.chats)).await.map_err(|error| error.to_string())?;
        if chat.ended.is_some() || chat.gone { return Err(ENDED.to_owned()); }
        self.trace_chat(&chat).await.map_err(|error| error.to_string())?;
        Ok(chat)
    }

    /// Reopens a Linked Chat for the one message the user allowed.
    pub(super) async fn allow(self: &Arc<Self>, id: &str, direction: &str) -> Result<(), Failure> {
        let gone = || (StatusCode::CONFLICT, GONE.to_owned());
        let (assistant, linked) = self.linked(id).filter(|(_, linked)| linked.directions.iter().any(|waiting| waiting.id == direction && waiting.state == Progress::Asking)).ok_or_else(gone)?;
        if self.current(&linked).is_none() { self.reopen(&assistant, &linked).await.map_err(|reason| (StatusCode::CONFLICT, reason))?; }
        let (id, authority) = (direction.to_owned(), linked.authority);
        let allowed = self.write(move |db| Ok(db.execute("UPDATE directions SET state = 'queued', created = ? WHERE id = ? AND state = 'asking' AND authority = ? AND EXISTS (SELECT 1 FROM linked_chats l WHERE l.id = linked AND l.direction = 'assistant' AND l.authority = directions.authority)", params![now(), id, authority])? > 0)).await;
        if !allowed.map_err(files::failure)? { return Err(gone()); }
        self.admit().await.map_err(files::failure)
    }

    /// Drops a waiting message, or the notice of one that may have arrived.
    pub(super) async fn drop_direction(&self, id: &str, direction: &str) -> Result<(), Failure> {
        let _directing = self.directing.lock().await;
        let (linked, direction) = (id.to_owned(), direction.to_owned());
        let discarded = self.write(move |db| Ok(db.execute("UPDATE directions SET state = 'withdrawn', problem = 'the user discarded it' WHERE id = ? AND linked = ? AND state IN ('asking', 'queued', 'uncertain')", params![direction, linked])? > 0)).await;
        if discarded.map_err(files::failure)? { Ok(()) } else { Err((StatusCode::CONFLICT, GONE.to_owned())) }
    }

    pub(super) async fn whole(self: &Arc<Self>, assistant: &Assistant) -> Result<Scope, String> {
        let host = Conversations { chats: Arc::clone(&self.chats), assistants: Arc::clone(self), sessions: Arc::clone(&self.sessions) };
        Scope::errand(&host, &assistant.id, &Errand { revision: assistant.scope_revision, project: None, alone: false }).await
    }

    /// Settles what a restart caught between claiming a message and knowing that it left.
    pub(super) async fn recover_directions(&self) -> io::Result<()> {
        self.write(|db| db.execute("UPDATE directions SET state = 'uncertain', problem = ? WHERE state = 'sending'", [UNCERTAIN]).map(|_| ())).await
    }

    /// Sends each Linked Chat that is free the next message waiting for it, and records what holds up the others.
    pub(super) async fn direct(self: &Arc<Self>, assistant: &Assistant) -> io::Result<()> {
        let all = || assistant.threads.iter().flat_map(|thread| &thread.linked);
        let waiting: Vec<_> = all().filter_map(|linked| Some((linked, linked.directions.iter().find(|waiting| waiting.state == Progress::Queued)?))).collect();
        if waiting.is_empty() { return Ok(()); }
        let mut busy = all().filter(|linked| self.occupies(linked)).count();
        for (linked, next) in waiting {
            let id = linked.id.clone();
            if let Some(rule) = &next.rule {
                // Automations load last, and only they know whether this one still stands.
                let Some(stands) = self.rules.get() else { continue };
                if !stands(rule) {
                    let direction = next.id.clone();
                    self.write(move |db| withdraw(db, "id = ?1", &direction, "its Automation was changed, paused or cancelled")).await?;
                    continue;
                }
            }
            let Some(chat) = self.current(linked) else {
                self.write(move |db| withdraw(db, "linked = ?1 AND state = 'queued'", &id, "the Chat closed")).await?;
                continue;
            };
            let free = self.chats.takes_turn(&chat.id);
            if !free && !chat.dormant && chat.location_error.is_none() { continue; }
            let held = self.hindrance(assistant, linked, &chat, next).await;
            if held != next.problem {
                let (direction, problem) = (next.id.clone(), held.clone());
                self.write(move |db| db.execute("UPDATE directions SET problem = ? WHERE id = ? AND state = 'queued'", params![problem, direction]).map(|_| ())).await?;
            }
            if held.is_some() || busy >= LIMIT && !self.occupies(linked) { continue; }
            if !self.occupies(linked) { busy += 1; }
            if free { self.send(assistant, linked, &chat, next).await?; } else { self.rouse(chat.id, next.id.clone()); }
        }
        Ok(())
    }

    /// What keeps a free Chat from getting a message until the user acts.
    async fn hindrance(self: &Arc<Self>, assistant: &Assistant, linked: &Linked, chat: &Chat, next: &Directed) -> Option<String> {
        if chat.ended.is_some() || chat.gone { return Some(ENDED.to_owned()); }
        if let Some(error) = &chat.location_error { return Some(error.clone()); }
        if chat.dormant && !next.reopens { return Some(ASLEEP.to_owned()); }
        if !chat.dormant && !linked.directions.iter().any(|direction| direction.state == Progress::Queued && direction.created > chat.status_since as i64)
            && let Some(cut) = self.chats.cut_short(&chat.id) {
            return Some(format!("Waits, as the last turn didn’t finish. {cut}"));
        }
        match self.whole(assistant).await {
            Ok(scope) => (!reaches(&scope, chat)).then(|| outside(assistant, &chat.cwd.to_string_lossy())),
            Err(reason) => Some(reason),
        }
    }

    /// Claims a message, unless who may direct the Chat or what its Assistant may read changed, and sends it before anyone else can.
    async fn send(&self, assistant: &Assistant, linked: &Linked, chat: &Chat, next: &Directed) -> io::Result<()> {
        let _directing = self.directing.lock().await;
        let (id, owner, revision, authority) = (next.id.clone(), assistant.id.clone(), assistant.scope_revision, linked.authority);
        let claimed = self.write(move |db| Ok(db.execute("
            UPDATE directions SET state = 'sending' WHERE id = ?1 AND state = 'queued' AND authority = ?2
                AND EXISTS (SELECT 1 FROM linked_chats l WHERE l.id = linked AND l.direction = 'assistant' AND l.authority = directions.authority)
                AND EXISTS (SELECT 1 FROM assistants a WHERE a.id = ?3 AND a.enabled = 1 AND a.scope_revision = ?4)", params![id, authority, owner, revision])? > 0)).await?;
        if !claimed { return Ok(()); }
        let state = if self.chats.send_turn(chat, &templates::directed(&next.from, &next.text)) { "sent" } else { "queued" };
        let id = next.id.clone();
        self.write(move |db| db.execute("UPDATE directions SET state = ? WHERE id = ? AND state = 'sending'", params![state, id]).map(|_| ())).await
    }

    /// Starts a reopened Chat's Agent, then sends it what waits, or withdraws that if it can't start.
    fn rouse(self: &Arc<Self>, chat: String, direction: String) {
        if self.chats.running(&chat) { return; }
        let assistants = Arc::clone(self);
        tokio::spawn(async move {
            if let Err(error) = assistants.chats.rouse(&chat).await {
                let failed = assistants.write(move |db| withdraw(db, "id = ?1", &direction, &format!("its Agent couldn't start: {error}"))).await;
                if let Err(error) = failed { eprintln!("cannot withdraw what waits for a Linked Chat: {error}"); }
            }
            assistants.admit_or_log().await;
        });
    }
}

/// Records a message under the authority it was asked with, or says why its sender may no longer direct the Chat.
#[expect(clippy::too_many_arguments, reason = "each is one column")]
fn accept(db: &Transaction, linked: &str, authority: i64, from: &str, thread: Option<&str>, rule: Option<&Rule>, reopens: bool, text: &str, state: &str) -> rusqlite::Result<Result<(), &'static str>> {
    let stands: bool = db.query_row("SELECT direction = 'assistant' AND authority = ? AND state = 'started' FROM linked_chats WHERE id = ?", params![authority, linked], |row| row.get(0))?;
    if !stands { return Ok(Err(TAKEN)); }
    let waiting: i64 = db.query_row("SELECT COUNT(*) FROM directions WHERE linked = ? AND state IN ('asking', 'queued')", [linked], |row| row.get(0))?;
    if waiting >= PENDING { return Ok(Err(FULL)); }
    let repeats: bool = db.query_row("SELECT EXISTS (SELECT 1 FROM directions WHERE linked = ? AND automation = ? AND state = 'queued')", params![linked, rule.map(|rule| &rule.automation)], |row| row.get(0))?;
    if repeats { return Ok(Err("Its last message still waits for this Linked Chat.")); }
    db.execute("INSERT INTO directions(id, linked, sender, thread, automation, revision, reopens, text, authority, state, created) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        params![new_id(), linked, from, thread, rule.map(|rule| &rule.automation), rule.map(|rule| rule.revision), reopens, text, authority, state, now()])?;
    Ok(Ok(()))
}

/// What the user knows an Assistant by.
fn sender(assistant: &Assistant) -> String {
    assistant.project.as_ref().map_or("Home".to_owned(), |path| format!("{} assistant", super::briefing::name(path)))
}

/// Whether a Chat works where the scope lets its Assistant act, whatever Project it started in.
pub(super) fn reaches(scope: &Scope, chat: &Chat) -> bool {
    project(chat).is_some_and(|id| scope.projects.iter().any(|known| known.id == id)) && !scope.bars(&chat.cwd)
}

fn outside(assistant: &Assistant, place: &str) -> String {
    format!("It works in {place} now, where {} may not direct it.", assistant.called())
}
