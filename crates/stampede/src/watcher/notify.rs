use std::{
    collections::{BTreeSet, HashSet},
    io,
    path::{Component, Path, PathBuf},
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::Instant,
};

use notify::{RecursiveMode, Watcher};
use tokio::sync::broadcast;

use super::{Changed, DEBOUNCE, Ignores, directories, git_dirs, relative};
use crate::projects::Project;

type Event = notify::Event;

enum Signal {
    Events(Vec<Event>),
    Open(PathBuf),
    Stop,
}

pub struct Handle(mpsc::Sender<Signal>);

impl Handle {
    pub fn open(&self, path: PathBuf) {
        let _ = self.0.send(Signal::Open(path));
    }

    pub fn stop(&self) {
        let _ = self.0.send(Signal::Stop);
    }
}

pub fn start(project: Project, changes: broadcast::Sender<Changed>) -> io::Result<Handle> {
    let (signals, pending) = mpsc::channel();
    let events = signals.clone();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
        if let Ok(event) = event {
            let _ = events.send(Signal::Events(vec![event]));
        }
    }).map_err(io::Error::other)?;
    thread::spawn(move || {
        let mut tree = Tree::new(PathBuf::from(&project.path));
        let outside = tree.git.iter().filter(|dir| !dir.starts_with(&tree.real)
            && !tree.git.iter().any(|other| *dir != other && dir.starts_with(other)));
        for path in std::iter::once(&tree.real).chain(outside) {
            if let Err(error) = watcher.watch(path, RecursiveMode::Recursive) {
                eprintln!("cannot watch {}: {error}", path.display());
            }
        }
        debounce(&project.id, &changes, &pending, &mut tree);
    });
    Ok(Handle(signals))
}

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
            let _ = changes.send(Changed { project_id: project_id.to_owned(), paths, git, overflow: false });
        }
    }
}

struct Tree {
    root: PathBuf,
    /// `root` with its symlinks resolved, as notify reports paths.
    real: PathBuf,
    git: Vec<PathBuf>,
    opened: HashSet<PathBuf>,
    ignores: Ignores,
}

impl Tree {
    fn new(root: PathBuf) -> Self {
        Self {
            real: crate::paths::canonicalize(&root).unwrap_or_else(|_| root.clone()),
            git: git_dirs(&root),
            opened: HashSet::new(),
            ignores: Ignores::new(&root),
            root,
        }
    }

    pub fn absorb(&mut self, batch: Vec<Event>) -> (BTreeSet<String>, bool) {
        let mut paths = BTreeSet::new();
        let mut git = false;
        let mut rescan = false;
        for real in batch.into_iter().filter(|event| !event.kind.is_access()).flat_map(|event| event.paths) {
            if let Some(dir) = self.git.iter().filter(|dir| real.starts_with(dir)).max_by_key(|dir| dir.as_os_str().len()) {
                git |= git_changed(real.strip_prefix(dir).unwrap());
                continue;
            }
            let Ok(path) = real.strip_prefix(&self.real).map(|rel| self.root.join(rel)) else { continue };
            let Some(rel) = relative(&self.root, &path) else { continue };
            if rel == ".git" {
                self.git = git_dirs(&self.root);
                git = true;
                continue;
            }
            if rel.is_empty() || Path::new(&rel).starts_with(".git") {
                continue;
            }
            let dir = path.is_dir();
            if self.ignores.ignored(&path, dir) && !self.opened.iter().any(|opened| opened.starts_with(&path)) {
                continue;
            }
            rescan |= path.file_name().is_some_and(|name| name == ".gitignore");
            if dir {
                self.scan(&path, Some(&mut paths));
            } else if !path.exists() {
                self.ignores.dirs.retain(|dir, _| !dir.starts_with(&path));
            }
            paths.insert(rel);
        }
        if rescan {
            self.ignores.dirs.clear();
        }
        (paths, git)
    }

    pub fn open(&mut self, path: PathBuf) {
        self.opened.insert(path);
    }

    fn scan(&mut self, dir: &Path, files: Option<&mut BTreeSet<String>>) {
        for _ in directories(&self.root, dir, files) {}
    }
}

fn git_changed(path: &Path) -> bool {
    let mut parts = path.components().map(Component::as_os_str);
    match parts.next().and_then(|part| part.to_str()) {
        None => true,
        Some("refs") => !path.to_string_lossy().ends_with(".lock"),
        Some("HEAD" | "index" | "config" | "packed-refs") => parts.next().is_none(),
        Some(_) => false,
    }
}
