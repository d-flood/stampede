//! General carries a short account forward without changing its conversation or the user's memories.

use std::{collections::HashSet, io, sync::Arc, time::Duration};

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use tokio::sync::broadcast::error::RecvError;

use super::{Assistant, Assistants, Thread, learning, memory, now, publish, recall, scope};
use crate::{automations::Automations, chats::{Context, Item, Lapse, Lifecycle, Phase, general::Snapshot}, config::Rig, templates};

const MINUTE: u64 = 60_000;
const IDLE: u64 = 10 * MINUTE;
const INPUT: usize = 24_000;
const SUMMARY: usize = 4_000;

fn deadline(since: u64, context: Option<Context>, characters: usize) -> Option<u64> {
    let pressure = context.is_some_and(|c| c.window > 0 && c.used >= c.window / 2);
    if !pressure && context.is_none_or(|c| c.used < 24_000) && characters < 48_000 { return None; }
    let cache = context.and_then(|c| c.cache).filter(|cache| cache.then != Lapse::ProbablyWarm);
    let before = cache.map_or(since + IDLE, |cache| cache.expires.saturating_sub(MINUTE));
    let due = if pressure { before.min(since + MINUTE) } else { before };
    Some(due.max(since + 15_000))
}

struct Review {
    home: Assistant,
    thread: Thread,
    snapshot: Snapshot,
    rig: Rig,
    stamp: String,
    due: i64,
    switching: bool,
}

pub fn follow(automations: Arc<Automations>) {
    let host = Arc::clone(&automations.conversations.assistants);
    let (mut roster, mut lifecycle, mut config) = (host.subscribe(), host.chats.lifecycle(), host.config.clone());
    tokio::spawn(async move {
        let mut attempted = None;
        loop {
            roster.mark_unchanged();
            config.mark_unchanged();
            let review = host.review().filter(|review| attempted.as_ref() != Some(&review.stamp));
            if let Some(review) = review.as_ref().filter(|review| review.due <= automations.now()) {
                attempted = Some(review.stamp.clone());
                if let Err(error) = host.prepare_general(review).await {
                    eprintln!("cannot prepare General’s next Session: {error}");
                    if let Err(error) = host.problem(review).await {
                        eprintln!("cannot record why General kept its Session: {error}");
                    }
                }
                continue;
            }
            let chat = host.home().and_then(|home| home.threads.into_iter().find(|thread| thread.default)?.chat_id);
            loop {
                tokio::select! {
                    () = automations.until(review.as_ref().map(|review| review.due)) => break,
                    changed = roster.changed() => if changed.is_err() { return } else { break },
                    changed = config.changed() => if changed.is_err() { return } else { break },
                    event = lifecycle.recv() => match event {
                        Ok(event) if Some(event.chat()) == chat.as_deref() => break,
                        Err(RecvError::Lagged(_)) => break,
                        Err(RecvError::Closed) => return,
                        _ => {}
                    }
                }
            }
        }
    });
}

impl Assistants {
    fn review(&self) -> Option<Review> {
        let home = self.home()?;
        let thread = home.threads.iter().find(|thread| thread.default)?.clone();
        let snapshot = self.chats.snapshot_general(thread.chat_id.as_ref()?)?;
        let chat = &snapshot.chat;
        let session = chat.session_key()?;
        if thread.sessions.last()?.key != session { return None; }
        let rig = self.rig(&home.default_rig).ok()?;
        let reset = thread.copied.iter().any(|copied| copied.current);
        let ended = chat.ended.is_some() || chat.gone;
        let switching = rig.name != chat.rig || rig.agent != chat.agent;
        let mut stamp = format!("{}:{}:{}:{}:{}:{ended}", session.session_id, chat.status_since, home.revision, home.scope_revision, home.taught);
        if switching { stamp.push_str(&format!(":{}:{}", chat.id, snapshot.seq)); }
        if thread.reviewed.as_ref() == Some(&stamp) { return None; }
        let due = if reset || switching || ended { 0 } else {
            if chat.failed() || self.chats.cut_short(&chat.id).is_some() { return None; }
            deadline(chat.status_since, chat.context, snapshot.characters)? as i64
        };
        Some(Review { home, thread, snapshot, rig, stamp, due, switching })
    }

    async fn prepare_general(self: &Arc<Self>, review: &Review) -> io::Result<()> {
        let (thread, stamp) = (review.thread.id.clone(), review.stamp.clone());
        let claimed = self.write(move |db| Ok(db.execute("UPDATE threads SET reviewed = ?, continuity_problem = NULL WHERE id = ? AND reviewed IS NOT ?",
            params![stamp, thread, stamp])? > 0)).await?;
        if !claimed { return Ok(()); }
        let reset = review.thread.copied.iter().any(|copy| copy.current);
        let (summary, warning) = if reset {
            (String::new(), None)
        } else {
            match self.summarize_general(review).await {
                Ok(Some(summary)) => (summary, None),
                Ok(None) => return Ok(()),
                Err(error) if review.switching => {
                    eprintln!("cannot summarize General while switching Rigs: {error}");
                    let chat = &review.snapshot.chat;
                    let items = self.sessions.stored(&chat.session_key().unwrap(), false).await.unwrap_or_default();
                    let db = self.db.lock().unwrap();
                    let summary = available(&db, &review.home.id, Some(&chat.id), &items).map_err(io::Error::other)?;
                    let warning = if summary.is_empty() {
                        "General switched Rigs without a summary. Earlier messages remain in history."
                    } else {
                        "General couldn’t prepare a summary. It switched Rigs with excerpts from the available history."
                    };
                    (summary, Some(warning))
                }
                Err(error) => return Err(error),
            }
        };
        let _opening = self.opening.lock().await;
        let (host, snapshot, rig) = (Arc::clone(self), review.snapshot.clone(), review.rig.clone());
        let (thread, home) = (review.thread.id.clone(), review.home.clone());
        tokio::task::spawn_blocking(move || {
            let mut db = host.db.lock().unwrap();
            let tx = db.transaction().map_err(io::Error::other)?;
            let current = tx.query_row("SELECT EXISTS (SELECT 1 FROM threads t JOIN assistants a ON a.id = t.assistant
                WHERE t.id = ? AND t.chat = ? AND a.enabled = 1 AND a.revision = ? AND a.taught = ? AND a.scope_revision = ?)",
                params![thread, snapshot.chat.id, home.revision, home.taught, home.scope_revision], |row| row.get::<_, bool>(0)).map_err(io::Error::other)?;
            if !current { return Ok(()); }
            advance(&tx, &thread, &summary, warning).map_err(io::Error::other)?;
            if host.chats.rotate_general(&snapshot, &rig, reset, || tx.commit().map_err(io::Error::other))? {
                publish(&db, &host.changed).map_err(io::Error::other)?;
            }
            Ok(())
        }).await.map_err(io::Error::other)?
    }

    pub(super) async fn recover_general(&self, thread: &str, chat: &str, items: Vec<Item>) -> io::Result<()> {
        let (thread, chat) = (thread.to_owned(), chat.to_owned());
        self.write(move |db| {
            let (home, old) = db.query_row("SELECT assistant, chat FROM threads WHERE id = ? AND is_default", [&thread],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)))?;
            let excluded = scope::excluded(db, &home)?;
            let summary = if scope::copied(db, &thread, &excluded)?.iter().any(|copy| copy.current) {
                String::new()
            } else {
                available(db, &home, old.as_deref(), &items)?
            };
            let warning = "The previous Session couldn’t resume. General is continuing with the history available on this Host.";
            advance(db, &thread, &summary, Some(warning))?;
            db.execute("UPDATE threads SET chat = ? WHERE id = ?", params![chat, thread]).map(|_| ())
        }).await
    }

    async fn summarize_general(&self, review: &Review) -> io::Result<Option<String>> {
        let chat = &review.snapshot.chat;
        let key = chat.session_key().unwrap();
        let ended = chat.ended.is_some() || chat.gone;
        let mut updated = self.sessions.subscribe();
        let history = async {
            loop {
                updated.mark_unchanged();
                let (items, _) = self.sessions.history(&key).await?;
                if !self.chats.still(&review.snapshot) { return Ok(None); }
                // A Rig change can race the catalogue's last scan, even after the Agent reports Done.
                if self.chats.caught_up(chat, &items) { return Ok::<_, io::Error>(Some(items)); }
                updated.changed().await.map_err(io::Error::other)?;
            }
        };
        let items = if ended {
            self.sessions.stored(&key, false).await.unwrap_or_default()
        } else {
            let Some(items) = tokio::time::timeout(Duration::from_secs(12), history).await.map_err(io::Error::other)?? else { return Ok(None) };
            items
        };
        let (previous, spent) = {
            let db = self.db.lock().unwrap();
            (latest(&db, &chat.id).map_err(io::Error::other)?.unwrap_or_default(), recall::spent(&db, &review.home.id).map_err(io::Error::other)?)
        };
        if items.is_empty() && !ended { return Err(io::Error::other("General’s history isn’t available.")); }
        let recent = recent(&items, &spent);
        let whole = format!("{previous}\n{recent}");
        if ended || self.rig(&chat.rig).is_err() || whole.chars().count() <= SUMMARY { return Ok(Some(excerpts(&whole))); }
        let prompt = format!("{}\n{}", templates::CONTINUITY, serde_json::json!({ "previous": previous, "recent": recent }));
        let mut lifecycle = self.chats.lifecycle();
        let mut roster = self.subscribe();
        let request = tokio::time::timeout(Duration::from_secs(60), self.chats.summarize_general(chat, &prompt));
        tokio::pin!(request);
        loop {
            if !self.chats.still(&review.snapshot) || self.home().is_none_or(|home| home.scope_revision != review.home.scope_revision
                || home.revision != review.home.revision || home.taught != review.home.taught) { return Ok(None); }
            tokio::select! {
                result = &mut request => {
                    let answer = result.map_err(io::Error::other)??;
                    let answer = answer.trim();
                    if answer.is_empty() || answer.chars().count() > SUMMARY || learning::secret(answer) {
                        return Err(io::Error::other("The summary couldn’t be used."));
                    }
                    return Ok(Some(answer.to_owned()));
                }
                event = lifecycle.recv() => match event {
                    Ok(Lifecycle::Ended(chat)) if chat.id == review.snapshot.chat.id => return Ok(None),
                    Err(RecvError::Closed) => return Ok(None),
                    _ => {}
                },
                open = roster.changed() => if open.is_err() { return Ok(None); }
            }
        }
    }

    async fn problem(&self, review: &Review) -> io::Result<()> {
        let (id, stamp) = (review.thread.id.clone(), review.stamp.clone());
        let problem = "Home couldn’t prepare a summary. General kept its current context and Rig.";
        self.write(move |db| db.execute("UPDATE threads SET continuity_problem = ? WHERE id = ? AND reviewed = ?", params![problem, id, stamp]).map(|_| ())).await
    }
}

fn available(db: &Connection, home: &str, chat: Option<&str>, items: &[Item]) -> rusqlite::Result<String> {
    let prior = chat.map(|id| latest(db, id)).transpose()?.flatten().unwrap_or_default();
    Ok(excerpts(&format!("{prior}\n{}", recent(items, &recall::spent(db, home)?))))
}

fn advance(db: &Transaction, thread: &str, summary: &str, warning: Option<&str>) -> rusqlite::Result<()> {
    if !summary.is_empty() {
        db.execute("INSERT INTO continuity SELECT id, epoch, ?, ? FROM threads WHERE id = ?", params![summary, now(), thread])?;
        db.execute("INSERT OR IGNORE INTO evidence SELECT t.id, t.epoch + 1, e.project, e.path FROM evidence e JOIN threads t ON t.id = e.thread AND t.epoch = e.epoch WHERE t.id = ?", [thread])?;
    }
    db.execute("UPDATE threads SET epoch = epoch + 1, began = NULL, reviewed = NULL, continuity_problem = ? WHERE id = ?", params![warning, thread]).map(|_| ())
}

fn excerpts(text: &str) -> String {
    let text = text.trim();
    text.chars().skip(text.chars().count().saturating_sub(SUMMARY)).collect()
}

fn recent(items: &[Item], spent: &HashSet<String>) -> String {
    let mut messages = Vec::new();
    let mut skip = false;
    for item in items {
        match item {
            Item::User { text, .. } => {
                let text = templates::untaught(text).unwrap_or(text);
                skip = spent.contains(&memory::named(text)) || learning::secret(text);
                if !skip { messages.push(("User", text)); }
            }
            Item::Text { text, phase: Phase::Final, .. } if !skip && !learning::secret(text) => messages.push(("Home", text.as_str())),
            _ => {}
        }
    }
    let mut left = INPUT;
    let mut kept = Vec::new();
    for (role, text) in messages.into_iter().rev() {
        let line = format!("{role}: {}\n", text.chars().take(left.min(SUMMARY)).collect::<String>());
        left = left.saturating_sub(line.chars().count());
        kept.push(line);
        if left == 0 { break; }
    }
    kept.reverse();
    kept.concat()
}

pub(super) fn latest(db: &Connection, chat: &str) -> rusqlite::Result<Option<String>> {
    db.query_row(&format!("SELECT c.summary FROM continuity c JOIN threads t ON c.thread = t.id AND c.epoch + 1 = t.epoch
        WHERE t.chat = ?1 AND t.is_default AND NOT EXISTS (
            SELECT 1 FROM evidence e JOIN excluded_roots x ON x.assistant = t.assistant AND {}
            WHERE e.thread = t.id AND e.epoch = c.epoch)", scope::within("e", "x.project", "x.path", "?2")),
        params![chat, std::path::MAIN_SEPARATOR_STR], |row| row.get(0)).optional()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chats::Cache;

    #[test]
    fn small_sessions_stay_open_and_large_ones_leave_room_before_cache_expiry() {
        let context = |used, then| Some(Context { used, window: 100_000, cache: Some(Cache { expires: 5 * MINUTE, then, settles: None }) });
        assert_eq!(deadline(0, context(4_000, Lapse::Cold), 20), None);
        assert_eq!(deadline(0, context(30_000, Lapse::ProbablyCold), 20), Some(4 * MINUTE));
        assert_eq!(deadline(0, context(30_000, Lapse::ProbablyWarm), 20), Some(IDLE));
        assert_eq!(deadline(0, context(80_000, Lapse::ProbablyWarm), 20), Some(MINUTE));
        assert_eq!(deadline(0, None, 50_000), Some(IDLE));
    }
}
