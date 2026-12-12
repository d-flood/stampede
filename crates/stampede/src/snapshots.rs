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
use tokio::sync::{broadcast::{self, error::RecvError}, watch};

use crate::{AppState, chats::{Chats, Lifecycle, Status, sessions::SessionKey}, config::Config, files::{self, Failure}, holder::Owner, paths, projects::Projects, storage};

const LIMIT: u64 = 50 * 1024 * 1024;
const MAX_FILES: usize = 100_000;
const DAY: u64 = 24 * 60 * 60 * 1000;
const AGE: u64 = 30 * DAY;

fn check_limits(files: usize, bytes: u64, max_mib: u64) -> io::Result<()> {
    if files > MAX_FILES {
        return Err(io::Error::new(io::ErrorKind::StorageFull, format!("The Project exceeds the Snapshot limit of {MAX_FILES} files.")));
    }
    if bytes > max_mib.saturating_mul(1024 * 1024) {
        return Err(io::Error::new(io::ErrorKind::StorageFull, format!("The Project exceeds the Snapshot limit of {max_mib} MiB.")));
    }
    Ok(())
}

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

impl Reason {
    fn describe(self) -> &'static str {
        match self {
            Self::TooLarge => "larger than 50 MB",
            Self::OnlineOnly => "online-only",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "lowercase")]
enum FileState {
    Content { hash: String, size: u64, modified: u64 },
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
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Content { hash, .. }, Self::Content { hash: other, .. }) => hash == other,
            (Self::Skipped { reason, size, modified }, Self::Skipped { reason: kept, size: known, modified: when }) => (reason, size, modified) == (kept, known, when),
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
    expired: Option<u64>,
}

/// Each skipped file's reason, size and modification time when a Snapshot was recorded.
type Skipped = HashMap<String, (Reason, u64, u64)>;

/// A turn whose "after" Snapshot is still to come.
struct Pending {
    turn: Option<usize>,
    skipped: Skipped,
}

pub struct Snapshots {
    root: PathBuf,
    data_dir: PathBuf,
    home: PathBuf,
    projects: Arc<Projects>,
    config: watch::Receiver<Arc<Config>>,
    reserved: Mutex<u64>,
    histories: Mutex<HashMap<String, Arc<Mutex<History>>>>,
    pending: Mutex<HashMap<String, Pending>>,
    /// The Project of each "after" Snapshot recorded.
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
            root: data_dir.join("snapshots"), data_dir, home, projects, config, reserved: Mutex::default(),
            histories: Mutex::default(), pending: Mutex::default(), recorded: broadcast::channel(64).0,
        }
    }

    fn covers(&self, root: &Path) -> bool {
        root.parent().is_some() && !self.home.starts_with(root)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<String> {
        self.recorded.subscribe()
    }

    pub(crate) async fn protects_edit(&self, chat: &str, project: &str, cwd: &Path, targets: &[String]) -> bool {
        if !self.pending.lock().unwrap().contains_key(chat) { return false; }
        let projects = self.projects.list();
        let Some(project) = projects.iter().find(|open| open.id == project) else { return false };
        let root = Path::new(&project.path);
        if targets.is_empty() || !cwd.starts_with(root) || !self.covers(root) || crate::git::common_dir(root).await.is_some() { return false; }
        targets.iter().all(|path| {
            if path.is_empty() { return false; }
            let Some(resolved) = edit_target(&cwd.join(paths::from_wire(path))) else { return false };
            let Ok(relative) = resolved.strip_prefix(root) else { return false };
            !relative.as_os_str().is_empty() && !relative.components().any(|part| part.as_os_str() == ".git")
                && !(self.data_dir.starts_with(root) && self.data_dir != root && resolved.starts_with(&self.data_dir))
                && (fs::symlink_metadata(&resolved).is_err() || self.reaches(root, &resolved))
        })
    }

    /// Whether a Snapshot's walk of `root` records `file`.
    fn reaches(&self, root: &Path, file: &Path) -> bool {
        let target = file.to_owned();
        self.walk(root, move |path| target.starts_with(path)).flatten().any(|entry| entry.path() == file)
    }

    /// Walks `root` as a Snapshot records it, entering only what `enter` accepts, and the Artifacts folder whatever the ignore rules say.
    fn walk(&self, root: &Path, enter: impl Fn(&Path) -> bool + Clone + Send + Sync + 'static) -> impl Iterator<Item = Result<ignore::DirEntry, ignore::Error>> {
        let excluded = (self.data_dir.starts_with(root) && self.data_dir != root).then(|| self.data_dir.clone());
        let keep = move |entry: &ignore::DirEntry| entry.file_name() != ".git" && excluded.as_deref() != Some(entry.path()) && enter(entry.path());
        let skip = crate::artifacts::location(root);
        let filter = keep.clone();
        let walk = WalkBuilder::new(root).hidden(false).filter_entry(move |entry| entry.path() != skip && filter(entry)).build();
        let artifacts = crate::artifacts::folder(root).map(|dir| WalkBuilder::new(dir).standard_filters(false).filter_entry(keep).build());
        walk.chain(artifacts.into_iter().flatten())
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
                let Owner::Project(project) = chat.owner.clone() else { continue };
                let Some(pending) = snapshots.pending.lock().unwrap().remove(&chat.id) else { continue };
                let (snapshots, chats) = (Arc::clone(&snapshots), Arc::clone(&chats));
                tokio::task::spawn_blocking(move || {
                    let turn = Turn { session: chat.session_key(), title: chat.title.unwrap_or(chat.rig), chat: chat.id.clone(), turn: pending.turn };
                    if let Some(text) = snapshots.finish(&project, &chat.cwd, turn, pending.skipped) { chats.notice(&chat.id, text); }
                });
            }
        });
    }

    /// Records a Chat's Project before the Chat starts `turn`, first recording after its turn still pending,
    /// and returns that turn's unprotected-file Notice, if any, to show as the Item just before `turn`.
    pub fn before(&self, project: &str, cwd: &Path, mut turn: Turn) -> Option<String> {
        let pending = self.pending.lock().unwrap().remove(&turn.chat);
        let notice = pending.and_then(|pending| self.finish(project, cwd, Turn { chat: turn.chat.clone(), title: turn.title.clone(), turn: pending.turn, session: turn.session.clone() }, pending.skipped));
        if notice.is_some() { turn.turn = turn.turn.map(|item| item + 1); }
        let (chat, number) = (turn.chat.clone(), turn.turn);
        match self.around(project, cwd, Some(turn), Phase::Before) {
            Some(Ok((skipped, _))) => {
                self.pending.lock().unwrap().insert(chat, Pending { turn: number, skipped });
            }
            Some(Err(error)) => return Some(format!("Stampede couldn't take a Snapshot before this turn. {error}")),
            None => {}
        }
        notice
    }

    /// Records the Project a Drawer Chat moves into: with no `chat` before its files arrive, then crediting them to `chat`.
    pub(crate) fn moved(&self, project: &str, cwd: &Path, chat: Option<Turn>) {
        let phase = if chat.is_some() { Phase::After } else { Phase::Before };
        if let Some(Ok(_)) = self.around(project, cwd, chat, phase) && phase == Phase::After {
            let _ = self.recorded.send(project.to_owned());
        }
    }

    /// Records a turn's "after" Snapshot, returning its unprotected-file Notice, if any.
    fn finish(&self, project: &str, cwd: &Path, turn: Turn, before: Skipped) -> Option<String> {
        let (skipped, deleted) = match self.around(project, cwd, Some(turn), Phase::After)? {
            Ok(recorded) => recorded,
            Err(error) => return Some(format!("Stampede couldn't take a Snapshot after this turn. {error}")),
        };
        let _ = self.recorded.send(project.to_owned());
        unprotected(&before, skipped, &deleted)
    }

    /// Records the Project when the Chat works inside it, returning the files it skipped and those deleted since the last Snapshot.
    fn around(&self, project: &str, cwd: &Path, turn: Option<Turn>, phase: Phase) -> Option<io::Result<(Skipped, Vec<String>)>> {
        let projects = self.projects.list();
        let project = projects.iter().find(|open| open.id == project)?;
        let root = Path::new(&project.path);
        if !cwd.starts_with(root) || !self.covers(root) { return None; }
        let history = self.history(&project.id);
        let mut history = history.lock().unwrap();
        let recorded = self.record(&mut history, &project.id, root, turn, phase, &[])
            .inspect_err(|error| eprintln!("cannot record a Snapshot of {}: {error}", project.path));
        if recorded.is_ok() && let Err(error) = self.expire(&mut history, &project.id) {
            eprintln!("cannot expire Snapshots of {}: {error}", project.path);
        }
        Some(recorded)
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

    /// Records a Snapshot, listing `restoring` even when unchanged so that its restore can be undone, and returns the files it skipped and those deleted since the last.
    fn record(&self, history: &mut History, project: &str, root: &Path, turn: Option<Turn>, phase: Phase, restoring: &[(&str, &FileState)]) -> io::Result<(Skipped, Vec<String>)> {
        let dir = self.root.join(project);
        let contents = dir.join("contents");
        let limits = self.config.borrow().storage.clone();
        let mut bytes = 0;
        let mut needed = 0u64;
        let mut head = HashMap::new();
        let mut changed = Vec::new();
        for entry in self.walk(root, |_| true).flatten() {
            if !entry.file_type().is_some_and(|kind| kind.is_file()) { continue; }
            let Some(path) = entry.path().strip_prefix(root).ok().and_then(paths::wire) else { continue };
            let Ok(metadata) = entry.metadata() else { continue };
            let (size, modified) = (metadata.len(), modified(&metadata));
            let reason = skipped_reason(&metadata);
            if reason.is_none() { bytes += size; }
            check_limits(head.len() + changed.len() + 1, bytes, limits.snapshot_max_mib)?;
            if reason.is_none() {
                if let Some(state @ FileState::Content { size: known, modified: when, .. }) = history.head.get(&path)
                    && (*known, *when) == (size, modified)
                {
                    head.insert(path, state.clone());
                    continue;
                }
                needed += size.next_multiple_of(4096);
            }
            changed.push((path, size, modified, reason));
        }
        fs::create_dir_all(&self.root)?;
        let mut copies = NewCopies::reserve(self, needed, limits.min_free_gib)?;
        let mut files = Vec::new();
        let mut skipped = Skipped::new();
        for (path, size, modified, reason) in changed {
            let state = if let Some(reason) = reason {
                skipped.insert(path.clone(), (reason, size, modified));
                FileState::Skipped { reason, size, modified }
            } else {
                match copies.keep(&contents, &root.join(paths::from_wire(&path)), size) {
                    Ok(hash) => FileState::Content { hash, size, modified },
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        bytes -= size;
                        continue;
                    }
                    Err(error) => return Err(error),
                }
            };
            if !history.head.get(&path).is_some_and(|previous| previous.same(&state)) {
                files.push(File { path: path.clone(), state: state.clone() });
            }
            head.insert(path, state);
        }
        let gone: Vec<_> = history.head.keys().filter(|path| !head.contains_key(*path)).cloned().collect();
        for path in &gone {
            files.push(File { path: path.clone(), state: FileState::Deleted });
        }
        if !restoring.is_empty() {
            let listed: HashSet<String> = files.iter().map(|file| file.path.clone()).collect();
            let mut count = head.len();
            for &(path, then) in restoring {
                let now = head.get(path).unwrap_or(&FileState::Deleted);
                if !listed.contains(path) { files.push(File { path: path.to_owned(), state: now.clone() }); }
                if matches!(now, FileState::Skipped { .. }) { continue; }
                if let FileState::Content { size, .. } = now { bytes -= size; count -= 1; }
                if let FileState::Content { size, .. } = then { bytes += size; count += 1; }
            }
            check_limits(count, bytes, limits.snapshot_max_mib)?;
        }
        files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        let id = history.snapshots.last().map_or(1, |snapshot| snapshot.id + 1);
        let at = now();
        let (chat, title, turn, session) = turn.map_or((None, None, None, None), |turn| (Some(turn.chat), Some(turn.title), turn.turn, turn.session));
        let snapshot = Snapshot { id, project: project.to_owned(), chat, title, turn, session, at, phase, files };
        let manifest = serde_json::to_vec_pretty(&snapshot)?;
        copies.commit(&dir, id, &manifest, limits.min_free_gib)?;
        history.head = head;
        history.snapshots.push(snapshot);
        Ok((skipped, gone))
    }

    /// Removes Snapshots older than `AGE`, at most once a day, rewriting the newest of them as a Chat-less baseline holding each file's newest state they hold.
    fn expire(&self, history: &mut History, project: &str) -> io::Result<()> {
        let now = now();
        if history.expired.is_some_and(|at| now.saturating_sub(at) < DAY) { return Ok(()); }
        history.expired = Some(now);
        let count = history.snapshots.iter().take_while(|snapshot| now.saturating_sub(snapshot.at) > AGE).count().min(history.snapshots.len().saturating_sub(1));
        if count == 0 { return Ok(()); }
        let dir = self.root.join(project);
        let mut carried = BTreeMap::new();
        for file in history.snapshots[..count].iter().flat_map(|snapshot| &snapshot.files) {
            match file.state {
                FileState::Deleted => carried.remove(&file.path),
                _ => carried.insert(file.path.clone(), file.state.clone()),
            };
        }
        let baseline = &mut history.snapshots[count - 1];
        (baseline.chat, baseline.title, baseline.turn, baseline.phase) = (None, None, None, Phase::Before);
        baseline.files = carried.into_iter().map(|(path, state)| File { path, state }).collect();
        write(&dir, &format!("{:08}.json", baseline.id), &serde_json::to_vec_pretty(&*baseline)?)?;
        for snapshot in history.snapshots.drain(..count - 1) {
            match fs::remove_file(dir.join(format!("{:08}.json", snapshot.id))) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        }
        let referenced: HashSet<&str> = history.snapshots.iter().flat_map(|snapshot| &snapshot.files).filter_map(|file| match &file.state {
            FileState::Content { hash, .. } => Some(hash.as_str()),
            _ => None,
        }).collect();
        for kept in fs::read_dir(dir.join("contents")).into_iter().flatten().flatten().filter(|entry| entry.path().is_dir()) {
            for content in fs::read_dir(kept.path())?.flatten() {
                if !content.file_name().to_str().is_some_and(|hash| referenced.contains(hash)) { fs::remove_file(content.path())?; }
            }
        }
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
                FileState::Skipped { reason, .. } => ("skipped", Some(*reason)),
            };
            Some(Listed { id: snapshot.id, at: snapshot.at, phase: snapshot.phase, chat: snapshot.chat.clone(), title: snapshot.title.clone(), state, reason })
        }).collect()
    }

    /// The Chat id, title and Session, and the id, of the newest "after" Snapshot that lists each file.
    pub fn changers(&self, project: &str) -> HashMap<String, (String, String, u64, Option<SessionKey>)> {
        let history = self.history(project);
        let history = history.lock().unwrap();
        let mut changers = HashMap::new();
        for snapshot in history.snapshots.iter().rev().filter(|snapshot| snapshot.phase == Phase::After) {
            let (Some(chat), Some(title)) = (&snapshot.chat, &snapshot.title) else { continue };
            for file in &snapshot.files {
                changers.entry(file.path.clone()).or_insert_with(|| (chat.clone(), title.clone(), snapshot.id, snapshot.session.clone()));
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
        let mut made: HashMap<usize, Vec<crate::artifacts::Made>> = HashMap::new();
        for snapshot in history.snapshots.iter().filter(|snapshot| snapshot.chat.as_deref() == Some(chat)) {
            let Some(turn) = snapshot.turn else { continue };
            if snapshot.phase == Phase::Before {
                turns.insert(turn, snapshot.id);
            } else {
                let artifacts = made.entry(turn).or_default();
                for file in &snapshot.files {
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

    fn plan(&self, project: &str, snapshot: u64) -> Result<Plan, Failure> {
        let history = self.history(project);
        let history = history.lock().unwrap();
        let mut plan = Plan::default();
        for (path, then) in since(&history, snapshot)? {
            match (&then, history.head.get(&path).unwrap_or(&FileState::Deleted)) {
                (FileState::Skipped { reason, .. }, _) | (_, FileState::Skipped { reason, .. }) => plan.keep.push(Kept { path, reason: *reason }),
                (then, now) if then.same(now) => {}
                (FileState::Deleted, _) => plan.delete.push(path),
                _ => plan.restore.push(path),
            }
        }
        Ok(plan)
    }

    fn restore(&self, project: &str, root: &Path, snapshot: u64, path: Option<&str>) -> Result<(), Failure> {
        let history = self.history(project);
        let mut history = history.lock().unwrap();
        let targets = match path {
            Some(path) => BTreeMap::from([(path.to_owned(), state(&history, snapshot, path)?)]),
            None => {
                let mut targets = since(&history, snapshot)?;
                targets.retain(|path, then| {
                    let now = history.head.get(path).unwrap_or(&FileState::Deleted);
                    !matches!(then, FileState::Skipped { .. }) && !matches!(now, FileState::Skipped { .. }) && !then.same(now)
                });
                targets
            }
        };
        let writes = targets.into_iter()
            .map(|(path, then)| self.source(project, root, &path, &then).map(|(target, copy)| (path, then, target, copy)))
            .collect::<Result<Vec<_>, Failure>>()?;
        let whole = path.is_none();
        if !whole && let Some(reason) = writes.iter().find_map(|(_, _, target, _)| fs::metadata(target).ok().and_then(|metadata| skipped_reason(&metadata))) {
            return Err((StatusCode::CONFLICT, format!("This file is {} now, so restoring it could not be undone", reason.describe())));
        }
        let restoring: Vec<_> = writes.iter().map(|(path, then, ..)| (path.as_str(), then)).collect();
        self.record(&mut history, project, root, None, Phase::Before, &restoring).map_err(files::failure)?;
        let written = writes.iter().try_for_each(|(path, then, target, copy)| {
            let now = history.head.get(path).unwrap_or(&FileState::Deleted);
            if whole && (matches!(now, FileState::Skipped { .. }) || now.same(then)) { return Ok(()); }
            put(target, copy.as_deref())
        });
        if whole { self.record(&mut history, project, root, None, Phase::After, &[]).map_err(files::failure)?; }
        written
    }

    /// The file a restore of `path` writes, and the copy it reads, or `None` to delete it.
    fn source(&self, project: &str, root: &Path, path: &str, state: &FileState) -> Result<(PathBuf, Option<PathBuf>), Failure> {
        let relative = paths::from_wire(path);
        if path.is_empty() || !relative.components().all(|part| matches!(part, Component::Normal(_))) {
            return Err((StatusCode::FORBIDDEN, format!("{path} is outside the Project")));
        }
        let copy = match state {
            FileState::Skipped { reason, .. } => return Err((StatusCode::UNPROCESSABLE_ENTITY, format!("{path} was {}, so this Snapshot holds no copy of it", reason.describe()))),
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

fn put(target: &Path, copy: Option<&Path>) -> Result<(), Failure> {
    match copy {
        Some(copy) => {
            fs::create_dir_all(target.parent().unwrap()).map_err(files::failure)?;
            let mut output = fs::OpenOptions::new().write(true).create(true).truncate(true).open(target).map_err(files::failure)?;
            io::copy(&mut fs::File::open(copy).map_err(files::failure)?, &mut output).map_err(files::failure)?;
        }
        None => match fs::remove_file(target) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            result => result.map_err(files::failure)?,
        },
    }
    Ok(())
}

/// A Notice naming the files skipped after a turn whose size or modification time changed since before it, and those skipped before it that it deleted, if any.
fn unprotected(before: &Skipped, after: Skipped, deleted: &[String]) -> Option<String> {
    let mut changed: Vec<(String, Reason)> = after.into_iter()
        .filter(|(path, (_, size, modified))| before.get(path).is_none_or(|(_, known, when)| (known, when) != (size, modified)))
        .map(|(path, (reason, ..))| (path, reason))
        .chain(deleted.iter().filter_map(|path| before.get(path).map(|(reason, ..)| (format!("{path} (deleted)"), *reason))))
        .collect();
    if changed.is_empty() { return None; }
    changed.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let count = if changed.len() == 1 { "a file".to_owned() } else { format!("{} files", changed.len()) };
    let groups: Vec<String> = [Reason::TooLarge, Reason::OnlineOnly].into_iter().filter_map(|reason| {
        let paths: Vec<&str> = changed.iter().filter(|(_, kept)| *kept == reason).map(|(path, _)| path.as_str()).collect();
        let describe = reason.describe();
        (!paths.is_empty()).then(|| format!("{}{}: {}.", describe[..1].to_uppercase(), &describe[1..], paths.join(", ")))
    }).collect();
    Some(format!("Snapshots couldn't protect {count} this turn changed, so restoring files can't undo those changes. {}", groups.join(" ")))
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis() as u64)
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
    History { loaded: true, snapshots, head, expired: None }
}

struct NewCopies<'a> {
    snapshots: &'a Snapshots,
    remaining: u64,
    created: Vec<PathBuf>,
}

impl Drop for NewCopies<'_> {
    fn drop(&mut self) {
        for path in &self.created { let _ = fs::remove_file(path); }
        *self.snapshots.reserved.lock().unwrap() -= self.remaining;
    }
}

impl<'a> NewCopies<'a> {
    fn reserve(snapshots: &'a Snapshots, bytes: u64, minimum: u64) -> io::Result<Self> {
        let mut reserved = snapshots.reserved.lock().unwrap();
        storage::ensure_space(&snapshots.root, *reserved + bytes, minimum)?;
        *reserved += bytes;
        Ok(Self { snapshots, remaining: bytes, created: Vec::new() })
    }

    fn commit(mut self, dir: &Path, id: u64, manifest: &[u8], minimum: u64) -> io::Result<()> {
        let reserved = self.snapshots.reserved.lock().unwrap();
        storage::ensure_space(&self.snapshots.root, *reserved - self.remaining + manifest.len() as u64, minimum)?;
        write(dir, &format!("{id:08}.json"), manifest)?;
        self.created.clear();
        Ok(())
    }

    fn keep(&mut self, contents: &Path, path: &Path, size: u64) -> io::Result<String> {
        let mut source = fs::File::open(path)?.take(size + 1);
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
        if source.limit() != 1 {
            return Err(io::Error::other(format!("{} changed size during the Snapshot.", path.display())));
        }
        let hash: String = hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
        let kept = contents.join(&hash[..2]).join(&hash);
        if !kept.try_exists()? {
            fs::create_dir_all(kept.parent().unwrap())?;
            copy.persist_noclobber(&kept).map_err(|error| error.error)?;
            self.created.push(kept);
        }
        // Other Projects can now see the allocated blocks in the filesystem's free space.
        let allocated = size.next_multiple_of(4096);
        self.remaining -= allocated;
        *self.snapshots.reserved.lock().unwrap() -= allocated;
        Ok(hash)
    }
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

fn edit_target(target: &Path) -> Option<PathBuf> {
    for existing in target.ancestors() {
        match fs::symlink_metadata(existing) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => return None,
            Ok(_) => {}
        }
        let resolved = paths::canonicalize(existing).ok()?;
        let metadata = fs::metadata(&resolved).ok()?;
        if existing == target {
            return (metadata.is_file() && skipped_reason(&metadata).is_none()).then_some(resolved);
        }
        let suffix = target.strip_prefix(existing).ok()?;
        return (metadata.is_dir() && suffix.components().all(|part| matches!(part, Component::Normal(_))))
            .then(|| resolved.join(suffix));
    }
    None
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

fn restore_root(state: &AppState, id: &str) -> Result<PathBuf, Failure> {
    let root = files::root(state, id)?;
    if !state.snapshots.covers(&root) {
        return Err((StatusCode::CONFLICT, "Stampede skips Snapshots of your whole home folder or drive. Open a smaller folder as a Project to protect its files.".to_owned()));
    }
    Ok(root)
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
    restore_root(&state, &id)?;
    let snapshots = Arc::clone(&state.snapshots);
    let plan = tokio::task::spawn_blocking(move || snapshots.plan(&id, snapshot))
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))??;
    Ok(Json(plan))
}

#[derive(Deserialize)]
pub struct Restore {
    path: Option<String>,
}

pub async fn restore(State(state): State<AppState>, Param((id, snapshot)): Param<(String, u64)>, Json(body): Json<Restore>) -> Result<StatusCode, Failure> {
    let root = restore_root(&state, &id)?;
    let snapshots = Arc::clone(&state.snapshots);
    tokio::task::spawn_blocking(move || snapshots.restore(&id, &root, snapshot, body.path.as_deref()))
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))??;
    Ok(StatusCode::NO_CONTENT)
}
