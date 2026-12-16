use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs, io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{Json, extract::{Path as Param, Query, State}, http::StatusCode};
use ignore::WalkBuilder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::{broadcast::{self, error::RecvError}, oneshot, watch};

use crate::{AppState, chats::{Builtin, Chats, Lifecycle, Rewind, Status, sessions::SessionKey}, config::Config, files::{self, Failure}, holder::Owner, paths, projects::Projects, storage};

mod git;
mod retention;

const LIMIT: u64 = 50 * 1024 * 1024;
const MAX_FILES: usize = 100_000;
const DAY: u64 = 24 * 60 * 60 * 1000;
const AGE: u64 = 30 * DAY;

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
    Budget,
    FileCount,
    Unreadable,
    BeforeTurn,
}

impl Reason {
    fn describe(self) -> &'static str {
        match self {
            Self::TooLarge => "larger than 50 MiB",
            Self::OnlineOnly => "online-only",
            Self::Budget => "over the Snapshot size limit",
            Self::FileCount => "over the Snapshot file limit",
            Self::Unreadable => "unreadable",
            Self::BeforeTurn => "skipped before the turn",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "lowercase")]
enum FileState {
    Content { hash: String, size: u64, modified: u64 },
    Git { blob: String, size: u64, modified: u64 },
    Deleted,
    Skipped {
        reason: Reason,
        #[serde(default)]
        size: u64,
        #[serde(default)]
        modified: u64,
    },
}

impl FileState {
    fn stamp(&self) -> Option<(u64, u64)> {
        match self {
            Self::Content { size, modified, .. } | Self::Git { size, modified, .. } | Self::Skipped { size, modified, .. } => Some((*size, *modified)),
            Self::Deleted => None,
        }
    }

    fn unchanged(&self, size: u64, modified: u64) -> bool {
        self.stamp() == Some((size, modified))
    }

    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Content { hash, .. }, Self::Content { hash: other, .. }) => hash == other,
            (Self::Skipped { reason, size, modified }, Self::Skipped { reason: kept, size: known, modified: when }) => (reason, size, modified) == (kept, known, when),
            (Self::Git { blob, .. }, Self::Git { blob: other, .. }) => blob == other,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session: Option<SessionKey>,
    at: u64,
    phase: Phase,
    files: Vec<File>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    missed: Vec<String>,
}

/// The Chat a Snapshot is taken for, and the item that begins the turn it is taken around, if any.
pub struct Turn {
    pub chat: String,
    pub title: String,
    pub turn: Option<usize>,
    pub session: Option<SessionKey>,
}

#[derive(Default)]
struct History {
    loaded: bool,
    snapshots: Vec<Snapshot>,
    /// Each present file's latest state, which a Snapshot lists only when it changes.
    head: HashMap<String, FileState>,
    incomplete: bool,
    error: Option<String>,
    dirty: HashMap<String, String>,
}

impl History {
    /// Each Snapshot with the files it lists that changed on disk since the one before.
    fn edits(&self) -> impl Iterator<Item = (&Snapshot, Vec<&File>)> {
        let mut stamps = HashMap::new();
        self.snapshots.iter().map(move |snapshot| {
            // A commit or a shift in the size budget also lists files nobody touched.
            let edited = snapshot.files.iter().filter(|file| {
                let stamp = file.state.stamp();
                stamps.insert(file.path.as_str(), stamp) != Some(stamp)
            }).collect();
            (snapshot, edited)
        })
    }
}

struct Pending {
    turn: Option<usize>,
    snapshot: u64,
}

pub struct Snapshots {
    root: PathBuf,
    data_dir: PathBuf,
    home: PathBuf,
    projects: Arc<Projects>,
    config: watch::Receiver<Arc<Config>>,
    reserved: Mutex<u64>,
    used: Mutex<Option<u64>>,
    histories: Mutex<HashMap<String, Arc<Mutex<History>>>>,
    pending: Mutex<HashMap<String, Pending>>,
    recorded: broadcast::Sender<String>,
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

#[derive(Serialize)]
pub struct Turned {
    snapshot: u64,
    turn: usize,
    made: Vec<crate::artifacts::Made>,
}

/// What restoring the whole Project to a Snapshot changes.
#[derive(Default, Serialize)]
pub struct Plan {
    revision: String,
    restore: Vec<String>,
    delete: Vec<String>,
    keep: Vec<Kept>,
}

#[derive(Serialize)]
struct Kept {
    path: String,
    reason: Reason,
}

impl Snapshots {
    pub fn new(data_dir: &Path, projects: Arc<Projects>, config: watch::Receiver<Arc<Config>>) -> Self {
        let data_dir = paths::canonicalize(data_dir).unwrap_or_else(|_| std::path::absolute(data_dir).unwrap_or_else(|_| data_dir.to_owned()));
        let home = crate::home();
        let home = paths::canonicalize(&home).unwrap_or(home);
        Self {
            root: data_dir.join("snapshots"), data_dir, home, projects, config, reserved: Mutex::default(), used: Mutex::default(),
            histories: Mutex::default(), pending: Mutex::default(), recorded: broadcast::channel(64).0,
        }
    }

    fn covers(&self, root: &Path) -> bool {
        root.parent().is_some() && !self.home.starts_with(root)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<String> {
        self.recorded.subscribe()
    }

    pub(crate) async fn protects_edit(self: &Arc<Self>, chat: &str, project: &str, cwd: &Path, targets: &[String]) -> bool {
        let Some(id) = self.pending.lock().unwrap().get(chat).map(|pending| pending.snapshot) else { return false };
        let projects = self.projects.list();
        let Some(project) = projects.iter().find(|open| open.id == project) else { return false };
        let root = PathBuf::from(&project.path);
        if targets.is_empty() || !cwd.starts_with(&root) || !self.covers(&root) || crate::git::common_dir(&root).await.is_some() { return false; }
        let paths: Vec<_> = targets.iter().map(|path| cwd.join(paths::from_wire(path))).collect();
        let (snapshots, project) = (Arc::clone(self), project.id.clone());
        let protected = tokio::task::spawn_blocking(move || {
            let history = snapshots.history(&project);
            let history = history.lock().unwrap();
            paths.iter().all(|path| {
                let Some(resolved) = edit_target(path) else { return false };
                let Some(relative) = resolved.strip_prefix(&root).ok().and_then(paths::wire) else { return false };
                let Ok(FileState::Content { hash, size, .. }) = state(&history, id, &relative) else { return false };
                let copy = snapshots.root.join(&project).join("contents").join(&hash[..2]).join(&hash);
                if !copy.is_file() || size > LIMIT { return false; }
                // A different Chat or the user may have edited this file since the turn began.
                digest::<Sha256>(&resolved, size, &[]).is_ok_and(|current| current == hash)
                    && digest::<Sha256>(&copy, size, &[]).is_ok_and(|saved| saved == hash)
            })
        }).await.unwrap_or(false);
        protected && self.pending.lock().unwrap().get(chat).is_some_and(|pending| pending.snapshot == id)
    }

    fn walk(&self, root: &Path) -> impl Iterator<Item = Result<ignore::DirEntry, ignore::Error>> {
        let excluded = (self.data_dir.starts_with(root) && self.data_dir != root).then(|| self.data_dir.clone());
        let keep = move |entry: &ignore::DirEntry| entry.file_name() != ".git" && excluded.as_deref() != Some(entry.path());
        let skip = crate::artifacts::location(root);
        let filter = keep.clone();
        let walk = WalkBuilder::new(root).hidden(false).filter_entry(move |entry| entry.path() != skip && filter(entry)).build();
        let artifacts = crate::artifacts::folder(root).map(|dir| WalkBuilder::new(dir).standard_filters(false).filter_entry(keep).build());
        walk.chain(artifacts.into_iter().flatten())
    }

    pub fn follow(self: &Arc<Self>, chats: Arc<Chats>) {
        self.schedule_cleanup();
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
                let Owner::Project(project) = chat.owner.clone() else { continue };
                let Some(pending) = snapshots.pending.lock().unwrap().remove(&chat.id) else { continue };
                let snapshots = Arc::clone(&snapshots);
                tokio::task::spawn_blocking(move || {
                    let turn = Turn { session: chat.session_key(), title: chat.title.unwrap_or(chat.rig), chat: chat.id.clone(), turn: pending.turn };
                    snapshots.around(&project, &chat.cwd, Some(turn), Phase::After);
                });
            }
        });
    }

    pub fn before(&self, project: &str, cwd: &Path, turn: Turn) {
        let pending = self.pending.lock().unwrap().remove(&turn.chat);
        if let Some(pending) = pending {
            let previous = Turn { chat: turn.chat.clone(), title: turn.title.clone(), turn: pending.turn, session: turn.session.clone() };
            self.around(project, cwd, Some(previous), Phase::After);
        }
        let (chat, number) = (turn.chat.clone(), turn.turn);
        if let Some(snapshot) = self.around(project, cwd, Some(turn), Phase::Before) {
            self.pending.lock().unwrap().insert(chat, Pending { turn: number, snapshot });
        }
    }

    pub(crate) fn moved(&self, project: &str, cwd: &Path, chat: Option<Turn>) {
        let phase = if chat.is_some() { Phase::After } else { Phase::Before };
        self.around(project, cwd, chat, phase);
    }

    fn around(&self, project: &str, cwd: &Path, turn: Option<Turn>, phase: Phase) -> Option<u64> {
        let projects = self.projects.list();
        let project = projects.iter().find(|open| open.id == project)?;
        let root = Path::new(&project.path);
        if !cwd.starts_with(root) || !self.covers(root) { return None; }
        let history = self.history(&project.id);
        let mut history = history.lock().unwrap();
        let result = self.record(&mut history, &project.id, root, turn, phase, &[]);
        if let Err(error) = &result { history.error = Some(error.to_string()); }
        let _ = self.recorded.send(project.id.clone());
        result.ok()
    }

    fn handle(&self, project: &str) -> Arc<Mutex<History>> {
        let open = self.projects.list();
        let mut histories = self.histories.lock().unwrap();
        histories.retain(|id, history| Arc::strong_count(history) > 1 || open.iter().any(|project| &project.id == id));
        Arc::clone(histories.entry(project.to_owned()).or_default())
    }

    fn history(&self, project: &str) -> Arc<Mutex<History>> {
        let history = self.handle(project);
        let mut loaded = history.lock().unwrap();
        if !loaded.loaded { *loaded = load(&self.root.join(project)); }
        drop(loaded);
        history
    }

    fn record(&self, history: &mut History, project: &str, root: &Path, turn: Option<Turn>, phase: Phase, restoring: &[&str]) -> io::Result<u64> {
        let dir = self.root.join(project);
        let contents = dir.join("contents");
        if history.incomplete { return Err(io::Error::other("Stampede could not read the existing Snapshot history.")); }
        let limits = self.config.borrow().storage.clone();
        if limits.snapshot_history_max_mib == 0 {
            return Err(io::Error::new(io::ErrorKind::StorageFull, "The Snapshot history storage budget is zero."));
        }
        let committed = git::committed(root);
        let mut dirty = HashMap::new();
        let mut head = HashMap::new();
        let mut candidates = Vec::new();
        for entry in self.walk(root) {
            let entry = entry.map_err(io::Error::other)?;
            if !entry.file_type().is_some_and(|kind| kind.is_file()) { continue; }
            let Some(path) = entry.path().strip_prefix(root).ok().and_then(paths::wire) else { continue };
            let metadata = match entry.metadata() {
                Ok(metadata) if metadata.is_file() => metadata,
                Ok(_) => continue,
                Err(error) if error.io_error().is_some_and(|inner| inner.kind() == io::ErrorKind::NotFound) => continue,
                Err(_) => {
                    head.insert(path, FileState::Skipped { reason: Reason::Unreadable, size: 0, modified: 0 });
                    continue;
                }
            };
            let (size, modified) = (metadata.len(), modified(&metadata));
            if online_only(&metadata) {
                head.insert(path, FileState::Skipped { reason: Reason::OnlineOnly, size, modified });
                continue;
            }
            if let Some(blob) = committed.get(&path) {
                let previous = history.head.get(&path).filter(|state| state.unchanged(size, modified));
                let clean = match previous {
                    Some(FileState::Git { blob: known, .. }) => known == blob,
                    Some(_) if history.dirty.get(&path) == Some(blob) => false,
                    _ => git::matches(entry.path(), size, blob).unwrap_or(false),
                };
                if clean {
                    head.insert(path, FileState::Git { blob: blob.clone(), size, modified });
                    continue;
                }
                dirty.insert(path.clone(), blob.clone());
            }
            if size > LIMIT {
                head.insert(path, FileState::Skipped { reason: Reason::TooLarge, size, modified });
            } else {
                candidates.push((size, path, modified));
            }
        }

        candidates.sort_unstable();
        let mut remaining = limits.snapshot_max_mib.saturating_mul(1024 * 1024);
        let mut needed = 0;
        let mut changed = Vec::new();
        for (index, (size, path, modified)) in candidates.into_iter().enumerate() {
            if index >= MAX_FILES || size > remaining {
                let reason = if index >= MAX_FILES { Reason::FileCount } else { Reason::Budget };
                head.insert(path, FileState::Skipped { reason, size, modified });
                continue;
            }
            remaining -= size;
            if let Some(state @ FileState::Content { hash, .. }) = history.head.get(&path)
                && state.unchanged(size, modified) && contents.join(&hash[..2]).join(hash).is_file()
            {
                head.insert(path, state.clone());
            } else {
                needed += size.next_multiple_of(4096);
                changed.push((path, size, modified));
            }
        }
        fs::create_dir_all(&self.root)?;
        let mut copies = NewCopies::reserve(self, needed, limits.min_free_gib)?;
        if !changed.is_empty() {
            fs::create_dir_all(&contents)?;
            copies.keep_all(&contents, root, changed, &mut head)?;
        }
        let mut files = Vec::new();
        for (path, state) in &head {
            if !history.head.get(path).is_some_and(|previous| previous.same(state)) {
                files.push(File { path: path.clone(), state: state.clone() });
            }
        }
        for path in history.head.keys().filter(|path| !head.contains_key(*path)) {
            files.push(File { path: path.clone(), state: FileState::Deleted });
        }
        if !restoring.is_empty() {
            let listed: HashSet<String> = files.iter().map(|file| file.path.clone()).collect();
            for &path in restoring {
                let now = head.get(path).unwrap_or(&FileState::Deleted);
                if matches!(now, FileState::Skipped { .. }) || (matches!(now, FileState::Deleted) && root.join(paths::from_wire(path)).try_exists()?) {
                    return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("Cannot restore {path} without a Snapshot of its current contents.")));
                }
                if !listed.contains(path) { files.push(File { path: path.to_owned(), state: now.clone() }); }
            }
        }
        files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        let id = match history.snapshots.last() {
            Some(snapshot) => snapshot.id + 1,
            None => match fs::read_to_string(dir.join("last-id")) {
                Ok(value) => value.parse::<u64>().map_err(io::Error::other)? + 1,
                Err(error) if error.kind() == io::ErrorKind::NotFound => 1,
                Err(error) => return Err(error),
            },
        };
        let at = now();
        let (chat, title, turn, session) = turn.map_or((None, None, None, None), |turn| (Some(turn.chat), Some(turn.title), turn.turn, turn.session));
        let mut missed = Vec::new();
        if phase == Phase::After && chat.is_some() {
            // Another Chat can record a Snapshot while this turn is running.
            let before = history.snapshots.iter().rev().find(|s| s.phase == Phase::Before && s.chat == chat && s.turn == turn);
            let mut prior = match before {
                Some(s) if s.id + 1 < id => since(history, s.id).map_err(|(_, error)| io::Error::other(error))?,
                _ => BTreeMap::new(),
            };
            for file in &files {
                if let Some(previous @ FileState::Skipped { .. }) = history.head.get(&file.path) {
                    prior.entry(file.path.clone()).or_insert_with(|| previous.clone());
                }
            }
            for (path, previous) in prior {
                if matches!(previous, FileState::Skipped { .. }) && !matches!(head.get(&path), Some(FileState::Skipped { .. })) {
                    missed.push(path);
                }
            }
        }
        let snapshot = Snapshot { id, project: project.to_owned(), chat, title, turn, session, at, phase, files, missed };
        let manifest = serde_json::to_vec(&snapshot)?;
        copies.commit(history, &snapshot, &manifest, !restoring.is_empty())?;
        history.head = head;
        history.dirty = dirty;
        history.error = None;
        history.snapshots.push(snapshot);
        Ok(id)
    }

    fn listed(&self, project: &str, path: &str) -> Vec<Listed> {
        let history = self.history(project);
        let history = history.lock().unwrap();
        history.snapshots.iter().rev().filter_map(|snapshot| {
            let file = snapshot.files.iter().find(|file| file.path == path)?;
            let (state, reason) = match &file.state {
                FileState::Content { .. } | FileState::Git { .. } => ("content", None),
                FileState::Deleted => ("deleted", None),
                FileState::Skipped { reason, .. } => ("skipped", Some(*reason)),
            };
            Some(Listed { id: snapshot.id, at: snapshot.at, phase: snapshot.phase, chat: snapshot.chat.clone(), title: snapshot.title.clone(), state, reason })
        }).collect()
    }

    /// The Chat id, title and Session, and the id, of the newest "after" Snapshot in which each file changed.
    pub fn changers(&self, project: &str) -> HashMap<String, (String, String, u64, Option<SessionKey>)> {
        let history = self.history(project);
        let history = history.lock().unwrap();
        let mut changers = HashMap::new();
        for (snapshot, edited) in history.edits().filter(|(snapshot, _)| snapshot.phase == Phase::After) {
            let (Some(chat), Some(title)) = (&snapshot.chat, &snapshot.title) else { continue };
            for file in edited {
                changers.insert(file.path.clone(), (chat.clone(), title.clone(), snapshot.id, snapshot.session.clone()));
            }
        }
        changers
    }

    /// The newest "before" Snapshot of each of a Chat's turns.
    fn turns(&self, project: &str, chat: &str, root: &Path) -> Vec<Turned> {
        if !self.covers(root) { return Vec::new(); }
        let history = self.history(project);
        let history = history.lock().unwrap();
        let mut described = HashMap::new();
        let mut turns = BTreeMap::new();
        let mut made: BTreeMap<usize, Vec<crate::artifacts::Made>> = BTreeMap::new();
        for (snapshot, edited) in history.edits().filter(|(snapshot, _)| snapshot.chat.as_deref() == Some(chat)) {
            let Some(turn) = snapshot.turn else { continue };
            if snapshot.phase == Phase::Before {
                let _ = turns.split_off(&turn);
                let _ = made.split_off(&turn);
                turns.insert(turn, snapshot.id);
            } else {
                let artifacts = made.entry(turn).or_default();
                for file in edited {
                    if matches!(file.state, FileState::Deleted) { continue; }
                    let Some(name) = crate::artifacts::changed_name(&file.path) else { continue };
                    if artifacts.iter().any(|item| item.name == name) { continue; }
                    if let Some(artifact) = described.entry(name).or_insert_with(|| crate::artifacts::describe(root, name)) {
                        artifacts.push(artifact.clone());
                    }
                }
            }
        }
        turns.into_iter().map(|(turn, snapshot)| Turned { snapshot, turn, made: made.remove(&turn).unwrap_or_default() }).collect()
    }

    fn plan(&self, project: &str, root: &Path, snapshot: u64) -> Result<Plan, Failure> {
        let history = self.history(project);
        let history = history.lock().unwrap();
        let (plan, _) = preview(&history, root, snapshot)?;
        Ok(plan)
    }

    fn restore(&self, project: &str, root: &Path, snapshot: u64, request: &Restore) -> Result<(), Failure> {
        let history = self.history(project);
        let mut history = history.lock().unwrap();
        let path = request.path.as_deref();
        if let Some(target) = &request.rewind {
            let before = history.snapshots.iter().rev().find(|s| s.phase == Phase::Before && s.chat.as_ref() == Some(&target.chat)
                && s.turn.is_some_and(|turn| turn <= target.index));
            if !before.is_some_and(|s| s.id == snapshot && s.turn == Some(target.index)) {
                return Err((StatusCode::CONFLICT, "This Snapshot no longer matches the selected message.".into()));
            }
        }
        let targets = match path {
            Some(path) => BTreeMap::from([(path.to_owned(), state(&history, snapshot, path)?)]),
            None => {
                let (plan, targets) = preview(&history, root, snapshot)?;
                if request.revision.as_ref().is_some_and(|reviewed| *reviewed != plan.revision) {
                    return Err((StatusCode::CONFLICT, "The Project changed. Review the files again.".into()));
                }
                targets
            }
        };
        let mut blobs = Vec::new();
        let writes = targets.into_iter()
            .map(|(path, then)| self.source(project, root, &path, &then, &mut blobs).map(|(target, copy)| (path, then, target, copy)))
            .collect::<Result<Vec<_>, Failure>>()?;
        let whole = path.is_none();
        let restoring: Vec<_> = writes.iter().map(|(path, ..)| path.as_str()).collect();
        self.record(&mut history, project, root, None, Phase::Before, &restoring).map_err(files::failure)?;
        let written = writes.iter().try_for_each(|(path, then, target, copy)| {
            let now = history.head.get(path).unwrap_or(&FileState::Deleted);
            if whole && now.same(then) { return Ok(()); }
            put(target, copy.as_deref())
        });
        if whole { self.record(&mut history, project, root, None, Phase::After, &[]).map_err(files::failure)?; }
        written
    }

    /// The file a restore of `path` writes, and the copy it reads, or `None` to delete it.
    fn source(&self, project: &str, root: &Path, path: &str, state: &FileState, blobs: &mut Vec<tempfile::TempPath>) -> Result<(PathBuf, Option<PathBuf>), Failure> {
        let relative = paths::from_wire(path);
        if path.is_empty() || !relative.components().all(|part| matches!(part, Component::Normal(_))) {
            return Err((StatusCode::FORBIDDEN, format!("{path} is outside the Project")));
        }
        let copy = match state {
            FileState::Skipped { reason, .. } => return Err((StatusCode::UNPROCESSABLE_ENTITY, format!("{path} was {}, so this Snapshot holds no copy of it", reason.describe()))),
            FileState::Git { blob, size, .. } => {
                let minimum = self.config.borrow().storage.min_free_gib;
                storage::ensure_space(&self.root, self.reserved.lock().unwrap().saturating_add(*size), minimum).map_err(files::failure)?;
                let file = git::materialize(root, &self.root, blob, *size).map_err(files::failure)?;
                let copy = file.to_path_buf();
                blobs.push(file);
                Some(copy)
            }
            FileState::Content { hash, .. } => Some(self.root.join(project).join("contents").join(&hash[..2]).join(hash)),
            FileState::Deleted => None,
        };
        if copy.as_ref().is_some_and(|copy| !copy.is_file()) {
            return Err((StatusCode::INTERNAL_SERVER_ERROR, format!("This Snapshot's copy of {path} is missing")));
        }
        Ok((inside(root, &relative)?, copy))
    }
}

fn exists(history: &History, snapshot: u64) -> Result<(), Failure> {
    if history.snapshots.iter().any(|kept| kept.id == snapshot) { Ok(()) } else { Err((StatusCode::NOT_FOUND, format!("Snapshot {snapshot} does not exist"))) }
}

/// `path`'s state as of `snapshot`.
fn state(history: &History, snapshot: u64, path: &str) -> Result<FileState, Failure> {
    exists(history, snapshot)?;
    history.snapshots.iter().rev()
        .filter(|kept| kept.id <= snapshot)
        .find_map(|kept| kept.files.iter().find(|file| file.path == path))
        .map(|file| file.state.clone())
        .ok_or_else(|| (StatusCode::NOT_FOUND, format!("{path} is not in this Snapshot")))
}

/// Each file a later Snapshot lists, with its state as of `snapshot`.
fn since(history: &History, snapshot: u64) -> Result<BTreeMap<String, FileState>, Failure> {
    exists(history, snapshot)?;
    let (earlier, later) = history.snapshots.split_at(history.snapshots.partition_point(|kept| kept.id <= snapshot));
    let mut since: BTreeMap<String, FileState> = later.iter().flat_map(|kept| &kept.files).map(|file| (file.path.clone(), FileState::Deleted)).collect();
    for file in earlier.iter().flat_map(|kept| &kept.files) {
        if let Some(state) = since.get_mut(&file.path) { *state = file.state.clone(); }
    }
    Ok(since)
}

fn preview(history: &History, root: &Path, snapshot: u64) -> Result<(Plan, BTreeMap<String, FileState>), Failure> {
    let mut targets = since(history, snapshot)?;
    let mut plan = Plan::default();
    for (path, state) in &history.head {
        if let FileState::Skipped { reason, .. } = state && !targets.contains_key(path) {
            plan.keep.push(Kept { path: path.clone(), reason: *reason });
        }
    }
    targets.retain(|path, then| {
        let now = history.head.get(path).unwrap_or(&FileState::Deleted);
        if let (FileState::Skipped { reason, .. }, _) | (_, FileState::Skipped { reason, .. }) = (&*then, now) {
            plan.keep.push(Kept { path: path.clone(), reason: *reason });
            return false;
        }
        !then.same(now)
    });
    plan.keep.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    let mut revision = Sha256::new();
    revision.update(snapshot.to_le_bytes());
    revision.update(history.snapshots.last().unwrap().id.to_le_bytes());
    for (path, then) in &targets {
        let target = inside(root, &paths::from_wire(path))?;
        revision.update(path.as_bytes());
        match fs::symlink_metadata(target) {
            Ok(metadata) => {
                revision.update(metadata.len().to_le_bytes());
                revision.update(modified(&metadata).to_le_bytes());
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => revision.update(b"missing"),
            Err(error) => return Err(files::failure(error)),
        }
        if matches!(then, FileState::Deleted) { plan.delete.push(path.clone()); }
        else { plan.restore.push(path.clone()); }
    }
    plan.revision = hex(revision);
    Ok((plan, targets))
}

fn put(target: &Path, copy: Option<&Path>) -> Result<(), Failure> {
    match copy {
        Some(copy) => {
            let mut input = fs::File::open(copy).map_err(files::failure)?;
            fs::create_dir_all(target.parent().unwrap()).map_err(files::failure)?;
            let mut output = fs::OpenOptions::new().write(true).create(true).truncate(true).open(target).map_err(files::failure)?;
            io::copy(&mut input, &mut output).map_err(files::failure)?;
        }
        None => match fs::remove_file(target) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            result => result.map_err(files::failure)?,
        },
    }
    Ok(())
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis() as u64)
}

fn load(dir: &Path) -> History {
    let mut incomplete = false;
    let mut snapshots = Vec::new();
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return History { loaded: true, ..History::default() },
        Err(error) => {
            eprintln!("cannot read Snapshots in {}: {error}", dir.display());
            return History { loaded: true, incomplete: true, ..History::default() };
        }
    };
    for entry in entries {
        let Ok(entry) = entry else { incomplete = true; continue };
        if !entry.file_name().to_str().and_then(|name| name.strip_suffix(".json")).is_some_and(|id| id.bytes().all(|byte| byte.is_ascii_digit())) { continue; }
        match fs::read(entry.path()).and_then(|bytes| serde_json::from_slice::<Snapshot>(&bytes).map_err(io::Error::other)) {
            Ok(snapshot) if entry.file_name() == format!("{:08}.json", snapshot.id).as_str() => snapshots.push(snapshot),
            _ => {
                eprintln!("cannot read Snapshot {}", entry.path().display());
                incomplete = true;
            }
        }
    }
    snapshots.sort_unstable_by_key(|snapshot| snapshot.id);
    let mut head = HashMap::new();
    for file in snapshots.iter().flat_map(|snapshot| &snapshot.files) {
        match file.state {
            FileState::Deleted => head.remove(&file.path),
            _ => head.insert(file.path.clone(), file.state.clone()),
        };
    }
    History { loaded: true, snapshots, head, incomplete, ..History::default() }
}

struct NewCopies<'a> {
    snapshots: &'a Snapshots,
    remaining: u64,
    created: Vec<PathBuf>,
    added: u64,
}

impl Drop for NewCopies<'_> {
    fn drop(&mut self) {
        for path in &self.created { let _ = fs::remove_file(path); }
        *self.snapshots.reserved.lock().unwrap() -= self.remaining;
    }
}

impl<'a> NewCopies<'a> {
    fn reserve(snapshots: &'a Snapshots, bytes: u64, minimum: u64) -> io::Result<Self> {
        snapshots.initialize_usage()?;
        let mut reserved = snapshots.reserved.lock().unwrap();
        storage::ensure_space(&snapshots.root, *reserved + bytes, minimum)?;
        *reserved += bytes;
        Ok(Self { snapshots, remaining: bytes, created: Vec::new(), added: 0 })
    }

    fn keep_all(
        &mut self,
        contents: &Path,
        root: &Path,
        changed: Vec<(String, u64, u64)>,
        head: &mut HashMap<String, FileState>,
    ) -> io::Result<()> {
        let workers = if changed.len() >= 64 {
            std::thread::available_parallelism().map(|n| n.get().min(4)).unwrap_or(1)
        } else {
            1
        };
        if workers <= 1 {
            let mut writer = CopyWorker::new(contents);
            for (path, size, modified) in changed {
                let source = root.join(paths::from_wire(&path));
                match writer.keep(&source, size) {
                    Ok((hash, created)) => {
                        if let Some(kept) = created {
                            self.created.push(kept);
                            self.added += size.next_multiple_of(4096);
                        }
                        head.insert(path, FileState::Content { hash, size, modified });
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                        head.insert(path, FileState::Skipped { reason: Reason::Unreadable, size, modified });
                    }
                    Err(error) => return Err(error),
                }
            }
            let release = self.remaining;
            self.remaining = 0;
            *self.snapshots.reserved.lock().unwrap() -= release;
            return Ok(());
        }
        let chunk_size = changed.len().div_ceil(workers);
        let chunks: Vec<_> = changed.chunks(chunk_size).collect();
        let results: Vec<io::Result<(Vec<(String, FileState)>, Vec<PathBuf>, u64)>> = std::thread::scope(|scope| {
            let handles: Vec<_> = chunks.into_iter().map(|chunk| {
                scope.spawn(move || {
                    let mut writer = CopyWorker::new(contents);
                    let mut states = Vec::with_capacity(chunk.len());
                    let mut created = Vec::new();
                    let mut added = 0u64;
                    for (path, size, modified) in chunk {
                        let source = root.join(paths::from_wire(path));
                        match writer.keep(&source, *size) {
                            Ok((hash, kept)) => {
                                if let Some(kept) = kept {
                                    created.push(kept);
                                    added += size.next_multiple_of(4096);
                                }
                                states.push((path.clone(), FileState::Content { hash, size: *size, modified: *modified }));
                            }
                            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                                states.push((path.clone(), FileState::Skipped { reason: Reason::Unreadable, size: *size, modified: *modified }));
                            }
                            Err(error) => return Err(error),
                        }
                    }
                    Ok((states, created, added))
                })
            }).collect();
            handles.into_iter().map(|handle| handle.join().unwrap()).collect()
        });
        let mut first_error = None;
        for result in results {
            match result {
                Ok((states, created, added)) => {
                    self.created.extend(created);
                    self.added += added;
                    if first_error.is_none() {
                        head.extend(states);
                    }
                }
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        let release = self.remaining;
        self.remaining = 0;
        *self.snapshots.reserved.lock().unwrap() -= release;
        if let Some(error) = first_error {
            return Err(error);
        }
        Ok(())
    }
}

struct CopyWorker<'a> {
    contents: &'a Path,
    buffer: Vec<u8>,
    shards: [bool; 256],
    #[cfg(target_os = "linux")]
    tmpfile_ok: bool,
}

impl<'a> CopyWorker<'a> {
    fn new(contents: &'a Path) -> Self {
        Self {
            contents,
            buffer: vec![0; 64 * 1024 + 1],
            shards: [false; 256],
            #[cfg(target_os = "linux")]
            tmpfile_ok: true,
        }
    }

    fn ensure_shard(&mut self, prefix: &str, shard_byte: u8) -> io::Result<PathBuf> {
        let dir = self.contents.join(prefix);
        if !self.shards[shard_byte as usize] {
            fs::create_dir_all(&dir)?;
            self.shards[shard_byte as usize] = true;
        }
        Ok(dir)
    }

    fn keep(&mut self, path: &Path, size: u64) -> io::Result<(String, Option<PathBuf>)> {
        let mut source = fs::File::open(path)?.take(size + 1);
        if size <= 64 * 1024 {
            let mut total = 0usize;
            while total < self.buffer.len() {
                let n = source.read(&mut self.buffer[total..])?;
                if n == 0 { break; }
                total += n;
            }
            if total as u64 != size {
                return Err(io::Error::other(format!("{} changed size during the Snapshot.", path.display())));
            }
            let digest = Sha256::digest(&self.buffer[..total]);
            let shard_byte = digest[0];
            let hash = hex_bytes(&digest);
            let dir = self.ensure_shard(&hash[..2], shard_byte)?;
            let kept = dir.join(&hash);
            if kept.try_exists()? {
                return Ok((hash, None));
            }
            if self.write_atomic(&dir, &kept, total)? {
                return Ok((hash, Some(kept)));
            }
            return Ok((hash, None));
        }
        let mut copy = tempfile::Builder::new().prefix(".partial-").tempfile_in(self.contents)?;
        let mut hasher = Sha256::new();
        loop {
            let read = source.read(&mut self.buffer[..64 * 1024])?;
            if read == 0 { break; }
            hasher.update(&self.buffer[..read]);
            copy.write_all(&self.buffer[..read])?;
        }
        if source.limit() != 1 {
            return Err(io::Error::other(format!("{} changed size during the Snapshot.", path.display())));
        }
        let digest = hasher.finalize();
        let shard_byte = digest[0];
        let hash = hex_bytes(&digest);
        let dir = self.ensure_shard(&hash[..2], shard_byte)?;
        let kept = dir.join(&hash);
        if !kept.try_exists()? {
            match copy.persist_noclobber(&kept) {
                Ok(_) => return Ok((hash, Some(kept))),
                Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => return Ok((hash, None)),
                Err(error) => return Err(error.error),
            }
        }
        Ok((hash, None))
    }

    fn write_atomic(&mut self, dir: &Path, kept: &Path, len: usize) -> io::Result<bool> {
        #[cfg(target_os = "linux")]
        if self.tmpfile_ok {
            use nix::{errno::Errno, fcntl::{AT_FDCWD, AtFlags, OFlag, openat}, sys::stat::Mode, unistd::linkat};
            use std::os::fd::AsRawFd;
            let parent = fs::File::open(dir)?;
            match openat(&parent, ".", OFlag::O_TMPFILE | OFlag::O_WRONLY | OFlag::O_CLOEXEC, Mode::from_bits_truncate(0o644)) {
                Ok(fd) => {
                    let mut file = fs::File::from(fd);
                    file.write_all(&self.buffer[..len])?;
                    let name = kept.file_name().unwrap();
                    return match linkat(AT_FDCWD, format!("/proc/self/fd/{}", file.as_raw_fd()).as_str(), &parent, name, AtFlags::AT_SYMLINK_FOLLOW) {
                        Ok(()) => Ok(true),
                        Err(Errno::EEXIST) => Ok(false),
                        Err(error) => Err(error.into()),
                    };
                }
                Err(Errno::EOPNOTSUPP | Errno::EISDIR) => self.tmpfile_ok = false,
                Err(error) => return Err(error.into()),
            }
        }
        let mut copy = tempfile::Builder::new().prefix(".partial-").tempfile_in(dir)?;
        copy.write_all(&self.buffer[..len])?;
        match copy.persist_noclobber(kept) {
            Ok(_) => Ok(true),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            Err(error) => Err(error.error),
        }
    }
}

fn hex_bytes(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn write(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let mut file = tempfile::Builder::new().prefix(".partial-").tempfile_in(dir)?;
    file.write_all(bytes)?;
    file.persist(dir.join(name)).map_err(|error| error.error)?;
    Ok(())
}

fn digest<D: Digest>(path: &Path, size: u64, prefix: &[u8]) -> io::Result<String> {
    let mut file = fs::File::open(path)?.take(size + 1);
    let mut digest = D::new();
    digest.update(prefix);
    let mut buffer = [0; 65536];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 { break; }
        digest.update(&buffer[..n]);
    }
    Ok(hex(digest))
}

fn hex(digest: impl Digest) -> String {
    use std::fmt::Write;
    let bytes = digest.finalize();
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes { write!(hex, "{byte:02x}").unwrap(); }
    hex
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

fn edit_target(target: &Path) -> Option<PathBuf> {
    let metadata = fs::symlink_metadata(target).ok()?;
    if !metadata.is_file() || skipped_reason(&metadata).is_some() { return None; }
    paths::canonicalize(target).ok()
}

fn skipped_reason(metadata: &fs::Metadata) -> Option<Reason> {
    if online_only(metadata) { Some(Reason::OnlineOnly) }
    else if metadata.len() > LIMIT { Some(Reason::TooLarge) }
    else { None }
}

#[cfg(windows)]
pub(crate) fn online_only(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN};
    metadata.file_attributes() & (FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS | FILE_ATTRIBUTE_RECALL_ON_OPEN) != 0
}

#[cfg(target_os = "macos")]
pub(crate) fn online_only(metadata: &fs::Metadata) -> bool {
    use std::os::macos::fs::MetadataExt;
    const SF_DATALESS: u32 = 0x4000_0000;
    metadata.st_flags() & SF_DATALESS != 0
}

#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn online_only(_: &fs::Metadata) -> bool {
    false
}

#[derive(Deserialize)]
pub struct FileQuery {
    path: String,
}

const HOME_WARNING: &str = "Stampede skips Snapshots of your whole home folder or drive. Open a smaller folder as a Project to protect its files.";

fn restore_root(state: &AppState, id: &str) -> Result<PathBuf, Failure> {
    let root = files::root(state, id)?;
    if !state.snapshots.covers(&root) {
        return Err((StatusCode::CONFLICT, HOME_WARNING.to_owned()));
    }
    Ok(root)
}

#[derive(Default, Deserialize)]
pub struct StatusQuery {
    #[serde(default)]
    details: bool,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Protection {
    at: Option<u64>,
    error: Option<String>,
    copied: usize,
    git: usize,
    skipped: usize,
    files: Vec<Kept>,
}

pub async fn status(State(state): State<AppState>, Param(id): Param<String>, Query(query): Query<StatusQuery>) -> Result<Json<Protection>, Failure> {
    let root = files::root(&state, &id)?;
    if !state.snapshots.covers(&root) {
        return Ok(Json(Protection { error: Some(HOME_WARNING.into()), ..Protection::default() }));
    }
    let snapshots = Arc::clone(&state.snapshots);
    tokio::task::spawn_blocking(move || {
        let history = snapshots.history(&id);
        let history = history.lock().unwrap();
        let mut status = Protection {
            at: history.snapshots.last().map(|snapshot| snapshot.at),
            error: history.error.clone().or_else(|| history.incomplete.then(|| "Stampede could not read the existing Snapshot history.".into())),
            ..Protection::default()
        };
        for (path, file) in &history.head {
            match file {
                FileState::Content { .. } => status.copied += 1,
                FileState::Git { .. } => status.git += 1,
                FileState::Skipped { reason, .. } => {
                    status.skipped += 1;
                    if query.details { status.files.push(Kept { path: path.clone(), reason: *reason }); }
                }
                FileState::Deleted => {}
            }
        }
        if let Some(last) = history.snapshots.last() {
            status.skipped += last.missed.len();
            if query.details {
                status.files.extend(last.missed.iter().map(|path| Kept { path: path.clone(), reason: Reason::BeforeTurn }));
            }
        }
        status.files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        Json(status)
    }).await.map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))
}

pub async fn list(State(state): State<AppState>, Param(id): Param<String>, Query(query): Query<FileQuery>) -> Result<Json<Vec<Listed>>, Failure> {
    restore_root(&state, &id)?;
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

#[derive(Deserialize)]
pub struct ChatQuery {
    chat: String,
}

pub async fn turns(State(state): State<AppState>, Param(id): Param<String>, Query(query): Query<ChatQuery>) -> Result<Json<Vec<Turned>>, Failure> {
    let root = files::root(&state, &id)?;
    let snapshots = Arc::clone(&state.snapshots);
    let turns = tokio::task::spawn_blocking(move || snapshots.turns(&id, &query.chat, &root))
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok(Json(turns))
}

pub async fn plan(State(state): State<AppState>, Param((id, snapshot)): Param<(String, u64)>) -> Result<Json<Plan>, Failure> {
    let root = restore_root(&state, &id)?;
    let snapshots = Arc::clone(&state.snapshots);
    let plan = tokio::task::spawn_blocking(move || snapshots.plan(&id, &root, snapshot))
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))??;
    Ok(Json(plan))
}

#[derive(Deserialize)]
struct Target {
    chat: String,
    index: usize,
}

#[derive(Deserialize)]
pub struct Restore {
    path: Option<String>,
    revision: Option<String>,
    rewind: Option<Target>,
}

struct RestoreJob {
    snapshots: Arc<Snapshots>,
    project: String,
    root: PathBuf,
    snapshot: u64,
    request: Restore,
}

impl RestoreJob {
    async fn run(self) -> Result<(), Failure> {
        tokio::task::spawn_blocking(move || {
            let result = self.snapshots.restore(&self.project, &self.root, self.snapshot, &self.request);
            let _ = self.snapshots.recorded.send(self.project);
            result
        }).await.map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
    }
}

pub(crate) struct RewindFiles {
    pub project: String,
    job: Option<RestoreJob>,
    reply: Option<oneshot::Sender<Result<(), Failure>>>,
}

impl RewindFiles {
    pub async fn restore(&mut self) -> bool {
        if let Err(error) = self.job.take().unwrap().run().await {
            let _ = self.reply.take().unwrap().send(Err(error));
            return false;
        }
        true
    }

    pub fn complete(mut self) {
        let _ = self.reply.take().unwrap().send(Ok(()));
    }
}

impl Drop for RewindFiles {
    fn drop(&mut self) {
        if let Some(reply) = self.reply.take() {
            let message = if self.job.is_some() { "The conversation cannot rewind here. Files are unchanged." }
                else { "Stampede restored files but could not confirm the conversation rewind. Check the Chat before retrying." };
            let _ = reply.send(Err((StatusCode::CONFLICT, message.into())));
        }
    }
}

pub async fn restore(State(state): State<AppState>, Param((id, snapshot)): Param<(String, u64)>, Json(request): Json<Restore>) -> Result<StatusCode, Failure> {
    let root = restore_root(&state, &id)?;
    let job = RestoreJob { snapshots: state.snapshots, project: id.clone(), root, snapshot, request };
    if let Some(target) = &job.request.rewind {
        if job.request.path.is_some() || job.request.revision.is_none() {
            return Err((StatusCode::BAD_REQUEST, "Review the Project files before rewinding.".into()));
        }
        let (chat, index) = (target.chat.clone(), target.index);
        let (reply, result) = oneshot::channel();
        let files = RewindFiles { project: id, job: Some(job), reply: Some(reply) };
        state.chats.run(&chat, Builtin::Rewind(Rewind { index, files: Some(Box::new(files)) }));
        result.await.map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Rewind interrupted.".to_owned()))??;
    } else {
        job.run().await?;
    }
    Ok(StatusCode::NO_CONTENT)
}
