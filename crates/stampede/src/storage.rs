use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File, OpenOptions},
    io,
    ops::Deref,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use sha2::{Digest, Sha256};

use crate::{config, git};

const GIB: u64 = 1024 * 1024 * 1024;
/// Where Compute keeps each slot's reusable build output on this Host.
pub const BUILD_CACHES: &str = "compute-cache";
pub const ENVIRONMENT: [&str; 9] = ["TMPDIR", "TMP", "TEMP", "CLAUDE_CODE_TMPDIR", "NODE_COMPILE_CACHE", "npm_config_cache", "CARGO_TARGET_DIR", "STAMPEDE_SCRATCH", "STAMPEDE_CACHE"];

#[derive(Clone)]
pub struct Storage {
    data: PathBuf,
    root: PathBuf,
}

pub struct Session {
    storage: Storage,
    owner: String,
    scratch: PathBuf,
    cache: PathBuf,
    _scratch_lease: Lease,
    _cache_lease: Lease,
    pub env: BTreeMap<String, String>,
}

/// Closing a file leaves its lock with any child forked but not yet running its program, so a lease unlocks first.
pub struct Lease(File);

impl Deref for Lease {
    type Target = File;

    fn deref(&self) -> &File {
        &self.0
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn lease(path: &Path) -> io::Result<Lease> {
    OpenOptions::new().create(true).truncate(false).read(true).write(true).open(path.join(".lease")).map(Lease)
}

/// One Compute slot's reusable build output, which only the job holding it may use.
pub struct BuildCache {
    pub path: PathBuf,
    _lease: Lease,
}

impl BuildCache {
    /// Evicts idle caches in `root` beyond `limit` bytes or unused for `age`, then holds `name` with its leftover temporary files
    /// removed. Below `min_free_gib` it evicts every idle cache and holds none, so the job builds in its own folder.
    pub fn lease(root: &Path, name: &str, limit: u64, age: Duration, min_free_gib: u64) -> io::Result<Self> {
        fs::create_dir_all(root)?;
        let low = free_space(root)? < min_free_gib.saturating_mul(GIB);
        evict(root, if low { 0 } else { limit }, age)?;
        if low { return Err(io::Error::new(io::ErrorKind::StorageFull, format!("disk space is below the {min_free_gib} GiB Stampede keeps free"))); }
        let cache = Self::hold(root, name)?;
        clear(&cache.temporary())?;
        Ok(cache)
    }

    /// Holds `name` as it is, such as for a job whose command may still run.
    pub fn hold(root: &Path, name: &str) -> io::Result<Self> {
        let maintenance = lease(root)?;
        maintenance.lock_shared()?;
        let path = root.join(name);
        fs::create_dir_all(&path)?;
        let path = crate::paths::canonicalize(path)?;
        let file = lease(&path)?;
        if file.try_lock().is_err() { return Err(io::Error::new(io::ErrorKind::ResourceBusy, "another job still holds it")); }
        fs::write(path.join(".used"), b"")?;
        Ok(Self { path, _lease: file })
    }

    pub fn target(&self) -> PathBuf {
        self.path.join("target")
    }

    /// Cargo's scratch folder for tests, which belongs to one job.
    fn temporary(&self) -> PathBuf {
        self.target().join("tmp")
    }

    /// Removes the job's temporary files and lets the next job have the cache.
    pub fn release(self) -> io::Result<()> {
        let _ = fs::write(self.path.join(".used"), b"");
        clear(&self.temporary())
    }
}

fn clear(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Evicts idle caches in `root`, oldest first, until they total at most `limit` bytes, and any unused for `age`.
fn evict(root: &Path, limit: u64, age: Duration) -> io::Result<()> {
    let maintenance = lease(root)?;
    if maintenance.try_lock().is_err() { return Ok(()) }
    trim(root, limit, age, &HashSet::new())
}

fn path_with_stampede(configured: Option<&String>) -> Option<String> {
    let binary = crate::program_path();
    let inherited = configured.cloned().or_else(|| std::env::var("PATH").ok())?;
    std::env::join_paths(std::iter::once(binary.parent()?.to_owned()).chain(std::env::split_paths(&inherited)))
        .ok().map(|paths| paths.to_string_lossy().into_owned())
}

impl Storage {
    pub fn new(data: &Path) -> Self {
        Self { data: data.to_owned(), root: data.join("storage") }
    }

    pub async fn prepare(&self, owner: &str, cwd: &Path, overrides: &BTreeMap<String, String>) -> io::Result<Session> {
        let repository = git::common_dir(cwd).await;
        let identity = repository.as_deref().unwrap_or(cwd);
        let key: String = Sha256::digest(identity.as_os_str().as_encoded_bytes()).iter().map(|byte| format!("{byte:02x}")).collect();
        fs::create_dir_all(&self.root)?;
        let maintenance = lease(&self.root)?;
        maintenance.lock_shared()?;
        let scratch = self.root.join("scratch").join(owner);
        let cache = self.root.join("cache").join(key);
        fs::create_dir_all(&scratch)?;
        fs::create_dir_all(&cache)?;
        let scratch = crate::paths::canonicalize(scratch)?;
        let cache = crate::paths::canonicalize(cache)?;
        let scratch_lease = lease(&scratch)?;
        scratch_lease.lock_shared()?;
        let cache_lease = lease(&cache)?;
        cache_lease.lock_shared()?;
        fs::write(scratch.join(".cache"), cache.as_os_str().as_encoded_bytes())?;
        fs::write(cache.join(".used"), b"")?;
        let temp = crate::ipc::short_temp_dir(&scratch).unwrap_or_else(|error| {
            eprintln!("cannot alias temporary storage for {owner}: {error}");
            scratch.clone()
        });
        let mut env = BTreeMap::from([
            ("TMPDIR".to_owned(), temp.to_string_lossy().into_owned()),
            ("TMP".to_owned(), temp.to_string_lossy().into_owned()),
            ("TEMP".to_owned(), temp.to_string_lossy().into_owned()),
            ("CLAUDE_CODE_TMPDIR".to_owned(), scratch.to_string_lossy().into_owned()),
            ("NODE_COMPILE_CACHE".to_owned(), cache.join("node").to_string_lossy().into_owned()),
            ("npm_config_cache".to_owned(), cache.join("npm").to_string_lossy().into_owned()),
        ]);
        let checkout = repository.as_deref().and_then(Path::parent).unwrap_or(cwd);
        if [cwd, checkout].iter().any(|directory| directory.join("Cargo.toml").exists()) {
            let target = checkout.join("target");
            let _ = fs::create_dir_all(&target);
            env.insert("CARGO_TARGET_DIR".to_owned(), target.to_string_lossy().into_owned());
        }
        env.extend(overrides.clone());
        if let Some(path) = path_with_stampede(env.get("PATH")) {
            env.insert("PATH".to_owned(), path);
        }
        env.insert("STAMPEDE_SCRATCH".to_owned(), scratch.to_string_lossy().into_owned());
        env.insert("STAMPEDE_CACHE".to_owned(), cache.to_string_lossy().into_owned());
        Ok(Session { storage: self.clone(), owner: owner.to_owned(), scratch, cache, _scratch_lease: scratch_lease, _cache_lease: cache_lease, env })
    }

    fn owned(&self, owner: &str) -> bool {
        self.data.join("chats").join(format!("{owner}.json")).exists()
    }

    fn remove_scratch(&self, path: &Path) -> io::Result<()> {
        let Some(owner) = path.file_name().and_then(|name| name.to_str()) else { return Ok(()) };
        if self.owned(owner) || active_storage().contains(path) { return Ok(()) }
        let file = match lease(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            file => file?,
        };
        if file.try_lock().is_ok() {
            match fs::remove_dir_all(path) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {},
                result => result?,
            }
            let _ = crate::ipc::remove_temp_alias(path);
        }
        Ok(())
    }

    pub(crate) fn exists(&self) -> bool {
        self.root.exists()
    }

    pub fn maintain(&self, settings: &config::Storage) -> io::Result<()> {
        if !self.exists() { return Ok(()) }
        let maintenance = lease(&self.root)?;
        if maintenance.try_lock().is_err() { return Ok(()) }
        let mut active = active_storage();
        for path in directories(&self.root.join("scratch"))? {
            if active.contains(&path) { continue }
            if path.file_name().and_then(|name| name.to_str()).is_some_and(|owner| self.owned(owner)) {
                if let Ok(cache) = fs::read_to_string(path.join(".cache")) { active.insert(PathBuf::from(cache)); }
            } else {
                self.remove_scratch(&path)?;
            }
        }
        let age = Duration::from_secs(settings.cache_max_age_days.saturating_mul(86400));
        self.trim(settings.cache_max_gib.saturating_mul(GIB), age, &active)?;
        let builds = self.root.join(BUILD_CACHES);
        if builds.exists() { evict(&builds, settings.compute_cache_max_gib.saturating_mul(GIB), age)?; }
        Ok(())
    }

    fn trim(&self, limit: u64, age: Duration, active: &HashSet<PathBuf>) -> io::Result<()> {
        trim(&self.root.join("cache"), limit, age, active)
    }

    pub fn pressure(&self, project: &Path, min_free_gib: u64) -> io::Result<Option<String>> {
        let required = min_free_gib.saturating_mul(GIB);
        if required == 0 { return Ok(None) }
        for path in [&self.data, project] {
            let available = free_space(path)?;
            if available >= required { continue }
            let mut consumers = Vec::new();
            for candidate in [self.root.join("scratch"), self.root.join("cache"), self.root.join(BUILD_CACHES), self.data.join("worktrees"), project.join("target")] {
                consumers.push((size(&candidate)?, candidate));
            }
            consumers.sort_by_key(|(bytes, _)| std::cmp::Reverse(*bytes));
            let largest = consumers.into_iter().filter(|(bytes, _)| *bytes > 0).take(3)
                .map(|(bytes, path)| format!("{} ({:.2} GiB)", path.display(), bytes as f64 / GIB as f64)).collect::<Vec<_>>().join(", ");
            let mut message = format!("Low disk space at {}: {:.2} GiB available; {min_free_gib} GiB required.", path.display(), available as f64 / GIB as f64);
            if !largest.is_empty() { message.push_str(&format!(" Largest consumers: {largest}.")); }
            return Ok(Some(message));
        }
        Ok(None)
    }
}

fn trim(caches: &Path, limit: u64, age: Duration, active: &HashSet<PathBuf>) -> io::Result<()> {
    let mut entries = Vec::new();
    let mut total = 0u64;
    for path in directories(caches)? {
        let bytes = size(&path)?;
        total = total.saturating_add(bytes);
        let used = fs::metadata(path.join(".used")).and_then(|metadata| metadata.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
        entries.push((used, path, bytes));
    }
    entries.sort_by_key(|(used, _, _)| *used);
    for (used, path, bytes) in entries {
        if active.contains(&path) { continue }
        if total <= limit && used.elapsed().unwrap_or_default() < age { continue }
        let file = lease(&path)?;
        if file.try_lock().is_err() { continue }
        fs::remove_dir_all(path)?;
        total = total.saturating_sub(bytes);
    }
    Ok(())
}

impl Session {
    pub fn scratch(&self) -> &Path {
        &self.scratch
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = fs::write(self.cache.join(".used"), b"");
        let _ = self._scratch_lease.unlock();
        let _ = self._cache_lease.unlock();
        if let Err(error) = self.storage.remove_scratch(&self.scratch) {
            if error.kind() != io::ErrorKind::NotFound { eprintln!("cannot clean temporary storage for {}: {error}", self.owner); }
        }
    }
}

pub fn inherited_leases() -> io::Result<Vec<Lease>> {
    ["STAMPEDE_SCRATCH", "STAMPEDE_CACHE"].into_iter().filter_map(std::env::var_os).map(|path| {
        let file = lease(Path::new(&path))?;
        file.lock_shared()?;
        Ok(file)
    }).collect()
}

fn active_storage() -> HashSet<PathBuf> {
    let mut paths = HashSet::new();
    for pid in crate::processes::pids() {
        for entry in crate::processes::environment(pid) {
            for prefix in [b"STAMPEDE_SCRATCH=".as_slice(), b"STAMPEDE_CACHE=".as_slice()] {
                if let Some(value) = entry.strip_prefix(prefix).and_then(|value| std::str::from_utf8(value).ok()) {
                    paths.insert(PathBuf::from(value));
                }
            }
        }
    }
    paths
}

/// The directories in `path`, canonical like the paths sessions record and hand to processes.
pub(crate) fn directories(path: &Path) -> io::Result<Vec<PathBuf>> {
    let entries = match crate::paths::canonicalize(path).and_then(fs::read_dir) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    entries.filter_map(|entry| match entry {
        Ok(entry) => match entry.file_type() {
            Ok(kind) if kind.is_dir() => Some(Ok(entry.path())),
            Ok(_) => None,
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => Some(Err(error)),
        },
        Err(error) => Some(Err(error)),
    }).collect()
}

pub(crate) fn ensure_space(path: &Path, bytes: u64, min_free_gib: u64) -> io::Result<()> {
    if free_space(path)? < min_free_gib.saturating_mul(GIB).saturating_add(bytes) {
        return Err(io::Error::new(io::ErrorKind::StorageFull, format!("Low disk space. Stampede needs to keep {min_free_gib} GiB free.")));
    }
    Ok(())
}

#[cfg(unix)]
fn free_space(path: &Path) -> io::Result<u64> {
    let filesystem = nix::sys::statvfs::statvfs(path).map_err(io::Error::from)?;
    Ok(u64::from(filesystem.blocks_available()).saturating_mul(u64::from(filesystem.fragment_size())))
}

#[cfg(unix)]
fn disk_usage(_: &Path, metadata: &fs::Metadata) -> io::Result<u64> {
    use std::os::unix::fs::MetadataExt;
    Ok(metadata.blocks().saturating_mul(512))
}

#[cfg(windows)]
#[path = "storage/windows.rs"]
mod windows;
#[cfg(windows)]
use windows::{free_space, disk_usage};

pub(crate) fn size(path: &Path) -> io::Result<u64> {
    let metadata = match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
        metadata => metadata?,
    };
    if metadata.is_symlink() { return Ok(0) }
    let mut bytes = disk_usage(path, &metadata)?;
    if metadata.is_dir() {
        let entries = match fs::read_dir(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
            entries => entries?,
        };
        for entry in entries { bytes = bytes.saturating_add(size(&entry?.path())?); }
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn scratch_survives_while_its_chat_record_exists_and_expires_afterward() {
        let root = tempfile::tempdir().unwrap();
        let storage = Storage::new(root.path());
        fs::create_dir(root.path().join("chats")).unwrap();
        fs::write(root.path().join("chats/owner.json"), b"{}").unwrap();
        let session = storage.prepare("owner", root.path(), &BTreeMap::new()).await.unwrap();
        let scratch = session.scratch.clone();
        let cache = session.cache.clone();
        fs::write(scratch.join("keep"), b"work").unwrap();
        fs::write(cache.join("data"), vec![0; 8192]).unwrap();
        drop(session);
        storage.maintain(&config::Storage { cache_max_gib: 0, ..config::Storage::default() }).unwrap();
        assert!(scratch.join("keep").exists());
        assert!(cache.exists());
        fs::remove_file(root.path().join("chats/owner.json")).unwrap();
        storage.maintain(&config::Storage { cache_max_gib: 0, ..config::Storage::default() }).unwrap();
        assert!(!scratch.exists());
        assert!(!cache.exists());
    }

    #[tokio::test]
    async fn idle_caches_expire_by_age_and_size_but_leased_caches_survive() {
        let root = tempfile::tempdir().unwrap();
        let storage = Storage::new(root.path());
        let session = storage.prepare("setup", root.path(), &BTreeMap::new()).await.unwrap();
        fs::write(session.cache.join("data"), vec![0; 8192]).unwrap();
        storage.trim(0, Duration::ZERO, &HashSet::new()).unwrap();
        assert!(session.cache.exists());
        let cache = session.cache.clone();
        drop(session);
        storage.trim(u64::MAX, Duration::MAX, &HashSet::new()).unwrap();
        assert_eq!(fs::read(cache.join("data")).unwrap(), vec![0; 8192]);
        storage.trim(u64::MAX, Duration::ZERO, &HashSet::new()).unwrap();
        assert!(!cache.exists());
        let session = storage.prepare("setup-2", root.path(), &BTreeMap::new()).await.unwrap();
        let cache = session.cache.clone();
        fs::write(cache.join("data"), vec![0; 8192]).unwrap();
        drop(session);
        storage.trim(0, Duration::MAX, &HashSet::new()).unwrap();
        assert!(!cache.exists());
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn maintenance_ignores_symlinks_and_keeps_a_live_setups_storage() {
        let root = tempfile::tempdir().unwrap();
        let storage = Storage::new(root.path());
        let session = storage.prepare("setup", root.path(), &BTreeMap::new()).await.unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("keep"), b"source").unwrap();
        let link = storage.root.join("cache/linked");
        std::os::unix::fs::symlink(outside.path(), &link).unwrap();
        storage.maintain(&config::Storage { cache_max_gib: 0, cache_max_age_days: 0, ..config::Storage::default() }).unwrap();
        assert!(session.scratch.exists());
        assert!(session.cache.exists());
        assert_eq!(fs::read_link(link).unwrap(), outside.path());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 1);
        assert_eq!(fs::read(outside.path().join("keep")).unwrap(), b"source");
    }

    #[tokio::test]
    async fn rig_storage_overrides_are_preserved() {
        let root = tempfile::tempdir().unwrap();
        let storage = Storage::new(root.path());
        let overrides = BTreeMap::from([("CARGO_TARGET_DIR".to_owned(), "/custom/target".to_owned())]);
        let session = storage.prepare("setup", root.path(), &overrides).await.unwrap();
        assert_eq!(session.env["CARGO_TARGET_DIR"], "/custom/target");
        assert_eq!(crate::paths::canonicalize(&session.env["TMPDIR"]).unwrap(), session.scratch);
    }

    #[tokio::test]
    async fn only_rust_projects_get_a_shared_build_target() {
        let root = tempfile::tempdir().unwrap();
        let storage = Storage::new(root.path());
        let project = root.path().join("project");
        fs::create_dir(&project).unwrap();
        assert!(crate::git::command().args(["init", "-q"]).current_dir(&project).status().unwrap().success());
        let session = storage.prepare("setup", &project, &BTreeMap::new()).await.unwrap();
        assert!(!session.env.contains_key("CARGO_TARGET_DIR"));
        assert!(!project.join("target").exists());
        fs::write(project.join("Cargo.toml"), "").unwrap();
        let session = storage.prepare("setup-2", &project, &BTreeMap::new()).await.unwrap();
        assert_eq!(crate::paths::canonicalize(&session.env["CARGO_TARGET_DIR"]).unwrap(), crate::paths::canonicalize(project.join("target")).unwrap());
    }

    #[tokio::test]
    async fn agents_find_the_running_stampede_first_on_their_path() {
        let root = tempfile::tempdir().unwrap();
        let overrides = BTreeMap::from([("PATH".to_owned(), "/rig/bin".to_owned())]);
        let session = Storage::new(root.path()).prepare("setup", root.path(), &overrides).await.unwrap();
        let binary = std::env::current_exe().unwrap();
        assert_eq!(std::env::split_paths(&session.env["PATH"]).collect::<Vec<_>>(), [binary.parent().unwrap().to_owned(), PathBuf::from("/rig/bin")]);
    }

    #[tokio::test]
    async fn tmpdir_is_a_short_alias_of_scratch_that_goes_with_it() {
        let root = tempfile::tempdir().unwrap();
        let storage = Storage::new(root.path());
        let session = storage.prepare("setup", root.path(), &BTreeMap::new()).await.unwrap();
        let temp = PathBuf::from(&session.env["TMPDIR"]);
        assert!(temp.as_os_str().len() <= 40, "{}", temp.display());
        assert_eq!(crate::paths::canonicalize(&temp).unwrap(), session.scratch);
        assert_eq!(session.env["CLAUDE_CODE_TMPDIR"], session.scratch.to_string_lossy());
        drop(session);
        assert!(fs::symlink_metadata(&temp).is_err());
    }

    #[test]
    fn low_space_reports_consumers_and_zero_disables_the_gate() {
        let root = tempfile::tempdir().unwrap();
        let storage = Storage::new(root.path());
        fs::create_dir_all(root.path().join("storage/cache/test")).unwrap();
        fs::write(root.path().join("storage/cache/test/cache"), vec![0; 8192]).unwrap();
        let message = storage.pressure(root.path(), u64::MAX).unwrap().unwrap();
        assert!(message.contains("Largest consumers:"));
        assert!(message.contains(&root.path().join("storage").join("cache").to_string_lossy().into_owned()));
        assert_eq!(storage.pressure(root.path(), 0).unwrap(), None);
    }
}
