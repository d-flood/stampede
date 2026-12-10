use std::{
    collections::{BTreeSet, HashSet},
    io,
    path::{Component, Path, PathBuf},
    sync::mpsc,
    thread,
};

use ignore::WalkBuilder;
use notify::{RecursiveMode, Watcher};
use tokio::sync::broadcast;

use super::{Changed, Ignores, Signal, debounce, git_dirs, relative};
use crate::projects::Project;

pub type Event = notify::Event;

pub fn start(project: Project, changes: broadcast::Sender<Changed>) -> io::Result<mpsc::Sender<Signal>> {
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
    Ok(signals)
}

pub struct Tree {
    root: PathBuf,
    /// `root` with its symlinks resolved, as notify reports paths.
    real: PathBuf,
    git: Vec<PathBuf>,
    opened: HashSet<PathBuf>,
    ignores: Ignores,
}

impl Tree {
    fn new(root: PathBuf) -> Self {
        let mut tree = Self {
            real: crate::paths::canonicalize(&root).unwrap_or_else(|_| root.clone()),
            git: git_dirs(&root),
            opened: HashSet::new(),
            ignores: Ignores::new(&root),
            root,
        };
        tree.scan(&tree.root.clone());
        tree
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
            if self.ignored(&path, dir) && !self.opened.iter().any(|opened| opened.starts_with(&path)) {
                continue;
            }
            rescan |= path.file_name().is_some_and(|name| name == ".gitignore");
            if dir {
                paths.extend(self.scan(&path));
            } else if !path.exists() {
                self.ignores.dirs.retain(|dir, _| !dir.starts_with(&path));
            }
            paths.insert(rel);
        }
        if rescan {
            self.ignores.dirs.clear();
            self.scan(&self.root.clone());
        }
        (paths, git)
    }

    pub fn open(&mut self, path: PathBuf) {
        self.opened.insert(path);
    }

    /// Reads the ignore rules in `dir`, giving its files.
    fn scan(&mut self, dir: &Path) -> Vec<String> {
        let mut files = Vec::new();
        let walk = WalkBuilder::new(dir)
            .hidden(false)
            .require_git(false)
            .filter_entry(|entry| entry.file_name() != ".git")
            .build();
        for entry in walk.flatten() {
            if entry.file_type().is_some_and(|kind| kind.is_dir()) {
                self.ignores.read(entry.path());
            } else {
                files.extend(relative(&self.root, entry.path()));
            }
        }
        files
    }

    /// Whether `path` or a directory holding it is ignored, since notify reports inside ignored directories too.
    fn ignored(&self, path: &Path, dir: bool) -> bool {
        path.ancestors()
            .take_while(|ancestor| *ancestor != self.root)
            .enumerate()
            .any(|(depth, ancestor)| self.ignores.ignored(ancestor, dir || depth > 0))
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
