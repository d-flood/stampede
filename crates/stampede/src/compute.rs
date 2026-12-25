//! Compute: a command a Chat deliberately submits, run on a private copy of its worktree.

use std::{
    collections::{BTreeMap, HashSet},
    fs, io,
    path::{Component, Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};

use axum::{Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc, oneshot};

use crate::{
    AppState,
    chats::{self, Chat, Lifecycle, Status, shell},
    config::{Agent, Edition},
    files::Failure,
    holder::Owner,
};

mod results;

pub const TOOL: &str = "run_compute";
const MAX_COMMAND: usize = 64 * 1024;
const TAIL: usize = 16 * 1024;
const MAX_CAPTURE: u64 = 4 * 1024 * 1024 * 1024;
const ATTEMPTS: usize = 3;
const DESTINATION: &str = "local";

pub fn tool() -> Value {
    json!({
        "name": TOOL,
        "description": crate::templates::tools::RUN_COMPUTE,
        "inputSchema": {
            "type": "object", "properties": {
                "command": { "type": "string", "minLength": 1, "maxLength": MAX_COMMAND, "description": "Non-interactive command for the destination's shell, exactly as you would type it." },
                "cwd": { "type": "string", "description": "Directory relative to the worktree root. Defaults to this Chat's working directory." },
                "destination": { "type": "string", "enum": ["auto", "local"], "default": "auto" },
                "outputs": { "type": "array", "maxItems": results::MAX_REQUESTS, "items": { "type": "string", "minLength": 1 }, "description": "Files or directories to return, such as screenshots, traces or reports, relative to the worktree root, not cwd. Collected whether or not the command succeeds." },
            }, "required": ["command"], "additionalProperties": false,
        },
        "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": false },
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    command: String,
    cwd: Option<String>,
    destination: Option<String>,
    requires: Option<Value>,
    outputs: Option<Vec<String>>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Grant {
    repository: PathBuf,
}

struct Slot {
    repository: PathBuf,
    revoked: Option<oneshot::Sender<()>>,
}

pub struct Compute {
    file: PathBuf,
    scratch: PathBuf,
    chats: PathBuf,
    grants: Mutex<Vec<Grant>>,
    slot: Mutex<Option<Slot>>,
}

/// Frees the local slot however a job ends.
struct Reservation<'a>(&'a Compute);

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        *self.0.slot.lock().unwrap() = None;
    }
}

/// Removes a job's private files however it ends.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = crate::ipc::remove_temp_alias(&self.0.join("tmp"));
        if let Err(error) = fs::remove_dir_all(&self.0) && error.kind() != io::ErrorKind::NotFound {
            eprintln!("cannot remove Compute scratch {}: {error}", self.0.display());
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum JobState {
    Completed,
    Cancelled,
    Busy,
    Error,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Outcome {
    job_id: String,
    destination: &'static str,
    state: JobState,
    #[serde(skip_serializing_if = "Option::is_none")]
    exit_code: Option<i32>,
    output_tail: String,
    truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    log: Option<String>,
    outputs: Vec<results::Returned>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

impl Outcome {
    fn new(job_id: &str, state: JobState) -> Self {
        Self { job_id: job_id.to_owned(), destination: DESTINATION, state, exit_code: None, output_tail: String::new(), truncated: false, log: None, outputs: Vec::new(), error: None }
    }

    fn failed(job_id: &str, error: impl ToString) -> Self {
        Self { error: Some(error.to_string()), ..Self::new(job_id, JobState::Error) }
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

impl Compute {
    pub fn load(data_dir: &Path) -> Self {
        let file = data_dir.join("compute.json");
        let grants = fs::read(&file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        let scratch = data_dir.join("storage").join("compute");
        // No job outlives the Host that ran it.
        if let Err(error) = fs::remove_dir_all(&scratch) && error.kind() != io::ErrorKind::NotFound {
            eprintln!("cannot remove leftover Compute scratch: {error}");
        }
        Self { file, scratch, chats: data_dir.join("storage").join("scratch"), grants: Mutex::new(grants), slot: Mutex::new(None) }
    }

    fn granted(&self, repository: &Path) -> bool {
        self.grants.lock().unwrap().iter().any(|grant| grant.repository == repository)
    }

    fn set(&self, repository: PathBuf, enabled: bool) -> io::Result<()> {
        let mut grants = self.grants.lock().unwrap();
        grants.retain(|grant| grant.repository != repository);
        if enabled { grants.push(Grant { repository: repository.clone() }); }
        let temporary = self.file.with_extension("json.tmp");
        fs::write(&temporary, serde_json::to_vec_pretty(&*grants)?)?;
        fs::rename(temporary, &self.file)?;
        drop(grants);
        if !enabled && let Some(slot) = self.slot.lock().unwrap().as_mut().filter(|slot| slot.repository == repository)
            && let Some(revoked) = slot.revoked.take()
        {
            let _ = revoked.send(());
        }
        Ok(())
    }

    fn reserve(&self, repository: &Path) -> Option<(Reservation<'_>, oneshot::Receiver<()>)> {
        let mut slot = self.slot.lock().unwrap();
        if slot.is_some() { return None; }
        let (revoked, revocation) = oneshot::channel();
        *slot = Some(Slot { repository: repository.to_owned(), revoked: Some(revoked) });
        Some((Reservation(self), revocation))
    }
}

/// The calling Chat, its repository and the worktree it works in, once each is verified.
async fn caller(state: &AppState, chat_id: Option<&str>) -> Result<(Chat, PathBuf, PathBuf), String> {
    let chat_id = chat_id.ok_or("Compute requires a calling Stampede chat.")?;
    let chat = state.chats.session_chat(chat_id).ok_or("The calling chat is no longer open.")?;
    if chat.closing { return Err("The calling chat is closing.".to_owned()); }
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

pub async fn call(state: &AppState, chat_id: Option<String>, arguments: Value, disconnected: impl Future<Output = ()>) -> Value {
    let request = match serde_json::from_value::<Request>(arguments) {
        Ok(request) if !request.command.trim().is_empty() && request.command.len() <= MAX_COMMAND
            && !request.command.chars().any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t')) => request,
        _ => return error("Provide a nonempty command up to 64 KiB without control characters, and optionally cwd, destination and outputs."),
    };
    if request.requires.is_some() { return error("Compute can't match capabilities yet. Leave out requires."); }
    let requests = match results::requests(request.outputs.as_deref().unwrap_or_default()) {
        Ok(requests) => requests,
        Err(reason) => return error(reason),
    };
    if !matches!(request.destination.as_deref(), None | Some("auto" | "local")) {
        return error("This Host is the only Compute destination. Use auto or local.");
    }
    let (chat, repository, root) = match caller(state, chat_id.as_deref()).await {
        Ok(caller) => caller,
        Err(reason) => return error(reason),
    };
    let edition = state.config.borrow().edition;
    if let Some(reason) = unenforced(chat.agent, chat.settings.chosen.mode.as_deref(), edition) { return error(reason); }
    let compute = &state.compute;
    if !compute.granted(&repository) {
        return error("Compute is off for this repository. Ask the user to turn it on in Settings › Projects.");
    }
    let directory = match &request.cwd {
        Some(cwd) => relative(cwd),
        None => chat.cwd.strip_prefix(&root).ok().map(Path::to_path_buf),
    };
    let Some(directory) = directory else { return error("Give cwd relative to the worktree root, without `..`.") };
    let job_id = format!("{:016x}", uuid::Uuid::new_v4().as_u64_pair().1);
    let Some((_reservation, revoked)) = compute.reserve(&repository) else {
        return Outcome { error: Some("This Host is already running a Compute job. Try again when it finishes.".to_owned()), ..Outcome::new(&job_id, JobState::Busy) }.reply();
    };
    let mut changes = state.chats.subscribe();
    let mut lifecycle = state.chats.lifecycle();
    let scratch = Scratch(compute.scratch.join(&job_id));
    let (minimum, setting) = {
        let config = state.config.borrow();
        (config.storage.min_free_gib, config.shell.clone())
    };
    let (source, folder) = (root.clone(), scratch.0.clone());
    let captured = tokio::task::spawn_blocking(move || capture(&source, &folder, minimum)).await.unwrap_or_else(|cause| Err(io::Error::other(cause)));
    let copy = match captured {
        Ok(copy) => copy,
        Err(cause) => return Outcome::failed(&job_id, cause).reply(),
    };
    let cwd = copy.join(&directory);
    if !cwd.is_dir() { return Outcome::failed(&job_id, format!("{} is not a directory in the submitted files.", directory.display())).reply(); }
    let temporary = scratch.0.join("tmp");
    if let Err(cause) = fs::create_dir_all(&temporary) { return Outcome::failed(&job_id, cause).reply(); }
    let temporary = crate::ipc::short_temp_dir(&temporary).unwrap_or(temporary).to_string_lossy().into_owned();
    let mut command = match crate::terminals::shell_command(setting.as_deref(), &request.command, true) {
        Ok(command) => command,
        Err(cause) => return Outcome::failed(&job_id, cause).reply(),
    };
    command.current_dir(&cwd);
    for name in crate::storage::ENVIRONMENT.into_iter().chain(["STAMPEDE_HOOK_URL", "STAMPEDE_TERMINAL_ID", "STAMPEDE_DATA_DIR"]) { command.env_remove(name); }
    command.envs(["TMPDIR", "TMP", "TEMP"].map(|name| (name, temporary.as_str())));
    let folder = match results::create(&compute.chats.join(&chat.id), &job_id, minimum) {
        Ok(folder) => folder,
        Err(cause) => return Outcome::failed(&job_id, format!("Could not prepare this job's results folder: {cause}")).reply(),
    };
    let mut log = match results::Log::create(&folder) {
        Ok(log) => log,
        Err(cause) => {
            let _ = fs::remove_dir_all(&folder);
            return Outcome::failed(&job_id, format!("Could not create this job's log: {cause}")).reply();
        }
    };
    let (progress, mut received) = mpsc::unbounded_channel();
    let stop = match shell::start(command, 0, progress) {
        Ok(stop) => stop,
        Err(cause) => {
            let _ = fs::remove_dir_all(&folder);
            return Outcome::failed(&job_id, format!("Could not start the shell: {cause}")).reply();
        }
    };
    let caller = chat.id.clone();
    let was_done = chat.status == Status::Done;
    let ended = async {
        loop {
            tokio::select! {
                changed = changes.recv() => match changed {
                    Ok(chats::Change::Status(id, Status::Done, _)) if id == caller && !was_done => break,
                    Err(broadcast::error::RecvError::Closed) => break,
                    Err(broadcast::error::RecvError::Lagged(_)) if state.chats.session_chat(&caller).is_none() => break,
                    _ => {}
                },
                ended = lifecycle.recv() => match ended {
                    Ok(Lifecycle::Ended(chat)) if chat.id == caller => break,
                    Err(broadcast::error::RecvError::Closed) => break,
                    _ => {}
                },
            }
        }
    };
    let mut tail = Tail::default();
    let mut stop = Some(stop);
    let mut cancelled = None;
    tokio::pin!(disconnected, ended, revoked);
    let code = loop {
        tokio::select! {
            progress = received.recv() => match progress {
                Some(shell::Progress::Output { text, .. }) => { tail.push(&text); log.push(&text); }
                Some(shell::Progress::Exit { code, .. }) => break code,
                None => break None,
            },
            () = &mut disconnected, if stop.is_some() => { cancelled = Some("The call ended before the command finished."); stop = None; }
            () = &mut ended, if stop.is_some() => { cancelled = Some("The Chat stopped before the command finished."); stop = None; }
            Ok(()) = &mut revoked, if stop.is_some() => { cancelled = Some("The user turned Compute off for this repository."); stop = None; }
        }
    };
    drop(stop);
    let (output_tail, truncated) = tail.finish();
    let mut outcome = Outcome { output_tail, truncated, ..Outcome::new(&job_id, JobState::Completed) };
    let mut problems = Vec::new();
    match (cancelled, code) {
        (Some(reason), _) => (outcome.state, outcome.error) = (JobState::Cancelled, Some(reason.to_owned())),
        (None, Some(code)) => outcome.exit_code = Some(code),
        (None, None) => problems.push("The command ended without an exit code, likely by a signal.".to_owned()),
    }
    match log.finish() {
        Ok(path) => outcome.log = Some(path),
        Err(reason) => problems.push(reason),
    }
    if cancelled.is_none() && !requests.is_empty() {
        let returned = tokio::task::spawn_blocking(move || results::collect(&copy, &folder, &requests, results::Limits::default(), minimum)).await;
        match returned {
            Ok(returned) => outcome.outputs = returned,
            Err(cause) => problems.push(format!("Collecting outputs failed: {cause}")),
        }
        let failed = outcome.outputs.iter().filter(|returned| returned.failed()).count();
        if failed > 0 { problems.push(format!("Could not return {failed} of the requested outputs; see each output's error.")); }
    }
    if !problems.is_empty() { outcome.error = Some(outcome.error.take().into_iter().chain(problems).collect::<Vec<_>>().join(" ")); }
    drop(tokio::task::spawn_blocking(move || drop(scratch)).await);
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
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Seen(None)),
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
fn capture(root: &Path, folder: &Path, min_free_gib: u64) -> io::Result<PathBuf> {
    let copy = folder.join("source");
    for attempt in 1..=ATTEMPTS {
        if copy.exists() { fs::remove_dir_all(&copy)?; }
        fs::create_dir_all(&copy)?;
        match capture_once(root, &copy, min_free_gib) {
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

fn capture_once(root: &Path, copy: &Path, min_free_gib: u64) -> io::Result<()> {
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
                Ok(_) => return Err(unsupported(format!("{} is a link to a directory, which Compute can't follow.", parent.display()))),
                Err(error) if error.kind() == io::ErrorKind::NotFound => break,
                Err(error) => return Err(error),
            }
        }
        let state = seen(&root.join(&relative))?;
        match &state.0 {
            None if tracked => {}
            None => return Err(changing()),
            Some((kind, size, ..)) if kind.is_file() => total = total.saturating_add(*size),
            Some((kind, ..)) if kind.is_symlink() => {}
            Some(_) => return Err(unsupported(format!("{path} is neither a file nor a link, which Compute can't copy."))),
        }
        observed.push((relative, state));
    }
    if total > MAX_CAPTURE {
        return Err(io::Error::new(io::ErrorKind::FileTooLarge, format!("This worktree's files total {} MiB, over Compute's {} MiB limit.", total >> 20, MAX_CAPTURE >> 20)));
    }
    crate::storage::ensure_space(copy, total, min_free_gib)?;
    for (relative, state) in &observed {
        let Some((kind, ..)) = &state.0 else { continue };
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
}

/// Each repository with an open Project or a grant, and whether Compute may run its Chats' commands on this Host.
pub async fn list(State(state): State<AppState>) -> Json<Vec<Listed>> {
    let mut listed: Vec<Listed> = Vec::new();
    for project in state.projects.list().iter() {
        let Some(repository) = crate::git::common_dir(Path::new(&project.path)).await else { continue };
        if listed.iter().any(|listed| listed.repository == repository) { continue; }
        listed.push(Listed { name: name(&repository), enabled: state.compute.granted(&repository), repository });
    }
    let grants = state.compute.grants.lock().unwrap().clone();
    for grant in grants {
        if listed.iter().any(|listed| listed.repository == grant.repository) { continue; }
        listed.push(Listed { name: name(&grant.repository), enabled: true, repository: grant.repository });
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
pub struct Change {
    repository: PathBuf,
    enabled: bool,
}

pub async fn change(State(state): State<AppState>, Json(change): Json<Change>) -> Result<StatusCode, Failure> {
    if change.enabled {
        let mut open = false;
        for project in state.projects.list().iter() {
            open |= crate::git::common_dir(Path::new(&project.path)).await.as_ref() == Some(&change.repository);
        }
        if !open { return Err((StatusCode::NOT_FOUND, "Open the repository as a Project to turn on Compute.".to_owned())); }
    }
    state.compute.set(change.repository, change.enabled).map_err(crate::files::failure)?;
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
