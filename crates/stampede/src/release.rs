use std::{collections::HashMap, fs, io::Read, net::IpAddr, path::{Path, PathBuf}, time::Duration};

use flate2::read::GzDecoder;
use minisign_verify::{PublicKey, Signature};
use notify::{RecursiveMode, Watcher};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, watch};

const ROOT: &str = "https://github.com/d-flood/stampede/releases";
const LIMIT: Duration = Duration::from_secs(60);

const SIGNING: &str = "RWTRzUMNX+DesLU+TAQ3Dt0xodts02zCvlzXxR/LbAVTLbmuqcNi1j79";
const RECOVERY: &str = "RWS60z73uLHyJZgTdERLhxG8FxJc4aHjTsfsqGz6pscyYO5LjWa942uU";
#[cfg(feature = "gate")]
const GATE: &[&str] = &[
    "RWQqOP3soCyUEhGrWJXCnBdwjT1yj4UHWSNMwdax8ewTLKRxDfYo0ZWX",
    "RWSPPWGC/vuRZWtTP/ObR/GwR29ZbUJz4COJ3gyI8sFweHkR3/tBdF58",
];
#[cfg(not(feature = "gate"))]
const GATE: &[&str] = &[];

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Holders {
    pub terminal: u16,
    pub chat: u16,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub version: String,
    pub notes: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct Artifact {
    pub sha256: String,
}

/// A Release's `release.json`.
#[derive(Debug, Deserialize)]
pub struct Manifest {
    pub version: String,
    pub holders: Holders,
    pub entries: Vec<Entry>,
    #[serde(default)]
    pub artifacts: HashMap<String, Artifact>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Available,
    Queued,
    Waiting,
    Starting,
    Downloading,
    Verifying,
    Swapping,
    Restarting,
    Refused,
    Restored,
}

impl State {
    /// Whether no Update is under way, so one may start.
    pub fn settled(self) -> bool {
        matches!(self, State::Available | State::Refused | State::Restored)
    }
}

/// How far `stampede update` got with `version`, as it records it in the data dir.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    pub version: String,
    pub state: State,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub percent: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
}

/// A newer Release than this one, as Devices see it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Available {
    pub version: String,
    pub entries: Vec<Entry>,
    pub ends_terminals: bool,
    pub state: State,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub percent: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    pub interrupts: Vec<Interrupt>,
    #[serde(skip)]
    pub holders: Holders,
}

/// A working Chat whose Agent does not survive the restart an Update makes.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Interrupt {
    pub chat_id: String,
    pub owner: crate::holder::Owner,
    pub title: String,
}

impl Available {
    /// This Release with the state of an Update to it, when `progress` is one.
    pub fn with(mut self, progress: Option<&Progress>) -> Self {
        if let Some(progress) = progress.filter(|progress| progress.version == self.version) {
            self.state = progress.state;
            self.percent = progress.percent;
            self.failure = progress.failure.clone();
        }
        self
    }

    /// This Release in the state `request` gives an Update to it that has yet to record progress.
    pub fn requested(mut self, request: Option<&(String, State)>) -> Self {
        if let Some((_, state)) = request.filter(|(version, _)| *version == self.version && self.state.settled()) {
            self.state = *state;
            self.failure = None;
        }
        self
    }
}

pub fn released() -> bool {
    env!("STAMPEDE_RELEASE") == "1" || cfg!(feature = "gate")
}

pub fn bundled() -> bool {
    let shell = match std::env::consts::OS {
        "macos" => "stampede-work",
        "windows" => "stampede-work.exe",
        _ => return false,
    };
    crate::program_path().with_file_name(shell).is_file()
}

/// The running Release's version.
pub fn version() -> String {
    // Lets a gate build stand in for a newer Release.
    #[cfg(feature = "gate")]
    if let Ok(version) = std::env::var("STAMPEDE_GATE_VERSION") {
        return version;
    }
    env!("CARGO_PKG_VERSION").to_owned()
}

pub fn progress_path(data_dir: &Path) -> PathBuf {
    data_dir.join("update.json")
}

fn read_progress(data_dir: &Path) -> Option<Progress> {
    let mut progress: Progress = serde_json::from_slice(&fs::read(progress_path(data_dir)).ok()?).ok()?;
    if !progress.state.settled() && !updating() {
        progress.state = State::Refused;
        progress.percent = None;
        progress.failure = Some("The Update was interrupted before it finished.".to_owned());
    }
    Some(progress)
}

/// Whether `stampede update` or `./rebuild` holds the lock beside the program.
fn updating() -> bool {
    let Ok(file) = fs::File::open(crate::install::update_lock(crate::program_path())) else { return false };
    file.try_lock_shared().is_err()
}

/// The progress `stampede update` records in `data_dir`, kept current as it changes.
pub fn watch_progress(data_dir: &Path) -> std::io::Result<watch::Receiver<Option<Progress>>> {
    let data_dir = data_dir.to_owned();
    fs::create_dir_all(&data_dir)?;
    let (sender, receiver) = watch::channel(read_progress(&data_dir));
    let (events, mut pending) = mpsc::unbounded_channel();
    let mut watcher = notify::recommended_watcher(move |event| {
        let _ = events.send(event);
    })
    .map_err(std::io::Error::other)?;
    watcher.watch(&data_dir, RecursiveMode::NonRecursive).map_err(std::io::Error::other)?;
    let path = progress_path(&data_dir);
    tokio::spawn(async move {
        let _watcher = watcher;
        while let Some(event) = pending.recv().await {
            let Ok(notify::Event { kind, paths, .. }) = event else { continue };
            if kind.is_access() || !paths.iter().any(|changed| changed.file_name() == path.file_name()) {
                continue;
            }
            sender.send_if_modified(|current| {
                let read = read_progress(&data_dir);
                std::mem::replace(current, read.clone()) != read
            });
        }
    });
    Ok(receiver)
}

/// The oldest holder protocols this build speaks, as the Release build records them in `release.json`.
pub fn info() -> String {
    let holders = Holders { terminal: crate::protocol::OLDEST, chat: crate::chats::protocol::OLDEST };
    serde_json::json!({ "version": env!("CARGO_PKG_VERSION"), "holders": holders }).to_string()
}

/// Whether a trusted key made `signature` over `bytes`.
pub fn verified(bytes: &[u8], signature: &str) -> bool {
    let Ok(signature) = Signature::decode(signature) else { return false };
    [SIGNING, RECOVERY]
        .iter()
        .chain(GATE)
        .filter_map(|key| PublicKey::from_base64(key).ok())
        .any(|key| key.verify(bytes, &signature, false).is_ok())
}

/// Where Releases are published: HTTPS, or plain HTTP on loopback.
pub fn root() -> Result<Url, String> {
    let root = std::env::var("STAMPEDE_RELEASES_URL").unwrap_or_else(|_| ROOT.to_owned());
    let mut url = Url::parse(&root).map_err(|error| format!("releases root {root}: {error}"))?;
    if !allowed(&url) {
        return Err(format!("releases root {root} must use HTTPS unless it is on loopback"));
    }
    if !url.path().ends_with('/') {
        url.set_path(&format!("{}/", url.path()));
    }
    Ok(url)
}

fn allowed(url: &Url) -> bool {
    let loopback = match url.host_str().map(|host| host.trim_start_matches('[').trim_end_matches(']')) {
        Some("localhost") => true,
        Some(host) => host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()),
        None => false,
    };
    url.scheme() == "https" || url.scheme() == "http" && loopback
}

/// Follows up to 10 redirects, as reqwest does by default, but only to URLs `root` would allow.
fn redirects() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 10 {
            attempt.error("too many redirects")
        } else if allowed(attempt.url()) {
            attempt.follow()
        } else {
            let error = format!("redirected to {}, which must use HTTPS unless it is on loopback", attempt.url());
            attempt.error(error)
        }
    })
}

/// A client for downloads, bounding stalls rather than the whole download, whose size varies with the connection.
pub fn downloader() -> Result<reqwest::Client, String> {
    let builder = reqwest::Client::builder().connect_timeout(LIMIT).read_timeout(LIMIT).redirect(redirects());
    builder.build().map_err(|error| error.to_string())
}

pub async fn fetch(client: &reqwest::Client, root: &Url, path: &str) -> Result<Vec<u8>, String> {
    fetch_reporting(client, root, path, |_| {}).await
}

/// Fetches `path`, telling `report` what percentage has arrived when the server gives the size.
pub async fn fetch_reporting(client: &reqwest::Client, root: &Url, path: &str, mut report: impl FnMut(u8)) -> Result<Vec<u8>, String> {
    let url = root.join(path).map_err(|error| error.to_string())?;
    let failure = |error| format!("cannot fetch {url}: {error}");
    let mut response = client.get(url.clone()).send().await.and_then(reqwest::Response::error_for_status).map_err(failure)?;
    let total = response.content_length().filter(|total| *total > 0);
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(failure)? {
        body.extend_from_slice(&chunk);
        if let Some(total) = total {
            report((body.len() as u64 * 100 / total).min(100) as u8);
        }
    }
    Ok(body)
}

/// The newest Release, once its signature verifies; `Ok(None)` when it does not.
pub async fn latest() -> Result<Option<Manifest>, String> {
    let root = root()?;
    let client = reqwest::Client::builder().timeout(LIMIT).redirect(redirects()).build().map_err(|error| error.to_string())?;
    let manifest = fetch(&client, &root, "latest/download/release.json").await?;
    let signature = fetch(&client, &root, "latest/download/release.json.minisig").await?;
    if !verified(&manifest, &String::from_utf8_lossy(&signature)) {
        eprintln!("ignoring the newest Release: release.json is not signed by a trusted key");
        return Ok(None);
    }
    serde_json::from_slice(&manifest).map(Some).map_err(|error| format!("cannot read release.json: {error}"))
}

/// What Devices learn of `manifest` on a Host running `running` whose oldest live holders speak `terminal` and `chat`.
pub fn available(manifest: Manifest, running: &str, terminal: Option<u16>, chat: Option<u16>) -> Option<Available> {
    let running = semver::Version::parse(running).ok()?;
    let newer = |version: &str| semver::Version::parse(version).is_ok_and(|version| version > running);
    if !newer(&manifest.version) {
        return None;
    }
    let ends_terminals = ends_terminals(manifest.holders, terminal, chat);
    let entries = manifest.entries.into_iter().filter(|entry| newer(&entry.version)).collect();
    Some(Available {
        version: manifest.version,
        entries,
        ends_terminals,
        state: State::Available,
        percent: None,
        failure: None,
        interrupts: Vec::new(),
        holders: manifest.holders,
    })
}

/// Whether a Release needing `holders` ends live holders whose oldest speak `terminal` and `chat`.
pub fn ends_terminals(holders: Holders, terminal: Option<u16>, chat: Option<u16>) -> bool {
    terminal.is_some_and(|oldest| oldest < holders.terminal) || chat.is_some_and(|oldest| oldest < holders.chat)
}

/// This Release's program for `arch` Linux, verified and cached under `cache`.
pub async fn program(cache: &Path, arch: &str) -> Result<PathBuf, String> {
    let version = env!("CARGO_PKG_VERSION");
    let path = cache.join(version).join(format!("stampede-{arch}"));
    if path.exists() {
        return Ok(path);
    }
    let download = async {
        let root = root()?;
        let client = downloader()?;
        let release = format!("download/v{version}/");
        let manifest = fetch(&client, &root, &format!("{release}release.json")).await?;
        let signature = fetch(&client, &root, &format!("{release}release.json.minisig")).await?;
        if !verified(&manifest, &String::from_utf8_lossy(&signature)) {
            return Err("release.json is not signed by a trusted key".to_owned());
        }
        let manifest: Manifest = serde_json::from_slice(&manifest).map_err(|error| format!("cannot read release.json: {error}"))?;
        if manifest.version != version {
            return Err(format!("release.json is for {}", manifest.version));
        }
        let expected = &manifest.artifacts.get(&format!("{arch}-linux")).ok_or("release.json lists no archive for it")?.sha256;
        let name = archive_name(arch, "linux");
        let archive = fetch(&client, &root, &format!("{release}{name}")).await?;
        let signature = fetch(&client, &root, &format!("{release}{name}.minisig")).await?;
        let program = program_in(&name, &archive, &signature, expected)?;
        cached(&path, &program).map_err(|error| format!("cannot cache it at {}: {error}", path.display()))?;
        Ok(path)
    };
    download.await.map_err(|error: String| format!("Cannot get Stampede {version} for {arch}: {error}"))
}

pub fn archive_name(arch: &str, os: &str) -> String {
    format!("stampede-{arch}-{os}.tar.gz")
}

/// The program in the archive `name`, once a trusted key made `signature` over it and it has the digest `sha256`.
pub fn program_in(name: &str, archive: &[u8], signature: &[u8], sha256: &str) -> Result<Vec<u8>, String> {
    verify_archive(name, archive, signature, sha256)?;
    unpacked(archive).map_err(|error| format!("cannot unpack {name}: {error}"))
}

pub(crate) fn verify_archive(name: &str, archive: &[u8], signature: &[u8], sha256: &str) -> Result<(), String> {
    if !verified(archive, &String::from_utf8_lossy(signature)) {
        return Err(format!("{name} is not signed by a trusted key"));
    }
    let digest: String = Sha256::digest(archive).iter().map(|byte| format!("{byte:02x}")).collect();
    if !digest.eq_ignore_ascii_case(sha256) {
        return Err(format!("{name} does not match release.json"));
    }
    Ok(())
}

fn unpacked(archive: &[u8]) -> std::io::Result<Vec<u8>> {
    for entry in tar::Archive::new(GzDecoder::new(archive)).entries()? {
        let mut entry = entry?;
        if entry.path()?.as_os_str() == "stampede" {
            let mut program = Vec::new();
            entry.read_to_end(&mut program)?;
            return Ok(program);
        }
    }
    Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "it holds no stampede"))
}

fn cached(path: &Path, program: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap();
    fs::create_dir_all(dir)?;
    let partial = dir.join(format!(".{}", uuid::Uuid::new_v4()));
    fs::write(&partial, program)?;
    mark_executable(&partial)?;
    fs::rename(partial, path)
}

#[cfg(unix)]
fn mark_executable(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
}

/// Deletes programs cached under `cache` for any Release but this one.
#[cfg(windows)]
fn mark_executable(_: &Path) -> std::io::Result<()> { Ok(()) }

pub fn prune(cache: &Path) {
    let Ok(entries) = fs::read_dir(cache) else { return };
    for entry in entries.flatten() {
        if entry.file_name() != env!("CARGO_PKG_VERSION") {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}
