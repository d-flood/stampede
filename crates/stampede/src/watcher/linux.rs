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

use super::{Changed, Ignores, Signal, debounce, directories, git_dirs};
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
    relative_dirs: HashMap<WatchDescriptor, Box<Path>>,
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
            relative_dirs: HashMap::new(),
            opened: HashSet::new(),
        };
        tree.watch_git_dirs();
        tree.scan(&tree.root.clone(), None);
        tree.reach_artifacts(None);
        tree
    }

    pub fn absorb(&mut self, batch: Vec<Event>) -> (BTreeSet<String>, bool) {
        let mut paths = BTreeSet::new();
        let mut git = false;
        let mut rescan = false;
        for Event { wd, mask, name } in batch {
            if mask.contains(EventMask::IGNORED) {
                self.relative_dirs.remove(&wd);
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
            let Some(parent) = self.relative_dirs.get(&wd) else { continue };
            let rel = match name {
                Some(name) => parent.join(name),
                None => parent.to_path_buf(),
            };
            let Ok(rel) = rel.into_os_string().into_string() else { continue };
            if rel == ".git" {
                self.watch_git_dirs();
                git = true;
                continue;
            }
            if rel.is_empty() || Path::new(&rel).starts_with(".git") {
                continue;
            }
            let path = self.root.join(&rel);
            let dir = mask.contains(EventMask::ISDIR) || path.is_dir();
            let gone = mask.intersects(EventMask::DELETE_SELF | EventMask::MOVE_SELF)
                || mask.contains(EventMask::ISDIR) && mask.intersects(EventMask::DELETE | EventMask::MOVED_FROM);
            if self.ignores.ignored(&path, dir) && !self.opened.iter().any(|opened| opened.starts_with(&path)) {
                if self.ignores.artifacts.starts_with(&path) {
                    if gone { self.forget(&path, &rel); } else if dir { self.reach_artifacts(Some(&mut paths)); }
                }
                continue;
            }
            rescan |= path.file_name().is_some_and(|name| name == ".gitignore");
            if gone {
                self.forget(&path, &rel);
            } else if dir {
                self.scan(&path, Some(&mut paths));
            }
            paths.insert(rel);
        }
        if rescan {
            for (wd, _) in self.relative_dirs.drain() {
                let _ = self.watches.remove(wd);
            }
            self.ignores.dirs.clear();
            self.scan(&self.root.clone(), None);
            self.reach_artifacts(None);
            for path in self.opened.clone() { self.open(path); }
        }
        (paths, git)
    }

    pub fn open(&mut self, path: PathBuf) {
        self.opened.insert(path.clone());
        for parent in path.ancestors().skip(1) {
            if !parent.starts_with(&self.root) { break; }
            if let Err(error) = self.watch_dir(parent, CHANGES) {
                eprintln!("cannot watch {}: {error}", parent.display());
            }
        }
    }

    fn watch_dir(&mut self, path: &Path, mask: WatchMask) -> io::Result<bool> {
        let relative = path.strip_prefix(&self.root).map_err(io::Error::other)?;
        let wd = self.watches.add(path, mask)?;
        Ok(self.relative_dirs.insert(wd, relative.into()).is_none())
    }

    fn scan(&mut self, dir: &Path, files: Option<&mut BTreeSet<String>>) {
        let mut failure = None;
        let root = self.root.clone();
        for entry in directories(&root, dir, files) {
            let path = entry.path();
            match self.watch_dir(path, CHANGES) {
                Ok(false) if path == dir => return,
                Ok(_) => (),
                Err(error) => failure = Some(error),
            }
            self.ignores.read(path);
        }
        if let Some(error) = failure {
            eprintln!("cannot watch all of {}: {error}", dir.display());
        }
    }

    /// Watches the directories holding the Artifacts folder even when ignored, to see it appear.
    fn reach_artifacts(&mut self, files: Option<&mut BTreeSet<String>>) {
        let artifacts = self.ignores.artifacts.clone();
        for dir in artifacts.ancestors().skip(1) {
            if dir == self.root { break; }
            let _ = self.watch_dir(dir, CHANGES | WatchMask::DONT_FOLLOW | WatchMask::ONLYDIR);
        }
        self.scan(&artifacts, files);
    }

    fn forget(&mut self, path: &Path, rel: &str) {
        self.relative_dirs.retain(|wd, dir| {
            let gone = dir.starts_with(rel);
            if gone {
                let _ = self.watches.remove(wd.clone());
            }
            !gone
        });
        self.ignores.dirs.retain(|dir, _| !dir.starts_with(path));
    }

    fn close(mut self) {
        for wd in self.relative_dirs.into_keys().chain(self.git.into_keys()) {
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
