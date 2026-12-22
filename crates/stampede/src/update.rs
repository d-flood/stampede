use std::{
    collections::HashSet,
    env,
    ffi::OsString,
    fmt::Display,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use serde_json::Value;
use tokio::time::{Instant, sleep};

use crate::{
    chats,
    holder,
    install::{self, Installed},
    processes::{self, Holder, holders},
    protocol,
    release::{self, Progress, State},
};

const ARCH: &str = std::env::consts::ARCH;
const OS: &str = std::env::consts::OS;
const READY: Duration = Duration::from_secs(30);
const ENDING: Duration = Duration::from_secs(5);
const REPORT_EVERY: Duration = Duration::from_millis(250);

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
    match processes::detach(processes::Detach::Wait, args, Ok::<_, io::Error>, |args| {
        let runtime = tokio::runtime::Runtime::new().map_err(|error| error.to_string());
        Ok(match runtime.and_then(|runtime| runtime.block_on(run(args))) {
            Ok(()) => 0,
            Err(error) => {
                complain(error);
                1
            }
        })
    }) {
        Ok(code) => code,
        Err(error) => {
            complain(error);
            1
        }
    }
}

async fn run(args: UpdateArgs) -> Result<(), String> {
    if release::bundled() {
        return Err("This installation receives updates from its package manager.".to_owned());
    }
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
    let replacement = install::swap(&installed, &available.version, &program).map_err(|error| {
        let failure = format!("cannot replace {}: {error}", installed.program.display());
        recorder.set(State::Refused, Some(&failure));
        failure
    })?;
    recorder.set(State::Restarting, None);
    let before: HashSet<Holder> = self::holders(&installed.data_dir).into_iter().collect();
    let restarted = async {
        install::restart_update(&unit, &installed, &replacement, ends_terminals.then_some(|| end(&installed.data_dir, &self::holders(&installed.data_dir)))).await?;
        answers(installed.port, Some(&available.version)).await
    }.await;
    match restarted {
        Ok(()) => {
            install::tray::updated(&unit);
            let _ = fs::remove_file(&recorder.path);
            say(format_args!("Stampede {} is running.", available.version));
            Ok(())
        }
        Err(failure) => {
            complain(format_args!("{failure}; restoring Stampede {running}"));
            let restored = restore(&unit, &installed, &replacement, &before, &running, &recorder, &failure).await;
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
        self.record(state, None, failure);
    }

    fn record(&self, state: State, percent: Option<u8>, failure: Option<&str>) {
        let progress = Progress { version: self.version.clone(), state, percent, failure: failure.map(str::to_owned) };
        let staged = self.path.with_extension("json.tmp");
        let written = fs::write(&staged, serde_json::to_vec(&progress).unwrap()).and_then(|()| fs::rename(&staged, &self.path));
        if let Err(error) = written {
            complain(format_args!("cannot record progress in {}: {error}", self.path.display()));
        }
    }
}

fn lock(program: &Path) -> Result<fs::File, String> {
    let path = install::update_lock(program);
    let file = fs::OpenOptions::new().create(true).write(true).truncate(false).open(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    file.try_lock().map_err(|_| "another update or ./rebuild is running".to_owned())?;
    Ok(file)
}

async fn download(recorder: &Recorder, sha256: Option<&str>) -> Result<install::UpdateFiles, String> {
    recorder.set(State::Downloading, None);
    let sha256 = sha256.ok_or_else(|| format!("release.json lists no archive for {ARCH} {OS}"))?;
    let (root, client) = (release::root()?, release::downloader()?);
    let name = release::archive_name(ARCH, OS);
    let path = format!("download/v{}/{name}", recorder.version);
    let mut reported = (0, Instant::now());
    let archive = release::fetch_reporting(&client, &root, &path, |percent| {
        if percent != reported.0 && reported.1.elapsed() >= REPORT_EVERY {
            recorder.record(State::Downloading, Some(percent), None);
            reported = (percent, Instant::now());
        }
    }).await?;
    let signature = release::fetch(&client, &root, &format!("{path}.minisig")).await?;
    recorder.set(State::Verifying, None);
    install::update_files(&name, &archive, &signature, sha256)
}

async fn restore(
    unit: &str,
    installed: &Installed,
    previous: &Path,
    before: &HashSet<Holder>,
    running: &str,
    recorder: &Recorder,
    failure: &str,
) -> Result<(), String> {
    install::stop_for_restore(unit).await;
    let started: Vec<Holder> = holders(&installed.data_dir).into_iter().filter(|holder| !before.contains(holder)).collect();
    end(&installed.data_dir, &started);
    install::restore_program(unit, installed, previous).map_err(|error| format!("cannot put {} back: {error}", previous.display()))?;
    recorder.set(State::Restored, Some(failure));
    install::start_restored(unit).await?;
    answers(installed.port, Some(running)).await
}

pub(crate) async fn answers(port: u16, version: Option<&str>) -> Result<(), String> {
    let client = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(1)).build().map_err(|error| error.to_string())?;
    let url = format!("http://127.0.0.1:{port}/api/version");
    let deadline = Instant::now() + READY;
    #[cfg(feature = "gate")]
    let expire = env::var_os("STAMPEDE_GATE_EXPIRE").filter(|_| version.is_some_and(|v| v != release::version()));
    loop {
        if let Ok(response) = client.get(&url).send().await
            && response.status().is_success()
            && let Ok(body) = response.bytes().await
            && let Ok(body) = serde_json::from_slice::<Value>(&body)
            && let Some(actual) = body["version"].as_str()
            && version.map_or_else(|| body["buildId"].is_string(), |expected| actual == expected)
        {
            return Ok(());
        }
        if Instant::now() >= deadline { break; }
        #[cfg(feature = "gate")]
        if expire.as_ref().is_some_and(|path| Path::new(path).exists()) { break; }
        sleep(Duration::from_millis(250)).await;
    }
    let version = version.map_or_else(String::new, |v| format!(" {v}"));
    Err(format!("Stampede{version} did not answer within {} seconds", READY.as_secs()))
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

fn connect(socket: &Path) -> Option<crate::ipc::BlockingStream> {
    let stream = crate::ipc::connect_blocking(socket).ok()?;
    stream.set_read_timeout(Some(ENDING)).ok()?;
    Some(stream)
}

/// Ends `holders` the way a reboot would, so that their records survive: Terminals come back Ended, keeping the
/// output they last showed, and Chats as Dormant Chats, whose Agents restoration leaves stopped.
fn end(data_dir: &Path, holders: &[Holder]) {
    let snapshots: Vec<(&Holder, Vec<u8>)> =
        holders.iter().filter(|holder| !holder.chat).filter_map(|holder| Some((holder, snapshot(data_dir, &holder.id)?))).collect();
    processes::end_holders(holders, ENDING);
    for (holder, snapshot) in snapshots {
        let path = holder::scrollback_path(data_dir, &holder.id);
        let staged = path.with_extension("scrollback.tmp");
        let _ = fs::write(&staged, snapshot).and_then(|()| fs::rename(&staged, &path));
    }
    for holder in holders {
        if holder.chat {
            let _ = crate::ipc::remove(&chats::holder::socket_path(data_dir, &holder.id));
            let _ = dormant(&data_dir.join("chats").join(format!("{}.json", holder.id)));
        } else {
            let _ = crate::ipc::remove(&holder::socket_path(data_dir, &holder.id));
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

fn say(text: impl Display) {
    let _ = writeln!(io::stdout(), "{text}");
}

fn complain(text: impl Display) {
    let _ = writeln!(io::stderr(), "stampede update: {text}");
}
