use std::{
    collections::{BTreeSet, HashMap},
    fs,
    path::{Path, PathBuf},
    sync::mpsc::{self, RecvTimeoutError},
    time::{Duration, Instant},
};

use ignore::{DirEntry, WalkBuilder, gitignore::{Gitignore, GitignoreBuilder}};
use serde::Serialize;
use tokio::sync::{broadcast, watch};

use crate::projects::List;

#[cfg_attr(target_os = "linux", path = "watcher/linux.rs")]
#[cfg_attr(any(target_os = "macos", windows), path = "watcher/notify.rs")]
mod platform;

use platform::{Event, start};
use platform::Tree;

const DEBOUNCE: Duration = Duration::from_millis(100);

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename = "fs.changed", rename_all = "camelCase")]
pub struct Changed {
    pub project_id: String,
    pub paths: Vec<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub git: bool,
}

enum Signal {
    Events(Vec<Event>),
    Open(PathBuf),
    Stop,
}

pub type Opened = tokio::sync::mpsc::UnboundedSender<(String, PathBuf)>;

pub fn spawn(mut projects: watch::Receiver<List>) -> (broadcast::Sender<Changed>, Opened) {
    let (changes, _) = broadcast::channel(256);
    let sender = changes.clone();
    let (opened, mut openings) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut watching = HashMap::<String, mpsc::Sender<Signal>>::new();
        loop {
            let list = projects.borrow_and_update().clone();
            watching.retain(|id, stop| {
                let open = list.iter().any(|project| project.id == *id);
                if !open {
                    let _ = stop.send(Signal::Stop);
                }
                open
            });
            for project in list.iter() {
                if watching.contains_key(&project.id) {
                    continue;
                }
                match start(project.clone(), sender.clone()) {
                    Ok(stop) => {
                        watching.insert(project.id.clone(), stop);
                    }
                    Err(error) => eprintln!("cannot watch {}: {error}", project.path),
                }
            }
            tokio::select! {
                changed = projects.changed() => if changed.is_err() { break; },
                Some((project, path)) = openings.recv() => {
                    if let Some(watcher) = watching.get(&project) {
                        let _ = watcher.send(Signal::Open(path));
                    }
                }
            }
        }
    });
    (changes, opened)
}

/// Sends what `tree` makes of each burst of events until stopped.
fn debounce(project_id: &str, changes: &broadcast::Sender<Changed>, pending: &mpsc::Receiver<Signal>, tree: &mut Tree) {
    'signals: while let Ok(signal) = pending.recv() {
        let mut batch = match signal {
            Signal::Events(events) => events,
            Signal::Open(path) => { tree.open(path); continue; }
            Signal::Stop => break,
        };
        let deadline = Instant::now() + DEBOUNCE;
        loop {
            match pending.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(Signal::Events(events)) => batch.extend(events),
                Ok(Signal::Open(path)) => tree.open(path),
                Err(RecvTimeoutError::Timeout) => break,
                Ok(Signal::Stop) | Err(RecvTimeoutError::Disconnected) => break 'signals,
            }
        }
        let (paths, git) = tree.absorb(batch);
        if !paths.is_empty() || git {
            let paths = paths.into_iter().collect();
            let _ = changes.send(Changed { project_id: project_id.to_owned(), paths, git });
        }
    }
}

struct Ignores {
    root: PathBuf,
    artifacts: PathBuf,
    dirs: HashMap<PathBuf, Gitignore>,
    excludes: [Gitignore; 2],
}

impl Ignores {
    fn new(root: &Path) -> Self {
        let mut exclude = GitignoreBuilder::new(root);
        exclude.add(root.join(".git/info/exclude"));
        let exclude = exclude.build().unwrap_or_else(|_| Gitignore::empty());
        let global = GitignoreBuilder::new(root).build_global().0;
        Self { root: root.to_owned(), artifacts: crate::artifacts::location(root), dirs: HashMap::new(), excludes: [exclude, global] }
    }

    fn read(&mut self, dir: &Path) {
        let gitignore = dir.join(".gitignore");
        if gitignore.is_file() {
            self.dirs.insert(dir.to_owned(), Gitignore::new(gitignore).0);
        }
    }

    /// Whether `path` or a directory holding it is ignored, though nothing in the Artifacts folder is.
    fn ignored(&self, path: &Path, dir: bool) -> bool {
        if path.starts_with(&self.artifacts) { return false; }
        path.ancestors()
            .take_while(|ancestor| *ancestor != self.root)
            .enumerate()
            .any(|(depth, ancestor)| self.matched(ancestor, dir || depth > 0))
    }

    fn matched(&self, path: &Path, dir: bool) -> bool {
        let local = path
            .ancestors()
            .skip(1)
            .take_while(|ancestor| ancestor.starts_with(&self.root))
            .filter_map(|ancestor| self.dirs.get(ancestor));
        for matcher in local.chain(&self.excludes) {
            let matched = matcher.matched(path, dir);
            if !matched.is_none() {
                return matched.is_ignore();
            }
        }
        false
    }
}

/// Only a newly arrived directory needs to report its files. Initial scans and rescans just install watches.
fn directories<'a>(root: &'a Path, dir: &Path, mut files: Option<&'a mut BTreeSet<String>>) -> impl Iterator<Item = DirEntry> {
    let location = crate::artifacts::location(root);
    let folder = crate::artifacts::folder(root);
    let inside = dir.starts_with(&location);
    let enter = !inside || folder.is_some() && fs::symlink_metadata(dir).is_ok_and(|metadata| metadata.is_dir());
    let walk = enter.then(|| WalkBuilder::new(dir)
        .standard_filters(!inside)
        .hidden(false)
        .require_git(false)
        .filter_entry(move |entry| entry.file_name() != ".git" && entry.path() != location)
        .build());
    let artifacts = folder.filter(|folder| !inside && folder.starts_with(dir)).map(|folder| WalkBuilder::new(folder).standard_filters(false).build());
    walk.into_iter().flatten().chain(artifacts.into_iter().flatten()).flatten().filter(move |entry| {
        if entry.file_type().is_some_and(|kind| kind.is_dir()) { return true; }
        if let Some(files) = &mut files { files.extend(relative(root, entry.path())); }
        false
    })
}

/// The Git directories holding `root`'s HEAD, index, and refs: a worktree's own, the one it shares, and those of
/// the submodules checked out in it.
fn git_dirs(root: &Path) -> Vec<PathBuf> {
    let Some(dir) = git_dir(root) else { return Vec::new() };
    let common = fs::read_to_string(dir.join("commondir")).ok().map(|path| dir.join(path.trim()));
    let mut modules = Vec::new();
    submodule_dirs(&dir.join("modules"), &mut modules);
    std::iter::once(dir).chain(common).chain(modules).filter_map(|dir| crate::paths::canonicalize(dir).ok()).collect()
}

/// Submodule names may hold slashes, so each one's directory can sit several levels under `modules`.
fn submodule_dirs(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten().filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir())) {
        let path = entry.path();
        if path.join("HEAD").is_file() {
            found.push(path);
        } else {
            submodule_dirs(&path, found);
        }
    }
}

fn git_dir(root: &Path) -> Option<PathBuf> {
    let dot_git = root.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git);
    }
    let link = fs::read_to_string(&dot_git).ok()?;
    let dir = root.join(link.strip_prefix("gitdir:")?.trim());
    dir.is_dir().then_some(dir)
}

fn relative(root: &Path, path: &Path) -> Option<String> {
    crate::paths::wire(path.strip_prefix(root).ok()?)
}
