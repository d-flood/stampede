//! Copies: one task that a Temporary Thread's Agent words for keeping, of which nothing is recorded unless the user accepts it.

use axum::{Json, extract::{Path as Param, State}, http::StatusCode};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Assistants, is_id, linked, new_id};
use crate::{AppState, automations::{delivery::{Kind, Place}, schedule::Trigger}, chats::{Item, structured}, files::{self, Failure}};

const UNKNOWN: &str = "This isn’t something to keep.";
pub const KEPT: &str = "Another Device already kept this.";

/// All of a Temporary Thread that lasts, as the user reviews it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Task {
    /// Kept as an Automation that still needs the user's approval.
    Reminder { message: String, trigger: Trigger },
    /// `path` is where the user saw that its Project is.
    Linked { path: String, #[serde(default)] fingerprint: String, task: linked::Task },
}

#[derive(Deserialize)]
struct Offer {
    copy: String,
    task: Task,
}

/// Offers a task for the user to review, which leaves nothing behind but the Agent's own record of this call.
pub fn offer(task: &Task) -> Value {
    json!({ "copy": new_id(), "task": task, "status": "Nothing is kept or started yet. The user sees exactly this on a card and decides whether and where to keep it." })
}

pub fn item(result: &Value) -> Option<Item> {
    let Offer { copy: id, task } = structured(result)?;
    is_id(&id).then_some(Item::Copy { id, task })
}

/// What a kept task is recorded under, from which its Temporary Thread can't be found.
fn record(copy: &str) -> Result<String, Failure> {
    if !is_id(copy) { return Err((StatusCode::NOT_FOUND, UNKNOWN.to_owned())); }
    Ok(files::hash(format!("copy:{copy}").as_bytes())[..16].to_owned())
}

/// What an offer became.
#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kept {
    Reminder(String),
    Linked(String),
}

impl Assistants {
    fn started(&self, id: &str) -> rusqlite::Result<bool> {
        self.consult(|db| db.query_row("SELECT 1 FROM linked_chats WHERE id = ?", [id], |_| Ok(())).optional()).map(|found| found.is_some())
    }
}

pub async fn inspect(State(state): State<AppState>, Param(id): Param<String>) -> Result<Json<Option<Kept>>, Failure> {
    let id = record(&id)?;
    if state.assistants.started(&id).map_err(|error| files::failure(std::io::Error::other(error)))? { return Ok(Json(Some(Kept::Linked(id)))); }
    Ok(Json(state.automations.keeps(id.clone()).await?.then_some(Kept::Reminder(id))))
}

/// What the user accepts, word for word, and the ordinary Thread it goes to. A reminder goes to the Devices without one.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Accepted {
    assistant: String,
    thread: Option<String>,
    task: Task,
}

pub async fn keep(State(state): State<AppState>, Param(id): Param<String>, Json(Accepted { assistant, thread, task }): Json<Accepted>) -> Result<Json<Kept>, Failure> {
    let conflict = |reason: String| (StatusCode::CONFLICT, reason);
    let id = record(&id)?;
    let assistant = state.assistants.list().iter().find(|other| other.id == assistant).cloned()
        .ok_or_else(|| conflict(state.assistants.off(&assistant).unwrap_or_else(|| "This Assistant is no longer set up.".to_owned())))?;
    let thread = match thread {
        Some(id) => Some(assistant.threads.iter().find(|thread| thread.id == id && !thread.temporary).ok_or_else(|| conflict(state.assistants.missing(&id)))?),
        None => None,
    };
    match (task, thread) {
        (Task::Reminder { message, trigger }, thread) => {
            state.automations.keep(id.clone(), &assistant, message, trigger, thread.map(|thread| Place::new(Kind::Thread, thread.id.clone()))).await?;
            Ok(Json(Kept::Reminder(id)))
        }
        (Task::Linked { path, fingerprint, task }, Some(thread)) => {
            linked::keep(&state, id.clone(), &assistant, thread, &path, &fingerprint, task).await.map_err(conflict)?;
            Ok(Json(Kept::Linked(id)))
        }
        (Task::Linked { .. }, None) => Err(conflict("Choose the Thread that keeps this Linked Chat.".to_owned())),
    }
}
