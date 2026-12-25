//! Computers the user connects over their own OpenSSH configuration for Compute, and the explicit check of one.

use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Mutex,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    Json,
    extract::{Path as Route, State},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
};

use crate::{AppState, files::Failure};

const NAME: usize = 80;
const ALIAS: usize = 255;
const CAPABILITY: usize = 32;
const CAPABILITIES: usize = 32;
/// The most jobs at a time Settings allow on one computer.
pub const MAX_CAPACITY: u32 = 64;
const CONNECT_TIMEOUT: u64 = 10;
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
const PROBE_OUTPUT: u64 = 64 * 1024;
/// Variables `ssh` keeps, so a `SendEnv` pattern can't carry an Agent's login or token to the destination.
const KEPT: &[&str] = &[
    "HOME", "USER", "LOGNAME", "PATH", "SSH_AUTH_SOCK", "LANG", "LC_ALL", "LC_CTYPE", "TMPDIR", "XDG_RUNTIME_DIR",
    "SYSTEMROOT", "SYSTEMDRIVE", "WINDIR", "USERPROFILE", "USERNAME", "HOMEDRIVE", "HOMEPATH", "APPDATA", "LOCALAPPDATA", "PROGRAMDATA", "TEMP", "TMP", "PATHEXT", "COMSPEC",
    "STAMPEDE_TEST_ROOT",
];

/// The commands every Compute job needs on a computer beyond `sh`, as a literal for `concat!`.
macro_rules! tools {
    () => { "tar find wc cat mkdir chmod rm mv ps tr sleep head dirname uname ls du df" };
}
pub(crate) use tools;

/// Reports the platform, the commands jobs and this check need beyond `sh`, and whether a private scratch folder works, then removes what it made.
const PROBE: &str = concat!(r#"printf 'stampede-probe 1\n'
printf 'os %s\n' "$(uname -s 2>/dev/null)"
printf 'arch %s\n' "$(uname -m 2>/dev/null)"
for tool in "#, tools!(), r#" mktemp; do command -v "$tool" >/dev/null 2>&1 || printf 'missing %s\n' "$tool"; done
root="${XDG_CACHE_HOME:-$HOME/.cache}/stampede-compute"
printf 'scratch %s\n' "$root"
[ -d "$root" ] || made=1
if mkdir -p "$root" 2>/dev/null && chmod 700 "$root" 2>/dev/null && probe=$(mktemp -d "$root/probe.XXXXXX" 2>/dev/null) && printf ok >"$probe/write" 2>/dev/null && [ "$(cat "$probe/write")" = ok ]; then printf 'writable\n'; fi
[ -n "${probe:-}" ] && rm -rf "$probe"
[ -n "${made:-}" ] && rmdir "$root" 2>/dev/null
printf 'end\n'
"#);

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Problem {
    NoSsh,
    UnknownHost,
    HostKey,
    SignIn,
    Unreachable,
    Timeout,
    Shell,
    Platform,
    Missing,
    Scratch,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Probed {
    #[serde(rename_all = "camelCase")]
    Ready { platform: String, arch: String, shell: String, scratch: String },
    #[serde(rename_all = "camelCase")]
    Failed { problem: Problem, message: String },
}

/// The outcome of the latest explicit check, for the alias it reached.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    alias: String,
    at: u64,
    #[serde(flatten)]
    probed: Probed,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Destination {
    pub id: String,
    pub name: String,
    pub alias: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default = "one")]
    pub capacity: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    check: Option<Check>,
}

fn one() -> u32 { 1 }

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Local {
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default = "one")]
    pub capacity: u32,
}

impl Default for Local {
    fn default() -> Self { Self { capabilities: Vec::new(), capacity: 1 } }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    #[serde(default)]
    host: Local,
    #[serde(default)]
    destinations: Vec<Destination>,
}

pub struct Destinations {
    file: PathBuf,
    stored: Mutex<Stored>,
    checking: Mutex<HashSet<String>>,
}

impl Destinations {
    pub fn load(data_dir: &Path) -> Self {
        let file = data_dir.join("compute-destinations.json");
        let stored = match fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                eprintln!("cannot read {}: {error}", file.display());
                Stored::default()
            }),
            Err(_) => Stored::default(),
        };
        Self { file, stored: Mutex::new(stored), checking: Mutex::default() }
    }

    fn change<T>(&self, modify: impl FnOnce(&mut Stored) -> Result<T, Failure>) -> Result<T, Failure> {
        let mut stored = self.stored.lock().unwrap();
        let mut changed = stored.clone();
        let value = modify(&mut changed)?;
        save(&self.file, &changed).map_err(crate::files::failure)?;
        *stored = changed;
        Ok(value)
    }

    /// Records a check's outcome unless the destination was removed or retargeted meanwhile.
    fn record(&self, id: &str, alias: &str, probed: Probed) -> Result<Destination, Failure> {
        self.change(|stored| {
            let destination = stored.destinations.iter_mut().find(|destination| destination.id == id).ok_or_else(gone)?;
            if destination.alias != alias { return Err((StatusCode::CONFLICT, "The SSH alias changed during the check. Check again.".to_owned())); }
            destination.check = Some(Check { alias: alias.to_owned(), at: now(), probed });
            Ok(destination.clone())
        })
    }
}

/// A destination whose latest check, for its current alias, found it ready.
#[derive(Clone)]
pub struct Ready {
    pub id: String,
    pub name: String,
    pub alias: String,
    pub platform: String,
    pub arch: String,
    pub shell: String,
    pub capabilities: Vec<String>,
}

/// Whether a destination declares every required label, counting its platform, such as `linux`, as one.
pub fn fits(capabilities: &[String], platform: &str, requires: &[String]) -> bool {
    requires.iter().all(|label| label == platform || capabilities.contains(label))
}

impl Destinations {
    /// The destination with `id` if jobs may go there now, or why not.
    pub fn ready(&self, id: &str) -> Result<Ready, String> {
        let stored = self.stored.lock().unwrap();
        let destination = stored.destinations.iter().find(|destination| destination.id == id).ok_or_else(|| format!("No computer has the id {id}."))?;
        readiness(destination)
    }

    /// Every destination jobs may go to now, in the order the user added them.
    pub fn all_ready(&self) -> Vec<Ready> {
        self.stored.lock().unwrap().destinations.iter().filter_map(|destination| readiness(destination).ok()).collect()
    }

    pub fn host(&self) -> Local {
        self.stored.lock().unwrap().host.clone()
    }

    /// How many jobs may run at once on this Host, or on the computer `id` while it keeps `alias`.
    pub fn capacity(&self, on: Option<(&str, &str)>) -> usize {
        let stored = self.stored.lock().unwrap();
        let capacity = match on {
            None => stored.host.capacity,
            Some((id, alias)) => stored.destinations.iter().find(|destination| destination.id == id && destination.alias == alias).map_or(0, |destination| destination.capacity),
        };
        capacity as usize
    }

    /// Each destination's id, alias and name.
    pub fn targets(&self) -> Vec<(String, String, String)> {
        self.stored.lock().unwrap().destinations.iter().map(|destination| (destination.id.clone(), destination.alias.clone(), destination.name.clone())).collect()
    }
}

fn readiness(destination: &Destination) -> Result<Ready, String> {
    let name = &destination.name;
    match &destination.check {
        Some(Check { alias, probed: Probed::Ready { platform, arch, shell, .. }, .. }) if *alias == destination.alias => Ok(Ready {
            id: destination.id.clone(), name: name.clone(), alias: alias.clone(), platform: platform.clone(), arch: arch.clone(),
            shell: shell.clone(), capabilities: destination.capabilities.clone(),
        }),
        Some(Check { alias, probed: Probed::Failed { message, .. }, .. }) if *alias == destination.alias => {
            Err(format!("{name} failed its last check: {message} Ask the user to fix it and check it again in Settings › Compute."))
        }
        _ => Err(format!("{name} hasn't been checked since its SSH alias was set. Ask the user to check it in Settings › Compute.")),
    }
}

/// Frees a destination for another check however this one ends.
struct Checking<'a>(&'a Destinations, String);

impl Drop for Checking<'_> {
    fn drop(&mut self) {
        self.0.checking.lock().unwrap().remove(&self.1);
    }
}

fn save(file: &Path, stored: &Stored) -> io::Result<()> {
    let temporary = file.with_extension("json.tmp");
    fs::write(&temporary, serde_json::to_vec_pretty(stored)?)?;
    fs::rename(temporary, file)
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_millis() as u64)
}

fn invalid(message: impl Into<String>) -> Failure {
    (StatusCode::BAD_REQUEST, message.into())
}

fn gone() -> Failure {
    (StatusCode::NOT_FOUND, "That computer was removed.".to_owned())
}

fn name(raw: &str) -> Result<String, Failure> {
    let name = raw.trim();
    if name.is_empty() { return Err(invalid("Enter a name.")); }
    if name.chars().count() > NAME || name.chars().any(char::is_control) { return Err(invalid(format!("Use a name of at most {NAME} characters on one line."))); }
    Ok(name.to_owned())
}

/// Accepts only a host alias or `user@host`, so the value can never be read as an `ssh` option or shell syntax.
fn alias(raw: &str) -> Result<String, Failure> {
    let alias = raw.trim();
    let allowed = |c: char| c.is_ascii_alphanumeric() || "._-@:[]".contains(c);
    if alias.is_empty() || alias.len() > ALIAS || alias.starts_with('-') || !alias.chars().all(allowed) {
        return Err(invalid("Enter a Host alias from your SSH config, such as gpu-box or me@build.lan, without spaces or options."));
    }
    Ok(alias.to_owned())
}

fn capacity(capacity: u32) -> Result<u32, Failure> {
    if !(1..=MAX_CAPACITY).contains(&capacity) { return Err(invalid(format!("Allow from 1 to {MAX_CAPACITY} jobs at a time."))); }
    Ok(capacity)
}

/// Lowercases and deduplicates labels such as `CUDA` or `gpu-24gb`.
pub fn capabilities(raw: &[String]) -> Result<Vec<String>, Failure> {
    let mut labels: Vec<String> = Vec::new();
    for label in raw.iter().map(|label| label.trim().to_lowercase()).filter(|label| !label.is_empty()) {
        let valid = label.len() <= CAPABILITY
            && label.starts_with(|c: char| c.is_ascii_alphanumeric())
            && label.chars().all(|c| c.is_ascii_alphanumeric() || ".-_+".contains(c));
        if !valid { return Err(invalid(format!("“{label}” isn't a capability. Use short labels such as cuda or gpu-24gb: letters, digits, dots, dashes and plus signs."))); }
        if !labels.contains(&label) { labels.push(label); }
    }
    if labels.len() > CAPABILITIES { return Err(invalid(format!("Use at most {CAPABILITIES} capabilities."))); }
    Ok(labels)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    host: Local,
    destinations: Vec<Shown>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Shown {
    #[serde(flatten)]
    destination: Destination,
    checking: bool,
}

fn shown(destinations: &Destinations, destination: Destination) -> Shown {
    let checking = destinations.checking.lock().unwrap().contains(&destination.id);
    Shown { destination, checking }
}

pub async fn list(State(state): State<AppState>) -> Json<Listed> {
    let stored = state.destinations.stored.lock().unwrap().clone();
    Json(Listed { host: stored.host, destinations: stored.destinations.into_iter().map(|destination| shown(&state.destinations, destination)).collect() })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fields {
    name: String,
    alias: String,
    #[serde(default)]
    capabilities: Vec<String>,
    capacity: Option<u32>,
}

impl Fields {
    fn validated(self, stored: &Stored, id: Option<&str>) -> Result<(String, String, Vec<String>, Option<u32>), Failure> {
        let name = name(&self.name)?;
        if stored.destinations.iter().any(|other| Some(other.id.as_str()) != id && other.name.to_lowercase() == name.to_lowercase()) {
            return Err((StatusCode::CONFLICT, format!("Another computer is already named “{name}”.")));
        }
        Ok((name, alias(&self.alias)?, capabilities(&self.capabilities)?, self.capacity.map(capacity).transpose()?))
    }
}

pub async fn create(State(state): State<AppState>, Json(fields): Json<Fields>) -> Result<(StatusCode, Json<Shown>), Failure> {
    let destination = state.destinations.change(|stored| {
        let (name, alias, capabilities, capacity) = fields.validated(stored, None)?;
        let destination = Destination { id: uuid::Uuid::new_v4().simple().to_string(), name, alias, capabilities, capacity: capacity.unwrap_or(1), check: None };
        stored.destinations.push(destination.clone());
        Ok(destination)
    })?;
    state.compute.reschedule();
    Ok((StatusCode::CREATED, Json(shown(&state.destinations, destination))))
}

/// Saves a destination's fields; a new alias is a new target, so it clears the check and every repository's grant to it.
pub async fn update(State(state): State<AppState>, Route(id): Route<String>, Json(fields): Json<Fields>) -> Result<Json<Shown>, Failure> {
    let (destination, retargeted) = state.destinations.change(|stored| {
        let (name, alias, capabilities, capacity) = fields.validated(stored, Some(&id))?;
        let destination = stored.destinations.iter_mut().find(|destination| destination.id == id).ok_or_else(gone)?;
        let retargeted = destination.alias != alias;
        if retargeted { destination.check = None; }
        *destination = Destination { name, alias, capabilities, capacity: capacity.unwrap_or(destination.capacity), ..destination.clone() };
        Ok((destination.clone(), retargeted))
    })?;
    if retargeted { state.compute.forget(&id, &format!("The user changed {}'s SSH alias.", destination.name)).map_err(crate::files::failure)?; }
    state.compute.reschedule();
    Ok(Json(shown(&state.destinations, destination)))
}

pub async fn remove(State(state): State<AppState>, Route(id): Route<String>) -> Result<StatusCode, Failure> {
    let name = state.destinations.change(|stored| {
        let at = stored.destinations.iter().position(|destination| destination.id == id).ok_or_else(gone)?;
        Ok(stored.destinations.remove(at).name)
    })?;
    state.compute.forget(&id, &format!("The user removed {name} from Compute.")).map_err(crate::files::failure)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostFields {
    capabilities: Vec<String>,
    capacity: Option<u32>,
}

pub async fn host(State(state): State<AppState>, Json(fields): Json<HostFields>) -> Result<Json<Local>, Failure> {
    let capabilities = capabilities(&fields.capabilities)?;
    let limit = fields.capacity.map(capacity).transpose()?;
    let host = state.destinations.change(|stored| {
        stored.host.capabilities = capabilities;
        if let Some(limit) = limit { stored.host.capacity = limit; }
        Ok(stored.host.clone())
    })?;
    state.compute.reschedule();
    Ok(Json(host))
}

/// Checks one destination now, at the user's request; nothing else ever connects to it from Settings.
pub async fn check(State(state): State<AppState>, Route(id): Route<String>) -> Result<Json<Shown>, Failure> {
    let destinations = &state.destinations;
    let alias = destinations.stored.lock().unwrap().destinations.iter().find(|destination| destination.id == id).map(|destination| destination.alias.clone()).ok_or_else(gone)?;
    if !destinations.checking.lock().unwrap().insert(id.clone()) { return Err((StatusCode::CONFLICT, "Stampede is already checking this computer.".to_owned())); }
    let checking = Checking(destinations, id.clone());
    let probed = probe(&alias).await;
    drop(checking);
    let destination = destinations.record(&id, &alias, probed)?;
    state.compute.reschedule();
    Ok(Json(shown(destinations, destination)))
}

/// `ssh` to `alias` without prompts, forwarding, a shared connection or a terminal, ready for the remote command.
pub fn ssh(alias: &str) -> Command {
    let mut command = Command::new("ssh");
    command
        .args(["-T", "-a", "-x", "-o", "BatchMode=yes", "-o", &format!("ConnectTimeout={CONNECT_TIMEOUT}"), "-o", "ClearAllForwardings=yes", "-o", "PermitLocalCommand=no", "-o", "ControlMaster=no", "-o", "ControlPath=none"])
        .args(["-o", "ServerAliveInterval=15", "-o", "ServerAliveCountMax=4", "--", alias])
        .env_clear()
        .envs(std::env::vars_os().filter(|(key, _)| KEPT.iter().any(|kept| key.eq_ignore_ascii_case(kept))))
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    command
}

/// Runs a fixed script through `ssh` and reads whether jobs could run there.
pub async fn probe(alias: &str) -> Probed {
    let mut command = ssh(alias);
    command.args(["sh", "-s"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return failed(Problem::NoSsh, "OpenSSH isn't installed on this Host. Install its ssh client, then check again."),
        Err(error) => return failed(Problem::Failed, format!("Stampede couldn't start ssh: {error}")),
    };
    let (mut stdin, stdout, stderr) = (child.stdin.take().unwrap(), child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let ran = tokio::time::timeout(PROBE_TIMEOUT, async {
        let send = async {
            let _ = stdin.write_all(PROBE.as_bytes()).await;
            drop(stdin);
        };
        let ((), out, err, status) = tokio::join!(send, bounded(stdout), bounded(stderr), child.wait());
        (out, err, status)
    })
    .await;
    match ran {
        Err(_) => failed(Problem::Timeout, format!("{alias} didn't finish the check within {} seconds. Make sure it's on and reachable, then check again.", PROBE_TIMEOUT.as_secs())),
        Ok((_, _, Err(error))) => failed(Problem::Failed, format!("Stampede lost track of ssh: {error}")),
        Ok((out, err, Ok(status))) => judge(alias, &out, &err, status.code()),
    }
}

async fn bounded(stream: impl tokio::io::AsyncRead + Unpin) -> String {
    let mut bytes = Vec::new();
    let _ = stream.take(PROBE_OUTPUT).read_to_end(&mut bytes).await;
    String::from_utf8_lossy(&bytes).into_owned()
}

fn failed(problem: Problem, message: impl Into<String>) -> Probed {
    Probed::Failed { problem, message: message.into() }
}

/// Reads the probe's report, or explains why `ssh` or the remote shell never ran it.
fn judge(alias: &str, out: &str, err: &str, code: Option<i32>) -> Probed {
    let mut lines = out.lines().skip_while(|line| *line != "stampede-probe 1");
    if lines.next().is_none() { return unreached(alias, err, code); }
    let (mut os, mut arch, mut scratch, mut missing, mut writable, mut ended) = ("", "", "", Vec::new(), false, false);
    for line in lines {
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        match key {
            "os" => os = value,
            "arch" => arch = value,
            "scratch" => scratch = value,
            "missing" => missing.push(value),
            "writable" => writable = true,
            "end" => ended = true,
            _ => {}
        }
    }
    let platform = match os {
        "Linux" => "linux",
        "Darwin" => "macos",
        "" => return failed(Problem::Platform, format!("{alias} has no uname command, so Stampede can't tell what it runs. Compute supports Linux and macOS computers.")),
        other => return failed(Problem::Platform, format!("{alias} runs {other}. Compute supports Linux and macOS computers.")),
    };
    if !missing.is_empty() { return failed(Problem::Missing, format!("{alias} is missing {}. Install them there, then check again.", missing.join(", "))); }
    if !writable { return failed(Problem::Scratch, format!("Stampede can't create a private folder in {scratch} on {alias}. Make it writable for that account, then check again.")); }
    if !ended { return failed(Problem::Failed, format!("The check on {alias} stopped early. Check again.")); }
    Probed::Ready { platform: platform.to_owned(), arch: arch.to_owned(), shell: "sh".to_owned(), scratch: scratch.to_owned() }
}

pub(crate) fn unreached(alias: &str, err: &str, code: Option<i32>) -> Probed {
    let lower = err.to_lowercase();
    let detail = err.lines().map(str::trim).rfind(|line| !line.is_empty()).unwrap_or("ssh exited without a message.");
    if code != Some(255) {
        return failed(Problem::Shell, format!("{alias} signed in, but its shell couldn't run POSIX sh: {detail} Compute supports Linux and macOS computers."));
    }
    if lower.contains("could not resolve hostname") {
        return failed(Problem::UnknownHost, format!("OpenSSH can't find a computer called {alias}. Add a Host entry to ~/.ssh/config or fix the alias."));
    }
    if lower.contains("remote host identification has changed") {
        return failed(Problem::HostKey, format!("{alias}'s host key has changed since you last connected. Confirm why, update ~/.ssh/known_hosts, then check again."));
    }
    if lower.contains("host key verification failed") {
        return failed(Problem::HostKey, format!("OpenSSH doesn't know {alias}'s host key yet. Run ssh {alias} in a Terminal to verify and accept it, then check again."));
    }
    if lower.contains("permission denied") || lower.contains("too many authentication failures") {
        return failed(Problem::SignIn, format!("{alias} refused to sign in without a prompt. Set up key sign-in, such as a key in your SSH agent or an IdentityFile in ~/.ssh/config, then check again."));
    }
    if ["timed out", "connection refused", "no route to host", "network is unreachable"].iter().any(|text| lower.contains(text)) {
        return failed(Problem::Unreachable, format!("Stampede couldn't reach {alias}: {detail}"));
    }
    failed(Problem::Failed, format!("ssh couldn't connect to {alias}: {detail}"))
}
