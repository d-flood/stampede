//! Linked Chats: full Project Chats started by a Thread or another Project Chat, a few at a time, each sent one opening message.

use std::{cmp::Reverse, collections::HashMap, io, path::{Path, PathBuf}, pin::Pin, sync::Arc};

use axum::{Json, extract::{Path as Param, State as Extract}, http::StatusCode};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;

use super::{Assistant, Assistants, TEMPORARY, Thread, briefing, coordination::{Director, Origin}, copies, directions::{self, Directed, Direction, Progress}, drafts::{TEXT_CHARS, TITLE_CHARS}, home::{self, CHANGED}, is_id, new_id, now, scope::{self, Scope, Source}, session};
use crate::{AppState, chats::{Chat, Item, Lifecycle, Status, pick, sessions::{Known, Proof, SessionKey}, structured, tool_reply}, config::Rig, files::{self, Failure}, holder::Owner, rigs};

pub const TOOL: &str = "linked_chats";
pub const CLAUDE_TOOL: &str = "mcp__stampede_chat__linked_chats";
/// How many Linked Chats may work at once for Home or one root Project Chat.
pub const LIMIT: usize = 2;
const LISTED: usize = 40;
const MESSAGE_CHARS: usize = 12_000;
/// How many Linked Chats one summary may cover.
const GROUP: usize = 12;
const UNKNOWN: &str = "There is no Linked Chat with that id that you may look at.";
const UNCERTAIN: &str = "Stampede restarted while sending its opening message and won't send it twice. Check whether it arrived.";

pub(super) const TABLES: &str = "
    CREATE TABLE linked_chats (
        id TEXT PRIMARY KEY, thread TEXT NOT NULL REFERENCES threads(id), project TEXT NOT NULL, path TEXT NOT NULL, proof TEXT NOT NULL,
        title TEXT NOT NULL, opening TEXT NOT NULL, rig TEXT NOT NULL, model TEXT, effort TEXT,
        state TEXT NOT NULL, problem TEXT, chat TEXT, checkout TEXT, direction TEXT NOT NULL DEFAULT 'assistant', created INTEGER NOT NULL
    );
    CREATE INDEX linked_threads ON linked_chats(thread);
    CREATE TABLE linked_sessions (
        linked TEXT NOT NULL REFERENCES linked_chats(id), position INTEGER NOT NULL,
        agent TEXT NOT NULL, store TEXT NOT NULL, session_id TEXT NOT NULL,
        PRIMARY KEY (linked, position), UNIQUE (agent, store, session_id)
    );";

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Queued,
    /// Its Chat is opening, and has not been sent anything.
    Starting,
    /// Its opening message may have reached its Agent, so it is never sent again.
    #[serde(rename = "starting")]
    Opening,
    Started,
    Failed,
    Cancelled,
    /// The user excluded a Project it came from or was for.
    Withdrawn,
}

impl State {
    const ALL: [Self; 7] = [Self::Queued, Self::Starting, Self::Opening, Self::Started, Self::Failed, Self::Cancelled, Self::Withdrawn];

    fn name(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Starting => "starting",
            Self::Opening => "opening",
            Self::Started => "started",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Withdrawn => "withdrawn",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Linked {
    pub id: String,
    pub title: String,
    /// The Project it was started for, whether or not that is open.
    pub project: String,
    pub path: String,
    /// The checkout its Chat works in, which follows Main.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checkout: Option<String>,
    pub rig: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    pub state: State,
    /// Why it failed, or what keeps it queued besides the limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    pub direction: Direction,
    /// The messages that wait to reach it or may have, oldest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub directions: Vec<Directed>,
    /// Why its work was incomplete when its Chat last closed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unfinished: Option<String>,
    /// The Chat that last held it. Its Sessions find it once that closes or moves.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
    /// Every Session it has held, oldest first.
    pub sessions: Vec<SessionKey>,
    /// The source its conversation is found under.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub created: i64,
    /// Counts how often direction changed hands, so whatever was accepted before that can be told apart.
    #[serde(skip)]
    pub authority: i64,
    /// Why the latest message for it never got through.
    #[serde(skip)]
    refused: Option<String>,
    #[serde(skip)]
    owner: String,
    #[serde(skip)]
    proof: Option<Proof>,
}

impl Linked {
    fn found(&self) -> Option<Source> {
        self.sessions.last().cloned().map(Source::Session).or_else(|| self.chat_id.clone().map(Source::Chat))
    }

    pub(super) fn holds(&self, chat: &Chat) -> bool {
        self.chat_id.as_ref() == Some(&chat.id) || chat.session_key().is_some_and(|key| self.sessions.contains(&key))
    }

    /// The Project it is for, as exclusions and scopes know Projects.
    fn known(&self) -> Known {
        Known { id: self.project.clone(), path: self.path.clone(), parent: (self.owner != self.project).then(|| self.owner.clone()) }
    }
}

pub(super) fn of(db: &Connection, thread: &str) -> rusqlite::Result<Vec<Linked>> {
    let mut sessions = db.prepare_cached("SELECT agent, store, session_id FROM linked_sessions WHERE linked = ? ORDER BY position")?;
    let mut linked = db.prepare_cached("SELECT id, title, project, path, checkout, rig, model, effort, state, problem, chat, created, proof, direction, authority, unfinished FROM linked_chats WHERE COALESCE(thread, starter) = ? ORDER BY rowid")?;
    linked.query_map([thread], |row| {
        let id: String = row.get(0)?;
        let state: String = row.get(8)?;
        let (owner, proof) = (row.get::<_, String>(2)?, super::stored_proof(row, 12)?);
        let sessions = sessions.query_map([&id], session)?.filter_map(Result::transpose).collect::<rusqlite::Result<_>>()?;
        let (directions, refused) = directions::of(db, &id)?;
        let mut linked = Linked {
            id, directions, refused, authority: row.get(14)?, unfinished: row.get(15)?, title: row.get(1)?, project: proof.as_ref().map_or_else(|| owner.clone(), Proof::id), path: row.get(3)?, checkout: row.get(4)?,
            rig: row.get(5)?, model: row.get(6)?, effort: row.get(7)?, state: State::ALL.into_iter().find(|known| known.name() == state).unwrap_or(State::Failed),
            problem: row.get(9)?, chat_id: row.get(10)?, created: row.get(11)?, sessions, source: None, owner, proof,
            direction: if row.get::<_, String>(13)? == "assistant" { Direction::Assistant } else { Direction::User },
        };
        linked.source = linked.found().map(|source| source.id());
        Ok(linked)
    })?.collect()
}

/// Where a Linked Chat stands, from its record and its live Chat.
enum Standing {
    Queued,
    Starting,
    Working,
    Waiting(Option<String>),
    TurnEnded { failed: Option<String> },
    Closed { unfinished: Option<String> },
    Never,
}

impl Assistants {
    /// The open Chat that holds a Linked Chat's conversation, wherever that went.
    pub(super) fn current(&self, linked: &Linked) -> Option<Chat> {
        linked.chat_id.as_ref().and_then(|id| self.chats.session_chat(id)).filter(|chat| !chat.closing)
            .or_else(|| linked.sessions.iter().rev().find_map(|key| self.chats.driving(key)))
    }

    fn progress(&self, linked: &Linked) -> Standing {
        match linked.state {
            State::Queued => Standing::Queued,
            State::Starting | State::Opening => Standing::Starting,
            State::Failed | State::Cancelled | State::Withdrawn => Standing::Never,
            State::Started => match self.current(linked) {
                None => Standing::Closed { unfinished: linked.unfinished.clone() },
                Some(chat) if chat.status == Status::Waiting => Standing::Waiting(chat.why()),
                Some(chat) if self.chats.engaged(&chat.id) => Standing::Working,
                Some(chat) if chat.dormant => Standing::TurnEnded { failed: linked.unfinished.clone() },
                Some(chat) => Standing::TurnEnded { failed: chat.failed().then(|| chat.why().unwrap_or_else(|| "It stopped with an error.".to_owned())).or_else(|| self.chats.cut_short(&chat.id)) },
            },
        }
    }

    /// Whether it takes one of its Assistant's places. One that waits for the user keeps its place, as answering resumes it at once.
    pub(super) fn occupies(&self, linked: &Linked) -> bool {
        match linked.state {
            State::Starting | State::Opening => true,
            State::Started => self.current(linked).is_some_and(|chat| self.chats.engaged(&chat.id)),
            _ => false,
        }
    }

    /// Whether nothing more happens to it unless the user acts.
    fn rests(&self, linked: &Linked) -> bool {
        match self.progress(linked) {
            Standing::Queued => linked.problem.is_some(),
            Standing::Starting | Standing::Working => false,
            Standing::TurnEnded { .. } if linked.directions.iter().any(|direction| direction.state == Progress::Queued && direction.problem.is_none()) => false,
            _ => true,
        }
    }

    /// What keeps a queued Linked Chat from starting, besides the limit.
    fn held(&self, linked: &Linked) -> Option<String> {
        if let Some(lost) = linked.proof.as_ref().and_then(|proof| proof.lost(self.host())) { return Some(lost.reason(Path::new(&linked.path))); }
        let open = self.sessions.opened().borrow().iter().any(|project| project.id == linked.project);
        (!open).then(|| format!("It starts once {} is open again.", briefing::name(&linked.path)))
    }

    pub fn linked(&self, id: &str) -> Option<(Assistant, Linked)> {
        self.list().iter().find_map(|assistant| {
            let linked = assistant.threads.iter().flat_map(|thread| &thread.linked).find(|linked| linked.id == id)?;
            Some((assistant.clone(), linked.clone()))
        })
    }

    /// Starts what the limit allows, favouring the Thread with the fewest at work and then what has waited longest.
    pub(super) async fn admit(self: &Arc<Self>) -> io::Result<()> {
        let _admitting = self.admitting.lock().await;
        for groups in self.roster().trees().values() { self.direct(groups).await?; }
        for groups in self.roster().trees().values() {
            self.conclude_summaries(groups).await?;
            let mut busy: HashMap<&str, usize> = HashMap::new();
            let mut queued = Vec::new();
            for thread in groups {
                for linked in thread.linked {
                    if self.occupies(linked) { *busy.entry(thread.id).or_default() += 1; }
                    if linked.state != State::Queued { continue; }
                    let held = self.held(linked);
                    if held != linked.problem { self.advance(&linked.id, State::Queued, State::Queued, held.clone()).await?; }
                    if held.is_none() { queued.push((thread.id, linked)); }
                }
            }
            for _ in busy.values().sum()..LIMIT {
                let next = queued.iter().enumerate().min_by_key(|(_, (thread, linked))| (busy.get(thread).copied().unwrap_or_default(), linked.created));
                let Some(index) = next.map(|(index, _)| index) else { break };
                let (thread, linked) = queued.remove(index);
                let (id, chat) = (linked.id.clone(), new_id());
                let claimed = chat.clone();
                let started = self.write(move |db| {
                    let started = db.execute("UPDATE linked_chats SET state = 'starting', chat = ?, problem = NULL WHERE id = ? AND state = 'queued'", params![claimed, id])? > 0;
                    if started { scope::keep(db, &Source::Chat(claimed))?; }
                    Ok(started)
                }).await?;
                if !started { continue; }
                *busy.entry(thread).or_default() += 1;
                let (assistants, linked) = (Arc::clone(self), linked.clone());
                tokio::spawn(async move {
                    if let Err(error) = assistants.launch(&linked, chat).await {
                        let failed = assistants.advance(&linked.id, State::Starting, State::Failed, Some(error.to_string())).await;
                        if let Err(error) = failed { eprintln!("cannot record a Linked Chat that failed to start: {error}"); }
                    }
                    assistants.admit_or_log().await;
                });
            }
        }
        Ok(())
    }

    pub fn admit_or_log(self: &Arc<Self>) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async {
            if let Err(error) = self.admit().await { eprintln!("cannot start queued Linked Chats: {error}"); }
        })
    }

    /// Opens a Linked Chat and sends its opening message, which only the step out of `Opening` can follow.
    async fn launch(self: &Arc<Self>, linked: &Linked, chat: String) -> io::Result<()> {
        let rig = tuned(self.rig(&linked.rig)?, linked.model.clone(), linked.effort.clone());
        let id = linked.id.clone();
        let opening: String = self.db.lock().unwrap().query_row("SELECT opening FROM linked_chats WHERE id = ?", [id], |row| row.get(0)).map_err(io::Error::other)?;
        let chat = self.chats.create_linked(chat, linked.project.clone(), Path::new(&linked.path), &rig).await?;
        let directing = self.directing.lock().await;
        match self.advance(&linked.id, State::Starting, State::Opening, None).await {
            Ok(true) => {}
            Ok(false) if self.roster().find(&linked.id).is_some_and(|(_, linked)| linked.state == State::Started) => return self.trace(&chat.id).await,
            refused => {
                self.chats.end(&chat.id);
                return refused.map(|_| ());
            }
        }
        self.chats.send_opening(&chat.id, &opening);
        if let Err(error) = self.advance(&linked.id, State::Opening, State::Started, None).await { eprintln!("cannot record a Linked Chat's opening message: {error}"); }
        drop(directing);
        self.trace(&chat.id).await
    }

    /// Moves a Linked Chat on, unless it has left the state it was expected in.
    async fn advance(&self, id: &str, from: State, to: State, problem: Option<String>) -> io::Result<bool> {
        let id = id.to_owned();
        self.write(move |db| Ok(db.execute("UPDATE linked_chats SET state = ?, problem = ? WHERE id = ? AND state = ?", params![to.name(), problem, id, from.name()])? > 0)).await
    }

    async fn trace(&self, chat: &str) -> io::Result<()> {
        match self.chats.session_chat(chat) {
            Some(chat) => self.trace_chat(&chat).await,
            None => Ok(()),
        }
    }

    /// Records the Chat, Session and checkout a Linked Chat is in now.
    pub(super) async fn trace_chat(&self, chat: &Chat) -> io::Result<()> {
        if chat.parent.is_some() || !matches!(chat.owner, Owner::Project(_)) { return Ok(()); }
        self.trace_starter(chat).await?;
        let roster = self.roster();
        let Some(linked) = roster.links()
            .find(|linked| matches!(linked.state, State::Opening | State::Started) && linked.holds(chat)) else { return Ok(()) };
        let checkout = chat.cwd.to_string_lossy().into_owned();
        let key = chat.session_key().filter(|key| !linked.sessions.contains(key));
        if key.is_none() && linked.chat_id.as_ref() == Some(&chat.id) && linked.checkout.as_ref() == Some(&checkout) { return Ok(()); }
        let (id, chat) = (linked.id.clone(), chat.id.clone());
        self.write(move |db| {
            db.execute("UPDATE linked_chats SET chat = ?, checkout = ? WHERE id = ?", params![chat, checkout, id])?;
            if let Some(key) = key {
                db.execute("INSERT OR IGNORE INTO linked_sessions(linked, position, agent, store, session_id) VALUES (?1, (SELECT COALESCE(MAX(position), 0) + 1 FROM linked_sessions WHERE linked = ?1), ?2, ?3, ?4)",
                    params![id, key.agent.name(), key.store, key.session_id])?;
                scope::keep(db, &Source::Session(key))?;
            }
            Ok(())
        }).await
    }

    /// Queues again what a restart caught before its opening message, and settles what it caught sending one.
    async fn recover_linked(&self) -> io::Result<()> {
        for linked in self.roster().links() {
            let chat = linked.chat_id.as_deref();
            match linked.state {
                State::Starting => {
                    if let Some(chat) = chat { self.chats.end(chat); }
                    self.advance(&linked.id, State::Starting, State::Queued, None).await?;
                }
                State::Opening => {
                    let (state, arrived) = chat.filter(|chat| self.chats.session_chat(chat).is_some()).map_or((State::Failed, false), |chat| (State::Started, !self.chats.unused(chat)));
                    self.advance(&linked.id, State::Opening, state, (!arrived).then(|| UNCERTAIN.to_owned())).await?;
                }
                _ => {}
            }
        }
        self.trace_all().await
    }

    /// Records whether a Linked Chat's work was still incomplete when its Chat closed.
    async fn trace_end(&self, chat: &Chat) -> io::Result<()> {
        self.trace_chat(chat).await?;
        // One that never woke did nothing since it last closed.
        if chat.dormant || !self.roster().links().any(|linked| linked.chat_id.as_ref() == Some(&chat.id)) { return Ok(()); }
        let whole = chat.called == Some((Status::Done, chat.status_since));
        let unfinished = if whole { chat.failed().then(|| chat.why().unwrap_or_else(|| "It stopped with an error.".to_owned())) } else { Some("It was closed in the middle of a turn.".to_owned()) };
        let id = chat.id.clone();
        self.write(move |db| db.execute("UPDATE linked_chats SET unfinished = ? WHERE chat = ?", params![unfinished, id]).map(|_| ())).await
    }

    pub(super) async fn trace_all(&self) -> io::Result<()> {
        for chat in self.chats.list() { self.trace_chat(&chat).await?; }
        Ok(())
    }

    /// Settles what an earlier Host left, then follows every Chat that could free a place or move.
    pub(super) async fn follow_linked(self: &Arc<Self>) -> io::Result<()> {
        let mut lifecycle = self.chats.lifecycle();
        self.recover_directions().await?;
        self.recover_summaries().await?;
        self.recover_linked().await?;
        let (assistants, mut changed) = (Arc::clone(self), self.subscribe());
        let mut projects = self.sessions.opened();
        tokio::spawn(async move {
            assistants.admit_or_log().await;
            loop {
                let event = tokio::select! {
                    event = lifecycle.recv() => event,
                    open = projects.changed() => {
                        if open.is_err() { break; }
                        assistants.admit_or_log().await;
                        continue;
                    }
                    open = changed.changed() => {
                        if open.is_err() { break; }
                        assistants.admit_or_log().await;
                        continue;
                    }
                };
                let traced = match event {
                    Ok(Lifecycle::Session(id, _) | Lifecycle::Status(id, _) | Lifecycle::Moved(id)) => assistants.trace(&id).await,
                    Ok(Lifecycle::Called(chat)) => assistants.trace_chat(&chat).await,
                    Ok(Lifecycle::Ended(chat)) => assistants.trace_end(&chat).await,
                    Ok(_) => continue,
                    Err(RecvError::Lagged(_)) => assistants.trace_all().await,
                    Err(RecvError::Closed) => break,
                };
                if let Err(error) = traced { eprintln!("cannot follow a Linked Chat: {error}"); }
                assistants.admit_or_log().await;
            }
        });
        Ok(())
    }

    /// Queues a Linked Chat, or refuses if the exclusions changed since its scope was read.
    async fn queue(&self, origin: Origin, linked: Linked, opening: String) -> io::Result<bool> {
        let proof = linked.proof.as_ref().map(super::proof_text);
        self.write(move |db| {
            if !origin.register(db)? { return Ok(false); }
            let (thread, starter) = origin.keys();
            db.execute("INSERT INTO linked_chats(id, thread, starter, project, path, proof, title, opening, rig, model, effort, state, created) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'queued', ?)",
                params![linked.id, thread, starter, linked.owner, linked.path, proof, linked.title, opening, linked.rig, linked.model, linked.effort, linked.created])?;
            Ok(true)
        }).await
    }

    fn admitted_linked(&self, scope: &Scope, whole: bool) -> Vec<(String, Linked)> {
        let Ok(origin) = scope.origin() else { return Vec::new() };
        self.roster().groups().filter(|group| group.id == origin.id() ||
            whole && matches!((&origin, group.director), (Origin::Thread(..), Director::Home(_))))
            .flat_map(|group| group.linked.iter().filter(|linked| self.admits(scope, linked)).map(move |linked| (group.title.to_owned(), linked.clone()))).collect()
    }

    fn admits(&self, scope: &Scope, linked: &Linked) -> bool {
        let (known, chat) = (linked.known(), self.current(linked));
        let place = chat.as_ref().and_then(|chat| crate::chats::project(chat)).unwrap_or(&linked.project);
        let checkout = chat.as_ref().map_or_else(|| PathBuf::from(linked.checkout.as_ref().unwrap_or(&linked.path)), |chat| chat.cwd.clone());
        scope.projects.iter().any(|project| project.id == place || chat.is_none() && project.id == known.owner()) && !scope.bars(&checkout) && !scope.bars(Path::new(&linked.path))
    }
}

/// A Rig with a Linked Chat's own model and effort. What a Rig sets for its own model doesn't carry over to another.
fn tuned(mut rig: Rig, model: Option<String>, effort: Option<String>) -> Rig {
    if model.is_some() { (rig.model, rig.speed) = (model, None); }
    if effort.is_some() { (rig.effort, rig.ultracode) = (effort, None); }
    rig
}

/// Checks a model and effort against what the Rig's Agent offers, before any Chat exists.
async fn choose(state: &AppState, rig: &Rig, model: Option<&str>, effort: Option<&str>) -> Result<(Option<String>, Option<String>), String> {
    if model.is_none() && effort.is_none() { return Ok((None, None)); }
    let (models, settings) = rigs::offered(state.chats.data_dir(), rig.agent, &rig.env, &rig.settings()).await.map_err(|error| format!("{} can't list its models: {error}", rig.name))?;
    if models.is_empty() { return Err(format!("{} lists no models to choose from.", rig.name)); }
    let model = model.map(|wanted| pick(models.iter().map(|model| &model.choice), wanted).map(str::to_owned)).transpose()?;
    let used = model.clone().or(settings.model).unwrap_or_else(|| "default".to_owned());
    let efforts = models.iter().find(|model| model.choice.value == used).map_or(&[][..], |model| &model.efforts);
    let supported = || if efforts.is_empty() { format!("{used} has no effort levels to choose from.") } else { format!("{used} supports effort {}.", efforts.join(", ")) };
    let effort = match (effort, &rig.effort) {
        (Some(wanted), _) => Some(efforts.iter().find(|effort| effort.eq_ignore_ascii_case(wanted.trim())).cloned().ok_or_else(supported)?),
        (None, Some(own)) if !efforts.contains(own) => return Err(format!("{} uses effort {own}. {}", rig.name, supported())),
        _ => None,
    };
    Ok((model, effort))
}

pub fn tool() -> Value {
    let text = |description: &str| json!({ "type": "string", "description": description });
    json!({
        "name": TOOL,
        "description": crate::templates::tools::LINKED_CHATS,
        "inputSchema": {
            "type": "object", "properties": {
                "action": { "type": "string", "enum": ["projects", "create_worktree", "list", "inspect", "start", "watch", "follow_up", "resume", "summarize"] },
                "project": text("For `start` or `create_worktree`: a Project id from `projects` or `create_worktree`."),
                "branch": text("For `create_worktree`: the new branch name. Omit to check out an existing branch named by `from`."),
                "from": text("For `create_worktree`: the starting branch or commit (default HEAD)."),
                "title": text("For `start`: a few words that name the task."),
                "text": text("For `start`: the Chat's whole opening message. For `follow_up` and `resume`: its next instruction. For `summarize`: what the user wants to know."),
                "rig": text("For `start`: a Rig's name, from list_rigs."),
                "model": text("For `start`: a model the Rig's Agent offers, instead of the Rig's own."),
                "effort": text("For `start`: an effort level that model supports, instead of the Rig's own."),
                "linked": text("For `inspect`, `follow_up` and `resume`, and optionally `watch`: a Linked Chat's id."),
                "group": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": GROUP, "description": "For `summarize`: the ids of the Linked Chats to cover." },
                "before": { "type": "integer", "minimum": 0, "description": "For `inspect`: reads the messages before this position." },
            },
            "required": ["action"], "additionalProperties": false,
        },
        "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": false },
    })
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Ask {
    Projects {},
    CreateWorktree { project: String, branch: Option<String>, from: Option<String> },
    List {},
    Inspect { linked: String, before: Option<usize> },
    Start(Task),
    Watch { linked: Option<String> },
    FollowUp { linked: String, text: String },
    Resume { linked: String, text: String },
    Summarize { group: Vec<String>, text: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    project: String,
    title: String,
    text: String,
    rig: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    effort: Option<String>,
}

pub async fn call(state: &AppState, chat: Chat, arguments: Value) -> Value {
    let ask: Ask = match serde_json::from_value(arguments) {
        Ok(ask) => ask,
        Err(error) => return tool_reply(format!("Invalid call: {error}"), true),
    };
    let scope = match Scope::coordination(&state.automations.conversations, &chat).await {
        Ok(scope) => scope,
        Err(reason) => return tool_reply(reason, true),
    };
    let answered = match ask {
        Ask::Start(task) if scope.temporary() => offer(state, &scope, task).await,
        _ if scope.temporary() => Err(TEMPORARY.to_owned()),
        Ask::Projects {} => Ok(tool_reply(home::projects(state, &scope), false)),
        Ask::CreateWorktree { project, branch, from } => worktree(state, &scope, &project, branch.as_deref(), from.as_deref().unwrap_or("HEAD")).await,
        Ask::List {} => Ok(tool_reply(list(state, &scope), false)),
        Ask::Inspect { linked, before } => read(state, &scope, &linked, before).await,
        Ask::Start(task) => start(state, &scope, task).await,
        Ask::Watch { linked } => watch(state, &scope, &chat, linked).await,
        Ask::FollowUp { linked, text } => follow_up(state, &scope, &linked, &text, false).await,
        Ask::Resume { linked, text } => follow_up(state, &scope, &linked, &text, true).await,
        Ask::Summarize { group, text } => summarize(state, &scope, &group, &text).await,
    };
    answered.unwrap_or_else(|reason| tool_reply(reason, true))
}

async fn worktree(state: &AppState, scope: &Scope, project: &str, branch: Option<&str>, from: &str) -> Result<Value, String> {
    let source = scope.project(&state.automations.conversations, project)?;
    let root = scope::root(source)?;
    let proof = state.sessions.prove(&root).await.map_err(|error| error.to_string())?;
    verify(scope, &proof)?;
    let supplied = scope::Supplied { material: vec![(source.owner().to_owned(), root.clone())], ..Default::default() };
    if !state.assistants.supply(scope, supplied).await.map_err(|error| error.to_string())? { return Err(CHANGED.to_owned()); }
    state.projects.open(&root.to_string_lossy())?;
    let id = state.runs.create_worktree(project, branch, from).await?;
    let projects = state.projects.list();
    let created = projects.iter().find(|project| project.id == id).ok_or("The Worktree Project closed.")?;
    let value = json!({ "project": id, "path": created.path, "branch": branch.unwrap_or(from) });
    Ok(json!({ "content": [{ "type": "text", "text": value.to_string() }], "structuredContent": value, "isError": false }))
}

fn verify(scope: &Scope, proof: &Proof) -> Result<(), String> {
    if let Ok(Origin::Chat(starter)) = scope.origin() && proof.family() != starter.family {
        return Err("That Project is outside this Chat’s repository.".to_owned());
    }
    Ok(())
}

fn find(state: &AppState, scope: &Scope, id: &str) -> Result<Linked, String> {
    state.assistants.admitted_linked(scope, true).into_iter().map(|(_, linked)| linked).find(|linked| linked.id == id).ok_or_else(|| UNKNOWN.to_owned())
}

/// Its state in a sentence for an Agent.
fn described(state: &AppState, linked: &Linked) -> String {
    let problem = linked.problem.as_deref();
    let mut text = match state.assistants.progress(linked) {
        Standing::Queued => problem.map_or_else(|| format!("queued until fewer than {LIMIT} Linked Chats are at work"), |problem| format!("queued: {problem}")),
        Standing::Starting => "starting".to_owned(),
        Standing::Working => "working".to_owned(),
        Standing::Waiting(why) => why.map_or_else(|| "waiting for the user".to_owned(), |why| format!("waiting for the user: {why}")),
        Standing::TurnEnded { failed: Some(why) } => format!("stopped: {why}"),
        Standing::TurnEnded { failed: None } => problem.map_or_else(|| "turn ended".to_owned(), str::to_owned),
        Standing::Closed { unfinished } => format!("closed{}", unfinished.map_or_else(String::new, |why| format!(" with its work incomplete: {why}"))),
        Standing::Never => match linked.state {
            State::Cancelled => "cancelled by the user before it started".to_owned(),
            State::Withdrawn => "withdrawn, as the user excluded a Project".to_owned(),
            _ => format!("never started: {}", problem.unwrap_or("its Agent stopped")),
        },
    };
    if linked.direction == Direction::User { text.push_str("; the user directs it now"); }
    for direction in &linked.directions {
        text.push_str(match direction.state {
            Progress::Asking => "; the user hasn't allowed reopening it for your message yet",
            Progress::Queued => "; a follow-up waits",
            Progress::Uncertain => "; a follow-up may not have arrived",
        });
        if let Some(problem) = &direction.problem { text.push_str(&format!(": {problem}")); }
    }
    if let Some(why) = &linked.refused { text.push_str(&format!("; the last follow-up wasn't sent, as {why}")); }
    text
}

fn line(state: &AppState, linked: &Linked) -> String {
    let title = linked.source.as_ref().map_or_else(|| linked.title.clone(), |source| briefing::linked(&linked.title, source));
    let place = state.assistants.current(linked).map(|chat| chat.cwd).or_else(|| linked.checkout.as_ref().map(PathBuf::from)).filter(|place| *place != Path::new(&linked.path));
    let moved = place.map_or_else(String::new, |place| format!(", now in {}", place.display()));
    let settings = [Some(linked.rig.as_str()), linked.model.as_deref(), linked.effort.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" ");
    format!("{title} · linked {} · {}{moved} · {settings} · {}", linked.id, linked.path, described(state, linked))
}

fn list(state: &AppState, scope: &Scope) -> String {
    let mut linked = state.assistants.admitted_linked(scope, true);
    linked.sort_by_key(|(_, linked)| (state.assistants.rests(linked), Reverse(linked.created)));
    let mut text = format!("At most {LIMIT} work at once, including nested Linked Chats.\n");
    for (thread, linked) in linked.iter().take(LISTED) { text.push_str(&format!("- {} · {thread}\n", line(state, linked))); }
    if linked.is_empty() { text.push_str("No Linked Chats.\n"); }
    if linked.len() > LISTED { text.push_str(&format!("{} older ones aren't listed.\n", linked.len() - LISTED)); }
    text
}

async fn read(state: &AppState, scope: &Scope, id: &str, before: Option<usize>) -> Result<Value, String> {
    let linked = find(state, scope, id)?;
    let mut text = format!("{}\n", line(state, &linked));
    let source = state.assistants.current(&linked).map(|chat| chat.session_key().map_or(Source::Chat(chat.id), Source::Session)).or_else(|| linked.found());
    let Some(source) = source.filter(|_| linked.state == State::Started) else { return Ok(tool_reply(text, false)) };
    let (messages, supplied) = home::messages(state, scope, source, before, MESSAGE_CHARS).await?;
    if !state.assistants.supply(scope, supplied).await.map_err(|error| error.to_string())? { return Err(CHANGED.to_owned()); }
    text.push_str(&format!("\n{messages}"));
    Ok(tool_reply(text, false))
}

/// Checks a task as far as that can be done before its Chat exists.
async fn prepare(state: &AppState, scope: &Scope, task: Task) -> Result<(Linked, String), String> {
    let (title, text) = (task.title.split_whitespace().collect::<Vec<_>>().join(" "), task.text.trim().to_owned());
    if title.is_empty() || title.chars().count() > TITLE_CHARS || text.is_empty() || text.chars().count() > TEXT_CHARS {
        return Err("Provide a short title, and the opening message the Project's Agent should get.".to_owned());
    }
    let project = scope.project(&state.automations.conversations, &task.project)?;
    let root = scope::root(project)?;
    let rig = state.assistants.rig(&task.rig).map_err(|error| error.to_string())?;
    let (model, effort) = choose(state, &rig, task.model.as_deref(), task.effort.as_deref()).await?;
    let proof = state.sessions.prove(&root).await.map_err(|error| error.to_string())?;
    verify(scope, &proof)?;
    let linked = Linked {
        id: new_id(), title, project: project.id.clone(), path: project.path.clone(), checkout: None, rig: rig.name, model, effort, state: State::Queued, problem: None,
        direction: Direction::Assistant, directions: Vec::new(), unfinished: None, authority: 0, refused: None, chat_id: None, sessions: Vec::new(), source: None, created: now(), owner: project.owner().to_owned(), proof: Some(proof),
    };
    Ok((linked, text))
}

/// Queues a prepared Linked Chat, unless what its Assistant may read changed, and starts it if there is room.
async fn begin(state: &AppState, origin: Origin, linked: Linked, text: String) -> Result<(), String> {
    let (id, path) = (linked.id.clone(), linked.path.clone());
    if !state.assistants.queue(origin, linked, text).await.map_err(|error| error.to_string())? { return Err(CHANGED.to_owned()); }
    if let Err(reason) = state.projects.open(&path) {
        state.assistants.advance(&id, State::Queued, State::Failed, Some(reason)).await.map_err(|error| error.to_string())?;
    }
    state.assistants.admit().await.map_err(|error| error.to_string())
}

/// Offers what a Temporary Thread would start for the user to review.
async fn offer(state: &AppState, scope: &Scope, task: Task) -> Result<Value, String> {
    let (linked, text) = prepare(state, scope, task).await?;
    let task = Task { project: linked.project, title: linked.title, text, rig: linked.rig, model: linked.model, effort: linked.effort };
    let fingerprint = files::hash(super::proof_text(linked.proof.as_ref().unwrap()).as_bytes());
    let value = copies::offer(&copies::Task::Linked { path: linked.path, fingerprint, task });
    Ok(json!({ "content": [{ "type": "text", "text": value.to_string() }], "structuredContent": value, "isError": false }))
}

/// Starts what the user accepted from a Temporary Thread for an ordinary one, as if that had asked for it.
pub async fn keep(state: &AppState, id: String, assistant: &Assistant, thread: &Thread, path: &str, fingerprint: &str, task: Task) -> Result<(), String> {
    let scope = state.assistants.whole(assistant).await?;
    let (linked, text) = prepare(state, &scope, task).await?;
    if linked.path != path || linked.proof.as_ref().is_none_or(|proof| files::hash(super::proof_text(proof).as_bytes()) != fingerprint) {
        return Err("That Project moved or changed since you saw this. Ask again.".to_owned());
    }
    // One Device at a time, so that two can't both start it.
    let _opening = state.assistants.opening.lock().await;
    if state.assistants.consult(|db| db.query_row("SELECT EXISTS (SELECT 1 FROM linked_chats WHERE id = ?)", [&id], |row| row.get(0))).map_err(|error| error.to_string())? { return Err(copies::KEPT.to_owned()); }
    begin(state, Origin::Thread(thread.id.clone(), assistant.scope_revision), Linked { id, ..linked }, text).await
}

async fn start(state: &AppState, scope: &Scope, task: Task) -> Result<Value, String> {
    let (linked, text) = prepare(state, scope, task).await?;
    let id = linked.id.clone();
    let mut changed = state.assistants.subscribe();
    begin(state, scope.origin()?, linked, text).await?;
    let linked = loop {
        let linked = find(state, scope, &id)?;
        if !matches!(linked.state, State::Starting | State::Opening) { break linked; }
        changed.changed().await.map_err(|error| error.to_string())?;
    };
    let status = match linked.state {
        State::Queued => format!("{}. It starts by itself, so don't start it again.", described(state, &linked)),
        State::Started => "Started in its own Chat, which the user can see. It works on its own from here.".to_owned(),
        _ => described(state, &linked),
    };
    let link = linked.source.as_ref().map(|source| briefing::linked(&linked.title, source));
    let value = json!({ "linked": id, "title": linked.title, "project": briefing::name(&linked.path), "status": status, "link": link });
    Ok(json!({ "content": [{ "type": "text", "text": value.to_string() }], "structuredContent": value, "isError": false }))
}

async fn follow_up(state: &AppState, scope: &Scope, id: &str, text: &str, resume: bool) -> Result<Value, String> {
    let (linked, text) = (find(state, scope, id)?, text.trim());
    if text.is_empty() || text.chars().count() > TEXT_CHARS { return Err(format!("Provide `text` of 1 to {TEXT_CHARS} characters.")); }
    state.assistants.follow_up(scope, &linked, text.to_owned(), resume).await?;
    let linked = find(state, scope, id)?;
    if !resume { return Ok(tool_reply(line(state, &linked), false)); }
    let value = json!({ "linked": id, "title": linked.title, "status": described(state, &linked) });
    Ok(json!({ "content": [{ "type": "text", "text": value.to_string() }], "structuredContent": value, "isError": false }))
}

async fn summarize(state: &AppState, scope: &Scope, group: &[String], request: &str) -> Result<Value, String> {
    let request = request.trim();
    if group.is_empty() || group.len() > GROUP { return Err(format!("Name 1 to {GROUP} Linked Chats in `group`.")); }
    if request.is_empty() || request.chars().count() > TEXT_CHARS { return Err("Say in `text` what the user wants to know.".to_owned()); }
    let linked = group.iter().map(|id| find(state, scope, id)).collect::<Result<Vec<_>, _>>()?;
    let text = match state.assistants.summarize(scope, linked, request.to_owned()).await? {
        Some(settled) => format!("All of them have settled already, so you won't be asked again. Inspect them and write the summary now.\n{}", settled.join("\n")),
        None => "You get one message once all of them have settled. End your turn instead of waiting for it.".to_owned(),
    };
    Ok(tool_reply(text, false))
}

/// Waits until one of the Thread's Linked Chats that is under way rests, or the calling turn ends.
async fn watch(state: &AppState, scope: &Scope, caller: &Chat, only: Option<String>) -> Result<Value, String> {
    if let Some(id) = &only { find(state, scope, id)?; }
    let (mut lifecycle, mut changed) = (state.chats.lifecycle(), state.assistants.subscribe());
    let watched = |all: bool| state.assistants.admitted_linked(scope, all).into_iter().map(|(_, linked)| linked);
    let under_way: Vec<_> = watched(only.is_some()).filter(|linked| only.as_ref().is_none_or(|only| *only == linked.id) && !state.assistants.rests(linked)).map(|linked| linked.id).collect();
    if under_way.is_empty() { return Ok(tool_reply(format!("Nothing is under way.\n{}", list(state, scope)), false)); }
    let nested = matches!(scope.origin()?, Origin::Chat(starter) if starter.id != starter.tree);
    loop {
        let work: Vec<_> = watched(true).filter(|linked| under_way.contains(&linked.id)).collect();
        if work.len() != under_way.len() { return Err(CHANGED.to_owned()); }
        if nested && work.iter().all(|linked| linked.state == State::Queued) {
            return Ok(tool_reply("Your turn takes a place in the queue. End it so the queued work can start.", false));
        }
        let rested: Vec<_> = work.into_iter().filter(|linked| state.assistants.rests(linked)).collect();
        if !rested.is_empty() { return Ok(tool_reply(rested.iter().map(|linked| line(state, linked)).collect::<Vec<_>>().join("\n"), false)); }
        tokio::select! {
            event = lifecycle.recv() => match event {
                Ok(Lifecycle::Status(id, Status::Done)) if id == caller.id => return Err("Stopped watching.".to_owned()),
                Ok(Lifecycle::Ended(chat)) if chat.id == caller.id => return Err("Stopped watching.".to_owned()),
                Err(RecvError::Closed) => return Err("Stopped watching.".to_owned()),
                _ => {}
            },
            open = changed.changed() => open.map_err(|error| error.to_string())?,
        }
    }
}

/// The card a started, queued or reopened Linked Chat shows in its Thread.
pub fn item(result: &Value) -> Option<Item> {
    #[derive(Deserialize)]
    struct Shown { linked: String, title: String }
    let Some(Shown { linked: id, title }) = structured(result) else { return copies::item(result) };
    is_id(&id).then_some(Item::Linked { id, title })
}

fn known(state: &AppState, id: &str) -> Result<(), Failure> {
    state.assistants.roster().find(id).map(|_| ()).ok_or((StatusCode::NOT_FOUND, "This Linked Chat is no longer recorded.".to_owned()))
}

#[derive(Serialize)]
pub struct Opening {
    text: String,
}

/// The exact opening message, which a card shows on demand.
pub async fn inspect(Extract(state): Extract<AppState>, Param(id): Param<String>) -> Result<Json<Opening>, Failure> {
    known(&state, &id)?;
    let text = state.assistants.db.lock().unwrap().query_row("SELECT opening FROM linked_chats WHERE id = ?", [&id], |row| row.get(0)).optional()
        .map_err(|error| files::failure(io::Error::other(error)))?.unwrap_or_default();
    Ok(Json(Opening { text }))
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
pub enum Action {
    /// Takes it out of the queue.
    Cancel {},
    /// Has the user direct it, or its Assistant again.
    Direct { to: Direction },
    /// Reopens it for one message its Assistant asked to send.
    Allow { direction: String },
    /// Drops one message that waits for it.
    Discard { direction: String },
}

pub async fn act(Extract(state): Extract<AppState>, Param(id): Param<String>, Json(action): Json<Action>) -> Result<StatusCode, Failure> {
    known(&state, &id)?;
    match action {
        Action::Cancel {} => if !state.assistants.advance(&id, State::Queued, State::Cancelled, None).await.map_err(files::failure)? {
            return Err((StatusCode::CONFLICT, "This Linked Chat already left the queue.".to_owned()));
        },
        Action::Direct { to } => state.assistants.hand(&id, to).await?,
        Action::Allow { direction } => state.assistants.allow(&id, &direction).await?,
        Action::Discard { direction } => state.assistants.drop_direction(&id, &direction).await?,
    }
    Ok(StatusCode::NO_CONTENT)
}
