//! Removing a Thread and turning an Assistant off: what ends, what stays, and the one step that decides it.

use std::{collections::BTreeMap, io, sync::Arc};

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Serialize;
use tokio::sync::MutexGuard;

use super::{Assistant, Assistants, Thread, briefing, commit, directions::withdraw, linked::State, now, target};
use crate::chats::sessions::{Proof, SessionKey};

/// A removed Thread keeps its row, so that what it started and the memories heard in it can still name it.
pub(super) const TABLES: &str = "ALTER TABLE threads ADD COLUMN removed INTEGER;";

#[derive(Clone, Debug)]
pub enum Retiring {
    /// Removes a Thread for good.
    Thread(String),
    /// Turns an Assistant off until the user turns it on again.
    Assistant(String),
}

/// What is leaving, as Devices were last told of it.
pub struct Leaving {
    pub assistant: Assistant,
    pub threads: Vec<Thread>,
}

/// The Thread a conversation belongs to, whether or not that and its Assistant are still there.
pub struct Keeper {
    pub thread: String,
    title: String,
    removed: bool,
    pub assistant: String,
    project: Option<String>,
    enabled: bool,
}

impl Keeper {
    fn parted(self) -> Option<String> {
        if self.removed { return Some(format!("You removed the Thread “{}”.", self.title)); }
        (!self.enabled).then(|| off(self.project.as_deref()))
    }
}

fn off(project: Option<&str>) -> String {
    project.map_or("Home is turned off.".to_owned(), |path| format!("The {} assistant is turned off.", briefing::name(path)))
}

/// Finds whose a Thread, its Chat or Session, or one of its Linked Chats is.
pub fn keeper(db: &Connection, id: &str, session: Option<&SessionKey>) -> rusqlite::Result<Option<Keeper>> {
    db.prepare_cached("
        SELECT t.id, t.title, t.removed IS NOT NULL, a.id, a.project, a.enabled FROM threads t JOIN assistants a ON a.id = t.assistant
        WHERE t.id = ?1 OR t.chat = ?1 OR t.id = (SELECT thread FROM linked_chats WHERE id = ?1)
            OR t.id = (SELECT thread FROM sessions WHERE agent = ?2 AND store = ?3 AND session_id = ?4)")?
        .query_row(params![id, session.map(|key| key.agent.name()), session.map(|key| &key.store), session.map(|key| &key.session_id)],
            |row| Ok(Keeper { thread: row.get(0)?, title: row.get(1)?, removed: row.get(2)?, assistant: row.get(3)?, project: row.get(4)?, enabled: row.get(5)? })).optional()
}

/// An Assistant the user turned off.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Disabled {
    pub id: String,
    #[serde(skip)]
    pub scope: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

#[derive(Serialize)]
struct Closing {
    title: String,
    working: bool,
    queued: usize,
}

#[derive(Serialize)]
struct Kept {
    id: String,
    title: String,
    path: String,
    /// It hasn't started, and never will.
    cancelled: bool,
    open: bool,
}

#[derive(Serialize)]
struct Dropped {
    text: String,
    to: String,
}

/// What the user decides on before a Thread or an Assistant leaves, apart from Automations.
#[derive(Serialize)]
pub struct Losses {
    name: String,
    /// The open Chats of its Threads.
    chats: Vec<Closing>,
    linked: Vec<Kept>,
    /// The messages that wait for a Linked Chat.
    directions: Vec<Dropped>,
    /// How many summaries were asked for and haven't been written.
    summaries: usize,
    /// How many memories stay that were heard there.
    facts: i64,
    /// Whether it consolidates its memories by itself.
    consolidates: bool,
}

impl Assistants {
    /// Why a conversation is no longer an Assistant's to use, if the user removed its Thread or turned that Assistant off.
    pub fn parted(&self, id: &str, session: Option<&SessionKey>) -> Option<String> {
        self.consult(|db| keeper(db, id, session)).unwrap_or_else(|error| { eprintln!("cannot read Threads: {error}"); None })?.parted()
    }

    /// Why a Thread can't be found.
    pub fn missing(&self, thread: &str) -> String {
        self.parted(thread, None).unwrap_or_else(|| "That Thread no longer exists.".to_owned())
    }

    /// Why an Assistant may do nothing, if the user turned it off.
    pub fn off(&self, assistant: &str) -> Option<String> {
        self.disabled().iter().find(|disabled| disabled.id == assistant).map(|disabled| off(disabled.project.as_deref()))
    }

    pub fn disabled(&self) -> Vec<Disabled> {
        self.consult(|db| db.prepare_cached("SELECT id, scope, project FROM assistants WHERE enabled = 0 ORDER BY created")?.query_map([], |row| Ok(Disabled { id: row.get(0)?, scope: row.get(1)?, project: row.get(2)? }))?.collect::<rusqlite::Result<Vec<_>>>())
            .unwrap_or_else(|error| { eprintln!("cannot read Assistants: {error}"); Vec::new() })
    }

    pub fn consult<T>(&self, query: impl FnOnce(&Connection) -> T) -> T {
        query(&self.db.lock().unwrap())
    }

    /// Commits `change` within the caller's own transaction, as `write` does. It must not consult this again.
    pub fn commit<T, E: From<rusqlite::Error>>(&self, change: impl FnOnce(&Transaction) -> Result<T, E>) -> Result<T, E> {
        commit(&self.db, &self.changed, self.host(), change)
    }

    pub fn leaving(&self, retiring: &Retiring) -> Result<Leaving, &'static str> {
        match retiring {
            Retiring::Thread(id) => {
                let (assistant, thread) = self.thread(id).ok_or("That Thread is already gone.")?;
                if thread.default { return Err("An Assistant always keeps its first Thread. You can turn the Assistant off instead."); }
                Ok(Leaving { assistant, threads: vec![thread] })
            }
            Retiring::Assistant(id) => {
                let assistant = self.list().iter().find(|assistant| assistant.id == *id).cloned().ok_or("That Assistant is already turned off.")?;
                Ok(Leaving { threads: assistant.threads.clone(), assistant })
            }
        }
    }

    pub fn losses(&self, db: &Connection, retiring: &Retiring, Leaving { assistant, threads }: &Leaving) -> rusqlite::Result<Losses> {
        let whole = matches!(retiring, Retiring::Assistant(_));
        let chats = threads.iter().filter_map(|thread| {
            let chat = self.chats.session_chat(thread.chat_id.as_ref()?).filter(|chat| !chat.closing)?;
            Some(Closing { title: thread.title.clone(), working: self.chats.engaged(&chat.id), queued: chat.queued.len() })
        }).collect();
        let linked = threads.iter().flat_map(|thread| &thread.linked).filter(|linked| !matches!(linked.state, State::Failed | State::Cancelled | State::Withdrawn))
            .map(|linked| Kept { id: linked.id.clone(), title: linked.title.clone(), path: linked.path.clone(), cancelled: matches!(linked.state, State::Queued | State::Starting), open: self.current(linked).is_some() }).collect();
        let mut waiting = db.prepare_cached("SELECT d.id, d.text, l.title FROM directions d JOIN linked_chats l ON l.id = d.linked WHERE d.state IN ('asking', 'queued') AND (d.thread = ?1 OR l.thread = ?1)")?;
        let mut directions = BTreeMap::new();
        for thread in threads {
            for dropped in waiting.query_map([&thread.id], |row| Ok((row.get::<_, String>(0)?, Dropped { text: row.get(1)?, to: row.get(2)? })))? {
                let (id, dropped) = dropped?;
                directions.insert(id, dropped);
            }
        }
        Ok(Losses {
            name: if whole { assistant.called() } else { threads[0].title.clone() }, chats, linked, directions: directions.into_values().collect(),
            summaries: threads.iter().map(|thread| thread.summaries.len()).sum(),
            facts: if whole { db.query_row("SELECT COUNT(*) FROM facts WHERE assistant = ? AND status = 'active'", [&assistant.id], |row| row.get(0))? }
                else { db.query_row("SELECT COUNT(DISTINCT e.fact) FROM fact_evidence e JOIN facts f ON f.id = e.fact WHERE e.thread = ? AND f.status = 'active'", [&threads[0].id], |row| row.get(0))? },
            consolidates: whole && db.query_row("SELECT EXISTS (SELECT 1 FROM consolidations WHERE assistant = ? AND status = 'on')", [&assistant.id], |row| row.get(0))?,
        })
    }

    /// Keeps Threads, and who directs their Linked Chats, as they are until the user's decision is carried out.
    pub async fn hold_still(&self, retiring: &Retiring) -> io::Result<(MutexGuard<'_, ()>, MutexGuard<'_, ()>)> {
        let held = (self.opening.lock().await, self.directing.lock().await);
        // A Chat may have moved to another Session that nothing recorded yet.
        for chat in self.leaving(retiring).iter().flat_map(|leaving| &leaving.threads).filter_map(|thread| thread.chat_id.as_ref()) { self.link_open(chat).await?; }
        Ok(held)
    }

    /// Closes the Chats of Threads that left, and lets the rest of the Host go on.
    pub async fn part(self: &Arc<Self>, Leaving { threads, .. }: &Leaving) {
        for chat in threads.iter().filter_map(|thread| thread.chat_id.as_ref()) { self.chats.end(chat); }
        self.admit_or_log().await;
    }

    /// Turns an Assistant on again with all it had, and nothing it was doing.
    pub async fn turn_on(self: &Arc<Self>, id: &str) -> io::Result<bool> {
        let opening = self.opening.lock().await;
        let id = id.to_owned();
        let found = self.write(move |db| {
            db.execute("UPDATE assistants SET enabled = 1, revision = revision + 1 WHERE id = ? AND enabled = 0", [&id])?;
            db.query_row("SELECT EXISTS (SELECT 1 FROM assistants WHERE id = ?)", [&id], |row| row.get(0))
        }).await?;
        drop(opening);
        // Its Linked Chats may have moved on meanwhile.
        self.trace_all().await?;
        Ok(found)
    }

    /// Gives the disabled assistant of a Project, if that is what it has.
    pub(super) fn away(&self, proof: &Proof) -> Option<String> {
        let scopes = target::scopes(proof);
        self.disabled().into_iter().find(|disabled| scopes.contains(&disabled.scope)).map(|disabled| disabled.id)
    }
}

/// Ends all that depends on what is leaving, and keeps the rest.
pub fn retire(db: &Transaction, retiring: &Retiring, Leaving { threads, .. }: &Leaving) -> rusqlite::Result<()> {
    let why = match retiring {
        Retiring::Thread(_) => "the user removed its Thread",
        Retiring::Assistant(_) => "the user turned its Assistant off",
    };
    for Thread { id, .. } in threads {
        withdraw(db, "(thread = ?1 OR linked IN (SELECT id FROM linked_chats WHERE thread = ?1))", id, why)?;
        db.execute("UPDATE linked_chats SET state = 'cancelled', problem = NULL WHERE thread = ? AND state IN ('queued', 'starting')", [id])?;
        db.execute("UPDATE linked_chats SET direction = 'user', authority = authority + 1 WHERE thread = ? AND direction = 'assistant' AND state IN ('opening', 'started')", [id])?;
        db.execute("UPDATE summaries SET state = 'cancelled' WHERE thread = ? AND state IN ('waiting', 'uncertain')", [id])?;
    }
    match retiring {
        Retiring::Thread(id) => {
            db.execute("DELETE FROM noted WHERE thread = ?", [id])?;
            db.execute("UPDATE threads SET removed = ? WHERE id = ?", params![now(), id])?;
        }
        Retiring::Assistant(id) => {
            db.execute("UPDATE consolidations SET status = 'paused' WHERE assistant = ? AND status = 'on'", [id])?;
            db.execute("UPDATE assistants SET enabled = 0, revision = revision + 1 WHERE id = ?", [id])?;
        }
    }
    Ok(())
}
