//! Who an Assistant is: the texts the user wrote or approved, the files that mirror them, and what each Thread's Agent gets of it all.

use std::{collections::HashMap, fs, io::{self, Read, Write}, path::{Path, PathBuf}, sync::Arc};

use axum::{Json, extract::{Path as Param, Query, State}, http::StatusCode};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

use super::{Assistants, integrations::{Whose, deceptive, keeper}, meaning::{self, Reason}, memory::{self, Evidence, Fact, refuse, settled}, new_id, now, private_dir, recall::{self, Recollection}, scope, target};
use crate::{AppState, chats::{self, Chat}, files::{self, Failure}, holder::Owner, templates};

pub const MEMORY: &str = "MEMORY.md";
pub const CHARS: usize = 8000;
pub const REASON_CHARS: usize = 300;
const FILE_BYTES: u64 = 256 * 1024;

const STALE: &str = "This changed since you opened it. Compare it with what it says now, then try again.";
const OUTSIDE: &str = "This file was also changed outside Stampede. Review that change first.";
const SETTLED: &str = "This proposal was already decided or replaced.";

pub(super) const TABLES: &str = "
    CREATE TABLE documents (
        assistant TEXT NOT NULL REFERENCES assistants(id), role TEXT NOT NULL, content TEXT NOT NULL, revision INTEGER NOT NULL, updated INTEGER NOT NULL,
        PRIMARY KEY (assistant, role)
    );
    CREATE TABLE identity_files (
        assistant TEXT NOT NULL REFERENCES assistants(id), file TEXT NOT NULL, written TEXT NOT NULL,
        PRIMARY KEY (assistant, file)
    );
    CREATE TABLE identity_proposals (
        id TEXT PRIMARY KEY, assistant TEXT NOT NULL REFERENCES assistants(id), role TEXT NOT NULL, content TEXT NOT NULL, reason TEXT NOT NULL,
        source TEXT NOT NULL REFERENCES sources(id), label TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'open', created INTEGER NOT NULL
    );
    CREATE UNIQUE INDEX open_identity_proposal ON identity_proposals(assistant, role) WHERE status = 'open';";

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Soul,
    User,
    Agents,
}

impl Role {
    const ALL: [Self; 3] = [Self::Soul, Self::User, Self::Agents];

    pub(super) fn file(self) -> &'static str {
        match self {
            Self::Soul => "SOUL.md",
            Self::User => "USER.md",
            Self::Agents => "AGENTS.md",
        }
    }

    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Soul => "Personality",
            Self::User => "Your preferences",
            Self::Agents => "Operating instructions",
        }
    }

    pub(super) fn of(file: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|role| role.file() == file)
    }
}

/// What the user approved for a role, and its revision, which is 0 until they first write it.
fn approved(db: &Connection, assistant: &str, role: Role) -> rusqlite::Result<(String, i64)> {
    Ok(db.query_row("SELECT content, revision FROM documents WHERE assistant = ? AND role = ?", params![assistant, role.file()], |row| Ok((row.get(0)?, row.get(1)?))).optional()?.unwrap_or_default())
}

/// What a file holds in place of what Stampede last wrote there.
pub(super) enum Found {
    Text(String),
    Unreadable,
}

impl Found {
    pub(super) fn digest(&self) -> String {
        match self {
            Self::Text(text) => files::hash(text.as_bytes()),
            Self::Unreadable => "unreadable".to_owned(),
        }
    }

    pub(super) fn text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            Self::Unreadable => None,
        }
    }
}

fn load(path: &Path) -> Option<Found> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        Ok(metadata) if metadata.is_file() && metadata.len() <= FILE_BYTES => {}
        _ => return Some(Found::Unreadable),
    }
    let mut text = String::new();
    let read = fs::File::open(path).and_then(|file| file.take(FILE_BYTES).read_to_string(&mut text));
    Some(if read.is_ok() { Found::Text(text) } else { Found::Unreadable })
}

pub(super) fn written(db: &Connection, assistant: &str, file: &str) -> rusqlite::Result<Option<String>> {
    db.query_row("SELECT written FROM identity_files WHERE assistant = ? AND file = ?", [assistant, file], |row| row.get(0)).optional()
}

fn record(db: &Connection, assistant: &str, file: &str, text: &str) -> rusqlite::Result<()> {
    db.execute("INSERT INTO identity_files(assistant, file, written) VALUES (?, ?, ?) ON CONFLICT(assistant, file) DO UPDATE SET written = excluded.written", [assistant, file, text]).map(|_| ())
}

/// An edit made to a file outside Stampede that the user has yet to decide on. A deleted file is only missing.
pub(super) fn outside(db: &Connection, dir: &Path, assistant: &str, file: &str, wanted: &str) -> rusqlite::Result<Option<Found>> {
    let Some(found) = load(&dir.join(file)) else { return Ok(None) };
    let ours = match found.text() {
        Some(text) => text == wanted || written(db, assistant, file)?.is_some_and(|written| written == text),
        None => false,
    };
    Ok((!ours).then_some(found))
}

/// Marks an edit outside Stampede as decided on, so the file is written over next.
pub(super) fn settle(db: &Transaction, dir: &Path, assistant: &str, file: &str, found: &Found) -> rusqlite::Result<()> {
    match found {
        Found::Text(text) => record(db, assistant, file, text),
        Found::Unreadable => fs::remove_file(dir.join(file)).or_else(|error| refuse(format!("Stampede can’t replace {file}: {error}"))),
    }
}

fn store(path: &Path, text: &str) -> io::Result<()> {
    // A temporary file is private to its owner.
    let mut file = tempfile::NamedTempFile::new_in(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    file.write_all(text.as_bytes())?;
    file.as_file().sync_all()?;
    file.persist(path).map(|_| ()).map_err(|error| error.error)
}

fn clean(content: &str) -> rusqlite::Result<String> {
    let content = content.replace("\r\n", "\n").trim_end().to_owned();
    if content.chars().count() > CHARS { return refuse(format!("Keep it within {CHARS} characters, as every Thread gets all of it.")); }
    Ok(content)
}

/// Puts the user's text in place of the revision they saw, along with any edit outside Stampede they saw.
fn replace(db: &Transaction, dir: &Path, assistant: &str, role: Role, content: &str, revision: i64, seen: Option<&str>) -> rusqlite::Result<()> {
    let (current, at) = approved(db, assistant, role)?;
    if at != revision { return refuse(STALE); }
    let content = clean(content)?;
    if let Some(found) = outside(db, dir, assistant, role.file(), &file_text(&current))? {
        if seen != Some(found.digest().as_str()) { return refuse(OUTSIDE); }
        settle(db, dir, assistant, role.file(), &found)?;
    }
    db.execute("INSERT INTO documents(assistant, role, content, revision, updated) VALUES (?, ?, ?, ?, ?) ON CONFLICT(assistant, role) DO UPDATE SET content = excluded.content, revision = excluded.revision, updated = excluded.updated",
        params![assistant, role.file(), content, at + 1, now()]).map(|_| ())
}

fn file_text(content: &str) -> String {
    if content.is_empty() { String::new() } else { format!("{content}\n") }
}

#[derive(Serialize)]
struct Edited {
    digest: String,
    /// Absent if the file can't be read as text.
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    diff: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Proposal {
    id: String,
    assistant: String,
    role: Role,
    status: String,
    content: String,
    /// What it would change in the text now approved.
    diff: String,
    reason: String,
    source: String,
    label: String,
    created_at: i64,
}

#[derive(Serialize)]
pub(super) struct Document {
    pub(super) role: Role,
    path: String,
    pub(super) content: String,
    revision: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    outside: Option<Edited>,
    #[serde(skip_serializing_if = "Option::is_none")]
    proposal: Option<Proposal>,
}

fn proposal(db: &Connection, assistant: &str, condition: &str, value: &str) -> rusqlite::Result<Option<Proposal>> {
    let found = db.query_row(&format!("SELECT id, role, status, content, reason, source, label, created FROM identity_proposals WHERE assistant = ? AND {condition}"), [assistant, value], |row| {
        let role: String = row.get(1)?;
        Ok(Role::of(&role).map(|role| Ok::<_, rusqlite::Error>(Proposal {
            id: row.get(0)?, assistant: assistant.to_owned(), role, status: row.get(2)?, content: row.get(3)?, diff: String::new(), reason: row.get(4)?, source: row.get(5)?, label: row.get(6)?, created_at: row.get(7)?,
        })))
    }).optional()?.flatten().transpose()?;
    found.map(|proposal| {
        let (current, _) = approved(db, assistant, proposal.role)?;
        Ok(Proposal { diff: chats::unified(&file_text(&current), &file_text(&proposal.content)), ..proposal })
    }).transpose()
}

/// How many proposals wait for the user's decision.
pub(super) fn waiting(db: &Connection, assistant: &str) -> rusqlite::Result<i64> {
    db.query_row("SELECT COUNT(*) FROM identity_proposals WHERE assistant = ? AND status = 'open'", [assistant], |row| row.get(0))
}

pub(super) fn documents(db: &Connection, dir: &Path, assistant: &str, mut outside: HashMap<&'static str, Found>) -> rusqlite::Result<Vec<Document>> {
    Role::ALL.into_iter().map(|role| {
        let (content, revision) = approved(db, assistant, role)?;
        let edited = outside.remove(role.file()).map(|found| Edited { digest: found.digest(), diff: found.text().map(|text| chats::unified(&file_text(&content), text)), text: found.text().map(str::to_owned) });
        Ok(Document { role, path: dir.join(role.file()).display().to_string(), revision, outside: edited, proposal: proposal(db, assistant, "status = 'open' AND role = ?", role.file())?, content })
    }).collect()
}

impl Assistants {
    /// Kept away from the workspace, where an Agent would load `AGENTS.md` as its own.
    pub(super) fn identity_dir(&self, assistant: &str) -> PathBuf {
        self.dir.join(assistant).join("identity")
    }

    /// Brings the files up to date with what the user approved, except any edited outside Stampede, which it returns.
    pub(super) fn sync(&self, db: &Connection, assistant: &str) -> io::Result<HashMap<&'static str, Found>> {
        let dir = self.identity_dir(assistant);
        private_dir(&dir)?;
        let mut edited = HashMap::new();
        let mut wanted = vec![(MEMORY, memory::render(&memory::facts(db, assistant).map_err(io::Error::other)?))];
        for role in Role::ALL { wanted.push((role.file(), file_text(&approved(db, assistant, role).map_err(io::Error::other)?.0))); }
        for (file, wanted) in wanted {
            if let Some(found) = outside(db, &dir, assistant, file, &wanted).map_err(io::Error::other)? {
                edited.insert(file, found);
                continue;
            }
            let path = dir.join(file);
            if load(&path).as_ref().and_then(Found::text) != Some(&wanted) { store(&path, &wanted)?; }
            record(db, assistant, file, &wanted).map_err(io::Error::other)?;
        }
        Ok(edited)
    }

    /// Brings the files up to date after a change, which stands even if that fails: the next one tries again.
    pub(super) async fn mirror(self: &Arc<Self>, assistant: &str) {
        let (assistants, assistant) = (Arc::clone(self), assistant.to_owned());
        let synced = tokio::task::spawn_blocking(move || assistants.sync(&assistants.db.lock().unwrap(), &assistant).map(|_| ())).await.map_err(io::Error::other).flatten();
        if let Err(error) = synced { eprintln!("cannot write an Assistant's files: {error}"); }
    }

    /// Submits a new text for the user to review, replacing one still waiting for the same file.
    pub(super) async fn propose_identity(self: &Arc<Self>, assistant: &str, role: Role, content: String, reason: String, evidence: Evidence) -> io::Result<Result<String, String>> {
        self.teach(assistant, move |db, assistant| {
            let (content, reason) = (clean(&content)?, reason.split_whitespace().collect::<Vec<_>>().join(" "));
            if content.chars().chain(reason.chars()).any(deceptive) { return refuse("The text contains hidden or direction-changing characters that a reviewer couldn't see. Remove them."); }
            if reason.is_empty() || reason.chars().count() > REASON_CHARS { return refuse(format!("Provide a reason of 1–{REASON_CHARS} characters.")); }
            if content == approved(db, assistant, role)?.0 { return refuse(format!("{} already says exactly that.", role.file())); }
            let (id, source) = (new_id(), scope::keep(db, &evidence.source)?);
            db.execute("UPDATE identity_proposals SET status = 'replaced' WHERE assistant = ? AND role = ? AND status = 'open'", [assistant, role.file()])?;
            db.execute("INSERT INTO identity_proposals(id, assistant, role, content, reason, source, label, created) VALUES (?, ?, ?, ?, ?, ?, ?, ?)", params![id, assistant, role.file(), content, reason, source, evidence.label, now()])?;
            Ok(id)
        }).await
    }
}

#[derive(Serialize)]
struct Lesson {
    #[serde(rename = "SOUL.md", skip_serializing_if = "String::is_empty")]
    soul: String,
    #[serde(rename = "USER.md", skip_serializing_if = "String::is_empty")]
    user: String,
    #[serde(rename = "AGENTS.md", skip_serializing_if = "String::is_empty")]
    agents: String,
    #[serde(rename = "MEMORY.md")]
    core: Vec<Known>,
    /// Whether `home_memory` can list more.
    more: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    target: Option<Aim>,
}

/// The checkout a Thread of a Project's assistant works in.
#[derive(Serialize)]
struct Aim {
    project: String,
    path: String,
}

#[derive(Serialize)]
struct Known {
    memory: String,
    revision: i64,
    text: String,
}

fn lesson(db: &Connection, assistant: &str, facts: &[Fact], target: Option<Aim>) -> rusqlite::Result<Lesson> {
    let text = |role| approved(db, assistant, role).map(|(content, _)| content);
    Ok(Lesson {
        target,
        soul: text(Role::Soul)?, user: text(Role::User)?, agents: text(Role::Agents)?, more: facts.iter().any(|fact| !fact.withheld && !fact.core),
        core: facts.iter().filter(|fact| fact.core).map(|fact| Known { memory: fact.id.clone(), revision: fact.revision, text: fact.content.clone() }).collect(),
    })
}

/// What a Temporary Thread gets: who the Assistant is and how it works, but nothing of the user.
#[derive(Serialize)]
struct Outline {
    #[serde(rename = "SOUL.md", skip_serializing_if = "String::is_empty")]
    soul: String,
    #[serde(rename = "AGENTS.md", skip_serializing_if = "String::is_empty")]
    agents: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    target: Option<Aim>,
}

/// Follows `prompt` with what the user approved for the Assistant whose Thread this Chat holds, unless its Session was already given exactly that,
/// and with what the prompt brings to mind. Records on the Chat what its Session then has.
/// Nothing if there is nothing to add, or if the Agent would take the addition as a command's arguments.
pub fn taught(data_dir: &Path, chat: &mut Chat, prompt: &str) -> Option<String> {
    let Owner::Assistant(assistant) = &chat.owner else { return None };
    let command = prompt.strip_prefix('/').and_then(|rest| rest.split_whitespace().next()).is_some_and(|name| !name.contains('/'));
    if chat.parent.is_some() || command { return None; }
    let mut given = chat.recalled.clone();
    let mut read = || -> rusqlite::Result<Option<(String, bool, Recollection)>> {
        let db = Connection::open_with_flags(data_dir.join(super::DIR).join("assistants.sqlite"), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.busy_timeout(std::time::Duration::from_secs(1))?;
        let held = db.query_row("SELECT temporary, target_project FROM threads WHERE chat = ? AND assistant = ?", [&chat.id, assistant], |row| Ok((row.get(0)?, target::stored(row, 1)?))).optional()?;
        let Some((temporary, proof)) = held else { return Ok(None) };
        let target = proof.map(|proof| Aim { project: proof.id(), path: proof.path.to_string_lossy().into_owned() });
        let aimed = target.is_some();
        if temporary {
            let outline = Outline { soul: approved(&db, assistant, Role::Soul)?.0, agents: approved(&db, assistant, Role::Agents)?.0, target };
            return Ok(Some((templates::temporary(aimed, &serde_json::to_string(&outline).expect("serialize an outline")), false, Recollection::default())));
        }
        let facts = memory::facts(&db, assistant)?;
        let lesson = lesson(&db, assistant, &facts, target)?;
        let nothing = !aimed && lesson.soul.is_empty() && lesson.user.is_empty() && lesson.agents.is_empty() && lesson.core.is_empty() && !lesson.more;
        let chosen: Option<String> = db.query_row("SELECT meaning FROM assistants WHERE id = ?", [assistant], |row| row.get(0))?;
        let recollection = recall::recollect(&facts, &mut given, prompt, |facts| meaning::alike(&data_dir.join(super::DIR), chosen.as_deref(), facts, prompt, Reason::Message))?;
        Ok(Some((templates::taught(aimed, &serde_json::to_string(&lesson).expect("serialize a lesson")), nothing, recollection)))
    };
    let (lesson, nothing, recollection) = read().unwrap_or_else(|error| { eprintln!("cannot read what an Assistant was taught: {error}"); None })?;
    let mut parts = vec![prompt.to_owned()];
    let digest = files::hash(lesson.as_bytes());
    if chat.taught.as_ref() != Some(&digest) && !(nothing && chat.taught.is_none()) {
        chat.taught = Some(digest);
        parts.push(lesson);
    }
    chat.recalled = given;
    if !recollection.is_empty() { parts.push(templates::recalled(&serde_json::to_string(&recollection).expect("serialize a recollection"))); }
    (parts.len() > 1).then(|| parts.join("\n\n"))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Save {
    content: String,
    revision: i64,
    /// Names the edit outside Stampede the user saw and decided to write over.
    outside: Option<String>,
}

pub async fn save(State(state): State<AppState>, Param(role): Param<Role>, Query(whose): Query<Whose>, Json(save): Json<Save>) -> Result<StatusCode, Failure> {
    let home = whose.find(&state)?;
    let dir = state.assistants.identity_dir(&home);
    settled(state.assistants.teach(&home, move |db, assistant| replace(db, &dir, assistant, role, &save.content, save.revision, save.outside.as_deref())).await)?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn inspect(State(state): State<AppState>, Param(id): Param<String>) -> Result<Json<Proposal>, Failure> {
    let home = keeper(&state, "identity_proposals", &id)?;
    let found = proposal(&state.assistants.db.lock().unwrap(), &home, "id = ?", &id).map_err(|error| files::failure(io::Error::other(error)))?;
    found.map(Json).ok_or((StatusCode::NOT_FOUND, "This proposal no longer exists.".to_owned()))
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
pub enum Action {
    /// `revision` is of the text the Device compared the proposal with.
    Approve { revision: i64 },
    Decline {},
}

pub async fn decide(State(state): State<AppState>, Param(id): Param<String>, Json(action): Json<Action>) -> Result<StatusCode, Failure> {
    let home = keeper(&state, "identity_proposals", &id)?;
    let dir = state.assistants.identity_dir(&home);
    settled(state.assistants.teach(&home, move |db, assistant| {
        let Some(proposal) = proposal(db, assistant, "id = ?", &id)?.filter(|proposal| proposal.status == "open") else { return refuse(SETTLED) };
        let status = match action {
            Action::Approve { revision } => {
                replace(db, &dir, assistant, proposal.role, &proposal.content, revision, None)?;
                "approved"
            }
            Action::Decline {} => "declined",
        };
        db.execute("UPDATE identity_proposals SET status = ? WHERE id = ?", [status, &id]).map(|_| ())
    }).await)?;
    Ok(StatusCode::NO_CONTENT)
}
