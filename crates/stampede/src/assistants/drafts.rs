//! Chat drafts: work an Assistant suggests for a Project, which begins only if the user opens and sends it.

use std::{io, path::Path};

use axum::{Json, extract::{Path as Param, State}, http::StatusCode};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::{Assistants, now, new_id, scope::{self, Scope}};
use crate::{AppState, chats::{Item, structured, sessions::{Known, Proof}}, files::{self, Failure}};

pub const HIDDEN: &str = "Remove hidden or direction-changing characters from the draft.";
pub const TITLE_CHARS: usize = 120;
pub const TEXT_CHARS: usize = 20_000;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Status {
    Open,
    /// The user put it in the Composer of a new Chat.
    Opened,
    Cancelled,
    /// The user excluded a Project it came from or was for.
    Withdrawn,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Draft {
    id: String,
    project: String,
    path: String,
    title: String,
    text: String,
    status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    chat_id: Option<String>,
    /// Which directory it was written for.
    #[serde(skip)]
    proof: Option<Proof>,
}

impl Assistants {
    /// Keeps a draft for the user to review, or refuses if the exclusions changed since its scope was read.
    pub async fn propose(&self, scope: &Scope, project: &Known, proof: Proof, title: String, text: String) -> io::Result<Option<String>> {
        let Some((thread, revision)) = scope.asker() else { return Ok(None) };
        let (id, thread, project) = (new_id(), thread.to_owned(), project.clone());
        self.write(move |db| {
            if !scope::unchanged(db, &thread, revision)? { return Ok(None); }
            db.execute("INSERT INTO drafts(id, thread, project, path, proof, title, text, status, created) VALUES (?, ?, ?, ?, ?, ?, ?, 'open', ?)",
                params![id, thread, project.parent.as_ref().unwrap_or(&project.id), project.path, super::proof_text(&proof), title, text, now()])?;
            Ok(Some(id))
        }).await
    }

    fn draft(&self, id: &str) -> rusqlite::Result<Option<Draft>> {
        self.db.lock().unwrap().query_row("SELECT id, project, path, title, text, status, chat, proof FROM drafts WHERE id = ?", [id], |row| Ok(Draft {
            id: row.get(0)?, project: row.get(1)?, path: row.get(2)?, title: row.get(3)?, text: row.get(4)?,
            status: match row.get::<_, String>(5)?.as_str() {
                "open" => Status::Open,
                "opened" => Status::Opened,
                "cancelled" => Status::Cancelled,
                _ => Status::Withdrawn,
            },
            chat_id: row.get(6)?,
            proof: super::stored_proof(row, 7)?,
        })).optional()
    }

    async fn settle(&self, id: &str, status: &'static str, chat: Option<String>, text: Option<String>) -> io::Result<bool> {
        let id = id.to_owned();
        self.write(move |db| {
            let settled = db.execute("UPDATE drafts SET status = ?, chat = ?, text = COALESCE(?, text) WHERE id = ? AND status = 'open'", params![status, chat, text, id])? > 0;
            if settled { db.execute("UPDATE assistants SET drafted = drafted + 1 WHERE id = (SELECT assistant FROM threads WHERE id = (SELECT thread FROM drafts WHERE id = ?))", [id])?; }
            Ok(settled)
        }).await
    }
}

/// What the user asks of a draft they reviewed.
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
pub enum Action {
    /// Puts the text, as the user left it, in the Composer of a new Chat in the Project.
    Open { rig: String, text: String },
    Cancel {},
}

fn found(state: &AppState, id: &str) -> Result<Draft, Failure> {
    state.assistants.draft(id).map_err(|error| files::failure(io::Error::other(error)))?.ok_or((StatusCode::NOT_FOUND, "This draft no longer exists.".to_owned()))
}

pub async fn inspect(State(state): State<AppState>, Param(id): Param<String>) -> Result<Json<Draft>, Failure> {
    found(&state, &id).map(Json)
}

pub async fn act(State(state): State<AppState>, Param(id): Param<String>, Json(action): Json<Action>) -> Result<Json<Draft>, Failure> {
    let conflict = |reason: &str| (StatusCode::CONFLICT, reason.to_owned());
    // One Device at a time, so two can't each open a Chat from the same draft.
    let _opening = state.assistants.opening.lock().await;
    let draft = found(&state, &id)?;
    if draft.status != Status::Open { return Ok(Json(draft)); }
    match action {
        Action::Cancel {} => { state.assistants.settle(&id, "cancelled", None, None).await.map_err(files::failure)?; }
        Action::Open { rig, text } => {
            if text.trim().is_empty() || text.chars().count() > TEXT_CHARS { return Err(conflict("Write what the new Chat should start with.")); }
            if text.chars().any(super::integrations::deceptive) { return Err(conflict(HIDDEN)); }
            let rig = state.assistants.rig(&rig).map_err(files::failure)?;
            if let Some(lost) = draft.proof.as_ref().and_then(|proof| proof.lost(state.assistants.host())) {
                return Err(conflict(&format!("{} Ask for a new draft.", lost.reason(Path::new(&draft.path)))));
            }
            let root = scope::root(&Known { id: draft.project.clone(), path: draft.path.clone(), parent: None }).map_err(|reason| conflict(&reason))?;
            let (project, _) = state.projects.open(&draft.path).map_err(|reason| conflict(&reason))?;
            let chat = state.chats.create_drafted(project, &root, &rig, text.clone()).await.map_err(files::failure)?;
            let settled = state.assistants.settle(&id, "opened", Some(chat.id.clone()), Some(text)).await;
            if !matches!(settled, Ok(true)) { state.chats.close(&chat.id); }
            settled.map_err(files::failure)?;
        }
    }
    found(&state, &id).map(Json)
}

/// The card a draft's result shows in its transcript.
pub fn item(result: &serde_json::Value) -> Option<Item> {
    #[derive(Deserialize)]
    struct Proposed { draft: String, title: String }
    let Proposed { draft: id, title } = structured(result)?;
    (id.len() == 16 && id.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(Item::Draft { id, title })
}
