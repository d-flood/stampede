use super::*;
use std::time::Duration;

impl Snapshots {
    pub(super) fn schedule_cleanup(self: &Arc<Self>) {
        let snapshots = Arc::clone(self);
        let mut config = self.config.clone();
        tokio::spawn(async move {
            let mut daily = tokio::time::interval(Duration::from_millis(DAY));
            let mut limit = config.borrow().storage.snapshot_history_max_mib;
            loop {
                tokio::select! {
                    _ = daily.tick() => {}
                    changed = config.changed() => {
                        if changed.is_err() { break; }
                        let updated = config.borrow().storage.snapshot_history_max_mib;
                        if updated == limit { continue; }
                        limit = updated;
                    }
                }
                let snapshots = Arc::clone(&snapshots);
                let result = tokio::task::spawn_blocking(move || snapshots.maintain()).await;
                if !matches!(result, Ok(Ok(()))) { eprintln!("cannot maintain Snapshots: {result:?}"); }
            }
        });
    }

    pub(super) fn initialize_usage(&self) -> io::Result<()> {
        let mut used = self.used.lock().unwrap();
        if used.is_none() { *used = Some(storage::size(&self.root)?); }
        Ok(())
    }

    fn maintain(&self) -> io::Result<()> {
        self.initialize_usage()?;
        let mut usage = self.used.lock().unwrap();
        let used = usage.as_mut().unwrap();
        let limit = self.config.borrow().storage.snapshot_history_max_mib.saturating_mul(1024 * 1024);
        self.trim(used, limit, true)
    }

    fn trim(&self, used: &mut u64, target: u64, expire: bool) -> io::Result<()> {
        let cutoff = now().saturating_sub(AGE);
        let open = self.projects.list();
        let mut candidates = Vec::new();
        for dir in storage::directories(&self.root)? {
            let Some(project) = dir.file_name().and_then(|name| name.to_str()) else { continue };
            if project.len() != 12 || !project.bytes().all(|byte| byte.is_ascii_hexdigit()) { continue; }
            let handle = self.handle(project);
            // Writers hold their Project lock while waiting to commit against the shared budget.
            let Ok(mut history) = handle.try_lock() else { continue };
            if !history.loaded { *history = load(&dir); }
            if history.incomplete { continue; }
            if expire {
                let expired = history.snapshots.iter().take_while(|snapshot| snapshot.at < cutoff).count();
                self.compact(&dir, &mut history, expired, used, None)?;
            }
            if *used > target && let Some(last) = history.snapshots.last() {
                candidates.push((open.iter().any(|p| p.id == project), last.at, project.to_owned()));
            }
        }
        candidates.sort_unstable();
        for (open, _, project) in candidates {
            if *used <= target { break; }
            let dir = self.root.join(&project);
            let handle = self.handle(&project);
            let Ok(mut history) = handle.try_lock() else { continue };
            if !history.loaded { *history = load(&dir); }
            self.reclaim(&dir, &mut history, used, target, None)?;
            if *used > target && !open {
                let count = history.snapshots.len();
                self.compact(&dir, &mut history, count, used, None)?;
            }
        }
        Ok(())
    }

    fn reclaim(&self, dir: &Path, history: &mut History, used: &mut u64, target: u64, incoming: Option<&Snapshot>) -> io::Result<()> {
        while *used > target && history.snapshots.len() > 2 {
            let n = history.snapshots.len();
            self.compact(dir, history, n / 2 + 1, used, incoming)?;
            if history.snapshots.len() == n { break; }
        }
        Ok(())
    }

    fn compact(&self, dir: &Path, history: &mut History, count: usize, used: &mut u64, incoming: Option<&Snapshot>) -> io::Result<()> {
        if count == 0 || history.incomplete { return Ok(()); }
        let pending = self.pending.lock().unwrap();
        let count = history.snapshots[..count].iter().take_while(|snapshot| {
            !snapshot.chat.as_ref().is_some_and(|chat| pending.get(chat).is_some_and(|turn| turn.turn == snapshot.turn))
        }).count();
        drop(pending);
        let all = count == history.snapshots.len();
        if count == 0 || (!all && count == 1 && history.snapshots[0].chat.is_none()) { return Ok(()); }
        let before = storage::size(dir)?;
        let last = &history.snapshots[count - 1];
        if all {
            write(dir, "last-id", last.id.to_string().as_bytes())?;
        } else {
            let mut carried = BTreeMap::new();
            for file in history.snapshots[..count].iter().flat_map(|snapshot| &snapshot.files) {
                match file.state {
                    FileState::Deleted => carried.remove(&file.path),
                    _ => carried.insert(file.path.clone(), file.state.clone()),
                };
            }
            let baseline = Snapshot {
                id: last.id, project: last.project.clone(), at: last.at, phase: Phase::Before,
                chat: None, title: None, turn: None, session: None, missed: Vec::new(),
                files: carried.into_iter().map(|(path, state)| File { path, state }).collect(),
            };
            write(dir, &format!("{:08}.json", baseline.id), &serde_json::to_vec_pretty(&baseline)?)?;
            history.snapshots[count - 1] = baseline;
        }
        let remove = if all { count } else { count - 1 };
        for snapshot in &history.snapshots[..remove] {
            if let Err(error) = fs::remove_file(dir.join(format!("{:08}.json", snapshot.id))) {
                history.loaded = false;
                return Err(error);
            }
        }
        history.snapshots.drain(..remove);
        if all { history.head.clear(); history.dirty.clear(); }
        let referenced: HashSet<&str> = history.snapshots.iter().chain(incoming).flat_map(|snapshot| &snapshot.files).filter_map(|file| match &file.state {
            FileState::Content { hash, .. } => Some(hash.as_str()),
            _ => None,
        }).collect();
        let contents = dir.join("contents");
        if contents.symlink_metadata().is_ok_and(|metadata| metadata.is_dir()) {
            for kept in storage::directories(&contents)? {
                if !kept.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.len() == 2 && name.bytes().all(|b| b.is_ascii_hexdigit())) { continue; }
                for entry in fs::read_dir(&kept)? {
                    let entry = entry?;
                    if entry.file_type()?.is_file() && entry.file_name().to_str().is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) && !referenced.contains(hash)) {
                        fs::remove_file(entry.path())?;
                    }
                }
                let _ = fs::remove_dir(kept);
            }
        }
        *used = used.saturating_add(storage::size(dir)?).saturating_sub(before);
        Ok(())
    }
}

impl NewCopies<'_> {
    pub(super) fn commit(mut self, history: &mut History, snapshot: &Snapshot, manifest: &[u8], restoring: bool) -> io::Result<()> {
        let snapshots = self.snapshots;
        let dir = snapshots.root.join(&snapshot.project);
        let settings = snapshots.config.borrow().storage.clone();
        let limit = settings.snapshot_history_max_mib.saturating_mul(1024 * 1024);
        let added = self.added + (manifest.len() as u64).next_multiple_of(4096);
        let mut usage = snapshots.used.lock().unwrap();
        let used = usage.as_mut().unwrap();
        let full = || io::Error::new(io::ErrorKind::StorageFull, format!("Snapshot history exceeds the {} MiB storage budget.", settings.snapshot_history_max_mib));
        let target = limit.checked_sub(added).ok_or_else(full)?;
        if *used > target {
            snapshots.trim(used, target, false)?;
            if *used > target && !restoring {
                snapshots.reclaim(&dir, history, used, target, Some(snapshot))?;
            }
            if *used > target { return Err(full()); }
        }
        let reserved = snapshots.reserved.lock().unwrap();
        storage::ensure_space(&snapshots.root, *reserved - self.remaining + manifest.len() as u64, settings.min_free_gib)?;
        write(&dir, &format!("{:08}.json", snapshot.id), manifest)?;
        *used += added;
        self.created.clear();
        Ok(())
    }
}
