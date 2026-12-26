//! Which checkout each Thread of a Project assistant works in, proven to still be the one the user chose.

use std::{io, path::Path, sync::Arc};

use axum::{Json, extract::{Path as Param, State}, http::StatusCode};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, params, types::Type};
use serde::{Deserialize, Serialize};

use super::{Assistant, Assistants, BUSY, DIR, HOME, Thread};
use crate::{AppState, chats::sessions::{Lost, Proof}, files::{self, Failure}};

const FAMILY: &str = "project:";
const CLOSED: &str = "This Project is no longer open.";
const MOVED: &str = "That checkout changed since you looked. Choose again.";

pub(super) const TABLES: &str = "
    ALTER TABLE assistants ADD COLUMN project TEXT;
    ALTER TABLE drafts ADD COLUMN proof TEXT;";

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Target {
    /// The Project at its path, whether or not that is open.
    pub project: String,
    #[serde(skip)]
    pub proof: Proof,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lost: Option<Lost>,
}

pub(super) fn stored(row: &Row, column: usize) -> rusqlite::Result<Option<Proof>> {
    row.get::<_, Option<String>>(column)?.map(|text| serde_json::from_str(&text)).transpose()
        .map_err(|error| rusqlite::Error::FromSqlConversionFailure(column, Type::Text, Box::new(error)))
}

pub(super) fn text(proof: &Proof) -> String {
    serde_json::to_string(proof).expect("a proof serializes to JSON")
}

impl Target {
    pub(super) fn of(proof: Proof, host: &str) -> Self {
        Self { project: proof.id(), path: proof.path.to_string_lossy().into_owned(), lost: proof.lost(host), proof }
    }
}

/// Whether the Thread a Chat holds may not act, by the Host's own record of its target.
pub fn lost(data_dir: &Path, host: &str, chat: &str) -> rusqlite::Result<bool> {
    let db = Connection::open_with_flags(data_dir.join(DIR).join("assistants.sqlite"), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(std::time::Duration::from_secs(1))?;
    let proof = db.query_row("SELECT target_project FROM threads WHERE chat = ?", [chat], |row| stored(row, 0)).optional()?.flatten();
    Ok(proof.is_some_and(|proof| proof.lost(host).is_some()))
}

impl Assistant {
    pub fn is_home(&self) -> bool {
        self.scope == HOME
    }

    /// The repository or plain folder it is for, unless it is Home.
    pub fn family(&self) -> Option<&str> {
        self.scope.strip_prefix(FAMILY)
    }

    /// What to call it in a sentence.
    pub fn called(&self) -> String {
        self.project.as_ref().map_or("Home".to_owned(), |path| format!("the {} assistant", super::briefing::name(path)))
    }
}

/// The scope of a Project's assistant, which is a different one for every repository and plain folder.
pub(super) fn scope(proof: &Proof) -> String {
    format!("{FAMILY}{}", proof.family())
}

/// Every scope under which a Project's assistant may be set up.
pub(super) fn scopes(proof: &Proof) -> Vec<String> {
    std::iter::once(scope(proof)).chain(proof.origin().map(|origin| format!("{FAMILY}{origin}"))).collect()
}

impl Assistants {
    pub(super) fn host(&self) -> &str {
        self.sessions.host()
    }

    pub(super) async fn prove(&self, project: &str) -> io::Result<Proof> {
        let path = self.sessions.opened().borrow().iter().find(|open| open.id == project).map(|open| open.path.clone()).ok_or_else(|| io::Error::other(CLOSED))?;
        self.sessions.prove(Path::new(&path)).await
    }

    /// The assistant of an open Project, if the user has set one up.
    pub async fn locate(&self, project: &str) -> io::Result<Option<Assistant>> {
        let proof = self.prove(project).await?;
        let find = |scope: &str| self.list().iter().find(|assistant| assistant.scope == scope).cloned();
        let scope = scope(&proof);
        if let Some(found) = find(&scope) { return Ok(Some(found)); }
        let Some(found) = proof.origin().and_then(|origin| find(&format!("{FAMILY}{origin}"))) else { return Ok(None) };
        let (id, next) = (found.id, scope.clone());
        self.write(move |db| db.execute("UPDATE assistants SET scope = ? WHERE id = ?", [next, id]).map(|_| ())).await?;
        Ok(find(&scope))
    }

    /// Checks every Thread's target again, telling Devices of any that was lost or came back, and lets those that came back go on.
    pub async fn recheck(&self) -> io::Result<()> {
        let lost = |assistants: &[Assistant]| assistants.iter().flat_map(|assistant| &assistant.threads)
            .filter(|thread| thread.target.as_ref().is_some_and(|target| target.lost.is_some())).filter_map(|thread| thread.chat_id.clone()).collect::<Vec<_>>();
        let before = lost(&self.list());
        self.write(|_| Ok(())).await?;
        let after = lost(&self.list());
        for chat in before.iter().filter(|chat| !after.contains(chat)) { self.chats.release(chat); }
        Ok(())
    }

    /// Refuses to act for a Thread whose target is not the checkout it was.
    pub fn steady(&self, thread: &Thread) -> Result<(), String> {
        let lost = thread.target.as_ref().and_then(|target| Some((target, target.proof.lost(self.host())?)));
        lost.map_or(Ok(()), |(target, lost)| Err(format!("{} The user must choose a target for this Thread before it can go on.", lost.reason(Path::new(&target.path)))))
    }

    async fn candidates(&self, thread: &str) -> io::Result<(Thread, Proof, Vec<Proof>)> {
        let (assistant, thread) = self.thread(thread).ok_or_else(|| io::Error::other(self.missing(thread)))?;
        let (Some(family), Some(target)) = (assistant.family(), &thread.target) else { return Err(io::Error::other("Home's Threads have no target.")) };
        let proof = target.proof.clone();
        let found = self.sessions.relatives(family, &proof).await;
        Ok((thread, proof, found))
    }

    /// Points a Thread at the checkout `token` names, if that and the one it leaves are still what the user saw.
    async fn retarget(&self, thread: &str, token: &str) -> io::Result<()> {
        let _opening = self.opening.lock().await;
        let (thread, from, found) = self.candidates(thread).await?;
        let to = found.into_iter().find(|to| self::token(&from, to) == token).ok_or_else(|| io::Error::other(MOVED))?;
        if thread.chat_id.as_ref().is_some_and(|chat| self.chats.running(chat)) { return Err(io::Error::other(BUSY)); }
        let (id, from, to) = (thread.id, text(&from), text(&to));
        let changed = self.write(move |db| Ok(db.execute("UPDATE threads SET target_project = ? WHERE id = ? AND target_project = ?", params![to, id, from])? > 0)).await?;
        if !changed { return Err(io::Error::other(MOVED)); }
        if let Some(chat) = &thread.chat_id { self.chats.release(chat); }
        Ok(())
    }

    /// Follows the open Projects, as opening, closing or deleting one can show that a target changed.
    pub(super) fn follow_projects(self: &Arc<Self>) {
        let (assistants, mut projects) = (Arc::clone(self), self.sessions.opened());
        tokio::spawn(async move {
            while projects.changed().await.is_ok() {
                if let Err(error) = assistants.recheck().await { eprintln!("cannot check the targets of Threads: {error}"); }
                assistants.admit_or_log().await;
            }
        });
    }
}

fn token(from: &Proof, to: &Proof) -> String {
    files::hash(format!("{}\0{}", text(from), text(to)).as_bytes())
}

fn conflict(error: io::Error) -> Failure {
    (StatusCode::CONFLICT, error.to_string())
}

#[derive(Serialize)]
pub struct Located {
    /// Its repository's main checkout, or the folder itself.
    path: String,
    /// The user may have turned it off.
    assistant: Option<String>,
}

pub async fn locate(State(state): State<AppState>, Param(project): Param<String>) -> Result<Json<Located>, Failure> {
    let proof = state.assistants.prove(&project).await.map_err(conflict)?;
    let found = state.assistants.locate(&project).await.map_err(conflict)?;
    Ok(Json(Located { path: proof.main().to_string_lossy().into_owned(), assistant: found.map(|assistant| assistant.id).or_else(|| state.assistants.away(&proof)) }))
}

/// A checkout the user may point a Thread at.
#[derive(Serialize)]
pub struct Choice {
    project: String,
    path: String,
    token: String,
    /// Whether it is the Thread's present target, wherever that is now.
    same: bool,
}

pub async fn choices(State(state): State<AppState>, Param(thread): Param<String>) -> Result<Json<Vec<Choice>>, Failure> {
    let (_, from, found) = state.assistants.candidates(&thread).await.map_err(conflict)?;
    let mut choices: Vec<_> = found.iter().map(|to| Choice { project: to.id(), path: to.path.to_string_lossy().into_owned(), token: token(&from, to), same: from.same(to) }).collect();
    choices.sort_by(|a, b| b.same.cmp(&a.same).then_with(|| a.path.cmp(&b.path)));
    Ok(Json(choices))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chosen {
    token: String,
}

pub async fn choose(State(state): State<AppState>, Param(thread): Param<String>, Json(chosen): Json<Chosen>) -> Result<StatusCode, Failure> {
    state.assistants.retarget(&thread, &chosen.token).await.map(|()| StatusCode::NO_CONTENT).map_err(conflict)
}
