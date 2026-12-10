use std::{
    collections::{BTreeSet, HashMap, HashSet},
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
};

use inotify::{EventMask, Inotify, WatchDescriptor, WatchMask, Watches};
use tokio::sync::broadcast;

use super::{Changed, Ignores, Signal, debounce, git_dirs, relative, walk};
use crate::projects::Project;

const CHANGES: WatchMask = WatchMask::ATTRIB
    .union(WatchMask::CREATE)
    .union(WatchMask::DELETE)
    .union(WatchMask::MODIFY)
    .union(WatchMask::MOVED_FROM)
    .union(WatchMask::MOVED_TO)
    .union(WatchMask::DELETE_SELF)
    .union(WatchMask::MOVE_SELF);

pub struct Event {
    wd: WatchDescriptor,
    mask: EventMask,
    name: Option<OsString>,
}

pub fn start(project: Project, changes: broadcast::Sender<Changed>) -> io::Result<mpsc::Sender<Signal>> {
    let (signals, pending) = mpsc::channel();
    let mut inotify = Inotify::init()?;
    let watches = inotify.watches();
    let events = signals.clone();
    thread::spawn(move || {
        let mut buffer = [0; 4096];
        loop {
            let read = match inotify.read_events_blocking(&mut buffer) {
                Ok(read) => read.map(|event| Event { wd: event.wd, mask: event.mask, name: event.name.map(OsString::from) }).collect(),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            if events.send(Signal::Events(read)).is_err() {
                break;
            }
        }
    });
    thread::spawn(move || {
        let mut tree = Tree::new(PathBuf::from(&project.path), watches);
        debounce(&project.id, &changes, &pending, &mut tree);
        // Removing the watches wakes the reader, which then stops on the closed channel.
        drop(pending);
        tree.close();
    });
    Ok(signals)
}

pub struct Tree {
    root: PathBuf,
    git: HashMap<WatchDescriptor, (PathBuf, bool)>,
    watches: Watches,
    dirs: HashMap<WatchDescriptor, PathBuf>,
    opened: HashSet<PathBuf>,
    ignores: Ignores,
}

impl Tree {
    fn new(root: PathBuf, watches: Watches) -> Self {
        let mut tree = Self {
            ignores: Ignores::new(&root),
            root,
            git: HashMap::new(),
            watches,
            dirs: HashMap::new(),
            opened: HashSet::new(),
        };
        tree.watch_git_dirs();
        tree.scan(&tree.root.clone());
        tree.reach_artifacts();
        tree
    }

    pub fn absorb(&mut self, batch: Vec<Event>) -> (BTreeSet<String>, bool) {
        let mut paths = BTreeSet::new();
        let mut git = false;
        let mut rescan = false;
        for Event { wd, mask, name } in batch {
            if mask.contains(EventMask::IGNORED) {
                self.dirs.remove(&wd);
                self.git.remove(&wd);
                continue;
            }
            if let Some((dir, metadata)) = self.git.get(&wd).cloned() {
                if let Some(name) = name {
                    if metadata {
                        git |= name == "HEAD" || name == "index" || name == "config" || name == "packed-refs" || name == "refs";
                        if name == "refs" {
                            self.watch_refs(&dir.join(name));
                        }
                    } else if !name.to_string_lossy().ends_with(".lock") {
                        git = true;
                        if mask.contains(EventMask::ISDIR) {
                            self.watch_refs(&dir.join(name));
                        }
                    }
                } else if mask.intersects(EventMask::DELETE_SELF | EventMask::MOVE_SELF) {
                    git = true;
                }
                continue;
            }
            let Some(parent) = self.dirs.get(&wd) else { continue };
            let path = match name {
                Some(name) => parent.join(name),
                None => parent.clone(),
            };
            let Some(rel) = relative(&self.root, &path) else { continue };
            if rel == ".git" {
                self.watch_git_dirs();
                git = true;
                continue;
            }
            if rel.is_empty() || Path::new(&rel).starts_with(".git") {
                continue;
            }
            let dir = mask.contains(EventMask::ISDIR) || path.is_dir();
            let gone = mask.intersects(EventMask::DELETE_SELF | EventMask::MOVE_SELF)
                || mask.contains(EventMask::ISDIR) && mask.intersects(EventMask::DELETE | EventMask::MOVED_FROM);
            if self.ignores.ignored(&path, dir) && !self.opened.iter().any(|opened| opened.starts_with(&path)) {
                if self.ignores.artifacts.starts_with(&path) {
                    if gone { self.forget(&path); } else if dir { paths.extend(self.reach_artifacts()); }
                }
                continue;
            }
            rescan |= path.file_name().is_some_and(|name| name == ".gitignore");
            if gone {
                self.forget(&path);
            } else if dir {
                paths.extend(self.scan(&path));
            }
            paths.insert(rel);
        }
        if rescan {
            for (wd, _) in self.dirs.drain() {
                let _ = self.watches.remove(wd);
            }
            self.ignores.dirs.clear();
            self.scan(&self.root.clone());
            self.reach_artifacts();
            for path in self.opened.clone() { self.open(path); }
        }
        (paths, git)
    }

    pub fn open(&mut self, path: PathBuf) {
        self.opened.insert(path.clone());
        for parent in path.ancestors().skip(1).take_while(|parent| parent.starts_with(&self.root)) {
            match self.watches.add(parent, CHANGES) {
                Ok(wd) => { self.dirs.insert(wd, parent.to_owned()); }
                Err(error) => eprintln!("cannot watch {}: {error}", parent.display()),
            }
        }
    }

    /// Watches `dir` and what it holds, giving its files; nothing when `dir` was already watched.
    fn scan(&mut self, dir: &Path) -> Vec<String> {
        let mut files = Vec::new();
        let mut failure = None;
        for entry in walk(&self.root, dir) {
            let path = entry.path();
            if !entry.file_type().is_some_and(|kind| kind.is_dir()) {
                files.extend(relative(&self.root, path));
                continue;
            }
            match self.watches.add(path, CHANGES) {
                Ok(wd) => {
                    if self.dirs.insert(wd, path.to_owned()).is_some() && path == dir {
                        return files;
                    }
                }
                Err(error) => failure = Some(error),
            }
            self.ignores.read(path);
        }
        if let Some(error) = failure {
            eprintln!("cannot watch all of {}: {error}", dir.display());
        }
        files
    }

    /// Watches the directories holding the Artifacts folder even when ignored, to see it appear, giving its files.
    fn reach_artifacts(&mut self) -> Vec<String> {
        let artifacts = self.ignores.artifacts.clone();
        for dir in artifacts.ancestors().skip(1).take_while(|dir| *dir != self.root) {
            if let Ok(wd) = self.watches.add(dir, CHANGES | WatchMask::DONT_FOLLOW | WatchMask::ONLYDIR) {
                self.dirs.insert(wd, dir.to_owned());
            }
        }
        self.scan(&artifacts)
    }

    fn forget(&mut self, path: &Path) {
        self.dirs.retain(|wd, dir| {
            let gone = dir.starts_with(path);
            if gone {
                let _ = self.watches.remove(wd.clone());
            }
            !gone
        });
        self.ignores.dirs.retain(|dir, _| !dir.starts_with(path));
    }

    fn close(mut self) {
        for wd in self.dirs.into_keys().chain(self.git.into_keys()) {
            let _ = self.watches.remove(wd);
        }
    }

    fn watch_git_dirs(&mut self) {
        for dir in git_dirs(&self.root) {
            self.watch_git(&dir, true);
            self.watch_refs(&dir.join("refs"));
        }
    }

    fn watch_git(&mut self, dir: &Path, metadata: bool) {
        match self.watches.add(dir, CHANGES) {
            Ok(wd) => { self.git.insert(wd, (dir.to_owned(), metadata)); }
            Err(error) => eprintln!("cannot watch {}: {error}", dir.display()),
        }
    }

    fn watch_refs(&mut self, dir: &Path) {
        let Ok(entries) = fs::read_dir(dir) else { return };
        self.watch_git(dir, false);
        for entry in entries.flatten().filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir())) {
            self.watch_refs(&entry.path());
        }
    }
}
