//! Compute: a command a Chat deliberately submits, run on a private copy of its worktree, on this Host or a computer the user allowed.

use std::{
    collections::{BTreeMap, HashSet},
    fs, io,
    path::{Component, Path, PathBuf},
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, broadcast, mpsc, watch};

use crate::{
    AppState,
    chats::{self, Chat, Chats, Lifecycle, Status, shell},
    config::{Agent, Edition},
    destinations::{self, Destinations, Ready},
    files::Failure,
    holder::Owner,
    processes,
};

mod remote;
mod results;

use remote::{Fault, Ran, Stopped};

pub const TOOL: &str = "run_compute";
const MAX_COMMAND: usize = 64 * 1024;
const TAIL: usize = 16 * 1024;
const MAX_CAPTURE: u64 = 4 * 1024 * 1024 * 1024;
const ATTEMPTS: usize = 3;
const LOCAL: &str = "local";
const HOST: &str = "This Host";
const LABEL: usize = 200;
const FINISHED: usize = 5;
const GRACE: Duration = Duration::from_secs(2);
const RECHECK: Duration = Duration::from_secs(5);
const RECONCILE_MAX: Duration = Duration::from_secs(300);
const OFF: &str = "Compute is off for this repository. Ask the user to turn it on in Settings › Compute.";
const STRANDED: &str = "Nothing this job may run on matches it anymore after a change in Settings › Compute, so it never ran.";
const RESTARTED: &str = "Stampede restarted before this job finished, and didn't rerun it.";
const UNCONFIRMED: &str = "Stampede couldn't confirm the command stopped, so it holds this Host's Compute slot until it does.";
const RESOLVED: &str = "You marked it stopped, which freed its slot. Stampede didn't rerun it.";
pub const DELEGATED: &str = "Compute is unavailable in delegated chats. Return your result to the calling agent and let it run the command.";

pub fn tool() -> Value {
    json!({
        "name": TOOL,
        "description": crate::templates::tools::RUN_COMPUTE,
        "inputSchema": {
            "type": "object", "properties": {
                "command": { "type": "string", "minLength": 1, "maxLength": MAX_COMMAND, "description": "Non-interactive command for the destination's shell, exactly as you would type it." },
                "cwd": { "type": "string", "description": "Directory relative to the worktree root. Defaults to this Chat's working directory." },
                "destination": { "type": "string", "default": "auto", "description": "auto, local for this Host, or a computer's id. auto takes the first free match, this Host first; a pinned job runs only there." },
                "requires": { "type": "array", "maxItems": 32, "items": { "type": "string", "minLength": 1 }, "description": "Labels the destination must all declare, such as cuda, or its platform: linux, macos or windows. Never relaxed." },
                "outputs": { "type": "array", "maxItems": results::MAX_REQUESTS, "items": { "type": "string", "minLength": 1 }, "description": "Files or directories to return, such as screenshots, traces or reports, relative to the worktree root, not cwd. Collected whether or not the command succeeds." },
            }, "required": ["command"], "additionalProperties": false,
        },
        "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": false },
    })
}

/// `run_compute` as a Chat sees it: naming the destinations its repository may use, if any.
pub async fn tool_for(state: &AppState, chat_id: Option<&str>) -> Value {
    let mut tool = tool();
    if let Ok((_, repository, _)) = caller(state, chat_id).await {
        let shell = shell(state.config.borrow().shell.as_deref());
        if let Some(choices) = state.compute.choices(&repository, shell).or_else(|| state.compute.unready(&repository)) {
            tool["description"] = json!(format!("{} {choices}", crate::templates::tools::RUN_COMPUTE));
        }
    }
    tool
}

/// The shell family this Host runs commands in, which automatic placement keeps a command within.
#[cfg(unix)]
fn shell(_: Option<&[String]>) -> &'static str { "sh" }

#[cfg(windows)]
fn shell(setting: Option<&[String]>) -> &'static str {
    match crate::terminals::shell_name(&crate::terminals::command_shell(setting)).as_str() {
        "pwsh" | "powershell" => "powershell",
        "cmd" => "cmd",
        _ => "sh",
    }
}

fn platform(platform: &str) -> &str {
    match platform {
        "linux" => "Linux",
        "macos" => "macOS",
        "windows" => "Windows",
        other => other,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    command: String,
    cwd: Option<String>,
    destination: Option<String>,
    requires: Option<Vec<String>>,
    outputs: Option<Vec<String>>,
}

/// What one repository's Chats may run on: this Host, and each computer as it was when the user allowed it.
#[derive(Clone, Serialize, Deserialize)]
struct Grant {
    repository: PathBuf,
    #[serde(default)]
    local: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    computers: Vec<Granted>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Granted {
    id: String,
    alias: String,
}

/// The computer a job was submitted to, fixed for its whole life.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Remote {
    id: String,
    alias: String,
    name: String,
}

/// Whether two jobs compete for the same capacity: this Host's, or one computer's at one SSH target.
fn same(a: Option<&Remote>, b: Option<&Remote>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.id == b.id && a.alias == b.alias,
        _ => false,
    }
}

fn named(on: Option<&Remote>) -> &str {
    on.map_or(HOST, |remote| &remote.name)
}

/// Where a job may go: wherever fits first, or only this Host or one computer.
#[derive(Clone)]
enum Placement {
    Auto,
    Local,
    Computer(Remote),
}

/// What a job asks of its destination, matched again whenever it could be dispatched.
#[derive(Clone)]
struct Want {
    placement: Placement,
    requires: Vec<String>,
    /// The shell family an automatic job's command was written for: this Host's.
    shell: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Queued,
    Preparing,
    Running,
    Collecting,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
    Uncertain,
}

impl Phase {
    fn live(self) -> bool {
        matches!(self, Self::Queued | Self::Preparing | Self::Running | Self::Collecting)
    }
}

/// A job as its Chat shows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    command: String,
    destination: String,
    phase: Phase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    submitted_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    started_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ended_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    exit_code: Option<i32>,
}

/// What a restarted Host needs to reconcile a job: its Chat, and the process group or computer where it may still run.
#[derive(Clone, Serialize, Deserialize)]
struct Journaled {
    chat: String,
    job: Job,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    group: Option<(u32, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    remote: Option<Remote>,
    /// Whether Stampede asked the computer to start the command, after which it may run there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    launched: bool,
    /// Which of its destination's slots the job holds, which picks the build cache only it may write.
    #[serde(default)]
    slot: usize,
    /// The build cache on this Host the job's command may write.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cache: Option<String>,
}

struct Live {
    entry: Journaled,
    repository: PathBuf,
    want: Want,
    /// The computer an automatic job couldn't start on, after which it may not move again.
    excluded: Option<Remote>,
    /// Why the job runs where it does, once it moved.
    note: Option<String>,
    captured: bool,
    cancel: watch::Sender<Option<String>>,
    shown: Option<Job>,
}

impl Live {
    fn queued(&self) -> bool {
        self.entry.job.phase == Phase::Queued && self.cancel.borrow().is_none()
    }
}

enum Holder {
    Job(String),
    /// A job whose command may still run, so its capacity stays taken.
    Unconfirmed(Box<Journaled>),
}

struct Held {
    on: Option<Remote>,
    slot: usize,
    holder: Holder,
}

#[derive(Default)]
struct Board {
    /// In submission order.
    live: Vec<Live>,
    held: Vec<Held>,
}

impl Board {
    /// How many slots on a destination are taken, and how many of those by jobs that may still run.
    fn taken(&self, on: Option<&Remote>) -> (usize, usize) {
        let held: Vec<_> = self.held.iter().filter(|held| same(held.on.as_ref(), on)).collect();
        (held.len(), held.iter().filter(|held| matches!(held.holder, Holder::Unconfirmed(_))).count())
    }

    /// The lowest slot on a destination that no job holds.
    fn free_slot(&self, on: Option<&Remote>) -> usize {
        let taken: HashSet<usize> = self.held.iter().filter(|held| same(held.on.as_ref(), on)).map(|held| held.slot).collect();
        (0..).find(|slot| !taken.contains(slot)).unwrap()
    }
}

pub struct Compute {
    host: String,
    caches: PathBuf,
    file: PathBuf,
    journal: PathBuf,
    scratch: PathBuf,
    results: PathBuf,
    grants: Mutex<Vec<Grant>>,
    board: Mutex<Board>,
    freed: Notify,
    chats: Arc<Chats>,
    destinations: Arc<Destinations>,
}

/// Holds a slot from dispatch until the job's command is known to have ended, freeing it exactly once.
struct Reservation {
    compute: Arc<Compute>,
    id: String,
}

impl Reservation {
    /// Keeps the slot, shown as uncertain, until `until` confirms the command ended or the user resolves it.
    fn unconfirmed(self, entry: Journaled, until: impl Future<Output = Option<String>> + Send + 'static) {
        let (compute, id) = (Arc::clone(&self.compute), self.id.clone());
        compute.hold(entry);
        drop(self);
        tokio::spawn(async move {
            if let Some(reason) = until.await { compute.confirm(&id, &reason); }
        });
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let mut board = self.compute.board.lock().unwrap();
        board.held.retain(|held| !matches!(&held.holder, Holder::Job(id) if *id == self.id));
        self.compute.sync(&mut board);
        drop(board);
        self.compute.freed.notify_waiters();
    }
}

/// Ends a submitted job once, as cancelled if nothing finished it first.
struct Submitted {
    compute: Arc<Compute>,
    id: String,
    chat: String,
    done: bool,
}

impl Submitted {
    fn finish(mut self, outcome: &Outcome) {
        self.done = true;
        let phase = match outcome.state {
            JobState::Completed if outcome.exit_code.is_some() => Phase::Completed,
            JobState::Completed | JobState::Error => Phase::Failed,
            JobState::Cancelled => Phase::Cancelled,
            JobState::Uncertain => Phase::Uncertain,
        };
        self.compute.finish(&self.chat, &self.id, phase, outcome.error.clone(), outcome.exit_code);
    }
}

impl Drop for Submitted {
    fn drop(&mut self) {
        if !self.done { self.compute.finish(&self.chat, &self.id, Phase::Cancelled, Some("Stampede stopped this job.".to_owned()), None); }
    }
}

/// Removes a job's private files however it ends.
struct Scratch(PathBuf);

impl Scratch {
    /// Removes the job's files, unlocking directories its command made unwritable if that's what stops it.
    fn remove(&self) -> io::Result<()> {
        let _ = crate::ipc::remove_temp_alias(&self.0.join("tmp"));
        let removed = match fs::remove_dir_all(&self.0) {
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                unlock(&self.0);
                fs::remove_dir_all(&self.0)
            }
            removed => removed,
        };
        match removed {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            removed => removed,
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Err(error) = self.remove() { eprintln!("cannot remove Compute scratch {}: {error}", self.0.display()); }
    }
}

#[cfg(unix)]
fn unlock(folder: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let mut pending = vec![folder.to_owned()];
    while let Some(directory) = pending.pop() {
        if let Ok(metadata) = fs::symlink_metadata(&directory) {
            let _ = fs::set_permissions(&directory, fs::Permissions::from_mode(metadata.permissions().mode() | 0o700));
        }
        for entry in fs::read_dir(&directory).into_iter().flatten().flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) { pending.push(entry.path()); }
        }
    }
}

#[cfg(not(unix))]
fn unlock(_: &Path) {}

/// Removes a job's files off the async runtime, returning what to tell the Chat if some remain.
async fn discard(scratch: Scratch) -> Option<String> {
    tokio::task::spawn_blocking(move || {
        scratch.remove().err().map(|_| format!("Stampede couldn't remove this job's files at {}; delete them there.", scratch.0.display()))
    }).await.ok().flatten()
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum JobState {
    Completed,
    Cancelled,
    Error,
    Uncertain,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Outcome {
    job_id: String,
    destination: String,
    state: JobState,
    #[serde(skip_serializing_if = "Option::is_none")]
    exit_code: Option<i32>,
    output_tail: String,
    truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    log: Option<String>,
    outputs: Vec<results::Returned>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fault: Option<Fault>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

impl Outcome {
    fn new(job_id: &str, destination: &str, state: JobState) -> Self {
        Self { job_id: job_id.to_owned(), destination: destination.to_owned(), state, exit_code: None, output_tail: String::new(), truncated: false, log: None, outputs: Vec::new(), fault: None, error: None }
    }

    fn failed(job_id: &str, destination: &str, error: impl ToString) -> Self {
        Self { error: Some(error.to_string()), ..Self::new(job_id, destination, JobState::Error) }
    }

    fn cancelled(job_id: &str, destination: &str, reason: String) -> Self {
        Self { error: Some(reason), ..Self::new(job_id, destination, JobState::Cancelled) }
    }

    /// Reports job files Stampede couldn't remove.
    fn leftover(&mut self, left: Option<String>) {
        let Some(left) = left else { return };
        self.error = Some(self.error.take().into_iter().chain([left]).collect::<Vec<_>>().join(" "));
        self.fault = self.fault.or(Some(Fault::Cleanup));
    }

    fn reply(self) -> Value {
        let failed = !matches!(self.state, JobState::Completed);
        let value = serde_json::to_value(self).unwrap();
        json!({ "content": [{ "type": "text", "text": value.to_string() }], "structuredContent": value, "isError": failed })
    }
}

fn error(message: impl ToString) -> Value {
    json!({ "content": [{ "type": "text", "text": message.to_string() }], "isError": true })
}

/// Why the Chat's Agent can't hold a submitted command to the boundary its own commands keep, if it can't.
fn unenforced(agent: Agent, mode: Option<&str>, edition: Edition) -> Option<&'static str> {
    let mode = mode.unwrap_or("default");
    let allowed = match agent {
        // Claude Code never pre-approves run_compute, so it judges or asks about each call in its own modes.
        Agent::ClaudeCode => match mode {
            "auto" | "bypassPermissions" => true,
            "default" | "acceptEdits" => edition == Edition::Stampede,
            _ => false,
        },
        _ => mode == "full-access",
    };
    (!allowed).then_some(match agent {
        Agent::ClaudeCode if edition == Edition::Work => "Compute runs only in Claude Code's auto or bypass permissions mode in Stampede Work. Ask the user to switch modes.",
        Agent::ClaudeCode => "Compute can't run in Claude Code's plan or don't-ask mode. Ask the user to switch modes.",
        _ => "This Agent can't check a submitted command the way it checks its own, so Compute runs only in full access mode. Ask the user to switch modes.",
    })
}

fn relative(cwd: &str) -> Option<PathBuf> {
    let path = crate::paths::from_wire(cwd);
    path.components().all(|component| matches!(component, Component::Normal(_) | Component::CurDir)).then_some(path)
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis() as u64)
}

fn label(command: &str) -> String {
    let line = command.trim().lines().next().unwrap_or_default();
    let mut label: String = line.chars().take(LABEL).collect();
    if label.len() < command.trim().len() { label.push('…'); }
    label
}

fn save(file: &Path, grants: &[Grant]) -> io::Result<()> {
    let temporary = file.with_extension("json.tmp");
    fs::write(&temporary, serde_json::to_vec_pretty(grants)?)?;
    fs::rename(temporary, file)
}

impl Compute {
    /// Loads grants and reconciles what jobs a previous run of this Host left behind, never rerunning one.
    pub async fn load(data_dir: &Path, host: &str, chats: Arc<Chats>, destinations: Arc<Destinations>) -> Arc<Self> {
        let file = data_dir.join("compute.json");
        let grants = fs::read(&file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        let journal = data_dir.join("compute-jobs.json");
        let left: Vec<Journaled> = fs::read(&journal).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        let compute = Arc::new(Self { host: host.to_owned(), caches: data_dir.join("storage").join(crate::storage::BUILD_CACHES), file, journal, scratch: data_dir.join("storage").join("compute"), results: data_dir.join("storage").join("scratch"), grants: Mutex::new(grants), board: Mutex::default(), freed: Notify::new(), chats, destinations });
        let mut kept = Vec::new();
        for mut entry in left {
            entry.job.ended_at = Some(now());
            let id = entry.job.id.clone();
            match entry.remote.clone() {
                Some(remote) if entry.launched => {
                    (entry.job.phase, entry.job.reason) = (Phase::Uncertain, Some(format!("Stampede restarted while this job ran on {}, and is checking that it stopped there. It won't rerun it.", remote.name)));
                    compute.show(&entry.chat, &entry.job);
                    compute.board.lock().unwrap().held.push(Held { on: Some(remote.clone()), slot: entry.slot, holder: Holder::Unconfirmed(Box::new(entry)) });
                    let waiting = Arc::clone(&compute);
                    tokio::spawn(async move {
                        if let Some(reason) = reconcile(Arc::clone(&waiting), remote, id.clone()).await { waiting.confirm(&id, &reason); }
                    });
                }
                Some(remote) => {
                    (entry.job.phase, entry.job.reason) = (Phase::Interrupted, Some(RESTARTED.to_owned()));
                    compute.show(&entry.chat, &entry.job);
                    tokio::spawn(async move { remote::finish(&remote.alias, &remote.name, &id, &[], None, results::Limits::default(), 0).await });
                }
                None => {
                    let stopped = match &entry.group {
                        Some((leader, started)) if processes::owned_group(*leader, started) => processes::end_remaining(*leader, GRACE).await,
                        _ => true,
                    };
                    (entry.job.phase, entry.job.reason) = if stopped { (Phase::Interrupted, Some(RESTARTED.to_owned())) } else { (Phase::Uncertain, Some(UNCONFIRMED.to_owned())) };
                    compute.show(&entry.chat, &entry.job);
                    if stopped { continue; }
                    let group = entry.group.as_ref().map(|(leader, _)| *leader);
                    let scratch = Scratch(compute.scratch.join(&id));
                    let cache = entry.cache.as_ref().and_then(|name| crate::storage::BuildCache::hold(&compute.caches, name).ok());
                    kept.push(id.clone());
                    compute.board.lock().unwrap().held.push(Held { on: None, slot: entry.slot, holder: Holder::Unconfirmed(Box::new(entry)) });
                    let waiting = Arc::clone(&compute);
                    tokio::spawn(async move {
                        while let Some(group) = group && !processes::end_remaining(group, GRACE).await { tokio::time::sleep(RECHECK).await; }
                        drop(cache);
                        discard(scratch).await;
                        waiting.confirm(&id, "Its processes have stopped. Stampede didn't rerun it.");
                    });
                }
            }
        }
        for leftover in fs::read_dir(&compute.scratch).into_iter().flatten().flatten() {
            if kept.iter().any(|kept| leftover.file_name() == kept.as_str()) { continue; }
            if let Err(error) = fs::remove_dir_all(leftover.path()) && error.kind() != io::ErrorKind::NotFound {
                eprintln!("cannot remove leftover Compute scratch: {error}");
            }
        }
        compute.persist(&compute.board.lock().unwrap());
        compute
    }

    fn granted(&self, repository: &Path, on: Option<&Remote>) -> bool {
        self.grants.lock().unwrap().iter().filter(|grant| grant.repository == repository).any(|grant| match on {
            None => grant.local,
            Some(remote) => grant.computers.iter().any(|granted| granted.id == remote.id && granted.alias == remote.alias),
        })
    }

    /// Allows or stops a repository's Chats running on this Host or computer `id`, which it may use only at the SSH alias the user
    /// confirmed, if given; stopping cancels its jobs there.
    fn set(&self, repository: PathBuf, computer: Option<(String, Option<String>)>, enabled: bool) -> Result<(), Failure> {
        let mut grants = self.grants.lock().unwrap();
        // Reading the target under `grants` makes a retarget's `forget` wait for, then drop, this grant.
        let (computer, name) = match computer {
            None => (None, HOST.to_owned()),
            Some((id, confirmed)) => match self.destinations.targets().into_iter().find(|(other, ..)| *other == id) {
                Some((_, alias, name)) if enabled && confirmed.as_ref().is_some_and(|confirmed| *confirmed != alias) => {
                    return Err((StatusCode::CONFLICT, format!("{name}'s SSH alias changed to {alias}. Review it, then allow it again.")));
                }
                Some((id, alias, name)) => (Some(Granted { id, alias }), name),
                None if !enabled => (Some(Granted { id, alias: String::new() }), "that computer".to_owned()),
                None => return Err((StatusCode::NOT_FOUND, "That computer was removed.".to_owned())),
            },
        };
        let mut changed = grants.clone();
        let at = changed.iter().position(|grant| grant.repository == repository).unwrap_or_else(|| {
            changed.push(Grant { repository: repository.clone(), local: false, computers: Vec::new() });
            changed.len() - 1
        });
        match &computer {
            None => changed[at].local = enabled,
            Some(granted) => {
                changed[at].computers.retain(|other| other.id != granted.id);
                if enabled { changed[at].computers.push(granted.clone()); }
            }
        }
        changed.retain(|grant| grant.local || !grant.computers.is_empty());
        save(&self.file, &changed).map_err(crate::files::failure)?;
        *grants = changed;
        drop(grants);
        let reason = format!("The user turned off Compute on {name} for this repository.");
        let mut board = self.board.lock().unwrap();
        if !enabled {
            for live in board.live.iter().filter(|live| live.repository == repository && live.entry.job.phase != Phase::Queued) {
                if computer.as_ref().map(|granted| granted.id.as_str()) == live.entry.remote.as_ref().map(|remote| remote.id.as_str()) {
                    live.cancel.send_replace(Some(reason.clone()));
                }
            }
        }
        self.settle(&mut board, if enabled { STRANDED } else { &reason });
        Ok(())
    }

    /// Drops every grant to a computer that was removed or retargeted, cancelling its jobs.
    pub fn forget(&self, id: &str, reason: &str) -> io::Result<()> {
        let mut grants = self.grants.lock().unwrap();
        let mut changed = grants.clone();
        for grant in &mut changed { grant.computers.retain(|granted| granted.id != id); }
        changed.retain(|grant| grant.local || !grant.computers.is_empty());
        save(&self.file, &changed)?;
        *grants = changed;
        drop(grants);
        let mut board = self.board.lock().unwrap();
        for live in board.live.iter().filter(|live| live.entry.job.phase != Phase::Queued && live.entry.remote.as_ref().is_some_and(|remote| remote.id == id)) {
            live.cancel.send_replace(Some(reason.to_owned()));
        }
        self.settle(&mut board, reason);
        Ok(())
    }

    /// Matches waiting jobs again after Settings change a destination's limit, labels or readiness.
    pub fn reschedule(&self) {
        self.settle(&mut self.board.lock().unwrap(), STRANDED);
    }

    /// Stops a job that belongs to `chat`, whether it waits or runs.
    pub fn cancel(&self, chat: &str, id: &str, reason: &str) {
        if let Some(live) = self.board.lock().unwrap().live.iter().find(|live| live.entry.job.id == id && live.entry.chat == chat) {
            live.cancel.send_if_modified(|cancel| cancel.is_none() && { *cancel = Some(reason.to_owned()); true });
        }
    }

    /// Frees the slot a job of `chat` holds while it may still run, once the user says it stopped.
    pub fn resolve(&self, chat: &str, id: &str) {
        let held = self.board.lock().unwrap().held.iter().any(|held| matches!(&held.holder, Holder::Unconfirmed(entry) if entry.job.id == id && entry.chat == chat));
        if held { self.confirm(id, RESOLVED); }
    }

    /// Shows a job's latest state in its Chat, keeping only its most recent ended jobs.
    fn show(&self, chat: &str, job: &Job) {
        self.chats.compute(chat, |jobs| {
            match jobs.iter_mut().find(|shown| shown.id == job.id) {
                Some(shown) => *shown = job.clone(),
                None => jobs.push(job.clone()),
            }
            // An uncertain job still holds its slot, and only its row can free it.
            let ended = |job: &Job| !job.phase.live() && job.phase != Phase::Uncertain;
            let mut excess = jobs.iter().filter(|job| ended(job)).count().saturating_sub(FINISHED);
            jobs.retain(|job| !ended(job) || excess == 0 || { excess -= 1; false });
        });
    }

    /// Where a job could run now, in the order automatic placement tries: this Host, then computers in the order the user added them.
    fn candidates(&self, repository: &Path, want: &Want, excluded: Option<&Remote>) -> Vec<Option<Remote>> {
        let grants = self.grants.lock().unwrap();
        let Some(grant) = grants.iter().find(|grant| grant.repository == repository) else { return Vec::new() };
        let mut places = Vec::new();
        if matches!(want.placement, Placement::Auto | Placement::Local) && grant.local {
            let host = self.destinations.host();
            if destinations::fits(&host.capabilities, std::env::consts::OS, &want.requires) { places.push(None); }
        }
        if matches!(want.placement, Placement::Local) { return places; }
        for ready in self.destinations.all_ready() {
            let remote = Remote { id: ready.id, alias: ready.alias, name: ready.name };
            let wanted = match &want.placement {
                Placement::Computer(pinned) => same(Some(pinned), Some(&remote)),
                _ => ready.shell == want.shell && !excluded.is_some_and(|excluded| same(Some(excluded), Some(&remote))),
            };
            let granted = grant.computers.iter().any(|granted| granted.id == remote.id && granted.alias == remote.alias);
            if wanted && granted && destinations::fits(&ready.capabilities, &ready.platform, &want.requires) { places.push(Some(remote)); }
        }
        places
    }

    /// Names the build caches a repository's jobs reuse on a destination, apart from other Hosts, clones, destinations and platforms.
    fn cache_key(&self, repository: &Path, on: Option<&Remote>) -> String {
        let destination = match on {
            None => format!("{LOCAL}\0{}\0{}", std::env::consts::OS, std::env::consts::ARCH),
            Some(remote) => format!("{}\0{}", remote.id, remote.alias),
        };
        let identity = [self.host.as_bytes(), b"\0", repository.as_os_str().as_encoded_bytes(), b"\0", destination.as_bytes()].concat();
        Sha256::digest(identity)[..8].iter().map(|byte| format!("{byte:02x}")).collect()
    }

    fn limit(&self, on: Option<&Remote>) -> usize {
        self.destinations.capacity(on.map(|remote| (remote.id.as_str(), remote.alias.as_str())))
    }

    fn sync(&self, board: &mut Board) {
        self.settle(board, STRANDED);
    }

    /// Cancels waiting jobs nothing matches anymore, for `stranded`; gives each free slot to the earliest waiting job that may use it;
    /// explains every other wait; then shows and records whatever changed.
    fn settle(&self, board: &mut Board, stranded: &str) {
        let matched: Vec<Vec<Option<Remote>>> = board.live.iter().map(|live| {
            if live.entry.job.phase == Phase::Queued { self.candidates(&live.repository, &live.want, live.excluded.as_ref()) } else { Vec::new() }
        }).collect();
        let mut dispatched = false;
        for (index, places) in matched.iter().enumerate() {
            let live = &board.live[index];
            if !live.queued() { continue; }
            if places.is_empty() {
                live.cancel.send_replace(Some(stranded.to_owned()));
                continue;
            }
            if !live.captured { continue; }
            let Some(on) = places.iter().find(|on| board.taken(on.as_ref()).0 < self.limit(on.as_ref())) else { continue };
            let slot = board.free_slot(on.as_ref());
            board.held.push(Held { on: on.clone(), slot, holder: Holder::Job(live.entry.job.id.clone()) });
            let live = &mut board.live[index];
            (live.entry.slot, live.entry.job.destination) = (slot, named(on.as_ref()).to_owned());
            (live.entry.remote, live.entry.job.phase, live.entry.job.reason) = (on.clone(), Phase::Preparing, live.note.clone());
            dispatched = true;
        }
        for (index, places) in matched.iter().enumerate() {
            let live = &board.live[index];
            if !live.queued() || places.is_empty() { continue; }
            let names: Vec<&str> = places.iter().map(|on| named(on.as_ref())).collect();
            let destination = match names.as_slice() {
                [one] => (*one).to_owned(),
                [rest @ .., last] => format!("{} or {last}", rest.join(", ")),
                [] => unreachable!(),
            };
            let reason = if live.captured {
                let waits: Vec<usize> = places.iter().filter_map(|on| {
                    let (taken, unconfirmed) = board.taken(on.as_ref());
                    let limit = self.limit(on.as_ref());
                    let ahead = board.live[..index].iter().zip(&matched[..index]).filter(|(other, theirs)| other.captured && other.queued() && theirs.iter().any(|their| same(their.as_ref(), on.as_ref()))).count();
                    (unconfirmed < limit).then(|| (taken + ahead + 1).saturating_sub(limit))
                }).collect();
                match waits.into_iter().min() {
                    None => "Waiting for an interrupted job to stop".to_owned(),
                    Some(0) => "Starting".to_owned(),
                    Some(1) => "1 job ahead".to_owned(),
                    Some(count) => format!("{count} jobs ahead"),
                }
            } else {
                "Copying submitted files".to_owned()
            };
            let live = &mut board.live[index];
            (live.entry.job.destination, live.entry.job.reason) = (destination, Some(reason));
        }
        let mut changed = false;
        for live in &mut board.live {
            if live.shown.as_ref() == Some(&live.entry.job) { continue; }
            self.show(&live.entry.chat, &live.entry.job);
            live.shown = Some(live.entry.job.clone());
            changed = true;
        }
        if changed { self.persist(board); }
        if dispatched { self.freed.notify_waiters(); }
    }

    fn persist(&self, board: &Board) {
        let mut entries: Vec<&Journaled> = board.live.iter().map(|live| &live.entry).collect();
        entries.extend(board.held.iter().filter_map(|held| match &held.holder {
            Holder::Unconfirmed(entry) => Some(&**entry),
            Holder::Job(_) => None,
        }));
        let temporary = self.journal.with_extension("json.tmp");
        let written = serde_json::to_vec(&entries).map_err(io::Error::other).and_then(|bytes| fs::write(&temporary, bytes)).and_then(|()| fs::rename(&temporary, &self.journal));
        if let Err(error) = written { eprintln!("cannot record Compute jobs: {error}"); }
    }

    fn update(&self, id: &str, change: impl FnOnce(&mut Journaled)) {
        let mut board = self.board.lock().unwrap();
        if let Some(live) = board.live.iter_mut().find(|live| live.entry.job.id == id) { change(&mut live.entry); }
        self.sync(&mut board);
        self.persist(&board);
    }

    fn submit(self: &Arc<Self>, chat: &str, repository: &Path, command: &str, want: Want) -> (Submitted, watch::Receiver<Option<String>>) {
        let id = format!("{:016x}", uuid::Uuid::new_v4().as_u64_pair().1);
        let (cancel, cancelled) = watch::channel(None);
        let job = Job { id: id.clone(), command: label(command), destination: String::new(), phase: Phase::Queued, reason: None, submitted_at: now(), started_at: None, ended_at: None, exit_code: None };
        let mut board = self.board.lock().unwrap();
        board.live.push(Live { entry: Journaled { chat: chat.to_owned(), job, group: None, remote: None, launched: false, slot: 0, cache: None }, repository: repository.to_owned(), want, excluded: None, note: None, captured: false, cancel, shown: None });
        self.sync(&mut board);
        (Submitted { compute: Arc::clone(self), id, chat: chat.to_owned(), done: false }, cancelled)
    }

    fn captured(&self, id: &str) {
        let mut board = self.board.lock().unwrap();
        if let Some(live) = board.live.iter_mut().find(|live| live.entry.job.id == id) { live.captured = true; }
        self.sync(&mut board);
    }

    /// Waits until the scheduler gives the job a slot, then returns it with where the job runs and which slot it holds there.
    async fn dispatched(self: &Arc<Self>, id: &str) -> (Reservation, Option<Remote>, usize) {
        loop {
            let freed = self.freed.notified();
            tokio::pin!(freed);
            freed.as_mut().enable();
            let placed = self.board.lock().unwrap().live.iter().find(|live| live.entry.job.id == id && live.entry.job.phase != Phase::Queued).map(|live| (live.entry.remote.clone(), live.entry.slot));
            if let Some((on, slot)) = placed { return (Reservation { compute: Arc::clone(self), id: id.to_owned() }, on, slot); }
            freed.await;
        }
    }

    /// Whether an automatic job that couldn't start on `on` may try once more elsewhere: it never moved, and another destination matches.
    fn may_move(&self, id: &str, on: &Remote) -> bool {
        let board = self.board.lock().unwrap();
        board.live.iter().find(|live| live.entry.job.id == id).is_some_and(|live| {
            matches!(live.want.placement, Placement::Auto) && live.excluded.is_none() && !self.candidates(&live.repository, &live.want, Some(on)).is_empty()
        })
    }

    /// Queues a job again, in its original place, after `on` proved it never started there.
    fn requeue(&self, id: &str, on: Remote, note: String) {
        let mut board = self.board.lock().unwrap();
        if let Some(live) = board.live.iter_mut().find(|live| live.entry.job.id == id) {
            (live.entry.job.phase, live.entry.job.started_at, live.entry.remote, live.entry.launched) = (Phase::Queued, None, None, false);
            (live.excluded, live.note) = (Some(on), Some(note));
        }
        self.sync(&mut board);
    }

    fn finish(&self, chat: &str, id: &str, phase: Phase, reason: Option<String>, exit_code: Option<i32>) {
        let mut board = self.board.lock().unwrap();
        let Some(at) = board.live.iter().position(|live| live.entry.job.id == id) else { return };
        // A job cancelled once dispatched but before it claimed its slot leaves that slot to free here.
        board.held.retain(|held| !matches!(&held.holder, Holder::Job(held) if held.as_str() == id));
        let mut job = board.live.remove(at).entry.job;
        (job.phase, job.reason, job.exit_code, job.ended_at) = (phase, reason, exit_code, Some(now()));
        self.show(chat, &job);
        self.sync(&mut board);
        self.persist(&board);
        drop(board);
        self.freed.notify_waiters();
    }

    /// Turns a running job's slot into one held while its command may still run.
    fn hold(&self, entry: Journaled) {
        let mut board = self.board.lock().unwrap();
        let id = entry.job.id.clone();
        match board.held.iter_mut().find(|held| matches!(&held.holder, Holder::Job(held) if *held == id)) {
            Some(held) => held.holder = Holder::Unconfirmed(Box::new(entry)),
            None => board.held.push(Held { on: entry.remote.clone(), slot: entry.slot, holder: Holder::Unconfirmed(Box::new(entry)) }),
        }
        self.persist(&board);
    }

    /// The jobs of `chat` that haven't ended.
    fn live(&self, chat: &str) -> Vec<String> {
        self.board.lock().unwrap().live.iter().filter(|live| live.entry.chat == chat).map(|live| live.entry.job.id.clone()).collect()
    }

    fn holding(&self, id: &str) -> bool {
        self.board.lock().unwrap().held.iter().any(|held| matches!(&held.holder, Holder::Unconfirmed(entry) if entry.job.id == id))
    }

    /// Frees the slot an unconfirmed job held, once its command is known to have ended or the user resolved it.
    fn confirm(&self, id: &str, reason: &str) {
        let mut board = self.board.lock().unwrap();
        let Some(at) = board.held.iter().position(|held| matches!(&held.holder, Holder::Unconfirmed(entry) if entry.job.id == id)) else { return };
        let Holder::Unconfirmed(entry) = board.held.remove(at).holder else { unreachable!() };
        let mut job = entry.job;
        (job.phase, job.reason) = (Phase::Interrupted, Some(reason.to_owned()));
        self.show(&entry.chat, &job);
        self.sync(&mut board);
        self.persist(&board);
        drop(board);
        self.freed.notify_waiters();
    }

    /// Updates how an unconfirmed job explains itself while Stampede keeps checking it.
    fn explain(&self, id: &str, reason: String) {
        let mut board = self.board.lock().unwrap();
        let Some(Holder::Unconfirmed(entry)) = board.held.iter_mut().map(|held| &mut held.holder).find(|holder| matches!(holder, Holder::Unconfirmed(entry) if entry.job.id == id)) else { return };
        if entry.job.reason.as_ref() == Some(&reason) { return; }
        entry.job.reason = Some(reason);
        let (chat, job) = (entry.chat.clone(), entry.job.clone());
        self.show(&chat, &job);
        self.persist(&board);
    }
}

/// Checks a computer until its job's command is known to have ended, or the user marks it stopped, then removes the job's folder there, never rerunning it.
async fn reconcile(compute: Arc<Compute>, remote: Remote, id: String) -> Option<String> {
    let mut wait = RECHECK;
    loop {
        if !compute.holding(&id) {
            // Its folder there leases that slot's build cache, and FINISH refuses while the command's wrapper lives.
            while remote::finish(&remote.alias, &remote.name, &id, &[], None, results::Limits::default(), 0).await.fault == Some(Fault::Cleanup) {
                tokio::time::sleep(wait).await;
                wait = (wait * 2).min(RECONCILE_MAX);
            }
            return None;
        }
        let stopped = remote::stop(&remote.alias, &id).await;
        if stopped.confirmed() {
            let finished = remote::finish(&remote.alias, &remote.name, &id, &[], None, results::Limits::default(), 0).await;
            return Some([stopped.explain(&remote.name), "Stampede didn't rerun it.".to_owned()].into_iter().chain(finished.problems).collect::<Vec<_>>().join(" "));
        }
        compute.explain(&id, format!("{} It holds one of {}'s slots while Stampede keeps checking. Once you've made sure it stopped, mark it stopped to free the slot.", stopped.explain(&remote.name), remote.name));
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(RECONCILE_MAX);
    }
}

/// The calling Chat, its repository and the worktree it works in, once each is verified.
async fn caller(state: &AppState, chat_id: Option<&str>) -> Result<(Chat, PathBuf, PathBuf), String> {
    let chat_id = chat_id.ok_or("Compute requires a calling Stampede chat.")?;
    let chat = state.chats.session_chat(chat_id).ok_or("The calling chat is no longer open.")?;
    if chat.closing { return Err("The calling chat is closing.".to_owned()); }
    if chat.parent.is_some() { return Err(DELEGATED.to_owned()); }
    if let Some(error) = chat.location_error.clone() { return Err(error); }
    let Owner::Project(project) = &chat.owner else { return Err("This Chat is in the Drawer, which has no repository to run commands in.".to_owned()) };
    let Some(project) = state.projects.list().iter().find(|open| open.id == *project).cloned() else {
        return Err("This Chat's Project is closed.".to_owned());
    };
    let repository = crate::git::common_dir(&chat.cwd).await.ok_or("Compute needs a Git repository; this Project is a plain folder.")?;
    if crate::git::common_dir(Path::new(&project.path)).await.as_ref() != Some(&repository) {
        return Err("This Chat is working outside its Project's repository.".to_owned());
    }
    let toplevel = crate::git::run(&chat.cwd, &["rev-parse", "--show-toplevel"]).await.ok()
        .and_then(|toplevel| crate::paths::canonicalize(crate::paths::from_wire(&toplevel)).ok())
        .filter(|toplevel| chat.cwd.starts_with(toplevel))
        .ok_or("Compute can't find this Chat's worktree.")?;
    Ok((chat, repository, toplevel))
}

impl Compute {
    /// The destinations a repository may use now, for the Agent: this Host if allowed, then each allowed computer ready at its latest check.
    fn choices(&self, repository: &Path, shell: &'static str) -> Option<String> {
        let local = self.granted(repository, None);
        let granted: Vec<Granted> = self.grants.lock().unwrap().iter().filter(|grant| grant.repository == repository).flat_map(|grant| grant.computers.clone()).collect();
        let ready: Vec<Ready> = self.destinations.all_ready().into_iter().filter(|ready| granted.iter().any(|granted| granted.id == ready.id && granted.alias == ready.alias)).collect();
        if !local && ready.is_empty() { return None; }
        let labels = |capabilities: &[String]| if capabilities.is_empty() { String::new() } else { format!("; declares {}", capabilities.join(", ")) };
        let mut choices = Vec::new();
        if local {
            let host = self.destinations.host();
            choices.push(format!("`local` {HOST} ({} {}, {shell}{})", platform(std::env::consts::OS), std::env::consts::ARCH, labels(&host.capabilities)));
        }
        for ready in &ready {
            let pinned = if ready.shell == shell { "" } else { ", pin only" };
            choices.push(format!("`{}` {} ({} {}, {}{pinned}{})", ready.id, ready.name, platform(&ready.platform), ready.arch, ready.shell, labels(&ready.capabilities)));
        }
        Some(format!("Destinations this repository may use, in the order auto tries them: {}.", choices.join("; ")))
    }

    /// Why no computer a repository may use is ready, when it may use computers but not this Host.
    fn unready(&self, repository: &Path) -> Option<String> {
        let reasons: Vec<String> = self.grants.lock().unwrap().iter().filter(|grant| grant.repository == repository)
            .flat_map(|grant| grant.computers.iter().filter_map(|granted| self.destinations.ready(&granted.id).err())).collect();
        (!reasons.is_empty()).then(|| format!("Compute is off on {HOST} for this repository, and no computer it may use is ready. {}", reasons.join(" ")))
    }

    /// Why nothing can take a job, so the Agent can fix its request rather than wait forever.
    fn unmatched(&self, repository: &Path, want: &Want) -> String {
        let choices = self.choices(repository, want.shell);
        let Some(choices) = choices else { return self.unready(repository).unwrap_or_else(|| OFF.to_owned()) };
        let requires = want.requires.iter().map(|label| format!("`{label}`")).collect::<Vec<_>>().join(" and ");
        let declare = "Ask the user to declare it in Settings › Compute if it's there, or leave it out of requires.";
        match &want.placement {
            Placement::Local if !self.granted(repository, None) => format!("Compute is off on {HOST} for this repository. Ask the user to turn it on in Settings › Compute. {choices}"),
            Placement::Local => format!("{HOST} doesn't declare {requires}, so the job won't run there or anywhere else. {declare} {choices}"),
            Placement::Computer(remote) => format!("{} doesn't declare {requires}, so the job won't run there or anywhere else. {declare} {choices}", remote.name),
            Placement::Auto if want.requires.is_empty() => format!("No destination this repository may use runs {} commands; pin one to run a command written for its shell. {choices}", want.shell),
            Placement::Auto => format!("No destination this repository may use declares {requires}, so the job didn't run anywhere. {declare} {choices}"),
        }
    }
}

/// The computer a pinned job goes to, if this repository may use it now.
fn target(state: &AppState, repository: &Path, id: &str) -> Result<Remote, String> {
    let shell = shell(state.config.borrow().shell.as_deref());
    let note = || state.compute.choices(repository, shell).unwrap_or_default();
    let ready = state.destinations.ready(id).map_err(|reason| format!("{reason} {}", note()))?;
    let remote = Remote { id: ready.id, alias: ready.alias, name: ready.name };
    if !state.compute.granted(repository, Some(&remote)) {
        return Err(format!("This repository may not use {}. Ask the user to allow it in Settings › Compute. {}", remote.name, note()));
    }
    Ok(remote)
}

/// Whether a Chat may still run a job in `repository` on its destination, rechecked before any files leave and before the command starts.
async fn allowed(state: &AppState, chat_id: &str, repository: &Path, remote: Option<&Remote>) -> Result<(), String> {
    let (chat, current, _) = caller(state, Some(chat_id)).await?;
    if current != repository { return Err("This Chat moved to another repository.".to_owned()); }
    let edition = state.config.borrow().edition;
    if let Some(reason) = unenforced(chat.agent, chat.settings.chosen.mode.as_deref(), edition) { return Err(reason.to_owned()); }
    let Some(remote) = remote else {
        return if state.compute.granted(repository, None) { Ok(()) } else { Err(OFF.to_owned()) };
    };
    let ready = state.destinations.ready(&remote.id)?;
    if ready.alias != remote.alias { return Err(format!("{}'s SSH alias changed after this job was submitted, so it won't run there.", remote.name)); }
    if !state.compute.granted(repository, Some(remote)) {
        return Err(format!("This repository may no longer use {}. Ask the user to allow it again in Settings › Compute.", remote.name));
    }
    Ok(())
}

/// Resolves once the calling Chat's turn ends or the Chat closes.
async fn ended(state: &AppState, caller: &str, was_done: bool, mut changes: broadcast::Receiver<chats::Change>, mut lifecycle: broadcast::Receiver<Lifecycle>) -> String {
    let closed = || state.chats.session_chat(caller).is_none_or(|chat| chat.closing);
    let (turn, close) = ("The Chat's turn ended before the job finished.", "The Chat closed before the job finished.");
    loop {
        tokio::select! {
            changed = changes.recv() => match changed {
                Ok(chats::Change::Status(id, Status::Done, _)) if id == caller && !was_done => return turn.to_owned(),
                Ok(chats::Change::Chats(_)) | Err(broadcast::error::RecvError::Lagged(_)) if closed() => return close.to_owned(),
                Err(broadcast::error::RecvError::Closed) => return close.to_owned(),
                _ => {}
            },
            ended = lifecycle.recv() => match ended {
                Ok(Lifecycle::Ended(chat)) if chat.id == caller => return close.to_owned(),
                Err(broadcast::error::RecvError::Closed) => return close.to_owned(),
                _ => {}
            },
        }
    }
}

/// A dispatched job with its captured files, ready to run.
struct Prepared {
    submitted: Submitted,
    scratch: Scratch,
    reservation: Reservation,
    copy: PathBuf,
    directory: PathBuf,
    requests: Vec<(String, PathBuf)>,
    minimum: u64,
    results: PathBuf,
    reuse: Reuse,
}

/// The build cache a job may reuse, one per slot so no two jobs write it at once, and how much such caches may keep.
struct Reuse {
    key: String,
    slot: usize,
    limit_gib: u64,
    age_days: u64,
}

pub async fn call(state: &AppState, chat_id: Option<String>, arguments: Value, disconnected: impl Future<Output = ()>) -> Value {
    let request = match serde_json::from_value::<Request>(arguments) {
        Ok(request) if !request.command.trim().is_empty() && request.command.len() <= MAX_COMMAND
            && !request.command.chars().any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t')) => request,
        _ => return error("Provide a nonempty command up to 64 KiB without control characters, and optionally cwd, destination, requires and outputs."),
    };
    let requires = match destinations::capabilities(request.requires.as_deref().unwrap_or_default()) {
        Ok(requires) => requires,
        Err((_, reason)) => return error(reason),
    };
    let requests = match results::requests(request.outputs.as_deref().unwrap_or_default()) {
        Ok(requests) => requests,
        Err(reason) => return error(reason),
    };
    let (chat, repository, root) = match caller(state, chat_id.as_deref()).await {
        Ok(caller) => caller,
        Err(reason) => return error(reason),
    };
    let (edition, shell) = {
        let config = state.config.borrow();
        (config.edition, shell(config.shell.as_deref()))
    };
    if let Some(reason) = unenforced(chat.agent, chat.settings.chosen.mode.as_deref(), edition) { return error(reason); }
    let compute = &state.compute;
    let (placement, requested) = match request.destination.as_deref() {
        None | Some("auto") => (Placement::Auto, "auto"),
        Some(LOCAL) => (Placement::Local, LOCAL),
        Some(id) => match target(state, &repository, id) {
            Ok(remote) => (Placement::Computer(remote), id),
            Err(reason) => return error(reason),
        },
    };
    let want = Want { placement, requires, shell };
    if compute.candidates(&repository, &want, None).is_empty() { return error(compute.unmatched(&repository, &want)); }
    let directory = match &request.cwd {
        Some(cwd) => relative(cwd),
        None => chat.cwd.strip_prefix(&root).ok().map(Path::to_path_buf),
    };
    let Some(directory) = directory else { return error("Give cwd relative to the worktree root, without `..`.") };
    let changes = state.chats.subscribe();
    let lifecycle = state.chats.lifecycle();
    let (mut submitted, mut cancelled) = compute.submit(&chat.id, &repository, &request.command, want);
    let job_id = submitted.id.clone();
    let stopped = async {
        tokio::select! {
            () = disconnected => "The call ended before the job finished.".to_owned(),
            reason = ended(state, &chat.id, chat.status == Status::Done, changes, lifecycle) => reason,
            reason = async {
                let reason = cancelled.wait_for(Option::is_some).await.ok().and_then(|reason| reason.clone());
                match reason { Some(reason) => reason, None => std::future::pending().await }
            } => reason,
        }
    };
    tokio::pin!(stopped);
    let mut scratch = Scratch(compute.scratch.join(&job_id));
    let (minimum, setting, limit_gib, age_days) = {
        let config = state.config.borrow();
        (config.storage.min_free_gib, config.shell.clone(), config.storage.compute_cache_max_gib, config.storage.cache_max_age_days)
    };
    let halted = Arc::new(AtomicBool::new(false));
    let mut capturing = tokio::task::spawn_blocking({
        let (source, folder, halted) = (root.clone(), scratch.0.clone(), Arc::clone(&halted));
        move || capture(&source, &folder, minimum, &halted)
    });
    let captured = tokio::select! {
        captured = &mut capturing => captured.unwrap_or_else(|cause| Err(io::Error::other(cause))),
        reason = &mut stopped => {
            halted.store(true, Ordering::Relaxed);
            drop(capturing.await);
            let mut outcome = Outcome::cancelled(&job_id, requested, reason);
            outcome.leftover(discard(scratch).await);
            submitted.finish(&outcome);
            return outcome.reply();
        }
    };
    let copy = match captured {
        Ok(copy) => copy,
        Err(cause) => return finished(submitted, scratch, None, Outcome::failed(&job_id, requested, cause)).await,
    };
    compute.captured(&job_id);
    let mut moved = None;
    let reply = loop {
        let (reservation, remote, slot) = tokio::select! {
            dispatched = compute.dispatched(&job_id) => dispatched,
            reason = &mut stopped => break finished(submitted, scratch, None, Outcome::cancelled(&job_id, requested, reason)).await,
        };
        let destination = remote.as_ref().map_or(LOCAL, |remote| &remote.id).to_owned();
        if let Err(reason) = allowed(state, &chat.id, &repository, remote.as_ref()).await {
            break finished(submitted, scratch, Some(reservation), Outcome::failed(&job_id, &destination, reason)).await;
        }
        let inside = fs::canonicalize(copy.join(&directory)).ok().zip(fs::canonicalize(&copy).ok()).is_some_and(|(cwd, base)| cwd.is_dir() && cwd.starts_with(base));
        if !inside {
            let outcome = Outcome::failed(&job_id, &destination, format!("{} is not a directory in the submitted files.", directory.display()));
            break finished(submitted, scratch, Some(reservation), outcome).await;
        }
        let reuse = Reuse { key: compute.cache_key(&repository, remote.as_ref()), slot, limit_gib, age_days };
        let job = Prepared { submitted, scratch, reservation, copy: copy.clone(), directory: directory.clone(), requests: requests.clone(), minimum, results: compute.results.join(&chat.id), reuse };
        let Some(remote) = remote else { break local(compute, job, &request.command, setting.as_deref(), stopped.as_mut()).await };
        let movable = compute.may_move(&job_id, &remote);
        match elsewhere(state, &chat.id, &repository, remote.clone(), job, &request.command, movable, stopped.as_mut()).await {
            Ok(reply) => break reply,
            Err(Unstarted { submitted: returned, scratch: kept, reason }) => {
                let note = format!("Moved from {}: {reason}", remote.name);
                (submitted, scratch, moved) = (returned, kept, Some(note.clone()));
                compute.requeue(&job_id, remote, note);
            }
        }
    };
    with_move(reply, moved)
}

/// Adds why an automatic job moved to its result.
fn with_move(mut reply: Value, moved: Option<String>) -> Value {
    let Some(moved) = moved else { return reply };
    if !reply["structuredContent"].is_object() { return reply; }
    reply["structuredContent"]["moved"] = json!(moved);
    reply["content"][0]["text"] = json!(reply["structuredContent"].to_string());
    reply
}

/// A job a computer couldn't take, with proof its command never started there.
struct Unstarted {
    submitted: Submitted,
    scratch: Scratch,
    reason: String,
}

/// Runs a dispatched job on this Host.
async fn local(compute: &Arc<Compute>, job: Prepared, command: &str, setting: Option<&[String]>, mut stopped: Pin<&mut impl Future<Output = String>>) -> Value {
    let Prepared { submitted, scratch, reservation, copy, directory, requests, minimum, results, reuse } = job;
    let job_id = submitted.id.clone();
    let temporary = scratch.0.join("tmp");
    if let Err(cause) = fs::create_dir_all(&temporary) { return finished(submitted, scratch, Some(reservation), Outcome::failed(&job_id, LOCAL, cause)).await; }
    let temporary = crate::ipc::short_temp_dir(&temporary).unwrap_or(temporary).to_string_lossy().into_owned();
    let mut command = match crate::terminals::shell_command(setting, command, true) {
        Ok(command) => command,
        Err(cause) => return finished(submitted, scratch, Some(reservation), Outcome::failed(&job_id, LOCAL, cause)).await,
    };
    command.current_dir(copy.join(&directory));
    for name in crate::storage::ENVIRONMENT.into_iter().chain(["STAMPEDE_HOOK_URL", "STAMPEDE_TERMINAL_ID", "STAMPEDE_DATA_DIR"]) { command.env_remove(name); }
    command.envs(["TMPDIR", "TMP", "TEMP"].map(|name| (name, temporary.as_str())));
    let leased = tokio::task::spawn_blocking({
        let (root, name, copy) = (compute.caches.clone(), format!("{}-{}", reuse.key, reuse.slot), copy.clone());
        move || {
            let cache = crate::storage::BuildCache::lease(&root, &name, reuse.limit_gib.saturating_mul(1 << 30), Duration::from_secs(reuse.age_days.saturating_mul(86400)), minimum)?;
            refresh(&copy)?;
            Ok::<_, io::Error>((name, cache))
        }
    }).await.unwrap_or_else(|cause| Err(io::Error::other(cause)));
    let mut problems = Vec::new();
    let cache = match leased {
        Ok((name, cache)) => {
            command.env("CARGO_TARGET_DIR", cache.target());
            compute.update(&job_id, |entry| entry.cache = Some(name));
            Some(cache)
        }
        Err(cause) => {
            problems.push(format!("This job built without its reusable build cache: {cause}."));
            None
        }
    };
    let folder = match results::create(&results, &job_id, &compute.live(&submitted.chat), minimum) {
        Ok(folder) => folder,
        Err(cause) => return finished(submitted, scratch, Some(reservation), Outcome::failed(&job_id, LOCAL, format!("Could not prepare this job's results folder: {cause}"))).await,
    };
    let mut log = match results::Log::create(&folder) {
        Ok(log) => log,
        Err(cause) => {
            let _ = fs::remove_dir_all(&folder);
            return finished(submitted, scratch, Some(reservation), Outcome::failed(&job_id, LOCAL, format!("Could not create this job's log: {cause}"))).await;
        }
    };
    if let Some(reason) = futures_util::FutureExt::now_or_never(stopped.as_mut()) {
        drop(log);
        let _ = fs::remove_dir_all(&folder);
        return finished(submitted, scratch, Some(reservation), Outcome::cancelled(&job_id, LOCAL, reason)).await;
    }
    let (progress, mut received) = mpsc::unbounded_channel();
    let (stop, group) = match shell::start(command, 0, progress) {
        Ok(started) => started,
        Err(cause) => {
            let _ = fs::remove_dir_all(&folder);
            return finished(submitted, scratch, Some(reservation), Outcome::failed(&job_id, LOCAL, format!("Could not start the shell: {cause}"))).await;
        }
    };
    let recorded = group.and_then(|leader| Some((leader, processes::started(leader)?)));
    compute.update(&job_id, |entry| {
        (entry.job.phase, entry.job.started_at, entry.group) = (Phase::Running, Some(now()), recorded);
    });
    let mut tail = Tail::default();
    let mut stop = Some(stop);
    let mut cancelled = None;
    let code = loop {
        tokio::select! {
            progress = received.recv() => match progress {
                Some(shell::Progress::Output { text, .. }) => { tail.push(&text); log.push(&text); }
                Some(shell::Progress::Exit { code, .. }) => break code,
                None => break None,
            },
            reason = &mut stopped, if stop.is_some() => {
                compute.update(&job_id, |entry| entry.job.reason = Some("Stopping".to_owned()));
                cancelled = Some(reason);
                stop = None;
            }
        }
    };
    drop(stop);
    let confirmed = match group {
        Some(group) => processes::end_remaining(group, GRACE).await,
        None => true,
    };
    let (output_tail, truncated) = tail.finish();
    let mut outcome = Outcome { output_tail, truncated, ..Outcome::new(&job_id, LOCAL, JobState::Completed) };
    match (confirmed, &cancelled, code) {
        (false, ..) => (outcome.state, outcome.error) = (JobState::Uncertain, Some(UNCONFIRMED.to_owned())),
        (true, Some(reason), _) => (outcome.state, outcome.error) = (JobState::Cancelled, Some(reason.clone())),
        (true, None, Some(code)) => outcome.exit_code = Some(code),
        (true, None, None) => (outcome.state, outcome.error) = (JobState::Error, Some("The command ended without an exit code, likely by a signal.".to_owned())),
    }
    match log.finish() {
        Ok(path) => outcome.log = Some(path),
        Err(reason) => problems.push(reason),
    }
    if cancelled.is_none() && !requests.is_empty() {
        compute.update(&job_id, |entry| entry.job.phase = Phase::Collecting);
        let returned = tokio::task::spawn_blocking(move || results::collect(&copy, &folder, &requests, results::Limits::default(), minimum)).await;
        match returned {
            Ok(returned) => outcome.outputs = returned,
            Err(cause) => problems.push(format!("Collecting outputs failed: {cause}")),
        }
        let failed = outcome.outputs.iter().filter(|returned| returned.failed()).count();
        if failed > 0 { problems.push(format!("Could not return {failed} of the requested outputs; see each output's error.")); }
    }
    let cache = match cache {
        Some(cache) if confirmed => {
            match tokio::task::spawn_blocking(move || cache.release()).await.unwrap_or_else(|cause| Err(io::Error::other(cause))) {
                Ok(()) => {}
                Err(cause) => problems.push(format!("Stampede couldn't clear temporary files from this job's build cache: {cause}.")),
            }
            None
        }
        cache => cache,
    };
    if !problems.is_empty() { outcome.error = Some(outcome.error.take().into_iter().chain(problems).collect::<Vec<_>>().join(" ")); }
    if let (false, Some(group)) = (confirmed, group) {
        let entry = compute.board.lock().unwrap().live.iter().find(|live| live.entry.job.id == job_id).map(|live| live.entry.clone());
        if let Some(mut entry) = entry {
            (entry.job.phase, entry.job.reason) = (Phase::Uncertain, Some(UNCONFIRMED.to_owned()));
            reservation.unconfirmed(entry, async move {
                while !processes::end_remaining(group, GRACE).await { tokio::time::sleep(RECHECK).await; }
                drop(cache);
                discard(scratch).await;
                Some("Its processes have stopped. Stampede didn't rerun it.".to_owned())
            });
            submitted.finish(&outcome);
            return outcome.reply();
        }
    }
    finished(submitted, scratch, Some(reservation), outcome).await
}

/// Runs a dispatched job on a computer over SSH, holding its slot until the command is known to have ended and its folder there is gone.
/// When `movable`, a job the computer couldn't take comes back unstarted, with its slot and files there released.
async fn elsewhere(state: &AppState, chat_id: &str, repository: &Path, remote: Remote, job: Prepared, command: &str, movable: bool, mut stopped: Pin<&mut impl Future<Output = String>>) -> Result<Value, Unstarted> {
    let Prepared { submitted, scratch, reservation, copy, directory, requests, minimum, results, reuse } = job;
    let compute = &state.compute;
    let (job_id, alias, name) = (submitted.id.clone(), remote.alias.clone(), remote.name.clone());
    let failed = |fault, message: String| Outcome { fault: Some(fault), ..Outcome::failed(&job_id, &remote.id, message) };
    let archive = scratch.0.join("upload.tar");
    let packed = tokio::task::spawn_blocking({
        let (archive, command, directory) = (archive.clone(), command.to_owned(), directory.clone());
        move || remote::archive(&copy, &archive, &command, &directory, minimum)
    }).await.unwrap_or_else(|cause| Err(io::Error::other(cause)));
    let manifest = match packed {
        Ok(manifest) => manifest,
        Err(cause) => return Ok(finished(submitted, scratch, Some(reservation), failed(Fault::Setup, format!("Could not pack the submitted files: {cause}"))).await),
    };
    if let Err(reason) = allowed(state, chat_id, repository, Some(&remote)).await {
        return Ok(finished(submitted, scratch, Some(reservation), Outcome::failed(&job_id, &remote.id, reason)).await);
    }
    let folder = match results::create(&results, &job_id, &compute.live(&submitted.chat), minimum) {
        Ok(folder) => folder,
        Err(cause) => return Ok(finished(submitted, scratch, Some(reservation), Outcome::failed(&job_id, &remote.id, format!("Could not prepare this job's results folder: {cause}"))).await),
    };
    let mut log = match results::Log::create(&folder) {
        Ok(log) => log,
        Err(cause) => {
            let _ = fs::remove_dir_all(&folder);
            return Ok(finished(submitted, scratch, Some(reservation), Outcome::failed(&job_id, &remote.id, format!("Could not create this job's log: {cause}"))).await);
        }
    };
    let abandon = async |mut outcome: Outcome, reached: bool| {
        if reached {
            let cleaned = remote::finish(&alias, &name, &job_id, &[], None, results::Limits::default(), minimum).await;
            outcome.error = Some(outcome.error.take().into_iter().chain(cleaned.problems).collect::<Vec<_>>().join(" "));
        }
        let _ = fs::remove_dir_all(&folder);
        outcome
    };
    let uploaded = tokio::select! {
        uploaded = remote::upload(&alias, &name, &job_id, &archive, &manifest, &reuse, minimum) => uploaded,
        reason = &mut stopped => {
            let outcome = abandon(Outcome::cancelled(&job_id, &remote.id, reason), true).await;
            return Ok(finished(submitted, scratch, Some(reservation), outcome).await);
        }
    };
    let cold = match uploaded {
        Ok(cold) => cold,
        Err(problem) => {
            let outcome = abandon(failed(problem.fault, problem.message), problem.reached).await;
            if movable { return Err(unstarted(submitted, scratch, reservation, &outcome)); }
            return Ok(finished(submitted, scratch, Some(reservation), outcome).await);
        }
    };
    if let Err(reason) = allowed(state, chat_id, repository, Some(&remote)).await {
        let outcome = abandon(Outcome::failed(&job_id, &remote.id, reason), true).await;
        return Ok(finished(submitted, scratch, Some(reservation), outcome).await);
    }
    compute.update(&job_id, |entry| (entry.launched, entry.job.phase, entry.job.started_at) = (true, Phase::Running, Some(now())));
    let mut tail = Tail::default();
    let cancelling = async {
        let reason = stopped.as_mut().await;
        compute.update(&job_id, |entry| entry.job.reason = Some("Stopping".to_owned()));
        reason
    };
    tokio::pin!(cancelling);
    let run = remote::run(&alias, &name, &job_id, |text| { tail.push(text); log.push(text); }, cancelling).await;
    let (output_tail, truncated) = tail.finish();
    let mut outcome = Outcome { output_tail, truncated, ..Outcome::new(&job_id, &remote.id, JobState::Completed) };
    let mut problems: Vec<String> = cold.into_iter().collect();
    let mut collect = false;
    let mut unresolved = None;
    let mut never = false;
    let held = format!("It may still be running there, so Stampede holds one of {name}'s slots and keeps checking; it won't rerun it. Don't run it again until the Tray shows it stopped.");
    match (run.ran, run.cancelled) {
        (_, Some((reason, found))) if found.confirmed() => (outcome.state, outcome.error) = (JobState::Cancelled, Some(format!("{reason} {}", found.explain(&name)))),
        (_, Some((reason, found))) => unresolved = Some(format!("{reason} {} {held}", found.explain(&name))),
        (Ran::Exited(code), None) => (outcome.exit_code, collect) = (Some(code), true),
        (Ran::Refused, None) => {
            (outcome.state, outcome.fault, never) = (JobState::Error, Some(Fault::Setup), true);
            outcome.error = Some(format!("{name} refused to start the job, so the command never ran. It's safe to try again."));
        }
        (Ran::Unreached(message), None) => {
            (outcome.state, outcome.fault, never) = (JobState::Error, Some(Fault::Connection), true);
            outcome.error = Some(format!("{message} The command never started, so it's safe to try again."));
        }
        (Ran::Lost(detail), None) => {
            let lost = format!("Stampede lost the connection to {name} ({})", detail.trim_end_matches('.'));
            match remote::stop(&alias, &job_id).await {
                Stopped::Unstarted => {
                    (outcome.state, outcome.fault, never) = (JobState::Error, Some(Fault::Connection), true);
                    outcome.error = Some(format!("{lost} before the command started. It never ran, so it's safe to try again."));
                }
                Stopped::Exited(code) => {
                    (outcome.exit_code, collect) = (Some(code), true);
                    problems.push(format!("{lost} while the command ran, then reconnected and found it had exited {code}. The log misses output after the drop."));
                }
                Stopped::Stopped => {
                    (outcome.state, outcome.fault) = (JobState::Error, Some(Fault::Lost));
                    outcome.error = Some(format!("{lost} while the command ran, then reconnected and stopped it. It didn't finish, and Stampede didn't rerun it. Run it again only if repeating it is safe."));
                }
                found => unresolved = Some(format!("{lost} after the command started. {} {held}", found.explain(&name))),
            }
        }
    }
    if never && movable {
        drop(log);
        let cleaned = remote::finish(&alias, &name, &job_id, &[], None, results::Limits::default(), minimum).await;
        let _ = fs::remove_dir_all(&folder);
        outcome.error = Some(outcome.error.take().into_iter().chain(cleaned.problems).collect::<Vec<_>>().join(" "));
        return Err(unstarted(submitted, scratch, reservation, &outcome));
    }
    match log.finish() {
        Ok(path) => outcome.log = Some(path),
        Err(reason) => problems.push(reason),
    }
    if let Some(reason) = unresolved {
        (outcome.state, outcome.fault) = (JobState::Uncertain, Some(Fault::Lost));
        outcome.error = Some([reason].into_iter().chain(problems).collect::<Vec<_>>().join(" "));
        let entry = compute.board.lock().unwrap().live.iter().find(|live| live.entry.job.id == job_id).map(|live| live.entry.clone());
        if let Some(mut entry) = entry {
            (entry.job.phase, entry.job.reason) = (Phase::Uncertain, outcome.error.clone());
            reservation.unconfirmed(entry, reconcile(Arc::clone(compute), remote, job_id.clone()));
        }
        outcome.leftover(discard(scratch).await);
        submitted.finish(&outcome);
        return Ok(outcome.reply());
    }
    if collect && !requests.is_empty() { compute.update(&job_id, |entry| entry.job.phase = Phase::Collecting); }
    let finished_there = remote::finish(&alias, &name, &job_id, &requests, collect.then_some((folder.as_path(), scratch.0.as_path())), results::Limits::default(), minimum).await;
    outcome.outputs = finished_there.outputs;
    problems.extend(finished_there.problems);
    outcome.fault = outcome.fault.or(finished_there.fault);
    if !problems.is_empty() { outcome.error = Some(outcome.error.take().into_iter().chain(problems).collect::<Vec<_>>().join(" ")); }
    Ok(finished(submitted, scratch, Some(reservation), outcome).await)
}

/// Releases a job's slot on a computer that proved it never started the command, keeping its captured files to try elsewhere.
fn unstarted(submitted: Submitted, scratch: Scratch, reservation: Reservation, outcome: &Outcome) -> Unstarted {
    drop(reservation);
    let _ = fs::remove_file(scratch.0.join("upload.tar"));
    let error = outcome.error.as_deref().unwrap_or_default();
    let reason = error.split_inclusive(". ").next().unwrap_or(error).trim_end().to_owned();
    Unstarted { submitted, scratch, reason }
}

/// Removes the job's files, then frees its slot, then reports its outcome.
async fn finished(submitted: Submitted, scratch: Scratch, reservation: Option<Reservation>, mut outcome: Outcome) -> Value {
    outcome.leftover(discard(scratch).await);
    drop(reservation);
    submitted.finish(&outcome);
    outcome.reply()
}

#[derive(Default)]
struct Tail {
    text: String,
    truncated: bool,
}

impl Tail {
    fn push(&mut self, text: &str) {
        self.text.push_str(text);
        if self.text.len() > 2 * TAIL { self.cut(); }
    }

    fn cut(&mut self) {
        if self.text.len() <= TAIL { return; }
        let at = self.text.ceil_char_boundary(self.text.len() - TAIL);
        self.text.drain(..at);
        self.truncated = true;
    }

    fn finish(mut self) -> (String, bool) {
        self.cut();
        (self.text, self.truncated)
    }
}

/// What a listed path held when Stampede looked: absent, or its kind, size, mode and modification time.
#[derive(Clone, PartialEq)]
struct Seen(Option<(fs::FileType, u64, u32, Option<SystemTime>)>);

fn seen(path: &Path) -> io::Result<Seen> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Seen(Some((metadata.file_type(), metadata.len(), mode(&metadata), metadata.modified().ok())))),
        Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => Ok(Seen(None)),
        Err(error) => Err(error),
    }
}

#[cfg(unix)]
fn mode(metadata: &fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode()
}

#[cfg(not(unix))]
fn mode(_: &fs::Metadata) -> u32 { 0 }

fn unsupported(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message)
}

/// Every path a job receives: the index's entries, which may since be deleted, then untracked files Git doesn't ignore.
fn listing(root: &Path) -> io::Result<BTreeMap<String, bool>> {
    let git = |args: &[&str]| -> io::Result<Vec<u8>> {
        let output = crate::git::command().arg("--no-optional-locks").arg("-C").arg(root).args(args).stdin(std::process::Stdio::null()).output()?;
        if !output.status.success() { return Err(io::Error::other(format!("git {} failed: {}", args.join(" "), String::from_utf8_lossy(&output.stderr).trim()))); }
        Ok(output.stdout)
    };
    let mut paths = BTreeMap::new();
    for record in git(&["ls-files", "-z", "-t", "--stage"])?.split(|byte| *byte == 0).filter(|record| !record.is_empty()) {
        let record = std::str::from_utf8(record).map_err(|_| unsupported("A tracked path isn't valid UTF-8.".to_owned()))?;
        let (entry, path) = record.split_once('\t').ok_or_else(|| io::Error::other("Unexpected git ls-files output."))?;
        if entry.starts_with("S ") { return Err(unsupported(format!("{path} is outside the sparse checkout, so Compute can't copy it."))); }
        if entry.split(' ').nth(1) == Some("160000") { return Err(unsupported(format!("{path} is a submodule, which Compute can't copy yet."))); }
        paths.insert(path.to_owned(), true);
    }
    for path in git(&["ls-files", "-z", "--others", "--exclude-standard"])?.split(|byte| *byte == 0).filter(|path| !path.is_empty()) {
        let path = std::str::from_utf8(path).map_err(|_| unsupported("An untracked path isn't valid UTF-8.".to_owned()))?;
        if path.ends_with('/') { return Err(unsupported(format!("{path} is a separate repository inside this worktree, which Compute can't copy."))); }
        paths.entry(path.to_owned()).or_insert(false);
    }
    Ok(paths)
}

/// Copies the worktree's submitted files into `folder`, failing rather than returning a copy that may be incomplete.
fn capture(root: &Path, folder: &Path, min_free_gib: u64, halted: &AtomicBool) -> io::Result<PathBuf> {
    let copy = folder.join("source");
    for attempt in 1..=ATTEMPTS {
        if copy.exists() { fs::remove_dir_all(&copy)?; }
        fs::create_dir_all(&copy)?;
        match capture_once(root, &copy, min_free_gib, halted) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted && attempt < ATTEMPTS => continue,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                return Err(io::Error::other("Files kept changing while Stampede copied them. Try again once edits settle."));
            }
            result => return result.map(|()| copy),
        }
    }
    unreachable!()
}

fn changing() -> io::Error {
    io::Error::from(io::ErrorKind::Interrupted)
}

fn capture_once(root: &Path, copy: &Path, min_free_gib: u64, halted: &AtomicBool) -> io::Result<()> {
    let listed = listing(root)?;
    let mut observed = Vec::with_capacity(listed.len());
    let mut total = 0u64;
    let mut verified = HashSet::from([PathBuf::new()]);
    for (path, &tracked) in &listed {
        let relative = crate::paths::from_wire(path);
        if !relative.components().all(|component| matches!(component, Component::Normal(_))) {
            return Err(unsupported(format!("{path} leaves the worktree.")));
        }
        // A directory replaced by a link would lead a copy outside the worktree.
        for parent in relative.ancestors().skip(1).filter(|parent| !verified.contains(*parent)).collect::<Vec<_>>().into_iter().rev() {
            match fs::symlink_metadata(root.join(parent)) {
                Ok(metadata) if metadata.is_dir() => { verified.insert(parent.to_owned()); }
                Ok(metadata) if metadata.is_symlink() => return Err(unsupported(format!("{} is a link to a directory, which Compute can't follow.", parent.display()))),
                Ok(_) => break,
                Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => break,
                Err(error) => return Err(error),
            }
        }
        let state = seen(&root.join(&relative))?;
        match &state.0 {
            None if tracked => {}
            None => return Err(changing()),
            Some((kind, size, ..)) if kind.is_file() => total = total.saturating_add(*size),
            Some((kind, ..)) if kind.is_symlink() => {}
            // A tracked file replaced by a directory is deleted; the untracked listing supplies what it holds.
            Some((kind, ..)) if kind.is_dir() && tracked => {}
            Some(_) => return Err(unsupported(format!("{path} is neither a file nor a link, which Compute can't copy."))),
        }
        observed.push((relative, state));
    }
    if total > MAX_CAPTURE {
        return Err(io::Error::new(io::ErrorKind::FileTooLarge, format!("This worktree's files total {} MiB, over Compute's {} MiB limit.", total >> 20, MAX_CAPTURE >> 20)));
    }
    crate::storage::ensure_space(copy, total, min_free_gib)?;
    for (relative, state) in &observed {
        if halted.load(Ordering::Relaxed) { return Err(io::Error::other("The job was cancelled.")); }
        let Some((kind, ..)) = state.0.as_ref().filter(|(kind, ..)| !kind.is_dir()) else { continue };
        let (from, to) = (root.join(relative), copy.join(relative));
        if let Some(parent) = to.parent() { fs::create_dir_all(parent)?; }
        if kind.is_symlink() {
            link(relative, &from, &to)?;
        } else {
            fs::copy(&from, &to)?;
            executable(&from, &to)?;
        }
        if seen(&from)? != *state { return Err(changing()); }
    }
    // Links that each stay inside can still chain outside, such as `alias -> .` with `out -> alias/..`.
    let base = fs::canonicalize(copy)?;
    for (relative, state) in &observed {
        if state.0.as_ref().is_some_and(|(kind, ..)| kind.is_symlink()) && fs::canonicalize(copy.join(relative)).is_ok_and(|real| !real.starts_with(&base)) {
            return Err(unsupported(format!("{} links outside the worktree.", relative.display())));
        }
    }
    if listing(root)? != listed { return Err(changing()); }
    for (relative, state) in &observed {
        if seen(&root.join(relative))? != *state { return Err(changing()); }
    }
    Ok(())
}

#[cfg(unix)]
fn executable(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = if fs::metadata(from)?.permissions().mode() & 0o111 != 0 { 0o755 } else { 0o644 };
    fs::set_permissions(to, fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn executable(_: &Path, _: &Path) -> io::Result<()> { Ok(()) }

/// Dates every submitted file now, so outputs a build cache kept from a job captured later can't look newer than this job's files.
fn refresh(folder: &Path) -> io::Result<()> {
    let now = SystemTime::now();
    let mut pending = vec![folder.to_owned()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                pending.push(entry.path());
            } else if kind.is_file() {
                fs::OpenOptions::new().write(true).open(entry.path())?.set_modified(now)?;
            }
        }
    }
    Ok(())
}

/// Recreates a link whose target stays inside the worktree.
fn link(relative: &Path, from: &Path, to: &Path) -> io::Result<()> {
    let target = fs::read_link(from)?;
    let escapes = || unsupported(format!("{} links outside the worktree.", relative.display()));
    let mut depth = relative.components().count() - 1;
    for component in target.components() {
        match component {
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            Component::ParentDir if depth > 0 => depth -= 1,
            _ => return Err(escapes()),
        }
    }
    #[cfg(unix)]
    { std::os::unix::fs::symlink(&target, to) }
    #[cfg(not(unix))]
    { let _ = to; Err(unsupported(format!("{} is a link, which Compute can't copy on Windows yet.", relative.display()))) }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    repository: PathBuf,
    name: String,
    enabled: bool,
    computers: Vec<String>,
}

/// Each repository with an open Project or a grant, whether its Chats may run commands on this Host, and the computers they may use.
pub async fn list(State(state): State<AppState>) -> Json<Vec<Listed>> {
    let grants = state.compute.grants.lock().unwrap().clone();
    let listed_for = |repository: PathBuf| {
        let grant = grants.iter().find(|grant| grant.repository == repository);
        Listed {
            name: name(&repository),
            enabled: grant.is_some_and(|grant| grant.local),
            computers: grant.map(|grant| grant.computers.iter().map(|granted| granted.id.clone()).collect()).unwrap_or_default(),
            repository,
        }
    };
    let mut listed: Vec<Listed> = Vec::new();
    for project in state.projects.list().iter() {
        let Some(repository) = crate::git::common_dir(Path::new(&project.path)).await else { continue };
        if listed.iter().any(|listed| listed.repository == repository) { continue; }
        listed.push(listed_for(repository));
    }
    for grant in &grants {
        if listed.iter().any(|listed| listed.repository == grant.repository) { continue; }
        listed.push(listed_for(grant.repository.clone()));
    }
    listed.sort_by(|a, b| (&a.name, &a.repository).cmp(&(&b.name, &b.repository)));
    Json(listed)
}

/// The folder a person knows a repository by: its main checkout, or the bare repository itself.
fn name(repository: &Path) -> String {
    let folder = if repository.file_name().is_some_and(|name| name == ".git") { repository.parent().unwrap_or(repository) } else { repository };
    folder.display().to_string()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    repository: PathBuf,
    /// A computer's id, or this Host when absent.
    destination: Option<String>,
    /// The computer's SSH alias as the user saw it when allowing it.
    alias: Option<String>,
    enabled: bool,
}

/// Allows or stops a repository using this Host or one computer, recording the computer's current SSH target so a new one needs new consent.
pub async fn change(State(state): State<AppState>, Json(change): Json<Change>) -> Result<StatusCode, Failure> {
    if change.enabled {
        let mut open = false;
        for project in state.projects.list().iter() {
            open |= crate::git::common_dir(Path::new(&project.path)).await.as_ref() == Some(&change.repository);
        }
        if !open { return Err((StatusCode::NOT_FOUND, "Open the repository as a Project to turn on Compute.".to_owned())); }
    }
    state.compute.set(change.repository, change.destination.map(|id| (id, change.alias)), change.enabled)?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_modes_that_judge_or_free_the_agents_own_commands_run_compute() {
        for (agent, mode, edition, allowed) in [
            (Agent::ClaudeCode, Some("auto"), Edition::Work, true),
            (Agent::ClaudeCode, Some("bypassPermissions"), Edition::Work, true),
            (Agent::ClaudeCode, None, Edition::Stampede, true),
            (Agent::ClaudeCode, Some("acceptEdits"), Edition::Stampede, true),
            (Agent::ClaudeCode, Some("default"), Edition::Work, false),
            (Agent::ClaudeCode, Some("plan"), Edition::Stampede, false),
            (Agent::ClaudeCode, Some("dontAsk"), Edition::Stampede, false),
            (Agent::Codex, Some("approve-for-me"), Edition::Stampede, false),
            (Agent::Codex, Some("full-access"), Edition::Work, true),
            (Agent::Copilot, Some("default"), Edition::Stampede, false),
            (Agent::Opencode, Some("full-access"), Edition::Stampede, true),
        ] {
            assert_eq!(unenforced(agent, mode, edition).is_none(), allowed, "{agent:?} {mode:?} {edition:?}");
        }
    }
}
