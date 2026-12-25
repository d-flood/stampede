//! A job on an SSH destination: a verified upload, a start/exit protocol, then collection and cleanup.
//!
//! Each job owns `$XDG_CACHE_HOME/stampede-compute/<job>` there (`~/.cache` by default), private to that account. `ready` marks an
//! upload that matched what Stampede sent. Creating `claim` is the only step that allows a start, so whoever creates it first decides:
//! the job's run, or a stop that guarantees it never runs. Before the command starts, `claim/pid` records the wrapper and its process
//! group, the evidence a later stop needs to end only this job's processes; `claim/exit` holds the command's exit status.
//!
//! Reusable build output lives apart, in `stampede-compute-cache/<key>-<platform>-<slot>` there. A job leases one by creating its
//! `lease` folder, naming itself in `lease/job`, and records the cache in its own `cache` file; a lease whose job folder is gone
//! or whose command ended is stale. Each preparation first evicts idle caches, least recently leased first, beyond the byte and age limits.

use std::{
    collections::VecDeque,
    fs, io,
    path::{Component, Path, PathBuf},
    pin::Pin,
    process::Stdio,
    time::Duration,
};

use serde::Serialize;
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, Command},
    sync::{mpsc, oneshot},
    time::{Instant, sleep_until, timeout},
};

use super::{Reuse, results::{self, Limits, Returned, Verdict}};
use crate::destinations::{self, Probed, Problem};

const PREFIX: &str = "stampede-compute";
const FOLDER: &str = "$XDG_CACHE_HOME/stampede-compute (~/.cache/stampede-compute by default)";
const CACHES: &str = "$XDG_CACHE_HOME/stampede-compute-cache (~/.cache/stampede-compute-cache by default)";
const REPLY: u64 = 64 * 1024;
const STOP_TIMEOUT: Duration = Duration::from_secs(90);
/// How long a finished command's connection may linger, such as for a background process still holding its output.
const LINGER: Duration = Duration::from_secs(5);
const DIAGNOSTICS: usize = 8;

/// Checks the tools jobs need, unpacks the upload into a fresh private folder dated now and verifies it against the counts Stampede
/// sent, then leases the slot's build cache unless space is low.
const PREPARE: &str = concat!(r#"job=$1
root="${XDG_CACHE_HOME:-$HOME/.cache}/stampede-compute"
caches="${XDG_CACHE_HOME:-$HOME/.cache}/stampede-compute-cache"
dir="$root/$job"
say() { printf "stampede-compute %s %s\n" "$job" "$*"; }
held() { [ -d "$1/lease" ] && { owner=$(cat "$1/lease/job" 2>/dev/null); [ -z "$owner" ] || { [ -d "$root/$owner" ] && [ ! -f "$root/$owner/claim/exit" ]; }; }; }
take() {
  if ! mkdir "$1/lease" 2>/dev/null; then held "$1" && return 1; rm -rf "$1/lease"; mkdir "$1/lease" 2>/dev/null || return 1; fi
  printf "%s\n" "$job" >"$1/lease/job"
}
prune() {
  total=0
  for name in $(cd "$caches" 2>/dev/null && ls -t); do
    cache="$caches/$name"
    size=$(du -sk "$cache" 2>/dev/null | { read -r kib rest; echo "${kib:-0}"; })
    if held "$cache" || { [ $((total + size)) -le "$1" ] && [ -z "$(find "$cache" -prune -mtime +"$2")" ]; } || ! take "$cache"; then total=$((total + size))
    else rm -rf "$cache"; fi
  done
}
missing=
for tool in "#, destinations::tools!(), r#"; do
  command -v "$tool" >/dev/null 2>&1 || missing="$missing $tool"
done
if [ -n "$missing" ]; then say missing$missing; exit 0; fi
umask 077
if ! { mkdir -p "$root" && chmod 700 "$root" && mkdir "$dir" && mkdir "$dir/tmp"; } 2>/dev/null; then say scratch; exit 0; fi
if ! (cd "$dir" && tar -xmf -) 2>/dev/null; then rm -rf "$dir"; say extract; exit 0; fi
files=$(( $(find "$dir/source" -type f | wc -l) ))
links=$(( $(find "$dir/source" -type l | wc -l) ))
runnable=$(( $(find "$dir/source" -type f -perm -u+x | wc -l) ))
bytes=$(( $(find "$dir/source" -type f -exec cat {} + | wc -c) ))
if [ "$files $links $runnable $bytes" != "$2 $3 $4 $5" ] || [ ! -f "$dir/command" ] || [ ! -f "$dir/cwd" ]; then
  rm -rf "$dir"; say mismatch "$files $links $runnable $bytes"; exit 0
fi
cold=
candidate="$caches/$6-$(uname -sm | tr -c "A-Za-z0-9\n" "-")-$7"
if ! { mkdir -p "$caches" && chmod 700 "$caches"; } 2>/dev/null; then cold=unavailable
else
  free=$(df -Pk "$caches" 2>/dev/null | { read -r header; read -r device blocks used free rest; echo "$free"; })
  case $free in ""|*[!0-9]*) free=${10};; esac
  if [ "$free" -lt "${10}" ]; then prune 0 "$9"; cold=space
  else
    prune "$8" "$9"
    if ! mkdir -p "$candidate" 2>/dev/null; then cold=unavailable
    elif ! take "$candidate"; then cold=busy
    elif ! rm -rf "$candidate/target/tmp" 2>/dev/null || [ -e "$candidate/target/tmp" ] || ! printf "%s\n" "$candidate" >"$dir/cache"; then
      rm -rf "$candidate/lease" "$dir/cache"; cold=unavailable
    fi
  fi
fi
if : >"$dir/ready"; then say ready; [ -n "$cold" ] && say cold "$cold"
else rm -rf "$dir"; [ -z "$cold" ] && rm -rf "$candidate/lease"; say scratch; fi
"#);

/// Claims the job, records its evidence, then runs the command with its output on stdout and this protocol on stderr.
const RUN: &str = r#"job=$1
dir="${XDG_CACHE_HOME:-$HOME/.cache}/stampede-compute/$job"
exec 3>&2 2>&1
say() { printf "stampede-compute %s %s\n" "$job" "$*" >&3; }
if [ ! -f "$dir/ready" ] || ! cd "$dir/source/$(cat "$dir/cwd")" 2>/dev/null || ! mkdir "$dir/claim" 2>/dev/null; then say refused; exit 0; fi
group=$(ps -o pgid= -p $$ | tr -d " ")
if ! { printf "%s %s\n" "$$" "$group" >"$dir/claim/pid.tmp" && mv "$dir/claim/pid.tmp" "$dir/claim/pid"; } 2>/dev/null; then rm -rf "$dir/claim"; say refused; exit 0; fi
trap ":" HUP INT PIPE TERM
if [ -f "$dir/cache" ]; then CARGO_TARGET_DIR="$(cat "$dir/cache")/target"; export CARGO_TARGET_DIR; else unset CARGO_TARGET_DIR; fi
say started
TMPDIR="$dir/tmp" TMP="$dir/tmp" TEMP="$dir/tmp" sh -c "$(cat "$dir/command")" 3>&- </dev/null
code=$?
printf "%s\n" "$code" >"$dir/claim/exit.tmp" && mv "$dir/claim/exit.tmp" "$dir/claim/exit"
say exit "$code"
"#;

/// Makes sure the job's command isn't running: claims an unstarted job so it never starts, or ends the process group it recorded.
const STOP: &str = r#"job=$1
dir="${XDG_CACHE_HOME:-$HOME/.cache}/stampede-compute/$job"
say() { printf "stampede-compute %s %s\n" "$job" "$*"; }
ended() { [ -f "$dir/claim/exit" ]; }
exited() { ended && say exited "$(cat "$dir/claim/exit")"; }
if [ ! -d "$dir" ]; then say gone; exit 0; fi
if mkdir "$dir/claim" 2>/dev/null; then say unstarted; exit 0; fi
i=0
while [ ! -f "$dir/claim/pid" ] && ! ended && [ "$i" -lt 10 ]; do sleep 1; i=$((i + 1)); done
exited && exit 0
if [ ! -f "$dir/claim/pid" ]; then say unknown; exit 0; fi
read -r wrapper group <"$dir/claim/pid"
mine=$(ps -o pgid= -p $$ | tr -d " ")
case "$wrapper$group" in ""|*[!0-9]*) say unknown; exit 0;; esac
if [ "$group" -le 1 ] || [ "$group" = "$mine" ] || [ "$(ps -o pgid= -p "$wrapper" 2>/dev/null | tr -d " ")" != "$group" ]; then
  sleep 1; exited && exit 0
  say unknown; exit 0
fi
kill -s TERM -- "-$group" 2>/dev/null
i=0
while ! ended && [ "$i" -lt 10 ]; do sleep 1; i=$((i + 1)); done
if ! ended; then kill -s KILL -- "-$group" 2>/dev/null; sleep 1; fi
if ended || ! kill -s 0 -- "-$group" 2>/dev/null; then say stopped; else say unknown; fi
"#;

/// Reports each requested path, sends the acceptable ones as one archive on stdout, then removes the job's folder and releases its
/// build cache, without its temporary files, unless it still runs.
const FINISH: &str = r#"job=$1
dir="${XDG_CACHE_HOME:-$HOME/.cache}/stampede-compute/$job"
say() { printf "stampede-compute %s %s\n" "$job" "$*" >&2; }
if [ ! -d "$dir" ]; then say gone; exit 0; fi
if ! mkdir "$dir/claim" 2>/dev/null && [ ! -f "$dir/claim/exit" ] && [ -f "$dir/claim/pid" ]; then
  read -r wrapper group <"$dir/claim/pid"
  if kill -s 0 "$wrapper" 2>/dev/null; then say running; exit 0; fi
fi
max_bytes=$2
max_entries=$3
bytes=0
entries=0
set --
if base=$(cd -P "$dir/source" 2>/dev/null && pwd -P); then
  while IFS= read -r path; do
    parent=$(dirname "./$path")
    parent=${parent#./}
    if [ ! -e "$base/$path" ] && [ ! -L "$base/$path" ]; then say absent
    elif [ "$parent" != . ] && [ "$(cd -P "$base/$parent" 2>/dev/null && pwd -P)" != "$base/$parent" ]; then say link
    elif [ -L "$base/$path" ] || [ -n "$(find "$base/$path" -type l | head -n 1)" ]; then say link
    elif [ -n "$(find "$base/$path" ! -type f ! -type d | head -n 1)" ]; then say special
    else
      size=$(( $(find "$base/$path" -type f -exec cat {} + | wc -c) ))
      count=$(( $(find "$base/$path" | wc -l) ))
      if [ $((bytes + size)) -gt "$max_bytes" ] || [ $((entries + count)) -gt "$max_entries" ]; then say over
      else bytes=$((bytes + size)); entries=$((entries + count)); set -- "$@" "./$path"; say ok; fi
    fi
  done
fi
say end
if [ "$#" -gt 0 ]; then (cd "$base" && tar -cf - "$@") 2>/dev/null || say incomplete; fi
cache=$(cat "$dir/cache" 2>/dev/null)
chmod -R u+rwx "$dir" 2>/dev/null
if rm -rf "$dir" 2>/dev/null && [ ! -e "$dir" ]; then say cleaned; else say uncleaned; fi
if [ -n "$cache" ] && [ "$(cat "$cache/lease/job" 2>/dev/null)" = "$job" ]; then
  if rm -rf "$cache/target/tmp" 2>/dev/null && [ ! -e "$cache/target/tmp" ]; then rm -rf "$cache/lease"; else say residue; fi
fi
"#;

/// Why a remote job didn't produce a result, so its caller knows whether trying again is safe.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Fault {
    /// Stampede never reached the destination's shell; the command never started.
    Connection,
    /// The destination can't take the job, such as a missing tool; the command never started.
    Setup,
    /// The connection ended after the command may have started.
    Lost,
    /// The command finished, but some requested outputs didn't come back.
    Collection,
    /// The command finished, but its folder on the destination remains.
    Cleanup,
}

/// What the uploaded copy must hold, which the destination recounts before the job may start.
pub struct Manifest {
    files: u64,
    links: u64,
    runnable: u64,
    bytes: u64,
}

pub struct Failed {
    pub fault: Fault,
    pub message: String,
    /// Whether the destination may hold some of the job's files.
    pub reached: bool,
}

/// The fixed `ssh` command for one step; only the job id and numbers follow the script, so no submitted text is ever parsed by a remote shell.
fn ssh(alias: &str, step: &str, script: &str, args: &[String]) -> Command {
    debug_assert!(!script.contains('\''));
    let mut command = destinations::ssh(alias);
    command.arg(format!("sh -c '{script}' {PREFIX}-{step} {}", args.join(" ")));
    command
}

/// The protocol lines a step's reply holds for `job`, without their prefix.
fn protocol<'a>(text: &'a str, job: &str) -> Vec<&'a str> {
    let prefix = format!("{PREFIX} {job} ");
    text.lines().filter_map(|line| line.strip_prefix(&prefix)).collect()
}

/// Explains a failure to reach the destination's shell at all, which proves the command never started.
fn unreached(alias: &str, name: &str, err: &str, code: Option<i32>) -> Option<String> {
    match destinations::unreached(alias, err, code) {
        Probed::Failed { problem: Problem::UnknownHost | Problem::HostKey | Problem::SignIn | Problem::Unreachable, message } => {
            Some(format!("Stampede couldn't connect to {name}. {message}"))
        }
        _ => None,
    }
}

fn detail(err: &str) -> String {
    let line = err.lines().map(str::trim).rfind(|line| !line.is_empty() && !line.starts_with(PREFIX)).unwrap_or("ssh exited without a message.");
    if line.ends_with(['.', '!', '?']) { line.to_owned() } else { format!("{line}.") }
}

fn spawn(command: &mut Command) -> Result<Child, String> {
    command.spawn().map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => "OpenSSH isn't installed on this Host. Install its ssh client.".to_owned(),
        _ => format!("Stampede couldn't start ssh: {error}"),
    })
}

/// Packs the captured copy, the command and its directory for upload, counting what the destination must find.
pub fn archive(copy: &Path, target: &Path, command: &str, cwd: &Path, min_free_gib: u64) -> io::Result<Manifest> {
    let mut entries = Vec::new();
    let mut pending = vec![PathBuf::new()];
    let mut manifest = Manifest { files: 0, links: 0, runnable: 0, bytes: 0 };
    while let Some(relative) = pending.pop() {
        for entry in fs::read_dir(copy.join(&relative))? {
            let entry = entry?;
            let path = relative.join(entry.file_name());
            if entry.file_name().as_encoded_bytes().contains(&b'\n') {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{path:?} has a line break in its name, which Compute can't send to another computer.")));
            }
            let metadata = entry.path().symlink_metadata()?;
            if metadata.is_dir() {
                pending.push(path.clone());
            } else if metadata.is_symlink() {
                manifest.links += 1;
            } else {
                manifest.files += 1;
                manifest.bytes += metadata.len();
                manifest.runnable += u64::from(runnable(&metadata));
            }
            entries.push(path);
        }
    }
    entries.sort();
    crate::storage::ensure_space(target.parent().unwrap_or(target), manifest.bytes.saturating_add(1024 * (entries.len() as u64 + 8)), min_free_gib)?;
    let mut builder = tar::Builder::new(io::BufWriter::new(fs::File::create(target)?));
    builder.mode(tar::HeaderMode::Deterministic);
    builder.follow_symlinks(false);
    builder.append_dir("source", copy)?;
    for relative in &entries {
        builder.append_path_with_name(copy.join(relative), Path::new("source").join(relative))?;
    }
    let cwd = cwd.components().filter_map(|component| match component {
        Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
        _ => None,
    }).collect::<Vec<_>>().join("/");
    for (name, text) in [("command", command), ("cwd", cwd.as_str())] {
        let mut header = tar::Header::new_gnu();
        header.set_size(text.len() as u64);
        header.set_mode(0o600);
        header.set_mtime(0);
        builder.append_data(&mut header, name, text.as_bytes())?;
    }
    builder.into_inner()?.into_inner().map_err(io::IntoInnerError::into_error)?.sync_all()?;
    Ok(manifest)
}

#[cfg(unix)]
fn runnable(metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn runnable(_: &fs::Metadata) -> bool { false }

async fn bounded(stream: Option<impl AsyncRead + Unpin>) -> String {
    let mut bytes = Vec::new();
    if let Some(stream) = stream { let _ = stream.take(REPLY).read_to_end(&mut bytes).await; }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Sends the job's files to a fresh private folder on the destination and confirms they arrived whole, then leases its slot's build
/// cache there. Returns why the job builds without one, if it does.
pub async fn upload(alias: &str, name: &str, job: &str, archive: &Path, manifest: &Manifest, reuse: &Reuse, min_free_gib: u64) -> Result<Option<String>, Failed> {
    let counts = [manifest.files, manifest.links, manifest.runnable, manifest.bytes].map(|count| count.to_string());
    let mut args = vec![job.to_owned()];
    args.extend(counts);
    args.extend([reuse.key.clone(), reuse.slot.to_string(), reuse.limit_gib.saturating_mul(1 << 20).to_string(), reuse.age_days.to_string(), min_free_gib.saturating_mul(1 << 20).to_string()]);
    let mut command = ssh(alias, "prepare", PREPARE, &args);
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let never = |fault, message| Failed { fault, message, reached: false };
    let mut child = spawn(&mut command).map_err(|message| never(Fault::Connection, message))?;
    let mut file = tokio::fs::File::open(archive).await.map_err(|error| never(Fault::Setup, format!("Stampede couldn't read the files it packed: {error}")))?;
    let mut stdin = child.stdin.take().unwrap();
    let send = async move {
        let _ = tokio::io::copy(&mut file, &mut stdin).await;
        let _ = stdin.shutdown().await;
    };
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let ((), out, err, status) = tokio::join!(send, bounded(stdout), bounded(stderr), child.wait());
    let code = status.ok().and_then(|status| status.code());
    let reply = protocol(&out, job);
    let setup = |message: String| Err(Failed { fault: Fault::Setup, message: format!("{message} The command never started."), reached: true });
    match reply.first().map(|line| line.split_once(' ').unwrap_or((line, ""))) {
        Some(("ready", _)) => Ok(reply.get(1).and_then(|line| line.strip_prefix("cold ")).map(|why| match why {
            "space" => format!("{name} has less free space than the {min_free_gib} GiB Stampede keeps free, so this job built without its reusable build cache."),
            "busy" => format!("Another job still held this slot's build cache on {name}, so this job built without it."),
            _ => format!("Stampede couldn't prepare a build cache in {CACHES} on {name}, so this job built without one."),
        })),
        Some(("missing", tools)) => setup(format!("{name} is missing {}, which Compute needs there. Install them, then check it again in Settings › Compute.", tools.split(' ').collect::<Vec<_>>().join(", "))),
        Some(("scratch", _)) => setup(format!("Stampede can't create a private folder in {FOLDER} on {name}. Make it writable for that account.")),
        Some(("extract", _)) => setup(format!("{name} couldn't unpack the submitted files, possibly for lack of space.")),
        Some(("mismatch", _)) => setup(format!("The copy on {name} didn't match the files Stampede sent, so it removed it.")),
        _ => match unreached(alias, name, &err, code) {
            Some(message) => Err(never(Fault::Connection, format!("{message} The command never started, so it's safe to try again."))),
            None => Err(Failed { fault: Fault::Connection, message: format!("Stampede lost the connection to {name} while sending the files: {} The command never started, so it's safe to try again.", detail(&err)), reached: true }),
        },
    }
}

/// How a run's connection ended.
pub enum Ran {
    Exited(i32),
    /// The destination refused to start it, such as for a missing upload; it never ran.
    Refused,
    /// Stampede never reached the destination's shell; it never ran.
    Unreached(String),
    /// The connection ended without an exit status, after the command may have started.
    Lost(String),
}

/// What a stop found on the destination.
pub enum Stopped {
    /// The job's folder is gone, so nothing shows whether its command runs.
    Gone,
    Unstarted,
    Exited(i32),
    Stopped,
    /// The recorded processes can't be confirmed as this job's or as ended.
    Unknown,
    Unreachable(String),
}

impl Stopped {
    /// Whether the command is known not to run anymore.
    pub fn confirmed(&self) -> bool {
        matches!(self, Self::Unstarted | Self::Exited(_) | Self::Stopped)
    }

    pub fn explain(&self, name: &str) -> String {
        match self {
            Self::Gone => format!("Its folder on {name} is gone, so Stampede can't tell whether the command still runs."),
            Self::Unstarted => format!("It never started on {name}."),
            Self::Exited(code) => format!("It exited {code} on {name}."),
            Self::Stopped => format!("Stampede stopped it on {name}."),
            Self::Unknown => format!("Stampede couldn't confirm on {name} that the command stopped."),
            Self::Unreachable(detail) => format!("Stampede couldn't reach {name} to stop it: {detail}"),
        }
    }
}

enum Event {
    Output(String),
    Protocol(String),
}

async fn output(pipe: Option<impl AsyncRead + Unpin>, events: mpsc::UnboundedSender<Event>) {
    let Some(mut pipe) = pipe else { return };
    let mut buffer = vec![0; 8192];
    let mut carry = Vec::new();
    while let Ok(read) = pipe.read(&mut buffer).await && read > 0 {
        carry.extend_from_slice(&buffer[..read]);
        let valid = match std::str::from_utf8(&carry) {
            Err(invalid) if invalid.error_len().is_none() => invalid.valid_up_to(),
            _ => carry.len(),
        };
        let text = String::from_utf8_lossy(&carry[..valid]).into_owned();
        carry.drain(..valid);
        if !text.is_empty() && events.send(Event::Output(text)).is_err() { return; }
    }
    if !carry.is_empty() { let _ = events.send(Event::Output(String::from_utf8_lossy(&carry).into_owned())); }
}

async fn lines(pipe: Option<impl AsyncRead + Unpin>, events: mpsc::UnboundedSender<Event>) {
    let Some(pipe) = pipe else { return };
    let mut reader = BufReader::new(pipe.take(REPLY));
    let mut line = String::new();
    while reader.read_line(&mut line).await.is_ok_and(|read| read > 0) {
        if events.send(Event::Protocol(line.trim_end().to_owned())).is_err() { return; }
        line.clear();
    }
}

pub struct Run {
    pub ran: Ran,
    /// Why the job was cancelled and what stopping it found, if it was.
    pub cancelled: Option<(String, Stopped)>,
}

/// Runs the uploaded job, streaming its output to `push` and stopping it on the destination if `cancelled` resolves.
pub async fn run(alias: &str, name: &str, job: &str, mut push: impl FnMut(&str), mut cancelled: Pin<&mut impl Future<Output = String>>) -> Run {
    let mut command = ssh(alias, "run", RUN, &[job.to_owned()]);
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match spawn(&mut command) {
        Ok(child) => child,
        Err(message) => return Run { ran: Ran::Unreached(message), cancelled: None },
    };
    let (events, mut received) = mpsc::unbounded_channel();
    let readers = [tokio::spawn(output(child.stdout.take(), events.clone())), tokio::spawn(lines(child.stderr.take(), events))];
    let (kill, killed) = oneshot::channel::<()>();
    let mut waiting = tokio::spawn(async move {
        tokio::select! {
            status = child.wait() => status,
            _ = killed => { let _ = child.kill().await; child.wait().await }
        }
    });
    let mut kill = Some(kill);
    let prefix = format!("{PREFIX} {job} ");
    let (mut exit, mut began, mut refused) = (None, false, false);
    let mut diagnostics = VecDeque::new();
    let mut handle = |event: Event, exit: &mut Option<i32>, began: &mut bool, refused: &mut bool| match event {
        Event::Output(text) => push(&text),
        Event::Protocol(line) => match line.strip_prefix(&prefix) {
            Some("started") => *began = true,
            Some("refused") => *refused = true,
            Some(rest) if let Some(code) = rest.strip_prefix("exit ").and_then(|code| code.parse().ok()) => *exit = Some(code),
            _ => {
                if diagnostics.len() == DIAGNOSTICS { diagnostics.pop_front(); }
                diagnostics.push_back(line);
            }
        },
    };
    let mut stopping: Option<Pin<Box<dyn Future<Output = Stopped> + Send + '_>>> = None;
    let mut reason = None;
    let mut found = None;
    let mut deadline: Option<Instant> = None;
    let status = loop {
        tokio::select! {
            event = received.recv(), if !received.is_closed() => if let Some(event) = event {
                handle(event, &mut exit, &mut began, &mut refused);
                if exit.is_some() && deadline.is_none() { deadline = Some(Instant::now() + LINGER); }
            },
            status = &mut waiting => break status.ok().and_then(Result::ok),
            why = &mut cancelled, if reason.is_none() => {
                reason = Some(why);
                stopping = Some(Box::pin(stop(alias, job)));
            }
            stopped = async { stopping.as_mut().unwrap().await }, if stopping.is_some() => {
                stopping = None;
                let after = if stopped.confirmed() { LINGER } else { Duration::ZERO };
                deadline = Some(deadline.map_or(Instant::now() + after, |deadline| deadline.min(Instant::now() + after)));
                found = Some(stopped);
            }
            () = async { sleep_until(deadline.unwrap()).await }, if deadline.is_some() => {
                if let Some(kill) = kill.take() { let _ = kill.send(()); }
                deadline = None;
            }
        }
    };
    for reader in readers {
        let abort = reader.abort_handle();
        if timeout(Duration::from_secs(1), reader).await.is_err() { abort.abort(); }
    }
    while let Ok(event) = received.try_recv() { handle(event, &mut exit, &mut began, &mut refused); }
    if let Some(stopping) = stopping { found = Some(stopping.await); }
    let err = diagnostics.iter().map(String::as_str).collect::<Vec<_>>().join("\n");
    let ran = match exit {
        Some(code) => Ran::Exited(code),
        None if refused => Ran::Refused,
        None => match (!began).then(|| unreached(alias, name, &err, status.and_then(|status| status.code()))).flatten() {
            Some(message) => Ran::Unreached(message),
            None => Ran::Lost(detail(&err)),
        },
    };
    Run { ran, cancelled: reason.zip(found) }
}

/// Makes sure the job's command no longer runs on the destination, ending only the process group it recorded.
pub async fn stop(alias: &str, job: &str) -> Stopped {
    let mut command = ssh(alias, "stop", STOP, &[job.to_owned()]);
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match spawn(&mut command) {
        Ok(child) => child,
        Err(message) => return Stopped::Unreachable(message),
    };
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let Ok((out, err, _)) = timeout(STOP_TIMEOUT, async { tokio::join!(bounded(stdout), bounded(stderr), child.wait()) }).await else {
        return Stopped::Unreachable("the connection stopped responding.".to_owned());
    };
    match protocol(&out, job).first().map(|line| line.split_once(' ').unwrap_or((line, ""))) {
        Some(("gone", _)) => Stopped::Gone,
        Some(("unstarted", _)) => Stopped::Unstarted,
        Some(("exited", code)) => code.trim().parse().map_or(Stopped::Unknown, Stopped::Exited),
        Some(("stopped", _)) => Stopped::Stopped,
        Some(_) => Stopped::Unknown,
        None => Stopped::Unreachable(detail(&err)),
    }
}

pub struct Finished {
    pub outputs: Vec<Returned>,
    pub problems: Vec<String>,
    pub fault: Option<Fault>,
}

/// Collects requested outputs into the results folder of `collect`, using its scratch folder, then removes the job's folder on the destination.
pub async fn finish(alias: &str, name: &str, job: &str, requests: &[(String, PathBuf)], collect: Option<(&Path, &Path)>, limits: Limits, min_free_gib: u64) -> Finished {
    let requests = if collect.is_some() { requests } else { &[] };
    let leftover = format!("Stampede couldn't remove this job's folder {job} in {FOLDER} on {name}; delete it there.");
    let mut command = ssh(alias, "finish", FINISH, &[job.to_owned(), limits.bytes.to_string(), limits.entries.to_string()]);
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match spawn(&mut command) {
        Ok(child) => child,
        Err(message) => return unfinished(requests, &message, leftover),
    };
    let archive = collect.map(|(_, scratch)| scratch.join("outputs.tar"));
    let list: String = requests.iter().map(|(_, path)| format!("{}\n", path.to_string_lossy().replace('\\', "/"))).collect();
    let mut stdin = child.stdin.take().unwrap();
    let send = async move {
        let _ = stdin.write_all(list.as_bytes()).await;
        let _ = stdin.shutdown().await;
    };
    // Tar headers and padding take at most a kilobyte per entry.
    let most = limits.bytes.saturating_add(1024 * (limits.entries as u64 + 4));
    let save = async {
        let mut stdout = child.stdout.take().unwrap().take(most + 1);
        let copied = match &archive {
            Some(archive) => {
                let mut file = tokio::fs::File::create(archive).await?;
                let copied = tokio::io::copy(&mut stdout, &mut file).await?;
                file.sync_all().await?;
                copied
            }
            None => tokio::io::copy(&mut stdout, &mut tokio::io::sink()).await?,
        };
        if copied > most { return Err(io::Error::new(io::ErrorKind::FileTooLarge, format!("{name} returned more than the outputs limit allows."))); }
        Ok(())
    };
    let stderr = child.stderr.take();
    let ((), saved, err) = tokio::join!(send, save, bounded(stderr));
    if saved.is_err() { let _ = child.start_kill(); }
    let code = child.wait().await.ok().and_then(|status| status.code());
    let reply = protocol(&err, job);
    let mut verdicts = Vec::new();
    let answers = reply.iter().take_while(|line| **line != "end").filter(|line| matches!(**line, "ok" | "absent" | "link" | "special" | "over"));
    for (line, (requested, _)) in answers.zip(requests) {
        verdicts.push(match *line {
            "ok" => Verdict::Ok,
            "absent" => Verdict::Absent,
            "link" => Verdict::Refused(format!("{requested} is a link or holds one, which Compute doesn't follow or return.")),
            "special" => Verdict::Refused(format!("{requested} holds something that is neither a file nor a directory.")),
            "over" => Verdict::Refused(format!("{requested} is over the {} MiB and {}-entry limit for a job's outputs.", limits.bytes >> 20, limits.entries)),
            _ => unreachable!(),
        });
    }
    let ended = reply.contains(&"end");
    let mut missing = match (&saved, ended) {
        (Ok(()), true) => format!("{name} didn't report on it."),
        (Err(error), _) => format!("Couldn't copy it from {name}: {error}"),
        (Ok(()), _) if reply.contains(&"running") => format!("The command still runs on {name}, so Stampede returned nothing."),
        (Ok(()), _) if reply.contains(&"gone") => format!("This job's folder on {name} is gone, so Stampede returned nothing."),
        (Ok(()), _) => match unreached(alias, name, &err, code) {
            Some(message) => message,
            None => format!("Stampede lost the connection to {name} before copying it: {}", detail(&err)),
        },
    };
    // A tar archive cut short between entries reads as whole, so only a reply from past tar proves it is.
    let complete = code == Some(0) && reply.iter().any(|line| matches!(*line, "cleaned" | "uncleaned"));
    let partial = !complete && verdicts.iter().any(|verdict| matches!(verdict, Verdict::Ok));
    if reply.contains(&"incomplete") || saved.is_err() || partial {
        missing = format!("Copying from {name} stopped early.");
        for verdict in &mut verdicts {
            if matches!(verdict, Verdict::Ok) { *verdict = Verdict::Refused(missing.clone()); }
        }
    }
    let outputs = match collect.zip(archive.clone()).filter(|_| !requests.is_empty()) {
        Some(((folder, _), archive)) => {
            let folder = folder.to_owned();
            let requests = requests.to_vec();
            tokio::task::spawn_blocking(move || results::unpack(&archive, &folder, &requests, &verdicts, &missing, limits, min_free_gib)).await.unwrap_or_default()
        }
        None => Vec::new(),
    };
    if let Some(archive) = &archive { let _ = fs::remove_file(archive); }
    let mut problems = Vec::new();
    let mut fault = None;
    let failed = outputs.iter().filter(|returned| returned.failed()).count();
    if failed > 0 {
        problems.push(format!("Could not return {failed} of the requested outputs; see each output's error."));
        fault = Some(Fault::Collection);
    }
    if !reply.contains(&"cleaned") && !reply.contains(&"gone") {
        problems.push(leftover);
        fault = fault.or(Some(Fault::Cleanup));
    }
    if reply.contains(&"residue") { problems.push(format!("Stampede couldn't clear this job's temporary files from its build cache in {CACHES} on {name}; the next job there builds without it.")); }
    Finished { outputs, problems, fault }
}

fn unfinished(requests: &[(String, PathBuf)], message: &str, leftover: String) -> Finished {
    let outputs = requests.iter().map(|(requested, _)| Returned::error(requested, message.to_owned())).collect::<Vec<_>>();
    let mut problems = vec![message.to_owned()];
    problems.push(leftover);
    Finished { fault: Some(if outputs.is_empty() { Fault::Cleanup } else { Fault::Collection }), outputs, problems }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_fit_in_one_single_quoted_argument() {
        for script in [PREPARE, RUN, STOP, FINISH] { assert!(!script.contains('\''), "{script}"); }
    }
}
