use std::{
    collections::{BTreeSet, HashMap, HashSet},
    ffi::{OsStr, OsString, c_int},
    fs, io,
    os::unix::{
        ffi::OsStrExt,
        io::{AsRawFd, RawFd},
    },
    path::{Path, PathBuf},
    sync::LazyLock,
};

use inotify::{EventMask, Inotify, WatchMask, Watches};
use tokio::{
    io::{Interest, unix::AsyncFd},
    sync::{Semaphore, broadcast, mpsc},
    time::{Instant, sleep_until},
};

use super::{Changed, DEBOUNCE, Ignores, directories, git_dirs};
use crate::projects::Project;

const CHANGES: WatchMask = WatchMask::ATTRIB
    .union(WatchMask::CREATE)
    .union(WatchMask::DELETE)
    .union(WatchMask::MODIFY)
    .union(WatchMask::MOVED_FROM)
    .union(WatchMask::MOVED_TO)
    .union(WatchMask::DELETE_SELF)
    .union(WatchMask::MOVE_SELF);

const ROOT_PARENT: i32 = 0;
const MAX_DEPTH: usize = 256;

/// Serialize initial directory walks across open Projects so startup doesn't peak memory across all of them at once.
static SCAN_LIMIT: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(1));

unsafe extern "C" {
    fn inotify_rm_watch(fd: c_int, wd: c_int) -> c_int;
}

pub struct Handle(mpsc::UnboundedSender<PathBuf>);

impl Handle {
    pub fn open(&self, path: PathBuf) {
        let _ = self.0.send(path);
    }

    pub fn stop(&self) {}
}

struct Event {
    wd: i32,
    mask: EventMask,
    name: Option<OsString>,
}

pub fn start(project: Project, changes: broadcast::Sender<Changed>) -> io::Result<Handle> {
    let inotify = Inotify::init()?;
    let (opened, mut openings) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut pending_opens = Vec::new();
        let _permit = loop {
            tokio::select! {
                permit = SCAN_LIMIT.acquire() => match permit {
                    Ok(permit) => break permit,
                    Err(_) => return,
                },
                cmd = openings.recv() => match cmd {
                    Some(path) => pending_opens.push(path),
                    None => return,
                },
            }
        };
        if openings.is_closed() {
            return;
        }
        let watches = inotify.watches();
        let fd = inotify.as_raw_fd();
        let root = PathBuf::from(&project.path);
        let Ok(mut tree) = tokio::task::spawn_blocking(move || {
            let mut tree = Tree::new(root, watches, fd);
            for path in pending_opens {
                tree.open(path);
            }
            tree.shrink_to_fit();
            crate::memory::trim();
            tree
        }).await else { return };
        drop(_permit);

        // SAFETY: `Inotify` owns its fd via `FdGuard` and does not close it while `AsyncFd` is registered.
        let Ok(mut async_fd) = (unsafe { AsyncFd::register_with_interest(inotify, Interest::READABLE) }) else { return };
        let mut buffer = [0u8; 4096];

        loop {
            while let Ok(path) = openings.try_recv() {
                tree.open(path);
            }
            if openings.is_closed() {
                break;
            }
            let mut batch = Vec::new();
            tokio::select! {
                cmd = openings.recv() => match cmd {
                    Some(path) => { tree.open(path); continue; }
                    None => break,
                },
                readable = async_fd.readable_mut() => match readable {
                    Ok(mut guard) => {
                        if !drain_events(&mut guard, &mut buffer, &mut batch) {
                            break;
                        }
                    }
                    Err(_) => break,
                },
            }
            if batch.is_empty() {
                continue;
            }
            let deadline = Instant::now() + DEBOUNCE;
            loop {
                tokio::select! {
                    _ = sleep_until(deadline) => break,
                    cmd = openings.recv() => match cmd {
                        Some(path) => tree.open(path),
                        None => return,
                    },
                    readable = async_fd.readable_mut() => match readable {
                        Ok(mut guard) => {
                            if !drain_events(&mut guard, &mut buffer, &mut batch) {
                                return;
                            }
                        }
                        Err(_) => return,
                    },
                }
            }
            let Ok((returned, paths, git)) = tokio::task::spawn_blocking(move || {
                let (paths, git) = tree.absorb(batch);
                (tree, paths, git)
            }).await else { break };
            tree = returned;
            if !paths.is_empty() || git {
                let paths = paths.into_iter().collect();
                let _ = changes.send(Changed { project_id: project.id.clone(), paths, git });
            }
        }
    });
    Ok(Handle(opened))
}

fn drain_events(guard: &mut tokio::io::unix::AsyncFdReadyMutGuard<'_, Inotify>, buffer: &mut [u8], batch: &mut Vec<Event>) -> bool {
    loop {
        match guard.get_inner_mut().read_events(buffer) {
            Ok(events) => {
                for event in events {
                    batch.push(Event {
                        wd: event.wd.get_watch_descriptor_id(),
                        mask: event.mask,
                        name: event.name.map(OsString::from),
                    });
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                guard.clear_ready();
                return true;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return false,
        }
    }
}

#[derive(Clone, Copy)]
struct DirNode {
    parent: i32,
    start: u32,
    len: u16,
}

#[derive(Default)]
struct DirTable {
    nodes: HashMap<i32, DirNode>,
    names: Vec<u8>,
}

impl DirTable {
    fn name(&self, node: DirNode) -> &[u8] {
        let start = node.start as usize;
        &self.names[start..start + node.len as usize]
    }

    fn insert(&mut self, wd: i32, parent: i32, name: &[u8]) -> bool {
        if let Some(&existing) = self.nodes.get(&wd)
            && existing.parent == parent
            && self.name(existing) == name
        {
            return false;
        }
        let Ok(len) = u16::try_from(name.len()) else { return false };
        let start = if len == 0 {
            0
        } else {
            let Ok(start) = u32::try_from(self.names.len()) else { return false };
            self.names.extend_from_slice(name);
            start
        };
        self.nodes.insert(wd, DirNode { parent, start, len });
        true
    }

    fn remove(&mut self, wd: i32) {
        self.nodes.remove(&wd);
    }

    fn path(&self, wd: i32, leaf: Option<&OsStr>) -> Option<String> {
        let mut parts: Vec<&[u8]> = Vec::new();
        let mut current = wd;
        for _ in 0..MAX_DEPTH {
            let node = *self.nodes.get(&current)?;
            if node.len > 0 {
                parts.push(self.name(node));
            }
            if node.parent == ROOT_PARENT {
                break;
            }
            current = node.parent;
        }
        parts.reverse();
        if let Some(leaf) = leaf {
            parts.push(leaf.as_bytes());
        }
        let total: usize = parts.iter().map(|part| part.len()).sum::<usize>() + parts.len().saturating_sub(1);
        let mut bytes = Vec::with_capacity(total);
        for (index, part) in parts.into_iter().enumerate() {
            if index > 0 {
                bytes.push(b'/');
            }
            bytes.extend_from_slice(part);
        }
        String::from_utf8(bytes).ok()
    }

    fn find_child(&self, parent: i32, name: &[u8]) -> Option<i32> {
        self.nodes.iter().find_map(|(&wd, &node)| {
            (node.parent == parent && self.name(node) == name).then_some(wd)
        })
    }

    fn forget_subtree(&mut self, target: i32, fd: RawFd) {
        let mut removed = Vec::new();
        for &wd in self.nodes.keys() {
            let mut current = wd;
            for _ in 0..MAX_DEPTH {
                if current == target {
                    removed.push(wd);
                    break;
                }
                let Some(&node) = self.nodes.get(&current) else { break };
                if node.parent == ROOT_PARENT {
                    break;
                }
                current = node.parent;
            }
        }
        for wd in removed {
            self.nodes.remove(&wd);
            unsafe { inotify_rm_watch(fd, wd) };
        }
    }

    fn clear(&mut self, fd: RawFd) {
        for wd in self.nodes.drain().map(|(wd, _)| wd) {
            unsafe { inotify_rm_watch(fd, wd) };
        }
        self.names.clear();
        self.names.shrink_to_fit();
    }

    fn shrink_to_fit(&mut self) {
        self.nodes.shrink_to_fit();
        self.names.shrink_to_fit();
    }
}

struct Tree {
    root: PathBuf,
    git: HashMap<i32, (PathBuf, bool)>,
    watches: Watches,
    fd: RawFd,
    dirs: DirTable,
    opened: HashSet<PathBuf>,
    ignores: Ignores,
}

impl Tree {
    fn new(root: PathBuf, watches: Watches, fd: RawFd) -> Self {
        let mut tree = Self {
            ignores: Ignores::new(&root),
            root,
            git: HashMap::new(),
            watches,
            fd,
            dirs: DirTable::default(),
            opened: HashSet::new(),
        };
        tree.watch_git_dirs();
        tree.scan(&tree.root.clone(), None);
        tree.reach_artifacts(None);
        tree
    }

    fn shrink_to_fit(&mut self) {
        self.dirs.shrink_to_fit();
        self.git.shrink_to_fit();
    }

    fn absorb(&mut self, batch: Vec<Event>) -> (BTreeSet<String>, bool) {
        let mut paths = BTreeSet::new();
        let mut git = false;
        let mut rescan = false;
        for Event { wd, mask, name } in batch {
            if mask.contains(EventMask::IGNORED) {
                self.dirs.remove(wd);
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
            let Some(rel) = self.dirs.path(wd, name.as_deref()) else { continue };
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
                    if gone {
                        self.forget(wd, name.as_deref(), &path);
                    } else if dir {
                        self.reach_artifacts(Some(&mut paths));
                    }
                }
                continue;
            }
            rescan |= path.file_name().is_some_and(|name| name == ".gitignore");
            if gone {
                self.forget(wd, name.as_deref(), &path);
            } else if dir {
                self.scan(&path, Some(&mut paths));
            }
            paths.insert(rel);
        }
        if rescan {
            self.dirs.clear(self.fd);
            self.ignores.dirs.clear();
            self.scan(&self.root.clone(), None);
            self.reach_artifacts(None);
            for path in self.opened.clone() {
                self.open(path);
            }
            self.shrink_to_fit();
            crate::memory::trim();
        }
        (paths, git)
    }

    fn open(&mut self, path: PathBuf) {
        self.opened.insert(path.clone());
        if let Some(parent) = path.parent()
            && parent.starts_with(&self.root)
            && let Err(error) = self.watch_chain(parent, CHANGES)
        {
            eprintln!("cannot watch {}: {error}", parent.display());
        }
    }

    fn watch_with_parent(&mut self, path: &Path, parent: i32, mask: WatchMask) -> io::Result<(i32, bool)> {
        let name = if parent == ROOT_PARENT {
            &b""[..]
        } else {
            path.file_name().ok_or_else(|| io::Error::other("directory has no name"))?.as_bytes()
        };
        let wd = self.watches.add(path, mask)?.get_watch_descriptor_id();
        let added = self.dirs.insert(wd, parent, name);
        Ok((wd, added))
    }

    /// Watches every directory from `self.root` down to `dir`, returning `dir`'s watch descriptor and whether it was new.
    fn watch_chain(&mut self, dir: &Path, mask: WatchMask) -> io::Result<(i32, bool)> {
        let mut chain = Vec::new();
        let mut current = dir;
        loop {
            chain.push(current);
            if current == self.root {
                break;
            }
            current = current.parent().ok_or_else(|| io::Error::other("path outside root"))?;
        }
        chain.reverse();
        let mut parent = ROOT_PARENT;
        let mut added = false;
        for step in chain {
            let (wd, step_added) = self.watch_with_parent(step, parent, mask)?;
            parent = wd;
            added = step_added;
        }
        Ok((parent, added))
    }

    fn scan(&mut self, dir: &Path, files: Option<&mut BTreeSet<String>>) {
        let mut failure = None;
        let root = self.root.clone();
        let mut stack: Vec<(PathBuf, i32)> = Vec::new();
        for entry in directories(&root, dir, files) {
            let path = entry.path();
            while stack.last().is_some_and(|(parent, _)| path.parent() != Some(parent.as_path())) {
                stack.pop();
            }
            let result = if let Some(&(_, parent_wd)) = stack.last() {
                self.watch_with_parent(path, parent_wd, CHANGES)
            } else {
                self.watch_chain(path, CHANGES)
            };
            match result {
                Ok((_, false)) if path == dir => return,
                Ok((wd, _)) => stack.push((path.to_owned(), wd)),
                Err(error) => failure = Some(error),
            }
        }
        if let Some(error) = failure {
            eprintln!("cannot watch all of {}: {error}", dir.display());
        }
    }

    /// Watches the directories holding the Artifacts folder even when ignored, to see it appear.
    fn reach_artifacts(&mut self, files: Option<&mut BTreeSet<String>>) {
        let artifacts = self.ignores.artifacts.clone();
        if let Some(parent) = artifacts.parent()
            && parent.starts_with(&self.root)
        {
            let _ = self.watch_chain(parent, CHANGES | WatchMask::DONT_FOLLOW | WatchMask::ONLYDIR);
        }
        self.scan(&artifacts, files);
    }

    fn forget(&mut self, wd: i32, name: Option<&OsStr>, path: &Path) {
        let target = match name {
            Some(name) => self.dirs.find_child(wd, name.as_bytes()),
            None => Some(wd),
        };
        if let Some(target) = target {
            self.dirs.forget_subtree(target, self.fd);
        }
        self.ignores.dirs.retain(|dir, _| !dir.starts_with(path));
    }

    fn watch_git_dirs(&mut self) {
        for dir in git_dirs(&self.root) {
            self.watch_git(&dir, true);
            self.watch_refs(&dir.join("refs"));
        }
    }

    fn watch_git(&mut self, dir: &Path, metadata: bool) {
        match self.watches.add(dir, CHANGES) {
            Ok(wd) => { self.git.insert(wd.get_watch_descriptor_id(), (dir.to_owned(), metadata)); }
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
