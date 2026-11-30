use std::{
    collections::{HashMap, HashSet},
    env,
    ffi::OsString,
    fmt::Display,
    fs,
    io::{self, Write},
    os::unix::{ffi::OsStrExt, fs::PermissionsExt, net::UnixStream},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use nix::{
    fcntl::{Flock, FlockArg},
    sys::{
        signal::{Signal, kill},
        wait::{WaitStatus, waitpid},
    },
    unistd::{ForkResult, Pid, fork, setsid},
};
use serde_json::Value;
use tokio::{
    process::Command,
    time::{Instant, sleep, timeout},
};

use crate::{
    chats,
    holder,
    install::{self, Installed},
    protocol,
    release::{self, Progress, State},
};

const ARCH: &str = std::env::consts::ARCH;
const OS: &str = std::env::consts::OS;
const READY: Duration = Duration::from_secs(30);
const SERVICE_TIMEOUT: Duration = Duration::from_secs(45);
const ENDING: Duration = Duration::from_secs(5);

#[derive(clap::Args)]
pub struct UpdateArgs {
    /// Update only if the newest Release is this version
    #[arg(long, value_name = "VERSION")]
    pub to: Option<String>,
    /// Accept that the Update ends running Terminals and Chats
    #[arg(long)]
    pub yes: bool,
    #[arg(long, hide = true)]
    pub unit_name: Option<String>,
}

/// Updates the installed service to the newest Release from a session of its own, so that neither the restart nor
/// ending the Terminal it was typed in ends the Update. Returns the exit code.
pub fn update(args: UpdateArgs) -> i32 {
    // SAFETY: no other threads exist yet.
    match unsafe { fork() } {
        Err(error) => {
            complain(error);
            1
        }
        Ok(ForkResult::Parent { child }) => match waitpid(child, None) {
            Ok(WaitStatus::Exited(_, code)) => code,
            _ => 1,
        },
        Ok(ForkResult::Child) => {
            let _ = setsid();
            let runtime = tokio::runtime::Runtime::new().map_err(|error| error.to_string());
            match runtime.and_then(|runtime| runtime.block_on(run(args))) {
                Ok(()) => 0,
                Err(error) => {
                    complain(error);
                    1
                }
            }
        }
    }
}

async fn run(args: UpdateArgs) -> Result<(), String> {
    if !release::released() {
        return Err("source build: use ./rebuild".to_owned());
    }
    if crate::data_dir().join("port").exists() {
        return Err("this is a Cloud Host, which its Home Host keeps up to date".to_owned());
    }
    let unit = args.unit_name.or_else(|| env::var("STAMPEDE_UNIT").ok()).unwrap_or_else(|| "stampede".to_owned());
    let installed = install::installed(&unit).map_err(|error| format!("no Stampede service is installed: {error}"))?;
    let _lock = lock(&installed.program)?;
    let refuse = |failure: String| {
        if let Some(to) = &args.to {
            Recorder { path: release::progress_path(&installed.data_dir), version: to.clone() }.set(State::Refused, Some(&failure));
        }
        failure
    };
    let manifest = release::latest().await.map_err(refuse)?.ok_or_else(|| refuse("the newest release.json is not signed by a trusted key".to_owned()))?;
    let running = release::version();
    let sha256 = manifest.artifacts.get(&format!("{ARCH}-{OS}")).map(|artifact| artifact.sha256.clone());
    let newest = manifest.version.clone();
    let holders = holders(&installed.data_dir);
    let (terminal, chat) = spoken(&installed.data_dir, &holders);
    let Some(available) = release::available(manifest, &running, terminal, chat) else {
        say(format_args!("Stampede {running} is up to date; the newest Release is {newest}."));
        return Ok(());
    };
    let recorder = Recorder { path: release::progress_path(&installed.data_dir), version: available.version.clone() };
    if let Some(to) = &args.to
        && *to != available.version
    {
        recorder.set(State::Available, None);
        return Err(format!("the newest Release is {}, not {to}", available.version));
    }
    if args.to.is_none() {
        say(format_args!("Updating Stampede {running} to {}:", available.version));
        for entry in &available.entries {
            say(format_args!("\n{}", entry.version));
            entry.notes.iter().for_each(|note| say(format_args!("  - {note}")));
        }
    }
    if available.ends_terminals {
        say("This Update ends running Terminals and Chats: Terminals come back Ended, and Chats as Sessions to resume.");
        if !args.yes {
            return Err(if args.to.is_some() { unaccepted(&recorder, true) } else { "rerun with --yes to accept that".to_owned() });
        }
    }

    let program = match download(&recorder, sha256.as_deref()).await {
        Ok(program) => program,
        Err(failure) => {
            recorder.set(State::Refused, Some(&failure));
            return Err(failure);
        }
    };
    let live = self::holders(&installed.data_dir);
    let (terminal, chat) = spoken(&installed.data_dir, &live);
    let ends_terminals = release::ends_terminals(available.holders, terminal, chat);
    if ends_terminals && !args.yes {
        return Err(unaccepted(&recorder, args.to.is_some()));
    }
    recorder.set(State::Swapping, None);
    let mut previous = installed.program.clone().into_os_string();
    previous.push(".previous");
    let previous = PathBuf::from(previous);
    if let Err(error) = swap(&installed.program, &previous, &program) {
        let failure = format!("cannot replace {}: {error}", installed.program.display());
        recorder.set(State::Refused, Some(&failure));
        return Err(failure);
    }
    recorder.set(State::Restarting, None);
    let before: HashSet<Holder> = self::holders(&installed.data_dir).into_iter().collect();
    match restart(&unit, &installed, &available.version, ends_terminals).await {
        Ok(()) => {
            let _ = fs::remove_file(&recorder.path);
            say(format_args!("Stampede {} is running.", available.version));
            Ok(())
        }
        Err(failure) => {
            complain(format_args!("{failure}; restoring Stampede {running}"));
            let restored = restore(&unit, &installed, &previous, &before, &running, &recorder, &failure).await;
            restored.map_err(|error| format!("{failure}, and restoring Stampede {running} failed: {error}"))?;
            Err(format!("{failure}; Stampede {running} is restored"))
        }
    }
}

/// Refuses an Update that has come to end running Terminals and Chats without anyone accepting that.
fn unaccepted(recorder: &Recorder, device: bool) -> String {
    let failure = if device {
        "This Update now ends running Terminals and Chats; choose Update again to accept that."
    } else {
        "This Update now ends running Terminals and Chats; rerun with --yes to accept that."
    };
    recorder.set(State::Refused, Some(failure));
    failure.to_owned()
}

struct Recorder {
    path: PathBuf,
    version: String,
}

impl Recorder {
    fn set(&self, state: State, failure: Option<&str>) {
        let progress = Progress { version: self.version.clone(), state, failure: failure.map(str::to_owned) };
        let staged = self.path.with_extension("json.tmp");
        let written = fs::write(&staged, serde_json::to_vec(&progress).unwrap()).and_then(|()| fs::rename(&staged, &self.path));
        if let Err(error) = written {
            complain(format_args!("cannot record progress in {}: {error}", self.path.display()));
        }
    }
}

fn lock(program: &Path) -> Result<Flock<fs::File>, String> {
    let path = program.with_file_name("rebuild.lock");
    let file = fs::OpenOptions::new().create(true).append(true).open(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    Flock::lock(file, FlockArg::LockExclusiveNonblock).map_err(|_| "another update or ./rebuild is running".to_owned())
}

async fn download(recorder: &Recorder, sha256: Option<&str>) -> Result<Vec<u8>, String> {
    recorder.set(State::Downloading, None);
    let sha256 = sha256.ok_or_else(|| format!("release.json lists no archive for {ARCH} {OS}"))?;
    let (root, client) = (release::root()?, release::downloader()?);
    let name = release::archive_name(ARCH, OS);
    let path = format!("download/v{}/{name}", recorder.version);
    let archive = release::fetch(&client, &root, &path).await?;
    let signature = release::fetch(&client, &root, &format!("{path}.minisig")).await?;
    recorder.set(State::Verifying, None);
    release::program_in(&name, &archive, &signature, sha256)
}

fn swap(program: &Path, previous: &Path, new: &[u8]) -> io::Result<()> {
    let staged = |path: &Path| {
        let mut staged = path.as_os_str().to_owned();
        staged.push(".new");
        PathBuf::from(staged)
    };
    let (kept, replacement) = (staged(previous), staged(program));
    let swapped = (|| {
        fs::copy(program, &kept)?;
        fs::rename(&kept, previous)?;
        fs::write(&replacement, new)?;
        fs::set_permissions(&replacement, fs::Permissions::from_mode(0o755))?;
        fs::rename(&replacement, program)
    })();
    if swapped.is_err() {
        let _ = fs::remove_file(kept);
        let _ = fs::remove_file(replacement);
    }
    swapped
}

#[cfg(not(target_os = "macos"))]
async fn restart(unit: &str, installed: &Installed, version: &str, ends_terminals: bool) -> Result<(), String> {
    if ends_terminals {
        systemctl(&["stop", unit]).await?;
        end(&installed.data_dir, &holders(&installed.data_dir));
    }
    systemctl(&["reset-failed", unit]).await?;
    systemctl(&["restart", unit]).await?;
    answers(installed.port, version).await
}

#[cfg(target_os = "macos")]
async fn restart(unit: &str, installed: &Installed, version: &str, ends_terminals: bool) -> Result<(), String> {
    let service = install::launchd_service(unit);
    let domain = install::launchd_domain();
    let plist = install::plist_path(unit);
    let plist = plist.to_string_lossy();
    if ends_terminals {
        bootout(&service).await;
        end(&installed.data_dir, &holders(&installed.data_dir));
        bootstrap(&domain, &plist).await?;
    } else if launchctl_ok(&["print", &service]).await {
        launchctl(&["kickstart", "-k", &service]).await?;
    } else {
        bootstrap(&domain, &plist).await?;
    }
    answers(installed.port, version).await
}

#[cfg(not(target_os = "macos"))]
async fn restore(
    unit: &str,
    installed: &Installed,
    previous: &Path,
    before: &HashSet<Holder>,
    running: &str,
    recorder: &Recorder,
    failure: &str,
) -> Result<(), String> {
    let _ = systemctl(&["stop", unit]).await;
    let started: Vec<Holder> = holders(&installed.data_dir).into_iter().filter(|holder| !before.contains(holder)).collect();
    end(&installed.data_dir, &started);
    fs::rename(previous, &installed.program).map_err(|error| format!("cannot put {} back: {error}", previous.display()))?;
    recorder.set(State::Restored, Some(failure));
    systemctl(&["reset-failed", unit]).await?;
    systemctl(&["start", unit]).await?;
    answers(installed.port, running).await
}

#[cfg(target_os = "macos")]
async fn restore(
    unit: &str,
    installed: &Installed,
    previous: &Path,
    before: &HashSet<Holder>,
    running: &str,
    recorder: &Recorder,
    failure: &str,
) -> Result<(), String> {
    let service = install::launchd_service(unit);
    let domain = install::launchd_domain();
    let plist = install::plist_path(unit);
    let plist = plist.to_string_lossy();
    bootout(&service).await;
    let started: Vec<Holder> = holders(&installed.data_dir).into_iter().filter(|holder| !before.contains(holder)).collect();
    end(&installed.data_dir, &started);
    fs::rename(previous, &installed.program).map_err(|error| format!("cannot put {} back: {error}", previous.display()))?;
    recorder.set(State::Restored, Some(failure));
    bootstrap(&domain, &plist).await?;
    answers(installed.port, running).await
}

#[cfg(not(target_os = "macos"))]
async fn systemctl(args: &[&str]) -> Result<(), String> {
    let command = || format!("systemctl --user {}", args.join(" "));
    let mut systemctl = Command::new("systemctl");
    systemctl.arg("--user").args(args).stdin(Stdio::null()).stdout(Stdio::null()).kill_on_drop(true);
    match timeout(SERVICE_TIMEOUT, systemctl.status()).await {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(Ok(status)) => Err(format!("`{}` {status}", command())),
        Ok(Err(error)) => Err(format!("cannot run `{}`: {error}", command())),
        Err(_) => Err(format!("`{}` timed out", command())),
    }
}

#[cfg(target_os = "macos")]
async fn launchctl(args: &[&str]) -> Result<(), String> {
    let command = || format!("launchctl {}", args.join(" "));
    let mut cmd = Command::new("launchctl");
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::null()).kill_on_drop(true);
    match timeout(SERVICE_TIMEOUT, cmd.status()).await {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(Ok(status)) => Err(format!("`{}` {status}", command())),
        Ok(Err(error)) => Err(format!("cannot run `{}`: {error}", command())),
        Err(_) => Err(format!("`{}` timed out", command())),
    }
}

#[cfg(target_os = "macos")]
async fn launchctl_ok(args: &[&str]) -> bool {
    let mut cmd = Command::new("launchctl");
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    matches!(timeout(SERVICE_TIMEOUT, cmd.status()).await, Ok(Ok(status)) if status.success())
}

#[cfg(target_os = "macos")]
async fn bootout(service: &str) {
    if !launchctl_ok(&["print", service]).await {
        return;
    }
    let _ = launchctl_ok(&["bootout", service]).await;
    let deadline = Instant::now() + ENDING;
    while launchctl_ok(&["print", service]).await && Instant::now() < deadline {
        sleep(Duration::from_millis(50)).await;
    }
}

#[cfg(target_os = "macos")]
async fn bootstrap(domain: &str, plist: &str) -> Result<(), String> {
    let mut last = None;
    for attempt in 0..5 {
        if attempt > 0 {
            sleep(Duration::from_millis(100)).await;
        }
        match launchctl(&["bootstrap", domain, plist]).await {
            Ok(()) => return Ok(()),
            Err(error) => last = Some(error),
        }
    }
    Err(last.unwrap())
}

/// Waits for the service on `port` to report `version`.
async fn answers(port: u16, version: &str) -> Result<(), String> {
    let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(1)).build().map_err(|error| error.to_string())?;
    let url = format!("http://127.0.0.1:{port}/api/version");
    let deadline = Instant::now() + READY;
    loop {
        if let Ok(response) = client.get(&url).send().await
            && let Ok(body) = response.bytes().await
            && serde_json::from_slice::<Value>(&body).is_ok_and(|body| body["version"] == version)
        {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!("Stampede {version} did not answer within {} seconds", READY.as_secs()));
        }
        sleep(Duration::from_millis(250)).await;
    }
}

/// A Terminal or Chat holder serving the data dir.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Holder {
    pid: i32,
    started: String,
    chat: bool,
    id: String,
}

fn holders(data_dir: &Path) -> Vec<Holder> {
    let data_dir = data_dir.as_os_str().as_bytes();
    let found = crate::processes::pids().into_iter().filter_map(|pid| {
        let cmdline = crate::processes::arguments(pid)?;
        let args: Vec<&[u8]> = cmdline.split(|byte| *byte == 0).collect();
        let chat = match *args.get(1)? {
            b"hold" => false,
            b"hold-chat" => true,
            _ => return None,
        };
        let value = |flag: &[u8]| args.windows(2).find(|pair| pair[0] == flag).map(|pair| pair[1]);
        if value(b"--data-dir") != Some(data_dir) {
            return None;
        }
        let id = String::from_utf8(value(b"--id")?.to_vec()).ok()?;
        Some(Holder { pid: pid as i32, started: crate::processes::started(pid)?, chat, id })
    });
    found.collect()
}

/// The oldest Terminal and Chat holder protocols spoken among `holders`.
fn spoken(data_dir: &Path, holders: &[Holder]) -> (Option<u16>, Option<u16>) {
    let hello = |holder: &Holder| {
        let socket = if holder.chat { chats::holder::socket_path(data_dir, &holder.id) } else { holder::socket_path(data_dir, &holder.id) };
        let mut stream = connect(&socket)?;
        if holder.chat {
            match chats::protocol::read(&mut stream).ok()?? {
                chats::protocol::Message::Hello(hello) => Some(hello.protocol),
                _ => None,
            }
        } else {
            match protocol::read(&mut stream).ok()?? {
                protocol::Message::Hello(hello) => Some(hello.protocol),
                _ => None,
            }
        }
    };
    let oldest = |chat: bool| holders.iter().filter(|holder| holder.chat == chat).filter_map(hello).min();
    (oldest(false), oldest(true))
}

fn connect(socket: &Path) -> Option<UnixStream> {
    let stream = UnixStream::connect(crate::unix::path(socket).ok()?).ok()?;
    stream.set_read_timeout(Some(ENDING)).ok()?;
    Some(stream)
}

/// Ends `holders` the way a reboot would, so that their records survive: Terminals come back Ended, keeping the
/// output they last showed, and Chats as Dormant Chats, whose Agents restoration leaves stopped.
fn end(data_dir: &Path, holders: &[Holder]) {
    let snapshots: Vec<(&Holder, Vec<u8>)> =
        holders.iter().filter(|holder| !holder.chat).filter_map(|holder| Some((holder, snapshot(data_dir, &holder.id)?))).collect();
    let pids: Vec<i32> = holders.iter().filter(|holder| crate::processes::started(holder.pid as u32).as_ref() == Some(&holder.started)).map(|holder| holder.pid).collect();
    // Spares this updater, which descends from the holder of a Terminal it was typed in.
    for pid in descendants(&pids).into_iter().filter(|pid| *pid as u32 != std::process::id()) {
        let _ = kill(Pid::from_raw(pid), Signal::SIGKILL);
    }
    let deadline = std::time::Instant::now() + ENDING;
    while pids.iter().any(|pid| crate::processes::started(*pid as u32).is_some()) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    for (holder, snapshot) in snapshots {
        let path = holder::scrollback_path(data_dir, &holder.id);
        let staged = path.with_extension("scrollback.tmp");
        let _ = fs::write(&staged, snapshot).and_then(|()| fs::rename(&staged, &path));
    }
    for holder in holders {
        if holder.chat {
            let _ = fs::remove_file(chats::holder::socket_path(data_dir, &holder.id));
            let _ = dormant(&data_dir.join("chats").join(format!("{}.json", holder.id)));
        } else {
            let _ = fs::remove_file(holder::socket_path(data_dir, &holder.id));
        }
    }
}

fn snapshot(data_dir: &Path, id: &str) -> Option<Vec<u8>> {
    let mut stream = connect(&holder::socket_path(data_dir, id))?;
    stream.write_all(&protocol::encode(&protocol::Message::Attach)).ok()?;
    loop {
        if let protocol::Message::Snapshot(bytes) = protocol::read(&mut stream).ok()?? {
            return Some(bytes);
        }
    }
}

fn dormant(record: &Path) -> io::Result<()> {
    let mut chat: Value = serde_json::from_slice(&fs::read(record)?)?;
    chat["dormant"] = true.into();
    chat["status"] = "done".into();
    let mut staged = OsString::from(record.as_os_str());
    staged.push(".tmp");
    fs::write(&staged, serde_json::to_vec(&chat)?)?;
    fs::rename(&staged, record)
}

/// `pids` and every live process descended from them.
fn descendants(pids: &[i32]) -> Vec<i32> {
    let mut children: HashMap<i32, Vec<i32>> = HashMap::new();
    for (pid, parent) in crate::processes::parents() {
        children.entry(parent as i32).or_default().push(pid as i32);
    }
    let mut found = pids.to_vec();
    let mut index = 0;
    while let Some(&parent) = found.get(index) {
        found.extend(children.get(&parent).into_iter().flatten());
        index += 1;
    }
    found
}

fn say(text: impl Display) {
    let _ = writeln!(io::stdout(), "{text}");
}

fn complain(text: impl Display) {
    let _ = writeln!(io::stderr(), "stampede update: {text}");
}
