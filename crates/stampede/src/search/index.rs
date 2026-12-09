use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, UNIX_EPOCH},
};

use grep_matcher::Matcher;
use grep_regex::RegexMatcherBuilder;
use ignore::WalkBuilder;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params, types::Value};
use tokio::sync::{broadcast, watch};

use super::extract::{self, DOCUMENT_KINDS, MAX_FILE_SIZE};
use crate::{paths, projects::Projects, snapshots, watcher};

const VERSION: i32 = 1;
const BATCH_SIZE: usize = 32;
const BATCH_INTERVAL: Duration = Duration::from_millis(50);
const SNIPPET_CHARS: usize = 200;

const SCHEMA: &str = "
    CREATE TABLE files (
        id INTEGER PRIMARY KEY,
        path TEXT NOT NULL UNIQUE,
        kind TEXT NOT NULL,
        size INTEGER NOT NULL,
        modified INTEGER NOT NULL,
        content TEXT NOT NULL
    );
    CREATE VIRTUAL TABLE files_fts USING fts5(
        content,
        content='files',
        content_rowid='id',
        tokenize='unicode61 remove_diacritics 2',
        prefix='2 3'
    );
    CREATE TRIGGER files_insert AFTER INSERT ON files BEGIN
        INSERT INTO files_fts(rowid, content) VALUES (new.id, new.content);
    END;
    CREATE TRIGGER files_delete AFTER DELETE ON files BEGIN
        INSERT INTO files_fts(files_fts, rowid, content) VALUES ('delete', old.id, old.content);
    END;
    CREATE TRIGGER files_update AFTER UPDATE OF content ON files BEGIN
        INSERT INTO files_fts(files_fts, rowid, content) VALUES ('delete', old.id, old.content);
        INSERT INTO files_fts(rowid, content) VALUES (new.id, new.content);
    END;
";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub generation: u64,
    pub done: bool,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct Hit {
    pub path: String,
    pub kind: String,
    pub snippet: String,
    pub score: f64,
}

pub struct Options<'a> {
    pub query: &'a str,
    pub kinds: Option<&'a [&'a str]>,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub limit: usize,
}

struct Work {
    running: bool,
    indexed: bool,
    full_sync: bool,
    changed_paths: HashSet<String>,
}

struct ProjectState {
    root: PathBuf,
    cancel: AtomicBool,
    work: Mutex<Work>,
    progress: watch::Sender<Progress>,
}

impl ProjectState {
    fn new(root: PathBuf) -> Self {
        Self {
            root,
            cancel: AtomicBool::new(false),
            work: Mutex::new(Work {
                running: false,
                indexed: false,
                full_sync: false,
                changed_paths: HashSet::new(),
            }),
            progress: watch::Sender::new(Progress { generation: 0, done: true }),
        }
    }

    fn bump(&self, done: bool) {
        self.progress.send_modify(|progress| {
            progress.generation += 1;
            progress.done = done;
        });
    }
}

pub struct Index {
    dir: PathBuf,
    data_dir: PathBuf,
    projects: Arc<Projects>,
    states: Mutex<HashMap<String, Arc<ProjectState>>>,
}

impl Index {
    pub fn new(data_dir: &Path, projects: Arc<Projects>) -> Self {
        let data_dir = paths::canonicalize(data_dir)
            .unwrap_or_else(|_| std::path::absolute(data_dir).unwrap_or_else(|_| data_dir.to_owned()));
        Self {
            dir: data_dir.join("search"),
            data_dir,
            projects,
            states: Mutex::default(),
        }
    }

    pub fn db_path(&self, project_id: &str) -> PathBuf {
        self.dir.join(format!("{project_id}.sqlite"))
    }

    /// Follows watcher events for Projects that have already been searched, and cancels work for closed Projects.
    pub fn follow(self: &Arc<Self>, disk: &broadcast::Sender<watcher::Changed>) {
        let index = Arc::clone(self);
        let mut disk = disk.subscribe();
        let mut projects = self.projects.subscribe();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    event = disk.recv() => match event {
                        Ok(changed) => index.on_changed(changed),
                        Err(broadcast::error::RecvError::Lagged(_)) => index.on_lagged(),
                        Err(broadcast::error::RecvError::Closed) => break,
                    },
                    changed = projects.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        let open = projects.borrow_and_update().clone();
                        index.retain_open(&open);
                    }
                }
            }
        });
    }

    fn retain_open(&self, open: &crate::projects::List) {
        let mut states = self.states.lock().unwrap();
        states.retain(|id, state| {
            let keep = open.iter().any(|project| project.id == *id);
            if !keep {
                state.cancel.store(true, Ordering::Relaxed);
            }
            keep
        });
    }

    fn on_changed(self: &Arc<Self>, changed: watcher::Changed) {
        if changed.paths.is_empty() {
            return;
        }
        let state = self.states.lock().unwrap().get(&changed.project_id).cloned();
        let Some(state) = state else { return };
        let db_path = self.db_path(&changed.project_id);
        let start = {
            let mut work = state.work.lock().unwrap();
            if !work.running && !db_path.exists() {
                drop(work);
                self.states.lock().unwrap().remove(&changed.project_id);
                return;
            }
            if changed.paths.iter().any(|path| is_ignore_file(path)) {
                work.full_sync = true;
            } else {
                work.changed_paths.extend(changed.paths);
            }
            if work.running {
                false
            } else {
                work.running = true;
                state.bump(false);
                true
            }
        };
        if start {
            self.spawn_worker(changed.project_id, state);
        }
    }

    fn on_lagged(self: &Arc<Self>) {
        let active: Vec<(String, Arc<ProjectState>)> = self
            .states
            .lock()
            .unwrap()
            .iter()
            .map(|(id, state)| (id.clone(), Arc::clone(state)))
            .collect();
        for (project_id, state) in active {
            let db_path = self.db_path(&project_id);
            let start = {
                let mut work = state.work.lock().unwrap();
                if !work.running && !db_path.exists() {
                    drop(work);
                    self.states.lock().unwrap().remove(&project_id);
                    continue;
                }
                work.full_sync = true;
                if work.running {
                    false
                } else {
                    work.running = true;
                    state.bump(false);
                    true
                }
            };
            if start {
                self.spawn_worker(project_id, state);
            }
        }
    }

    /// Ensures `project_id` has an up-to-date index, starting a background pass when cold, missing, or corrupt.
    /// Returns a progress receiver while a pass is in flight, or `None` when the index is already ready.
    pub fn ensure(self: &Arc<Self>, project_id: &str, root: &Path) -> Option<watch::Receiver<Progress>> {
        let state = {
            let mut states = self.states.lock().unwrap();
            let state = states
                .entry(project_id.to_owned())
                .or_insert_with(|| Arc::new(ProjectState::new(root.to_owned())));
            Arc::clone(state)
        };
        let db_path = self.db_path(project_id);
        let (rx, start) = {
            let mut work = state.work.lock().unwrap();
            if work.running {
                return Some(state.progress.subscribe());
            }
            if work.indexed && db_valid(&db_path) {
                return None;
            }
            work.indexed = false;
            work.running = true;
            work.full_sync = true;
            work.changed_paths.clear();
            state.bump(false);
            (state.progress.subscribe(), true)
        };
        if start {
            self.spawn_worker(project_id.to_owned(), state);
        }
        Some(rx)
    }

    /// Queries the index for every indexed kind (`.pdf`, `.docx`, `.xlsx`, `.csv`, `.md`, `.txt`, `.html`, `.htm`),
    /// waiting for initial indexing if this Project has not been indexed yet.
    #[allow(dead_code)]
    pub async fn search(
        self: &Arc<Self>,
        project_id: &str,
        root: &Path,
        query: &str,
        limit: usize,
    ) -> io::Result<Vec<Hit>> {
        if let Some(mut progress) = self.ensure(project_id, root) {
            while !progress.borrow_and_update().done {
                if progress.changed().await.is_err() {
                    break;
                }
            }
        }
        let index = Arc::clone(self);
        let project_id = project_id.to_owned();
        let query = query.to_owned();
        tokio::task::spawn_blocking(move || {
            index.query_db(
                &project_id,
                &Options {
                    query: &query,
                    kinds: None,
                    case_sensitive: false,
                    whole_word: false,
                    limit,
                },
            )
        })
        .await
        .map_err(io::Error::other)?
    }

    /// Queries the SQLite FTS5 database for `project_id` as it currently stands.
    pub fn query_db(&self, project_id: &str, options: &Options<'_>) -> io::Result<Vec<Hit>> {
        if options.limit == 0 {
            return Ok(Vec::new());
        }
        let fts = fts_query(options.query, !options.whole_word);
        if fts.is_empty() {
            return Ok(Vec::new());
        }
        let db_path = self.db_path(project_id);
        let Some(db) = open_valid_readonly(&db_path)? else {
            return Ok(Vec::new());
        };
        let post_matcher = (options.case_sensitive || options.whole_word)
            .then(|| {
                RegexMatcherBuilder::new()
                    .case_insensitive(!options.case_sensitive)
                    .word(options.whole_word)
                    .fixed_strings(true)
                    .build(options.query)
                    .map_err(io::Error::other)
            })
            .transpose()?;

        let mut sql = String::from(if post_matcher.is_some() {
            "SELECT files.path, files.kind, files.content, bm25(files_fts) \
             FROM files_fts JOIN files ON files.id = files_fts.rowid \
             WHERE files_fts MATCH ?1"
        } else {
            "SELECT files.path, files.kind, snippet(files_fts, 0, '', '', '…', 24), bm25(files_fts) \
             FROM files_fts JOIN files ON files.id = files_fts.rowid \
             WHERE files_fts MATCH ?1"
        });
        let mut values: Vec<Value> = vec![Value::Text(fts)];
        if let Some(kinds) = options.kinds {
            if kinds.is_empty() {
                return Ok(Vec::new());
            }
            sql.push_str(" AND files.kind IN (");
            for (index, kind) in kinds.iter().enumerate() {
                if index > 0 {
                    sql.push_str(", ");
                }
                values.push(Value::Text((*kind).to_owned()));
                sql.push('?');
                sql.push_str(&values.len().to_string());
            }
            sql.push(')');
        }
        sql.push_str(" ORDER BY bm25(files_fts), files.path");
        if post_matcher.is_none() {
            values.push(Value::Integer(options.limit.min(i64::MAX as usize) as i64));
            sql.push_str(" LIMIT ?");
            sql.push_str(&values.len().to_string());
        }

        let mut statement = db.prepare(&sql).map_err(io::Error::other)?;
        let rows = statement
            .query_map(rusqlite::params_from_iter(values.iter()), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, f64>(3)?,
                ))
            })
            .map_err(io::Error::other)?;

        let mut hits = Vec::new();
        for row in rows {
            let (path, kind, text, score) = row.map_err(io::Error::other)?;
            let snippet = match &post_matcher {
                Some(matcher) => {
                    let Some(found) = matcher.find(text.as_bytes()).map_err(io::Error::other)? else {
                        continue;
                    };
                    snippet_around(&text, found.start())
                }
                None => collapse_whitespace(&text, SNIPPET_CHARS),
            };
            hits.push(Hit { path, kind, snippet, score: -score });
            if hits.len() >= options.limit {
                break;
            }
        }
        Ok(hits)
    }

    fn spawn_worker(self: &Arc<Self>, project_id: String, state: Arc<ProjectState>) {
        let index = Arc::clone(self);
        let worker_id = project_id.clone();
        let worker_state = Arc::clone(&state);
        let spawned = std::thread::Builder::new()
            .name(format!("project-search-{project_id}"))
            .spawn(move || {
                crate::processes::lower_priority();
                let _guard = WorkerGuard { state: Arc::clone(&worker_state) };
                index.run_worker(&worker_id, &worker_state);
            });
        if let Err(error) = spawned {
            eprintln!("cannot start search indexer for {project_id}: {error}");
            let mut work = state.work.lock().unwrap();
            work.running = false;
            state.bump(true);
        }
    }

    fn run_worker(&self, project_id: &str, state: &ProjectState) {
        let db_path = self.db_path(project_id);
        loop {
            if state.cancel.load(Ordering::Relaxed) {
                break;
            }
            let (full_sync, changed_paths) = {
                let mut work = state.work.lock().unwrap();
                let full_sync = std::mem::replace(&mut work.full_sync, false);
                let changed_paths = std::mem::take(&mut work.changed_paths);
                (full_sync, changed_paths)
            };
            if full_sync {
                if let Err(error) = self.full_sync(&db_path, state) {
                    eprintln!("cannot index {}: {error}", state.root.display());
                }
            } else if !changed_paths.is_empty() {
                if !db_path.exists() {
                    self.states.lock().unwrap().remove(project_id);
                    break;
                }
                match self.incremental_sync(&db_path, state, changed_paths) {
                    Ok(true) => {
                        let mut work = state.work.lock().unwrap();
                        work.full_sync = true;
                        continue;
                    }
                    Ok(false) => {}
                    Err(error) => eprintln!("cannot update search index for {}: {error}", state.root.display()),
                }
            }
            let mut work = state.work.lock().unwrap();
            if !state.cancel.load(Ordering::Relaxed) && (work.full_sync || !work.changed_paths.is_empty()) {
                continue;
            }
            work.running = false;
            if !state.cancel.load(Ordering::Relaxed) && db_path.exists() {
                work.indexed = true;
            }
            state.bump(true);
            break;
        }
    }

    fn full_sync(&self, db_path: &Path, state: &ProjectState) -> io::Result<()> {
        let (mut db, _rebuilt) = open_or_create(db_path)?;
        let known = load_known(&db)?;
        let root = &state.root;
        let excluded = (self.data_dir.starts_with(root) && self.data_dir != *root).then(|| self.data_dir.clone());
        let walk = WalkBuilder::new(root)
            .hidden(false)
            .filter_entry(move |entry| entry.file_name() != ".git" && excluded.as_deref() != Some(entry.path()))
            .build();
        let mut seen = HashSet::new();
        let mut batch: Vec<FileRecord> = Vec::new();
        let mut last_flush = Instant::now();

        for entry in walk.flatten() {
            if state.cancel.load(Ordering::Relaxed) {
                return Ok(());
            }
            if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                continue;
            }
            let Some(kind) = extract::kind(entry.path()) else {
                continue;
            };
            let Some(rel) = entry.path().strip_prefix(root).ok().and_then(paths::wire) else {
                continue;
            };
            let Ok(metadata) = fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if !metadata.is_file() || snapshots::online_only(&metadata) || metadata.len() > MAX_FILE_SIZE {
                continue;
            }
            let (size, mtime) = (metadata.len() as i64, modified(&metadata));
            seen.insert(rel.clone());
            if known.get(&rel) == Some(&(size, mtime)) {
                continue;
            }
            let content = match extract::extract(entry.path(), kind) {
                Ok(content) => content,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    seen.remove(&rel);
                    continue;
                }
                Err(error) => {
                    eprintln!("cannot extract text from {}: {error}", entry.path().display());
                    String::new()
                }
            };
            let is_doc = DOCUMENT_KINDS.contains(&kind);
            batch.push(FileRecord { path: rel, kind, size, modified: mtime, content });
            if is_doc || batch.len() >= BATCH_SIZE || last_flush.elapsed() >= BATCH_INTERVAL {
                upsert_batch(&mut db, &mut batch)?;
                state.bump(false);
                last_flush = Instant::now();
            }
        }

        if state.cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        let mut changed = !batch.is_empty();
        if !batch.is_empty() {
            upsert_batch(&mut db, &mut batch)?;
        }
        let gone: Vec<&str> = known.keys().filter(|path| !seen.contains(*path)).map(String::as_str).collect();
        if !gone.is_empty() {
            delete_paths(&mut db, &gone)?;
            changed = true;
        }
        if changed {
            state.bump(false);
        }
        Ok(())
    }

    /// Returns `Ok(true)` if the database had to be rebuilt and therefore needs a full sync.
    fn incremental_sync(&self, db_path: &Path, state: &ProjectState, paths_changed: HashSet<String>) -> io::Result<bool> {
        let (mut db, rebuilt) = open_or_create(db_path)?;
        if rebuilt {
            return Ok(true);
        }
        let root = &state.root;
        let mut batch: Vec<FileRecord> = Vec::new();
        let mut delete_exact: Vec<String> = Vec::new();
        let mut delete_prefixes: Vec<String> = Vec::new();
        let mut last_flush = Instant::now();

        for rel in paths_changed {
            if state.cancel.load(Ordering::Relaxed) {
                return Ok(false);
            }
            if rel.is_empty() || Path::new(&rel).components().any(|part| part.as_os_str() == ".git") {
                continue;
            }
            let full = root.join(paths::from_wire(&rel));
            let metadata = match fs::symlink_metadata(&full) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    delete_prefixes.push(rel);
                    continue;
                }
                Err(_) => continue,
            };
            if metadata.is_dir() {
                continue;
            }
            let Some(kind) = extract::kind(&full) else {
                continue;
            };
            if !metadata.is_file()
                || snapshots::online_only(&metadata)
                || metadata.len() > MAX_FILE_SIZE
                || !is_listed(root, &full)
            {
                delete_exact.push(rel);
                continue;
            }
            let (size, mtime) = (metadata.len() as i64, modified(&metadata));
            let existing: Option<(i64, i64)> = db
                .query_row("SELECT size, modified FROM files WHERE path = ?1", [&rel], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })
                .optional()
                .map_err(io::Error::other)?;
            if existing == Some((size, mtime)) {
                continue;
            }
            let content = match extract::extract(&full, kind) {
                Ok(content) => content,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    delete_exact.push(rel);
                    continue;
                }
                Err(error) => {
                    eprintln!("cannot extract text from {}: {error}", full.display());
                    String::new()
                }
            };
            let is_doc = DOCUMENT_KINDS.contains(&kind);
            batch.push(FileRecord { path: rel, kind, size, modified: mtime, content });
            if is_doc || batch.len() >= BATCH_SIZE || last_flush.elapsed() >= BATCH_INTERVAL {
                upsert_batch(&mut db, &mut batch)?;
                state.bump(false);
                last_flush = Instant::now();
            }
        }

        let mut changed = !batch.is_empty();
        if !batch.is_empty() {
            upsert_batch(&mut db, &mut batch)?;
        }
        if !delete_exact.is_empty() || !delete_prefixes.is_empty() {
            let tx = db.transaction().map_err(io::Error::other)?;
            for path in &delete_exact {
                tx.execute("DELETE FROM files WHERE path = ?1", [path]).map_err(io::Error::other)?;
            }
            for prefix in &delete_prefixes {
                let pattern = format!("{}/%", escape_like(prefix));
                tx.execute(
                    "DELETE FROM files WHERE path = ?1 OR path LIKE ?2 ESCAPE '\\'",
                    params![prefix, pattern],
                )
                .map_err(io::Error::other)?;
            }
            tx.commit().map_err(io::Error::other)?;
            changed = true;
        }
        if changed {
            state.bump(false);
        }
        Ok(false)
    }
}

struct WorkerGuard {
    state: Arc<ProjectState>,
}

impl Drop for WorkerGuard {
    fn drop(&mut self) {
        let mut work = self.state.work.lock().unwrap();
        if work.running {
            work.running = false;
            self.state.bump(true);
        }
    }
}

struct FileRecord {
    path: String,
    kind: &'static str,
    size: i64,
    modified: i64,
    content: String,
}

fn configure(db: Connection) -> io::Result<Connection> {
    db.pragma_update(None, "foreign_keys", "ON").map_err(io::Error::other)?;
    db.busy_timeout(Duration::from_secs(5)).map_err(io::Error::other)?;
    Ok(db)
}

fn version(db: &Connection) -> io::Result<i32> {
    db.pragma_query_value(None, "user_version", |row| row.get(0)).map_err(io::Error::other)
}

fn check_tables(db: &Connection) -> io::Result<()> {
    db.query_row("SELECT 1 FROM files LIMIT 1", [], |row| row.get::<_, i64>(0))
        .optional()
        .map_err(io::Error::other)?;
    db.query_row("SELECT 1 FROM files_fts LIMIT 1", [], |row| row.get::<_, i64>(0))
        .optional()
        .map_err(io::Error::other)?;
    Ok(())
}

fn db_valid(path: &Path) -> bool {
    matches!(open_valid_readonly(path), Ok(Some(_)))
}

fn open_valid_readonly(path: &Path) -> io::Result<Option<Connection>> {
    if !path.exists() {
        return Ok(None);
    }
    let db = configure(
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(io::Error::other)?,
    )?;
    if version(&db)? != VERSION {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "search index schema version mismatch"));
    }
    check_tables(&db)?;
    Ok(Some(db))
}

fn remove_db(path: &Path) -> io::Result<()> {
    let base = path.as_os_str();
    let mut wal = base.to_os_string();
    wal.push("-wal");
    let mut shm = base.to_os_string();
    shm.push("-shm");
    for candidate in [path.to_path_buf(), PathBuf::from(wal), PathBuf::from(shm)] {
        match fs::remove_file(candidate) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn open_or_create(path: &Path) -> io::Result<(Connection, bool)> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let existing = if path.exists() {
        Some(
            Connection::open(path)
                .map_err(io::Error::other)
                .and_then(configure)
                .and_then(|db| {
                    let ver = version(&db)?;
                    if ver == VERSION {
                        check_tables(&db)?;
                    }
                    Ok((ver, db))
                }),
        )
    } else {
        None
    };
    match existing {
        Some(Ok((VERSION, db))) => {
            db.pragma_update(None, "journal_mode", "WAL").map_err(io::Error::other)?;
            Ok((db, false))
        }
        stale => {
            if let Some(Err(error)) = &stale {
                eprintln!("cannot open Project search index {}; rebuilding it: {error}", path.display());
            }
            drop(stale);
            remove_db(path)?;
            let db = configure(Connection::open(path).map_err(io::Error::other)?)?;
            db.execute_batch(&format!("BEGIN IMMEDIATE; {SCHEMA} PRAGMA user_version = {VERSION}; COMMIT;"))
                .map_err(io::Error::other)?;
            db.pragma_update(None, "journal_mode", "WAL").map_err(io::Error::other)?;
            Ok((db, true))
        }
    }
}

fn load_known(db: &Connection) -> io::Result<HashMap<String, (i64, i64)>> {
    let mut statement = db.prepare("SELECT path, size, modified FROM files").map_err(io::Error::other)?;
    let rows = statement
        .query_map([], |row| Ok((row.get::<_, String>(0)?, (row.get::<_, i64>(1)?, row.get::<_, i64>(2)?))))
        .map_err(io::Error::other)?;
    rows.collect::<rusqlite::Result<_>>().map_err(io::Error::other)
}

fn upsert_batch(db: &mut Connection, batch: &mut Vec<FileRecord>) -> io::Result<()> {
    let tx = db.transaction().map_err(io::Error::other)?;
    {
        let mut statement = tx
            .prepare(
                "INSERT INTO files(path, kind, size, modified, content) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(path) DO UPDATE SET
                     kind = excluded.kind,
                     size = excluded.size,
                     modified = excluded.modified,
                     content = excluded.content",
            )
            .map_err(io::Error::other)?;
        for record in batch.drain(..) {
            statement
                .execute(params![record.path, record.kind, record.size, record.modified, record.content])
                .map_err(io::Error::other)?;
        }
    }
    tx.commit().map_err(io::Error::other)
}

fn delete_paths(db: &mut Connection, gone: &[&str]) -> io::Result<()> {
    let tx = db.transaction().map_err(io::Error::other)?;
    {
        let mut statement = tx.prepare("DELETE FROM files WHERE path = ?1").map_err(io::Error::other)?;
        for path in gone {
            statement.execute([path]).map_err(io::Error::other)?;
        }
    }
    tx.commit().map_err(io::Error::other)
}

fn modified(metadata: &fs::Metadata) -> i64 {
    metadata
        .modified()
        .ok()
        .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_nanos().min(i64::MAX as u128) as i64)
}

fn is_ignore_file(path: &str) -> bool {
    matches!(Path::new(path).file_name().and_then(|name| name.to_str()), Some(".gitignore" | ".ignore"))
}

fn is_listed(root: &Path, full: &Path) -> bool {
    let owned_root = root.to_owned();
    let owned_full = full.to_owned();
    WalkBuilder::new(root)
        .hidden(false)
        .filter_entry(move |entry| {
            entry.file_name() != ".git" && (entry.path() == owned_root || owned_full.starts_with(entry.path()))
        })
        .build()
        .flatten()
        .any(|entry| entry.path() == full && entry.file_type().is_some_and(|kind| kind.is_file()))
}

fn escape_like(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

fn fts_query(query: &str, prefix_last: bool) -> String {
    let mut terms = Vec::new();
    let mut part = String::new();
    let mut quoted = false;
    let push = |terms: &mut Vec<(String, bool)>, part: &mut String, quoted| {
        if part.chars().any(char::is_alphanumeric) {
            terms.push((format!("\"{}\"", part.replace('"', "\"\"")), quoted));
        }
        part.clear();
    };
    for ch in query.chars() {
        if ch == '"' {
            push(&mut terms, &mut part, quoted);
            quoted = !quoted;
        } else if quoted || ch.is_alphanumeric() {
            part.push(ch);
        } else {
            push(&mut terms, &mut part, false);
        }
    }
    push(&mut terms, &mut part, quoted);
    if prefix_last
        && let Some((last, false)) = terms.last_mut()
        && last.chars().filter(|ch| ch.is_alphanumeric()).count() > 1
    {
        last.push('*');
    }
    terms.into_iter().map(|(term, _)| term).collect::<Vec<_>>().join(" AND ")
}

fn collapse_whitespace(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut count = 0usize;
    let mut space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if count > 0 {
                space = true;
            }
            continue;
        }
        if space {
            if count + 1 >= max_chars {
                out.push('…');
                break;
            }
            out.push(' ');
            count += 1;
            space = false;
        }
        if count >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
        count += 1;
    }
    out
}

fn snippet_around(content: &str, byte_offset: usize) -> String {
    let before = &content[..byte_offset.min(content.len())];
    let after = &content[byte_offset.min(content.len())..];
    let lead: Vec<char> = before.chars().rev().take(SNIPPET_CHARS / 3).collect();
    let truncated_start = before.chars().count() > lead.len();
    let mut raw = String::new();
    if truncated_start {
        raw.push('…');
    }
    for ch in lead.into_iter().rev() {
        raw.push(ch);
    }
    let tail_budget = SNIPPET_CHARS.saturating_sub(lead_len(&raw));
    let mut tail = after.chars();
    for ch in tail.by_ref().take(tail_budget) {
        raw.push(ch);
    }
    if tail.next().is_some() {
        raw.push('…');
    }
    collapse_whitespace(&raw, SNIPPET_CHARS)
}

fn lead_len(text: &str) -> usize {
    text.chars().count()
}
