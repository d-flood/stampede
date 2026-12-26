//! The one message a Chat gets once the Linked Chats the user wants summarized together have all settled.

use std::{io, sync::Arc};

use axum::{extract::{Path as Param, State as Extract}, http::StatusCode};
use rusqlite::{Connection, params};
use serde::Serialize;

use super::{Assistants, coordination::{Director, Group}, directions::{Direction, Progress, reaches}, linked::{LIMIT, Linked, State}, new_id, now, scope::Scope};
use crate::{AppState, chats::Status, files::{self, Failure}, templates};

const UNCERTAIN: &str = "Stampede restarted while asking for this summary and won’t ask twice. Check whether it arrived.";

pub(super) const TABLES: &str = "
    CREATE TABLE summaries (id TEXT PRIMARY KEY, thread TEXT NOT NULL REFERENCES threads(id), request TEXT NOT NULL, state TEXT NOT NULL, problem TEXT, created INTEGER NOT NULL);
    CREATE INDEX open_summaries ON summaries(thread) WHERE state IN ('waiting', 'sending', 'uncertain');
    CREATE TABLE summarized (
        summary TEXT NOT NULL REFERENCES summaries(id), linked TEXT NOT NULL REFERENCES linked_chats(id), position INTEGER NOT NULL, completion TEXT,
        PRIMARY KEY (summary, linked)
    ) WITHOUT ROWID;";

/// A summary the user asked for that hasn't certainly been requested from the Agent.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Summary {
    pub id: String,
    pub request: String,
    pub linked: Vec<String>,
    /// Whether a restart leaves open if the Agent was asked.
    pub uncertain: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

pub(super) fn of(db: &Connection, thread: &str) -> rusqlite::Result<Vec<Summary>> {
    let mut members = db.prepare_cached("SELECT linked FROM summarized WHERE summary = ? ORDER BY position")?;
    db.prepare_cached("SELECT id, request, state = 'uncertain', problem FROM summaries WHERE COALESCE(thread, starter) = ? AND state IN ('waiting', 'sending', 'uncertain') ORDER BY rowid")?.query_map([thread], |row| {
        let id: String = row.get(0)?;
        let linked = members.query_map([&id], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(Summary { id, request: row.get(1)?, linked, uncertain: row.get(2)?, problem: row.get(3)? })
    })?.collect()
}

/// How a Linked Chat came to rest.
struct Settled {
    how: String,
    /// Names this rest, and changes once anything more happens.
    completion: Option<String>,
}

impl Assistants {
    /// How a Linked Chat settled within `scope`, or None while its work, the user's answer or a message for it is still to come.
    fn settled(&self, scope: Option<&Scope>, linked: &Linked) -> Option<Settled> {
        let rest = |how: String| Settled { how, completion: None };
        let waits = |state: Progress| linked.directions.iter().any(|direction| direction.state == state && direction.problem.is_none());
        match linked.state {
            State::Queued | State::Starting | State::Opening => return None,
            State::Failed | State::Cancelled | State::Withdrawn => return Some(rest("never started".to_owned())),
            State::Started if waits(Progress::Queued) || waits(Progress::Asking) => return None,
            State::Started => {}
        }
        let who = if linked.direction == Direction::User { ", directed by the user since they took over" } else { "" };
        let unsent = if linked.directions.iter().any(|direction| direction.state == Progress::Queued) { ", with a follow-up that couldn't be sent" } else { "" };
        let Some(chat) = self.current(linked) else {
            let how = linked.unfinished.as_ref().map_or_else(|| "closed after its turn ended".to_owned(), |why| format!("closed with its work incomplete: {why}"));
            return Some(rest(format!("{how}{who}")));
        };
        let cut = self.chats.cut_short(&chat.id).or_else(|| linked.unfinished.clone().filter(|_| chat.dormant));
        if self.chats.engaged(&chat.id) || !self.chats.idle(&chat.id) && cut.is_none() { return None; }
        if !chat.dormant && chat.called.is_some_and(|called| called != (Status::Done, chat.status_since)) { return None; }
        let how = if scope.is_some_and(|scope| !reaches(scope, &chat)) { "moved or excluded, so you can't read or direct it: incomplete".to_owned() }
            else if let Some(why) = cut { format!("stopped with its work incomplete: {why}") }
            else { "turn ended".to_owned() };
        Some(Settled { how: format!("{how}{who}{unsent}"), completion: Some(format!("{}:{}", chat.id, chat.status_since)) })
    }

    /// Records which Linked Chats to summarize once they have settled, unless they all have, and says how each of those did.
    pub(super) async fn summarize(self: &Arc<Self>, scope: &Scope, linked: Vec<Linked>, request: String) -> Result<Option<Vec<String>>, String> {
        let origin = scope.origin()?;
        let settled: Option<Vec<_>> = linked.iter().map(|linked| Some(format!("{} · linked {} · {}", linked.title, linked.id, self.settled(Some(scope), linked)?.how))).collect();
        if settled.is_some() { return Ok(settled); }
        let recorded = self.write(move |db| {
            if !origin.stands(db)? { return Ok(false); }
            let (thread, starter) = origin.keys();
            let id = new_id();
            db.execute("INSERT INTO summaries(id, thread, starter, request, state, created) VALUES (?, ?, ?, ?, 'waiting', ?)", params![id, thread, starter, request, now()])?;
            for (position, linked) in linked.iter().enumerate() {
                db.execute("INSERT OR IGNORE INTO summarized(summary, linked, position) VALUES (?, ?, ?)", params![id, linked.id, position as i64])?;
            }
            Ok(true)
        }).await.map_err(|error| error.to_string())?;
        if !recorded { return Err(super::home::CHANGED.to_owned()); }
        self.admit().await.map_err(|error| error.to_string())?;
        Ok(None)
    }

    /// Requests a summary once all its Linked Chats have settled.
    pub(super) async fn conclude_summaries(self: &Arc<Self>, groups: &[Group<'_>]) -> io::Result<()> {
        for thread in groups {
            let Some((summary, group)) = thread.summaries.iter().filter(|summary| !summary.uncertain).find_map(|summary| {
                let group: Vec<_> = groups.iter().flat_map(|group| group.linked).filter(|linked| summary.linked.contains(&linked.id)).collect();
                group.iter().all(|linked| self.settled(None, linked).is_some()).then_some((summary, group))
            }) else { continue };
            if let Director::Chat(starter) = thread.director && starter.id != starter.tree
                && groups.iter().flat_map(|group| group.linked).filter(|linked| self.occupies(linked)).count() >= LIMIT { continue; }
            let Ok(scope) = thread.director.scope(self).await else { continue };
            let settled: Option<Vec<_>> = group.into_iter().map(|linked| Some((linked, self.settled(Some(&scope), linked)?))).collect();
            if let Some(settled) = settled { self.ask_summary(thread, summary, &settled).await?; }
        }
        Ok(())
    }

    async fn ask_summary(self: &Arc<Self>, thread: &Group<'_>, summary: &Summary, settled: &[(&Linked, Settled)]) -> io::Result<()> {
        let Some(chat) = thread.chat.and_then(|id| self.chats.session_chat(id)).filter(|chat| !chat.closing) else { return Ok(()) };
        if chat.dormant {
            if summary.problem.is_none() && !self.chats.running(&chat.id) { self.rouse_thread(chat.id, summary.id.clone()); }
            return Ok(());
        }
        if !self.chats.takes_turn(&chat.id) { return Ok(()); }
        let mut lines: Vec<_> = settled.iter().map(|(linked, settled)| format!("- {} · linked {} · {}", linked.title, linked.id, settled.how)).collect();
        let left = summary.linked.len() - settled.len();
        if left > 0 { lines.push(format!("- {left} more, whose Thread the user removed, so you can't look at them")); }
        let text = templates::summary(&summary.request, &lines.join("\n"));
        let completions: Vec<_> = settled.iter().map(|(linked, settled)| (linked.id.clone(), settled.completion.clone())).collect();
        let id = summary.id.clone();
        let claimed = self.write(move |db| {
            if db.execute("UPDATE summaries SET state = 'sending', problem = NULL WHERE id = ? AND state = 'waiting'", [&id])? == 0 { return Ok(false); }
            for (linked, completion) in completions { db.execute("UPDATE summarized SET completion = ? WHERE summary = ? AND linked = ?", params![completion, id, linked])?; }
            Ok(true)
        }).await?;
        if !claimed { return Ok(()); }
        let (id, state) = (summary.id.clone(), if self.chats.send_turn(&chat, &text) { "sent" } else { "waiting" });
        self.write(move |db| db.execute("UPDATE summaries SET state = ? WHERE id = ? AND state = 'sending'", params![state, id]).map(|_| ())).await
    }

    fn rouse_thread(self: &Arc<Self>, chat: String, summary: String) {
        let assistants = Arc::clone(self);
        tokio::spawn(async move {
            if let Err(error) = assistants.chats.rouse(&chat).await {
                let problem = format!("Its Agent couldn’t start: {error}");
                let failed = assistants.write(move |db| db.execute("UPDATE summaries SET problem = ? WHERE id = ? AND state = 'waiting'", [problem, summary]).map(|_| ())).await;
                if let Err(error) = failed { eprintln!("cannot record why a summary waits: {error}"); }
            }
            assistants.admit_or_log().await;
        });
    }

    pub(super) async fn recover_summaries(&self) -> io::Result<()> {
        self.write(|db| db.execute("UPDATE summaries SET state = 'uncertain', problem = ? WHERE state = 'sending'", [UNCERTAIN]).map(|_| ())).await
    }
}

/// Drops a summary the user no longer wants, or the notice of one the Agent may have been asked for.
pub async fn cancel(Extract(state): Extract<AppState>, Param(id): Param<String>) -> Result<StatusCode, Failure> {
    let cancelled = state.assistants.write(move |db| Ok(db.execute("UPDATE summaries SET state = 'cancelled' WHERE id = ? AND state IN ('waiting', 'uncertain')", [id])? > 0)).await.map_err(files::failure)?;
    if cancelled { Ok(StatusCode::NO_CONTENT) } else { Err((StatusCode::CONFLICT, "This summary was already asked for.".to_owned())) }
}
