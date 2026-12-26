//! Memory consolidation: learning from what the user wrote since the last pass, on the Rig and within the turns they allowed.
//! Each pass is one turn of an Agent without tools, whose answer the Host checks before anything is learned.

use std::{collections::{HashMap, HashSet}, io, sync::Arc, time::Duration};

use axum::{Json, extract::{Path as Param, Query, State}, http::StatusCode};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Assistants, briefing::{self, DAY}, integrations::{Whose, keeper}, learning, memory::{self, Basis, Category, Evidence, Fact, Note, Origin, facts, named, refuse, refused, settled, squash}, new_id, recall, scope::{self, Source}};
use crate::{AppState, automations::{Automations, delivery::Conversations}, chats::{Item, Tokens, errand::{self, Closing, Ended, Errand}, sessions::SessionKey}, config::Rig, files::{self, Failure}, holder::Owner};

const HOUR: i64 = 60 * 60 * 1000;
/// How long a message waits, so that those around it share its turn.
const GATHERING: i64 = HOUR;
/// How long a pass that failed, or a message that can't be read yet, waits to be tried again.
const AGAIN: i64 = HOUR;
/// How often a message is looked for before it counts as never sent.
const MISSES: i64 = 24;
/// How many passes in a row may fail before the user has to look.
const FAILURES: i64 = 2;
const BATCH: usize = 100;
const BATCH_CHARS: usize = 24_000;
const MESSAGE_CHARS: usize = 4000;
const KNOWN_CHARS: usize = 8000;
const CHANGES: usize = 20;
const REASON_CHARS: usize = 500;
const THINKING: Duration = Duration::from_secs(10 * 60);
const TURNS: std::ops::RangeInclusive<i64> = 1..=50;
const PERIODS: [i64; 3] = [1, 7, 30];
const KEPT: i64 = 31 * DAY;

const PAUSED: &str = "All Automations are paused on this Host, which also stops new passes.";
const OVERTAKEN: &str = "You changed what it may do or read, so Stampede stopped this pass and learned nothing from it.";
const INTERRUPTED: &str = "Stampede stopped during this pass, so nothing was learned from it.";
const HELD: &str = "The last two passes failed, so Stampede stopped trying.";
const UNREADABLE: &str = "Its answer wasn't in the form Stampede asked for, so nothing was learned from it.";
const CHANGED: &str = "This changed since you saw it. Look at what it says now, then try again.";
const SETTLED: &str = "This suggestion no longer applies.";

pub(super) const TABLES: &str = "
    ALTER TABLE assistants ADD COLUMN consolidated INTEGER NOT NULL DEFAULT 0;
    CREATE TABLE consolidations (
        assistant TEXT PRIMARY KEY REFERENCES assistants(id), status TEXT NOT NULL, rig TEXT NOT NULL, turns INTEGER NOT NULL, days INTEGER NOT NULL,
        revision INTEGER NOT NULL DEFAULT 1, failures INTEGER NOT NULL DEFAULT 0, held TEXT
    );
    CREATE TABLE passes (
        id TEXT PRIMARY KEY, assistant TEXT NOT NULL REFERENCES assistants(id), rig TEXT NOT NULL, state TEXT NOT NULL, sent INTEGER NOT NULL DEFAULT 0,
        started INTEGER NOT NULL, finished INTEGER, messages INTEGER NOT NULL DEFAULT 0, input INTEGER, output INTEGER, problem TEXT
    );
    CREATE UNIQUE INDEX running_pass ON passes(assistant) WHERE state = 'running';
    CREATE TABLE pass_changes (
        pass TEXT NOT NULL REFERENCES passes(id) ON DELETE CASCADE, position INTEGER NOT NULL, kind TEXT NOT NULL, fact TEXT NOT NULL REFERENCES facts(id), revision INTEGER NOT NULL,
        PRIMARY KEY (pass, position)
    );
    CREATE TABLE noted (
        thread TEXT NOT NULL REFERENCES threads(id), epoch INTEGER NOT NULL, message TEXT NOT NULL, assistant TEXT NOT NULL REFERENCES assistants(id),
        at INTEGER NOT NULL, due INTEGER NOT NULL, misses INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (thread, epoch, message)
    );
    CREATE TABLE suggestions (
        fact TEXT PRIMARY KEY REFERENCES facts(id), assistant TEXT NOT NULL REFERENCES assistants(id), content TEXT NOT NULL, source TEXT NOT NULL REFERENCES sources(id),
        message TEXT NOT NULL, label TEXT NOT NULL, thread TEXT NOT NULL, epoch INTEGER, created INTEGER NOT NULL
    );";

/// The user's consent, as it stands.
struct Allowed {
    status: String,
    rig: String,
    turns: i64,
    days: i64,
    revision: i64,
    held: Option<String>,
}

fn allowed(db: &Connection, assistant: &str) -> rusqlite::Result<Option<Allowed>> {
    db.query_row("SELECT status, rig, turns, days, revision, held FROM consolidations WHERE assistant = ?", [assistant],
        |row| Ok(Allowed { status: row.get(0)?, rig: row.get(1)?, turns: row.get(2)?, days: row.get(3)?, revision: row.get(4)?, held: row.get(5)? })).optional()
}

pub(super) fn consent(db: &Connection, assistant: &str) -> rusqlite::Result<Option<i64>> {
    Ok(allowed(db, assistant)?.filter(|allowed| allowed.status != "off").map(|allowed| allowed.revision))
}

pub(super) fn suggested(db: &Connection, assistant: &str) -> rusqlite::Result<i64> {
    db.query_row("SELECT COUNT(*) FROM suggestions WHERE assistant = ?", [assistant], |row| row.get(0))
}

pub(super) fn rename_rig(db: &Transaction, original: &str, name: &str) -> rusqlite::Result<()> {
    db.execute("UPDATE assistants SET consolidated = consolidated + 1 WHERE id IN (SELECT assistant FROM consolidations WHERE rig = ?)", [original])?;
    db.execute("UPDATE consolidations SET rig = ? WHERE rig = ?", [name, original]).map(|_| ())
}

/// Tells Devices that there is something new to show.
fn touch(db: &Transaction, assistant: &str) -> rusqlite::Result<()> {
    db.execute("UPDATE assistants SET consolidated = consolidated + 1 WHERE id = ?", [assistant]).map(|_| ())
}

/// When each turn counted against the limit began, latest first. One under way counts before its prompt is sent, so no other can take its place.
fn spent(db: &Connection, assistant: &str, since: i64) -> rusqlite::Result<Vec<i64>> {
    db.prepare_cached("SELECT started FROM passes WHERE assistant = ? AND (sent = 1 OR state = 'running') AND started > ? ORDER BY started DESC")?.query_map(params![assistant, since], |row| row.get(0))?.collect()
}

/// Whether what a pass was started under still holds. One under way may finish while the user pauses the next.
fn stands(db: &Transaction, assistant: &str, claim: &Claim, starting: bool) -> rusqlite::Result<bool> {
    db.query_row("SELECT EXISTS (SELECT 1 FROM passes p JOIN assistants a ON a.id = p.assistant JOIN consolidations c ON c.assistant = a.id
        WHERE p.id = ?1 AND p.state = 'running' AND a.id = ?2 AND a.enabled = 1 AND a.scope_revision = ?3 AND c.revision = ?4 AND (c.status = 'on' OR c.status = 'paused' AND NOT ?5))",
        params![claim.pass, assistant, claim.scope, claim.consent, starting], |row| row.get(0))
}

/// What keeps the next pass from starting, or when it starts.
struct Outlook {
    allowed: Allowed,
    waiting: i64,
    used: usize,
    blocked: Option<String>,
    /// When the limit allows another turn, if it is used up.
    free: Option<i64>,
    next: Option<i64>,
}

fn outlook(state: &Automations, db: &Connection, assistant: &str) -> rusqlite::Result<Option<Outlook>> {
    let Some(allowed) = allowed(db, assistant)? else { return Ok(None) };
    let period = allowed.days * DAY;
    let spent = spent(db, assistant, state.now() - period)?;
    let free = spent.get(allowed.turns as usize - 1).map(|started| started + period);
    let blocked = allowed.held.clone().or_else(|| state.paused().then(|| PAUSED.to_owned())).or_else(|| state.conversations.assistants.consolidating_rig(&allowed.rig).err());
    let (waiting, due) = db.query_row("SELECT COUNT(*), MIN(due) FROM noted WHERE assistant = ?", [assistant], |row| Ok((row.get(0)?, row.get::<_, Option<i64>>(1)?)))?;
    let next = due.filter(|_| allowed.status == "on" && blocked.is_none()).map(|due| due.max(free.unwrap_or(due)));
    Ok(Some(Outlook { waiting, used: spent.len(), blocked, free, next, allowed }))
}

/// A message the user wrote, as its conversation holds it.
struct Message {
    /// What `noted` calls it.
    key: String,
    text: String,
    at: i64,
    evidence: Evidence,
}

impl Message {
    fn fresh(&self, db: &Transaction, assistant: &str) -> rusqlite::Result<()> {
        let queued: bool = db.query_row("SELECT EXISTS (SELECT 1 FROM noted n JOIN threads t ON t.id = n.thread
            WHERE t.removed IS NULL AND n.assistant = ? AND n.thread = ? AND n.epoch = ? AND n.message = ? AND n.at = ?)",
            params![assistant, self.evidence.thread, self.evidence.epoch, self.key, self.at], |row| row.get(0))?;
        if !queued { return refuse(OVERTAKEN); }
        memory::fresh(db, assistant, &self.evidence, false)
    }
}

/// What a pass was started under.
struct Claim {
    pass: String,
    rig: Rig,
    consent: i64,
    scope: i64,
}

/// What a pass was given, to compare with what is so once it answers.
struct Given {
    messages: Vec<Message>,
    facts: Vec<Seen>,
}

struct Seen {
    id: String,
    revision: i64,
    content: String,
}

enum Outcome {
    /// Nothing was asked, so it neither costs a turn nor leaves a trace.
    Unasked,
    Learned,
    Stopped,
    Failed(String),
}

/// A change an Agent answered with, none of which is trusted.
#[derive(Deserialize)]
struct Proposed {
    message: usize,
    quote: String,
    text: String,
    basis: Basis,
    #[serde(default)]
    category: Category,
    importance: Option<i64>,
    memory: Option<String>,
}

fn answered(text: &str) -> Option<Vec<Proposed>> {
    #[derive(Deserialize)]
    struct Answer { changes: Vec<Value> }
    let answer: Answer = serde_json::from_str(text.get(text.find('{')?..=text.rfind('}')?)?).ok()?;
    Some(answer.changes.into_iter().take(CHANGES).filter_map(|change| serde_json::from_value(change).ok()).collect())
}

/// Starts passes as they come due, waking for the next one or for a change to anything they depend on.
pub async fn follow(automations: Arc<Automations>) -> io::Result<()> {
    automations.conversations.assistants.recover(automations.now()).await?;
    tokio::spawn(async move {
        let assistants = Arc::clone(&automations.conversations.assistants);
        let (mut listed, mut paused, mut config) = (assistants.subscribe(), automations.subscribe(), assistants.config.clone());
        loop {
            listed.mark_unchanged();
            paused.mark_unchanged();
            config.mark_unchanged();
            let mut next = None;
            for assistant in assistants.list().iter().filter(|assistant| assistant.consent.is_some()) {
                let due = assistants.consolidate(&automations, &assistant.id).await.unwrap_or_else(|error| {
                    eprintln!("cannot consolidate memory: {error}");
                    Some(automations.now() + AGAIN)
                });
                next = next.into_iter().chain(due).min();
            }
            tokio::select! {
                () = automations.until(next) => {}
                changed = listed.changed() => if changed.is_err() { break },
                changed = paused.changed() => if changed.is_err() { break },
                changed = config.changed() => if changed.is_err() { break },
            }
        }
    });
    Ok(())
}

impl Assistants {
    /// Keeps note of a message the user sends in a Thread they let the Assistant learn from by itself. Its text stays in the conversation.
    pub fn note(self: &Arc<Self>, chat: &str, text: &str, at: i64) {
        let Some((assistant, thread)) = self.holding(chat) else { return };
        if assistant.consent.is_none() || thread.temporary || learning::words(text).is_empty() { return; }
        let (assistants, chat, message) = (Arc::clone(self), chat.to_owned(), named(&squash(text)));
        tokio::spawn(async move {
            let noted = assistants.write(move |db| {
                let noted = db.execute("INSERT OR IGNORE INTO noted(thread, epoch, message, assistant, at, due) SELECT t.id, t.epoch, ?, t.assistant, ?, ? FROM threads t JOIN consolidations c ON c.assistant = t.assistant
                    WHERE t.chat = ? AND t.temporary = 0 AND t.removed IS NULL AND c.status != 'off'", params![message, at, at + GATHERING, chat])?;
                if noted > 0 { touch(db, &assistant.id)?; }
                Ok(())
            }).await;
            if let Err(error) = noted { eprintln!("cannot note a message for memory consolidation: {error}"); }
        });
    }

    /// The Rig passes run on, if it can be kept to answering.
    fn consolidating_rig(&self, name: &str) -> Result<Rig, String> {
        let rig = self.rig(name).map_err(|error| error.to_string())?;
        errand::unconfined(&rig, "consolidate memory").map_or(Ok(rig), Err)
    }

    /// Settles the passes a stopped Host left. One that was sent stays spent, as its Agent may have answered.
    async fn recover(&self, now: i64) -> io::Result<()> {
        self.write(move |db| {
            let left = db.prepare("SELECT id, assistant, sent FROM passes WHERE state = 'running'")?.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?.collect::<rusqlite::Result<Vec<(String, String, bool)>>>()?;
            for (pass, assistant, sent) in left {
                if sent { fail(db, &assistant, &pass, "interrupted", INTERRUPTED, None, now)?; } else { db.execute("DELETE FROM passes WHERE id = ?", [pass])?; }
            }
            Ok(())
        }).await
    }

    /// Runs a pass if one is due, and says when to look again.
    async fn consolidate(self: &Arc<Self>, automations: &Arc<Automations>, id: &str) -> io::Result<Option<i64>> {
        let next = || outlook(automations, &self.db.lock().unwrap(), id).map(|outlook| outlook.and_then(|outlook| outlook.next)).map_err(io::Error::other);
        if next()?.is_none_or(|due| due > automations.now()) { return next(); }
        let Some(scope) = self.list().iter().find(|assistant| assistant.id == id).map(|assistant| assistant.scope_revision) else { return Ok(None) };
        let messages = self.gather(&automations.conversations, id, automations.now()).await?;
        if !messages.is_empty() && let Some(claim) = self.claim(automations, id, scope).await? {
            let (outcome, tokens) = self.pass(automations, id, &claim, messages).await.unwrap_or_else(|error| (Outcome::Failed(error.to_string()), None));
            self.conclude(id, &claim, outcome, tokens, automations.now()).await?;
        }
        next()
    }

    /// The messages that wait, oldest first, as far as they fit one pass. Those that can't be found are put off, and those the Assistant may no longer learn from are dropped.
    async fn gather(&self, host: &Conversations, assistant: &str, now: i64) -> io::Result<Vec<Message>> {
        struct Noted { thread: String, epoch: i64, key: String, at: i64, title: String, chat: Option<String>, sessions: Vec<SessionKey> }
        let id = assistant.to_owned();
        let noted = self.write(move |db| {
            db.execute(&format!("DELETE FROM noted WHERE assistant = ?1 AND EXISTS (SELECT 1 FROM evidence e JOIN excluded_roots x ON x.assistant = ?1 AND {} WHERE e.thread = noted.thread AND e.epoch = noted.epoch)",
                scope::within("e", "x.project", "x.path", "?2")), params![id, std::path::MAIN_SEPARATOR_STR])?;
            let mut sessions = db.prepare("SELECT agent, store, session_id FROM sessions WHERE thread = ? AND epoch = ? ORDER BY position DESC")?;
            let mut noted = db.prepare("SELECT n.thread, n.epoch, n.message, n.at, t.title, CASE WHEN t.epoch = n.epoch THEN t.chat END FROM noted n JOIN threads t ON t.id = n.thread WHERE n.assistant = ? ORDER BY n.due, n.rowid LIMIT ?")?;
            noted.query_map(params![id, BATCH as i64], |row| {
                let (thread, epoch): (String, i64) = (row.get(0)?, row.get(1)?);
                let sessions = sessions.query_map(params![thread, epoch], super::session)?.filter_map(Result::transpose).collect::<rusqlite::Result<_>>()?;
                Ok(Noted { sessions, thread, epoch, key: row.get(2)?, at: row.get(3)?, title: row.get(4)?, chat: row.get(5)? })
            })?.collect::<rusqlite::Result<Vec<_>>>()
        }).await?;
        let mut histories: HashMap<SessionKey, Vec<Item>> = HashMap::new();
        let (mut messages, mut missing, mut chars) = (Vec::new(), Vec::new(), 0);
        for Noted { thread, epoch, key, at, title, chat, sessions } in noted {
            let is = |text: &str| named(&squash(text)) == key;
            let mut found = chat.and_then(|chat| {
                let text = host.chats.said(&chat, 0, is)?;
                Some((text, host.chats.session_chat(&chat)?.session_key().map_or(Source::Chat(chat), Source::Session)))
            });
            for session in sessions {
                if found.is_some() { break; }
                if !histories.contains_key(&session) {
                    let items = host.sessions.history(&session).await.map(|(items, _)| items).unwrap_or_default();
                    histories.insert(session.clone(), items);
                }
                found = histories[&session].iter().find_map(|item| match item { Item::User { text, .. } if is(text) => Some(text.clone()), _ => None }).map(|text| (text, Source::Session(session)));
            }
            let Some((text, source)) = found else { missing.push((thread, epoch, key)); continue };
            let size = text.chars().count().min(MESSAGE_CHARS);
            if chars + size > BATCH_CHARS { break; }
            chars += size;
            messages.push(Message { evidence: Evidence { source, message: named(&text), label: title, thread, epoch: Some(epoch) }, key, text, at });
        }
        if !missing.is_empty() {
            self.write(move |db| {
                for (thread, epoch, key) in missing {
                    db.execute("UPDATE noted SET due = ?, misses = misses + 1 WHERE thread = ? AND epoch = ? AND message = ?", params![now + AGAIN, thread, epoch, key])?;
                }
                db.execute("DELETE FROM noted WHERE misses >= ?", [MISSES])
            }).await?;
        }
        messages.sort_by_key(|message| message.at);
        Ok(messages)
    }

    /// Takes a turn from what the user allows, unless something keeps the pass from starting after all.
    async fn claim(&self, automations: &Arc<Automations>, assistant: &str, scope: i64) -> io::Result<Option<Claim>> {
        let (id, automations) = (assistant.to_owned(), Arc::clone(automations));
        self.write(move |db| {
            let now = automations.now();
            let Some(Outlook { allowed, .. }) = outlook(&automations, db, &id)?.filter(|outlook| outlook.next.is_some_and(|due| due <= now)) else { return Ok(None) };
            let Ok(rig) = automations.conversations.assistants.consolidating_rig(&allowed.rig) else { return Ok(None) };
            db.execute("DELETE FROM passes WHERE assistant = ? AND started < ?", params![id, now - KEPT])?;
            let claim = Claim { pass: new_id(), rig, consent: allowed.revision, scope };
            db.execute("INSERT INTO passes(id, assistant, rig, state, started) VALUES (?, ?, ?, 'running', ?)", params![claim.pass, id, allowed.rig, now])?;
            touch(db, &id)?;
            Ok(Some(claim))
        }).await
    }

    async fn pass(self: &Arc<Self>, automations: &Arc<Automations>, id: &str, claim: &Claim, messages: Vec<Message>) -> io::Result<(Outcome, Option<Tokens>)> {
        let chats = &automations.conversations.chats;
        let errand = Errand { revision: claim.scope, project: None, alone: true };
        let directory = self.errand_directory(id, &errand)?;
        let chat = match chats.start_errand(Owner::Assistant(id.to_owned()), &directory, &claim.rig, &claim.pass, errand).await {
            Ok(chat) => Closing { chats: Arc::clone(chats), id: chat.id },
            Err(error) => return Ok((Outcome::Failed(format!("{} couldn't start: {error}", claim.rig.name)), None)),
        };
        let Some((prompt, given)) = self.ask(automations, id, claim, messages).await? else { return Ok((Outcome::Unasked, None)) };
        let ended = tokio::select! {
            biased;
            () = self.overtaken(id, claim) => return Ok((Outcome::Stopped, chats.session_chat(&chat.id).and_then(|chat| chat.tokens))),
            ended = tokio::time::timeout(THINKING, chats.answer_errand(&chat.id, &prompt)) => ended,
        };
        let tokens = chats.session_chat(&chat.id).and_then(|chat| chat.tokens);
        let outcome = match ended {
            Ok(Ended::Answered(text)) => match answered(&text) {
                Some(changes) => self.learned(id, claim, given, changes, tokens, automations.now()).await?,
                None => Outcome::Failed(UNREADABLE.to_owned()),
            },
            Ok(Ended::Failed(reason)) => Outcome::Failed(reason),
            Ok(Ended::Overstepped(wanted)) => Outcome::Failed(format!("Its Agent wanted to {wanted}, which you didn’t approve, so Stampede stopped it.")),
            Err(_) => Outcome::Failed("Its Agent was still working after 10 minutes, so Stampede stopped it.".to_owned()),
        };
        Ok((outcome, tokens))
    }

    /// Writes the only prompt of a pass from what holds right now, and counts its turn as spent.
    async fn ask(&self, automations: &Arc<Automations>, assistant: &str, claim: &Claim, messages: Vec<Message>) -> io::Result<Option<(String, Given)>> {
        let (id, automations) = (assistant.to_owned(), Arc::clone(automations));
        let claim = Claim { pass: claim.pass.clone(), rig: claim.rig.clone(), ..*claim };
        self.write(move |db| {
            if automations.paused() || !stands(db, &id, &claim, true)? { return Ok(None); }
            let mut kept = Vec::new();
            for message in messages {
                match message.fresh(db, &id) {
                    Ok(()) => kept.push(message),
                    Err(error) if refused(&error).is_some() => forgo(db, &message)?,
                    Err(error) => return Err(error),
                }
            }
            if kept.is_empty() { return Ok(None); }
            let usable: Vec<_> = facts(db, &id)?.into_iter().filter(|fact| !fact.withheld).collect();
            let prompt = prompt(&kept, &usable)?;
            db.execute("UPDATE passes SET sent = 1, messages = ? WHERE id = ?", params![kept.len() as i64, claim.pass])?;
            touch(db, &id)?;
            let facts = usable.into_iter().map(|fact| Seen { id: fact.id, revision: fact.revision, content: fact.content }).collect();
            Ok(Some((prompt, Given { messages: kept, facts })))
        }).await
    }

    /// Waits for the user to withdraw or change what a pass under way was started under.
    async fn overtaken(&self, assistant: &str, claim: &Claim) {
        let mut changed = self.subscribe();
        let holds = |listed: &Arc<Vec<super::Assistant>>| listed.iter().any(|other| other.id == assistant && other.scope_revision == claim.scope && other.consent == Some(claim.consent));
        if changed.wait_for(|listed| !holds(listed)).await.is_err() { std::future::pending().await }
    }

    /// Learns from an answer, moves past the messages it came from and settles the pass, all at once or not at all.
    async fn learned(self: &Arc<Self>, assistant: &str, claim: &Claim, given: Given, changes: Vec<Proposed>, tokens: Option<Tokens>, now: i64) -> io::Result<Outcome> {
        let claim = Claim { pass: claim.pass.clone(), rig: claim.rig.clone(), ..*claim };
        let settled = self.teach(assistant, move |db, assistant| {
            if !stands(db, assistant, &claim, false)? { return refuse(OVERTAKEN); }
            let mut position = 0;
            for change in changes {
                db.execute_batch("SAVEPOINT proposed")?;
                match merge(db, assistant, &given, change, now) {
                    Ok(None) => {}
                    Ok(Some((kind, fact, revision))) => {
                        position += 1;
                        db.execute("INSERT INTO pass_changes(pass, position, kind, fact, revision) VALUES (?, ?, ?, ?, ?)", params![claim.pass, position, kind, fact, revision])?;
                    }
                    Err(error) if refused(&error).is_some() => db.execute_batch("ROLLBACK TO proposed")?,
                    Err(error) => return Err(error),
                }
                db.execute_batch("RELEASE proposed")?;
            }
            for message in &given.messages { forgo(db, message)?; }
            finish(db, &claim.pass, "learned", None, tokens, now)?;
            db.execute("UPDATE consolidations SET failures = 0 WHERE assistant = ?", [assistant])?;
            touch(db, assistant)
        }).await?;
        Ok(if settled.is_ok() { Outcome::Learned } else { Outcome::Stopped })
    }

    async fn conclude(&self, assistant: &str, claim: &Claim, outcome: Outcome, tokens: Option<Tokens>, now: i64) -> io::Result<()> {
        let (id, pass) = (assistant.to_owned(), claim.pass.clone());
        self.write(move |db| match outcome {
            Outcome::Learned => Ok(()),
            Outcome::Unasked => {
                db.execute("DELETE FROM passes WHERE id = ?", [pass])?;
                touch(db, &id)
            }
            Outcome::Stopped => {
                finish(db, &pass, "stopped", Some(OVERTAKEN), tokens, now)?;
                touch(db, &id)
            }
            Outcome::Failed(reason) => fail(db, &id, &pass, "failed", &reason.chars().take(REASON_CHARS).collect::<String>(), tokens, now),
        }).await
    }
}

/// Drops a message from those that wait.
fn forgo(db: &Transaction, message: &Message) -> rusqlite::Result<()> {
    db.execute("DELETE FROM noted WHERE thread = ? AND epoch IS ? AND message = ?", params![message.evidence.thread, message.evidence.epoch, message.key]).map(|_| ())
}

fn finish(db: &Transaction, pass: &str, state: &str, problem: Option<&str>, tokens: Option<Tokens>, now: i64) -> rusqlite::Result<()> {
    db.execute("UPDATE passes SET state = ?, problem = ?, input = ?, output = ?, finished = ? WHERE id = ?",
        params![state, problem, tokens.map(|tokens| tokens.input as i64), tokens.map(|tokens| tokens.output as i64), now, pass]).map(|_| ())
}

/// Settles a pass that taught nothing. Its messages wait to be tried again, unless too many failed in a row.
fn fail(db: &Transaction, assistant: &str, pass: &str, state: &str, reason: &str, tokens: Option<Tokens>, now: i64) -> rusqlite::Result<()> {
    finish(db, pass, state, Some(reason), tokens, now)?;
    db.execute("UPDATE noted SET due = MAX(due, ?) WHERE assistant = ?", params![now + AGAIN, assistant])?;
    db.execute("UPDATE consolidations SET failures = failures + 1, held = CASE WHEN failures + 1 >= ? THEN ? ELSE held END WHERE assistant = ?",
        params![FAILURES, HELD, assistant])?;
    touch(db, assistant)
}

fn prompt(messages: &[Message], usable: &[Fact]) -> rusqlite::Result<String> {
    let said = messages.iter().map(|message| message.text.as_str()).collect::<Vec<_>>().join("\n");
    let listed: Vec<_> = usable.iter().collect();
    let related = recall::ranked(&listed, &said, &HashMap::new())?;
    let (mut met, mut left) = (HashSet::new(), KNOWN_CHARS);
    // What the messages are about comes first, as that is what they may repeat or correct.
    let memories: Vec<_> = related.into_iter().map(|(fact, _)| fact).chain(listed.iter().copied()).filter(|fact| met.insert(&fact.id)).take_while(|fact| {
        let size = fact.content.chars().count();
        let fits = size <= left;
        left = left.saturating_sub(size);
        fits
    }).map(|fact| json!({ "memory": fact.id, "text": fact.content, "guess": fact.origin == Origin::Inferred })).collect();
    let messages: Vec<_> = messages.iter().enumerate().map(|(index, message)| json!({
        "message": index + 1, "thread": message.evidence.label, "at": briefing::local(message.at), "text": message.text.chars().take(MESSAGE_CHARS).collect::<String>(),
    })).collect();
    Ok(json!({ "memories": memories, "messages": messages }).to_string())
}

/// Learns one proposed change if the user's own words bear it out and nothing they did meanwhile speaks against it. What would replace
/// something they settled is kept for them to decide.
fn merge(db: &Transaction, assistant: &str, given: &Given, change: Proposed, now: i64) -> rusqlite::Result<Option<(&'static str, String, i64)>> {
    let Some(message) = change.message.checked_sub(1).and_then(|index| given.messages.get(index)) else { return Ok(None) };
    let Ok(content) = memory::checked(&change.text) else { return Ok(None) };
    if !learning::wrote(&message.text, &change.quote) { return Ok(None); }
    message.fresh(db, assistant)?;
    let origin = if change.basis == Basis::Stated && learning::rests(&content, &message.text) { Origin::Stated } else { Origin::Inferred };

    let known = facts(db, assistant)?;
    let current = |seen: &Seen| known.iter().find(|fact| fact.id == seen.id);
    let alike = |seen: &&Seen| learning::rests(&content, &seen.content);
    if known.iter().any(|fact| fact.said(&content)) || given.facts.iter().filter(alike).any(|seen| current(seen).is_none()) { return Ok(None); }
    let target = match change.memory {
        Some(id) => Some(given.facts.iter().find(|seen| seen.id == id)),
        // It repeats what the user corrected meanwhile, so it bears on that memory whether it says so or not.
        None => given.facts.iter().filter(alike).find(|seen| current(seen).is_some_and(|fact| fact.revision != seen.revision)).map(Some),
    };
    let replaced = match target {
        None => None,
        Some(seen) => {
            let Some((seen, fact)) = seen.and_then(|seen| Some((seen, current(seen)?))) else { return Ok(None) };
            if fact.says(&content) { return Ok(None); }
            if fact.revision != seen.revision || fact.pinned || fact.origin > origin {
                let Evidence { source, message, label, thread, epoch } = &message.evidence;
                let source = scope::keep(db, source)?;
                db.execute("INSERT OR REPLACE INTO suggestions(fact, assistant, content, source, message, label, thread, epoch, created) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    params![fact.id, assistant, content, source, message, label, thread, epoch, now])?;
                return Ok(Some(("suggested", fact.id.clone(), fact.revision)));
            }
            Some((fact.id.clone(), fact.revision))
        }
    };
    let kind = if replaced.is_some() { "corrected" } else { "learned" };
    let note = Note { content, category: change.category, importance: change.importance.unwrap_or(2).clamp(1, 3), project: None, origin };
    let (fact, revision) = memory::learn(db, assistant, note, replaced, &message.evidence)?;
    Ok(revision.map(|revision| (kind, fact, revision)))
}

/// What the user sees of an Assistant's memory consolidation.
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    /// `off`, `on` or `paused`.
    status: String,
    /// Of the consent below, or 0 before there ever was any.
    revision: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    rig: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    turns: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    days: Option<i64>,
    used: usize,
    /// When the limit allows another turn, if it is used up.
    #[serde(skip_serializing_if = "Option::is_none")]
    free_at: Option<i64>,
    /// How many messages wait for a pass.
    waiting: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_at: Option<i64>,
    running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    blocked: Option<String>,
    held: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    last: Option<Last>,
    suggestions: Vec<Suggestion>,
}

#[derive(Serialize)]
struct Last {
    state: String,
    at: i64,
    rig: String,
    /// Whether it cost a turn.
    spent: bool,
    messages: i64,
    /// What its Agent said it used, if it did.
    #[serde(skip_serializing_if = "Option::is_none")]
    tokens: Option<Tokens>,
    #[serde(skip_serializing_if = "Option::is_none")]
    problem: Option<String>,
    changes: Vec<Changed>,
}

#[derive(Serialize)]
struct Changed {
    kind: String,
    memory: String,
    /// What it made the memory say, unless that was undone or forgotten since.
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<String>,
}

/// A change that would replace what the user settled.
#[derive(Serialize)]
struct Suggestion {
    memory: String,
    revision: i64,
    content: String,
    suggested: String,
    pinned: bool,
    source: String,
    label: String,
}

fn last(db: &Connection, assistant: &str) -> rusqlite::Result<Option<Last>> {
    let found = db.query_row("SELECT id, state, finished, rig, sent, messages, input, output, problem FROM passes WHERE assistant = ? AND state != 'running' ORDER BY finished DESC, rowid DESC LIMIT 1", [assistant], |row| {
        let tokens = row.get::<_, Option<i64>>(6)?.zip(row.get::<_, Option<i64>>(7)?).map(|(input, output)| Tokens { input: input as u64, output: output as u64 });
        Ok((row.get::<_, String>(0)?, Last { state: row.get(1)?, at: row.get(2)?, rig: row.get(3)?, spent: row.get(4)?, messages: row.get(5)?, tokens, problem: row.get(8)?, changes: Vec::new() }))
    }).optional()?;
    let Some((pass, last)) = found else { return Ok(None) };
    let mut changes = db.prepare("SELECT p.kind, p.fact, c.content FROM pass_changes p LEFT JOIN fact_contents c ON c.fact = p.fact AND c.revision = p.revision AND p.kind != 'suggested' WHERE p.pass = ? ORDER BY p.position")?;
    let changes = changes.query_map([pass], |row| Ok(Changed { kind: row.get(0)?, memory: row.get(1)?, content: row.get(2)? }))?.collect::<rusqlite::Result<_>>()?;
    Ok(Some(Last { changes, ..last }))
}

fn suggestions(db: &Connection, assistant: &str) -> rusqlite::Result<Vec<Suggestion>> {
    db.prepare("SELECT f.id, f.revision, c.content, s.content, f.pinned, s.source, s.label FROM suggestions s JOIN facts f ON f.id = s.fact JOIN fact_contents c ON c.fact = f.id AND c.superseded IS NULL WHERE s.assistant = ? ORDER BY s.created, s.rowid")?
        .query_map([assistant], |row| Ok(Suggestion { memory: row.get(0)?, revision: row.get(1)?, content: row.get(2)?, suggested: row.get(3)?, pinned: row.get(4)?, source: row.get(5)?, label: row.get(6)? }))?.collect()
}

pub async fn inspect(State(state): State<AppState>, Query(whose): Query<Whose>) -> Result<Json<View>, Failure> {
    let assistant = whose.find(&state)?;
    let db = state.assistants.db.lock().unwrap();
    let read = || -> rusqlite::Result<View> {
        let (last, suggestions) = (last(&db, &assistant)?, suggestions(&db, &assistant)?);
        let Some(Outlook { allowed, waiting, used, blocked, free, next }) = outlook(&state.automations, &db, &assistant)? else { return Ok(View { status: "off".to_owned(), ..View::default() }) };
        let running = db.query_row("SELECT EXISTS (SELECT 1 FROM passes WHERE assistant = ? AND state = 'running')", [&assistant], |row| row.get(0))?;
        Ok(View {
            blocked: blocked.filter(|_| allowed.status == "on"), held: allowed.held.is_some(), status: allowed.status, revision: allowed.revision, rig: Some(allowed.rig), turns: Some(allowed.turns), days: Some(allowed.days),
            used, free_at: free, waiting, next_at: next, running, last, suggestions,
        })
    };
    read().map(Json).map_err(|error| files::failure(io::Error::other(error)))
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
pub enum Choice {
    /// Consents to passes on `rig`, up to `turns` in any `days`, in place of the consent the user saw at `revision`.
    Allow { revision: i64, rig: String, turns: i64, days: i64 },
    Pause,
    Resume,
    /// Withdraws the consent, along with what waits for a pass. What was learned stays.
    Off,
}

pub async fn choose(State(state): State<AppState>, Query(whose): Query<Whose>, Json(choice): Json<Choice>) -> Result<StatusCode, Failure> {
    let assistant = whose.find(&state)?;
    let conflict = |reason: String| (StatusCode::CONFLICT, reason);
    if let Choice::Allow { rig, turns, days, .. } = &choice {
        if !TURNS.contains(turns) || !PERIODS.contains(days) { return Err((StatusCode::BAD_REQUEST, "Choose 1 to 50 turns in 1, 7 or 30 days.".to_owned())); }
        state.assistants.consolidating_rig(rig).map_err(conflict)?;
    }
    let chosen = state.assistants.write(move |db| {
        let chosen = match choice {
            Choice::Allow { revision, rig, turns, days } => db.execute("INSERT INTO consolidations(assistant, status, rig, turns, days) SELECT ?1, 'on', ?3, ?4, ?5 WHERE ?2 = (SELECT ifnull(MAX(revision), 0) FROM consolidations WHERE assistant = ?1)
                ON CONFLICT(assistant) DO UPDATE SET status = CASE status WHEN 'paused' THEN 'paused' ELSE 'on' END, rig = excluded.rig, turns = excluded.turns, days = excluded.days, revision = revision + 1, failures = 0, held = NULL",
                params![assistant, revision, rig, turns, days])?,
            Choice::Pause => db.execute("UPDATE consolidations SET status = 'paused' WHERE assistant = ? AND status != 'off'", [&assistant])?,
            Choice::Resume => db.execute("UPDATE consolidations SET status = 'on', failures = 0, held = NULL WHERE assistant = ? AND status != 'off'", [&assistant])?,
            Choice::Off => {
                db.execute("DELETE FROM noted WHERE assistant = ?", [&assistant])?;
                db.execute("UPDATE consolidations SET status = 'off', revision = revision + 1 WHERE assistant = ?", [&assistant])?
            }
        };
        touch(db, &assistant)?;
        Ok(chosen > 0)
    }).await.map_err(files::failure)?;
    if chosen { Ok(StatusCode::NO_CONTENT) } else { Err(conflict(CHANGED.to_owned())) }
}

/// The user's decision on a suggestion for a memory, as they saw both.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    revision: i64,
    suggested: String,
    accept: bool,
}

pub async fn decide(State(state): State<AppState>, Param(id): Param<String>, Json(decision): Json<Decision>) -> Result<StatusCode, Failure> {
    let assistant = keeper(&state, "facts", &id)?;
    settled(state.assistants.teach(&assistant, move |db, assistant| {
        let found = db.query_row("SELECT source, message, label, thread, epoch FROM suggestions WHERE fact = ? AND content = ?", [&id, &decision.suggested],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, String>(3)?, row.get::<_, Option<i64>>(4)?))).optional()?;
        let Some((source, message, label, thread, epoch)) = found else { return refuse(SETTLED) };
        if !decision.accept { return db.execute("DELETE FROM suggestions WHERE fact = ?", [&id]).map(|_| ()); }
        let revision = memory::correct(db, assistant, &id, decision.revision, &decision.suggested, Origin::Explicit, None)?;
        db.execute("INSERT INTO fact_evidence(fact, revision, source, message, label, created, thread, epoch) VALUES (?, ?, ?, ?, ?, ?, ?, ?)", params![id, revision, source, message, label, super::now(), thread, epoch]).map(|_| ())
    }).await)?;
    Ok(StatusCode::NO_CONTENT)
}
