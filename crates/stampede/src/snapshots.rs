use std::{
    collections::{HashMap, HashSet},
    fs, io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{Json, extract::{Path as Param, Query, State}, http::StatusCode};
use ignore::WalkBuilder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::broadcast::error::RecvError;

use crate::{AppState, chats::{Chats, Lifecycle, Status}, files::{self, Failure}, paths, projects::Projects};

const LIMIT: u64 = 50 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Before,
    After,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Reason {
    TooLarge,
    OnlineOnly,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "lowercase")]
enum FileState {
    Content { hash: String, size: u64, modified: u64 },
    Deleted,
    Skipped { reason: Reason },
}

impl FileState {
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Content { hash, .. }, Self::Content { hash: other, .. }) => hash == other,
            (Self::Skipped { reason }, Self::Skipped { reason: other }) => reason == other,
            (Self::Deleted, Self::Deleted) => true,
            _ => false,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct File {
    path: String,
    #[serde(flatten)]
    state: FileState,
}

#[derive(Serialize, Deserialize)]
struct Snapshot {
    id: u64,
    project: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    chat: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    turn: Option<usize>,
    at: u64,
    phase: Phase,
    files: Vec<File>,
}

/// The Chat turn a Snapshot is taken around, and the item that begins it.
pub struct Turn {
    pub chat: String,
    pub title: String,
    pub turn: usize,
}

#[derive(Default)]
struct History {
    loaded: bool,
    snapshots: Vec<Snapshot>,
    /// Each present file's latest state, which a Snapshot lists only when it changes.
    head: HashMap<String, FileState>,
}

pub struct Snapshots {
    root: PathBuf,
    data_dir: PathBuf,
    projects: Arc<Projects>,
    histories: Mutex<HashMap<String, Arc<Mutex<History>>>>,
    /// The turn each Chat's "after" Snapshot belongs to, once its "before" Snapshot is taken.
    pending: Mutex<HashMap<String, usize>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    id: u64,
    at: u64,
    phase: Phase,
    chat: Option<String>,
    title: Option<String>,
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<Reason>,
}

impl Snapshots {
    pub fn new(data_dir: &Path, projects: Arc<Projects>) -> Self {
        let data_dir = paths::canonicalize(data_dir).unwrap_or_else(|_| std::path::absolute(data_dir).unwrap_or_else(|_| data_dir.to_owned()));
        Self { root: data_dir.join("snapshots"), data_dir, projects, histories: Mutex::default(), pending: Mutex::default() }
    }

    pub fn follow(self: &Arc<Self>, chats: Arc<Chats>) {
        let mut lifecycle = chats.lifecycle();
        let snapshots = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                let chat = match lifecycle.recv().await {
                    Ok(Lifecycle::Status(id, Status::Done)) => chats.session_chat(&id),
                    Ok(Lifecycle::Ended(chat)) => Some(*chat),
                    Ok(_) | Err(RecvError::Lagged(_)) => None,
                    Err(RecvError::Closed) => break,
                };
                let Some(chat) = chat else { continue };
                let Some(turn) = snapshots.pending.lock().unwrap().remove(&chat.id) else { continue };
                let snapshots = Arc::clone(&snapshots);
                tokio::task::spawn_blocking(move || {
                    let turn = Turn { title: chat.title.unwrap_or(chat.rig), chat: chat.id, turn };
                    snapshots.around(&chat.project_id, &chat.cwd, turn, Phase::After)
                });
            }
        });
    }

    /// Records a Chat's Project before the Chat starts `turn`.
    pub fn before(&self, project: &str, cwd: &Path, turn: Turn) {
        let (chat, number) = (turn.chat.clone(), turn.turn);
        if self.around(project, cwd, turn, Phase::Before) {
            self.pending.lock().unwrap().insert(chat, number);
        }
    }

    /// Records the Project when the Chat works inside it, and whether it does.
    fn around(&self, project: &str, cwd: &Path, turn: Turn, phase: Phase) -> bool {
        let projects = self.projects.list();
        let Some(project) = projects.iter().find(|open| open.id == project) else { return false };
        let root = Path::new(&project.path);
        if !cwd.starts_with(root) { return false; }
        let history = self.history(&project.id);
        let mut history = history.lock().unwrap();
        if let Err(error) = self.record(&mut history, &project.id, root, Some(turn), phase, None) {
            eprintln!("cannot record a Snapshot of {}: {error}", project.path);
        }
        true
    }

    fn history(&self, project: &str) -> Arc<Mutex<History>> {
        let open = self.projects.list();
        let mut histories = self.histories.lock().unwrap();
        histories.retain(|id, _| open.iter().any(|project| &project.id == id));
        let history = Arc::clone(histories.entry(project.to_owned()).or_default());
        drop(histories);
        let mut loaded = history.lock().unwrap();
        if !loaded.loaded { *loaded = load(&self.root.join(project)); }
        drop(loaded);
        history
    }

    /// Records a Snapshot, listing `restoring` even when it is unchanged so that its restore can be undone.
    fn record(&self, history: &mut History, project: &str, root: &Path, turn: Option<Turn>, phase: Phase, restoring: Option<&str>) -> io::Result<()> {
        let dir = self.root.join(project);
        let contents = dir.join("contents");
        let excluded = (self.data_dir.starts_with(root) && self.data_dir != root).then(|| self.data_dir.clone());
        let walk = WalkBuilder::new(root)
            .hidden(false)
            .filter_entry(move |entry| entry.file_name() != ".git" && excluded.as_deref() != Some(entry.path()))
            .build();
        let mut seen = HashSet::new();
        let mut files = Vec::new();
        for entry in walk.flatten() {
            if !entry.file_type().is_some_and(|kind| kind.is_file()) { continue; }
            let Some(path) = entry.path().strip_prefix(root).ok().and_then(paths::wire) else { continue };
            let Ok(metadata) = entry.metadata() else { continue };
            let previous = history.head.get(&path);
            let state = if online_only(&metadata) {
                FileState::Skipped { reason: Reason::OnlineOnly }
            } else if metadata.len() > LIMIT {
                FileState::Skipped { reason: Reason::TooLarge }
            } else {
                let (size, modified) = (metadata.len(), modified(&metadata));
                if let Some(FileState::Content { size: known, modified: when, .. }) = previous && (*known, *when) == (size, modified) {
                    seen.insert(path);
                    continue;
                }
                match keep(&contents, entry.path()) {
                    Ok(hash) => FileState::Content { hash, size, modified },
                    Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                    Err(_) => {
                        if previous.is_some() { seen.insert(path); }
                        continue;
                    }
                }
            };
            if !previous.is_some_and(|previous| previous.same(&state)) {
                files.push(File { path: path.clone(), state: state.clone() });
            }
            seen.insert(path.clone());
            history.head.insert(path, state);
        }
        let gone: Vec<_> = history.head.keys().filter(|path| !seen.contains(*path)).cloned().collect();
        for path in gone {
            history.head.remove(&path);
            files.push(File { path, state: FileState::Deleted });
        }
        if let Some(path) = restoring && !files.iter().any(|file| file.path == path) {
            files.push(File { path: path.to_owned(), state: history.head.get(path).cloned().unwrap_or(FileState::Deleted) });
        }
        files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        let id = history.snapshots.last().map_or(1, |snapshot| snapshot.id + 1);
        let at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis() as u64);
        let (chat, title, turn) = turn.map_or((None, None, None), |turn| (Some(turn.chat), Some(turn.title), Some(turn.turn)));
        let snapshot = Snapshot { id, project: project.to_owned(), chat, title, turn, at, phase, files };
        if let Err(error) = write(&dir, &format!("{id:08}.json"), &serde_json::to_vec_pretty(&snapshot)?) {
            *history = History::default();
            return Err(error);
        }
        history.snapshots.push(snapshot);
        Ok(())
    }

    fn listed(&self, project: &str, path: &str) -> Vec<Listed> {
        let history = self.history(project);
        let history = history.lock().unwrap();
        history.snapshots.iter().rev().filter_map(|snapshot| {
            let file = snapshot.files.iter().find(|file| file.path == path)?;
            let (state, reason) = match &file.state {
                FileState::Content { .. } => ("content", None),
                FileState::Deleted => ("deleted", None),
                FileState::Skipped { reason } => ("skipped", Some(*reason)),
            };
            Some(Listed { id: snapshot.id, at: snapshot.at, phase: snapshot.phase, chat: snapshot.chat.clone(), title: snapshot.title.clone(), state, reason })
        }).collect()
    }

    fn restore(&self, project: &str, root: &Path, snapshot: u64, path: &str) -> Result<(), Failure> {
        let relative = paths::from_wire(path);
        if path.is_empty() || !relative.components().all(|part| matches!(part, Component::Normal(_))) {
            return Err((StatusCode::FORBIDDEN, format!("{path} is outside the Project")));
        }
        let history = self.history(project);
        let mut history = history.lock().unwrap();
        if !history.snapshots.iter().any(|kept| kept.id == snapshot) {
            return Err((StatusCode::NOT_FOUND, format!("Snapshot {snapshot} does not exist")));
        }
        let state = history.snapshots.iter().rev()
            .filter(|kept| kept.id <= snapshot)
            .find_map(|kept| kept.files.iter().find(|file| file.path == path))
            .map(|file| file.state.clone())
            .ok_or_else(|| (StatusCode::NOT_FOUND, format!("{path} is not in this Snapshot")))?;
        let copy = match state {
            FileState::Skipped { reason: Reason::TooLarge } => return Err((StatusCode::UNPROCESSABLE_ENTITY, format!("{path} was larger than 50 MB, so this Snapshot holds no copy of it"))),
            FileState::Skipped { reason: Reason::OnlineOnly } => return Err((StatusCode::UNPROCESSABLE_ENTITY, format!("{path} was online-only, so this Snapshot holds no copy of it"))),
            FileState::Content { hash, .. } => Some(self.root.join(project).join("contents").join(&hash[..2]).join(&hash)),
            FileState::Deleted => None,
        };
        if copy.as_ref().is_some_and(|copy| !copy.is_file()) {
            return Err((StatusCode::INTERNAL_SERVER_ERROR, format!("This Snapshot's copy of {path} is missing")));
        }
        let target = inside(root, &relative)?;
        self.record(&mut history, project, root, None, Phase::Before, Some(path)).map_err(files::failure)?;
        match copy {
            Some(copy) => {
                fs::create_dir_all(target.parent().unwrap()).map_err(files::failure)?;
                let mut output = fs::OpenOptions::new().write(true).create(true).truncate(true).open(&target).map_err(files::failure)?;
                io::copy(&mut fs::File::open(copy).map_err(files::failure)?, &mut output).map_err(files::failure)?;
            }
            None => match fs::remove_file(&target) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                result => result.map_err(files::failure)?,
            },
        }
        Ok(())
    }
}

fn load(dir: &Path) -> History {
    let mut snapshots: Vec<Snapshot> = fs::read_dir(dir).into_iter().flatten().flatten()
        .filter(|entry| entry.file_name().to_str().and_then(|name| name.strip_suffix(".json")).is_some_and(|id| id.bytes().all(|byte| byte.is_ascii_digit())))
        .filter_map(|entry| {
            let parsed = fs::read(entry.path()).map_err(|error| error.to_string()).and_then(|bytes| serde_json::from_slice(&bytes).map_err(|error| error.to_string()));
            parsed.inspect_err(|error| eprintln!("cannot read Snapshot {}: {error}", entry.path().display())).ok()
        })
        .collect();
    snapshots.sort_unstable_by_key(|snapshot| snapshot.id);
    let mut head = HashMap::new();
    for file in snapshots.iter().flat_map(|snapshot| &snapshot.files) {
        match file.state {
            FileState::Deleted => head.remove(&file.path),
            _ => head.insert(file.path.clone(), file.state.clone()),
        };
    }
    History { loaded: true, snapshots, head }
}

/// Copies a file into `contents` under its hash, reading it once.
fn keep(contents: &Path, path: &Path) -> io::Result<String> {
    let mut source = fs::File::open(path)?;
    fs::create_dir_all(contents)?;
    let mut copy = tempfile::Builder::new().prefix(".partial-").tempfile_in(contents)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = source.read(&mut buffer)?;
        if read == 0 { break; }
        hasher.update(&buffer[..read]);
        copy.write_all(&buffer[..read])?;
    }
    let hash: String = hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
    let kept = contents.join(&hash[..2]).join(&hash);
    if !kept.exists() {
        fs::create_dir_all(kept.parent().unwrap())?;
        copy.persist(kept).map_err(|error| error.error)?;
    }
    Ok(hash)
}

fn write(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let mut file = tempfile::Builder::new().prefix(".partial-").tempfile_in(dir)?;
    file.write_all(bytes)?;
    file.persist(dir.join(name)).map_err(|error| error.error)?;
    Ok(())
}

fn modified(metadata: &fs::Metadata) -> u64 {
    metadata.modified().ok().and_then(|at| at.duration_since(UNIX_EPOCH).ok()).map_or(0, |since| since.as_nanos() as u64)
}

/// The path to write `relative` to, refusing one a symbolic link would lead outside the Project.
fn inside(root: &Path, relative: &Path) -> Result<PathBuf, Failure> {
    let target = root.join(relative);
    let existing = target.ancestors().skip(1).find(|dir| fs::symlink_metadata(dir).is_ok()).unwrap_or(root);
    if !paths::canonicalize(existing).map_err(files::failure)?.starts_with(root) {
        return Err((StatusCode::FORBIDDEN, format!("{} is outside the Project", relative.display())));
    }
    if fs::symlink_metadata(&target).is_ok_and(|metadata| !metadata.is_file()) {
        return Err((StatusCode::CONFLICT, format!("{} is not a file", relative.display())));
    }
    Ok(target)
}

#[cfg(windows)]
fn online_only(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN};
    metadata.file_attributes() & (FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS | FILE_ATTRIBUTE_RECALL_ON_OPEN) != 0
}

#[cfg(target_os = "macos")]
fn online_only(metadata: &fs::Metadata) -> bool {
    use std::os::macos::fs::MetadataExt;
    const SF_DATALESS: u32 = 0x4000_0000;
    metadata.st_flags() & SF_DATALESS != 0
}

#[cfg(not(any(windows, target_os = "macos")))]
fn online_only(_: &fs::Metadata) -> bool {
    false
}

#[derive(Deserialize)]
pub struct FileQuery {
    path: String,
}

pub async fn list(State(state): State<AppState>, Param(id): Param<String>, Query(query): Query<FileQuery>) -> Result<Json<Vec<Listed>>, Failure> {
    files::root(&state, &id)?;
    let snapshots = Arc::clone(&state.snapshots);
    let mut listed = tokio::task::spawn_blocking(move || snapshots.listed(&id, &query.path))
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    for snapshot in &mut listed {
        if let Some(title) = snapshot.chat.as_deref().and_then(|chat| state.chats.session_chat(chat)).and_then(|chat| chat.title) {
            snapshot.title = Some(title);
        }
    }
    Ok(Json(listed))
}

pub async fn restore(State(state): State<AppState>, Param((id, snapshot)): Param<(String, u64)>, Json(query): Json<FileQuery>) -> Result<StatusCode, Failure> {
    let root = files::root(&state, &id)?;
    let snapshots = Arc::clone(&state.snapshots);
    tokio::task::spawn_blocking(move || snapshots.restore(&id, &root, snapshot, &query.path))
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))??;
    Ok(StatusCode::NO_CONTENT)
}
