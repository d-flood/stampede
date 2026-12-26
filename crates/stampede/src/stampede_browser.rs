use std::{
    collections::HashMap,
    env, fs, io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Path as Segment, State, WebSocketUpgrade, ws::Message},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use futures_util::SinkExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, Command},
    sync::{Mutex as AsyncMutex, oneshot},
    time::timeout,
};
use tokio_tungstenite::{connect_async, tungstenite::{Message as UpstreamMessage, client::IntoClientRequest}};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::{
    AppState,
    addresses::Addresses,
    browser::Endpoint,
    chats::Chats,
    files::Failure,
    holder::Owner,
    projects::Projects,
    website_access::{self, Grants, Level, Target},
};

pub const TOOL: &str = "browser";
pub const PREFIX: &str = "browser_";
pub const CLAUDE_TOOL: &str = "mcp__stampede_chat__browser_*";
pub const STORE_ID: &str = "mfnicocicmmlkpjnaffgihfjhdgjkdjg";
pub const HOST: &str = "Host";

#[cfg(unix)]
pub const INSTALL_COMMAND: &str = "curl -fsSL https://opencode.ai/browse/install | bash -s -- --no-setup";
#[cfg(windows)]
pub const INSTALL_COMMAND: &str = "& ([scriptblock]::Create((irm https://opencode.ai/browse/install.ps1))) --no-setup";

const NO_BROWSER: &str = "No Chrome or Edge browser was found. Install Google Chrome or Microsoft Edge, then try again.";
const PAIR_FALLBACK_INSTRUCTION: &str = "Open Extensions → browse → Options, expand advanced (or click Pair with a code), enter the pairing code, then click Connect.";
const MCP_INIT_TIMEOUT: Duration = Duration::from_secs(15);
const MCP_CALL_TIMEOUT: Duration = Duration::from_secs(600);
const PAIR_TIMEOUT: Duration = Duration::from_secs(15);
const REMOTE_PAIR_TIMEOUT: Duration = Duration::from_secs(600);
const DEFAULT_RELAY_PORT: u16 = 19988;
static SAVING: Mutex<()> = Mutex::new(());

pub struct BrowserBinary {
    pub name: &'static str,
    pub path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairedBrowser {
    pub id: Option<String>,
    pub name: Option<String>,
    pub profile_key: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub browse_installed: bool,
    pub browser_name: Option<&'static str>,
    pub browser_opened: bool,
    pub extension_added: bool,
    pub paired: bool,
    pub browser_id: Option<String>,
    pub store_url: String,
    pub install_command: &'static str,
    pub remotes: Vec<RemoteStatus>,
    pub default_browser: Option<String>,
    pub remote_refusal: Option<String>,
}

#[derive(Serialize)]
pub struct RemoteStatus {
    pub name: String,
    pub paired: bool,
}

#[derive(Serialize)]
pub struct RemotePairing {
    pub id: String,
    pub code: String,
    pub address: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    remotes: Vec<Remote>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default: Option<String>,
    /// Each remote extension saves this port, so it stays the same across restarts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    port: Option<u16>,
}

#[derive(Serialize, Deserialize)]
struct Remote {
    name: String,
    profile: String,
}

impl Saved {
    fn path(data_dir: &Path) -> PathBuf {
        data_dir.join("browser").join("browsers.json")
    }

    fn load(data_dir: &Path) -> Self {
        fs::read(Self::path(data_dir)).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
    }

    fn update(data_dir: &Path, change: impl FnOnce(&mut Self)) -> io::Result<Self> {
        let _saving = SAVING.lock().unwrap();
        let mut saved = Self::load(data_dir);
        change(&mut saved);
        let path = Self::path(data_dir);
        fs::create_dir_all(path.parent().unwrap())?;
        let temporary = path.with_extension("json.tmp");
        fs::write(&temporary, serde_json::to_vec_pretty(&saved)?)?;
        fs::rename(temporary, path)?;
        Ok(saved)
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Known {
    name: String,
    id: Option<String>,
    host: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingCode {
    pub code: String,
    pub instruction: String,
    pub opened: bool,
}

pub fn store_id() -> String {
    env::var("OPENCODE_BROWSER_STORE_ID")
        .ok()
        .filter(|id| id.len() == 32 && id.bytes().all(|byte| (b'a'..=b'p').contains(&byte)))
        .unwrap_or_else(|| STORE_ID.to_owned())
}

pub fn store_url() -> String {
    format!("https://chromewebstore.google.com/detail/{}", store_id())
}

pub fn profile_dir(data_dir: &Path) -> PathBuf {
    let profile = data_dir.join("browser").join("profile");
    std::path::absolute(&profile).unwrap_or(profile)
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use nix::unistd::{AccessFlags, access};
        path.is_file() && access(path, AccessFlags::X_OK).is_ok()
    }
    #[cfg(windows)]
    {
        path.is_file()
    }
}

fn find_on_path(names: &[&str]) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    #[cfg(windows)]
    let extensions: Vec<String> = env::var("PATHEXT")
        .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_owned())
        .split(';')
        .filter(|ext| !ext.is_empty())
        .map(str::to_owned)
        .collect();
    for dir in env::split_paths(&path) {
        for name in names {
            let candidate = dir.join(name);
            if is_executable(&candidate) {
                return Some(candidate);
            }
            #[cfg(windows)]
            if Path::new(name).extension().is_none() {
                for ext in &extensions {
                    let mut with_ext = candidate.as_os_str().to_owned();
                    with_ext.push(ext);
                    let with_ext = PathBuf::from(with_ext);
                    if is_executable(&with_ext) {
                        return Some(with_ext);
                    }
                }
            }
        }
    }
    None
}

/// Rejects Debian/Ubuntu's `/usr/bin/browse` symlink to `xdg-open` or `run-mailcap`.
fn is_mailcap_browse(path: &Path) -> bool {
    #[cfg(unix)]
    {
        let targets = [fs::read_link(path).ok(), fs::canonicalize(path).ok()];
        if targets.iter().flatten().any(|target| {
            matches!(
                target.file_name().and_then(|name| name.to_str()),
                Some("xdg-open" | "run-mailcap")
            )
        }) {
            return true;
        }
        use std::io::Read;
        let mut bytes = [0; 512];
        if let Ok(n) = fs::File::open(path).and_then(|mut file| file.read(&mut bytes)) {
            let head = &bytes[..n];
            if head.starts_with(b"#!/bin/sh") || head.starts_with(b"#!/usr/bin/env sh") {
                let text = String::from_utf8_lossy(head);
                if text.contains("xdg-open") || text.contains("run-mailcap") {
                    return true;
                }
            }
        }
        false
    }
    #[cfg(windows)]
    {
        let _ = path;
        false
    }
}

/// Locates the OpenCode Browse binary on `PATH` or in its default `~/.local/bin` install directory.
pub fn find_browse() -> Option<PathBuf> {
    if let Some(path) = env::var_os("PATH") {
        #[cfg(windows)]
        let extensions: Vec<String> = env::var("PATHEXT")
            .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_owned())
            .split(';')
            .filter(|ext| !ext.is_empty())
            .map(str::to_owned)
            .collect();
        for dir in env::split_paths(&path) {
            #[cfg(unix)]
            {
                let candidate = dir.join("browse");
                if is_executable(&candidate) && !is_mailcap_browse(&candidate) {
                    return Some(candidate);
                }
            }
            #[cfg(windows)]
            {
                for ext in &extensions {
                    let candidate = dir.join(format!("browse{ext}"));
                    if is_executable(&candidate) {
                        return Some(candidate);
                    }
                }
            }
        }
    }
    let bin_name = if cfg!(windows) { "browse.exe" } else { "browse" };
    let mut fallbacks = Vec::new();
    #[cfg(unix)]
    if let Some(home) = env::var_os("OPENCODE_BROWSER_HOME").map(PathBuf::from).filter(|dir| dir.is_absolute()) {
        fallbacks.push(home.join("bin").join(bin_name));
    }
    if let Some(xdg_bin) = env::var_os("XDG_BIN_HOME").map(PathBuf::from).filter(|dir| dir.is_absolute()) {
        fallbacks.push(xdg_bin.join(bin_name));
    }
    fallbacks.push(crate::home().join(".local").join("bin").join(bin_name));
    fallbacks.into_iter().find(|path| is_executable(path) && !is_mailcap_browse(path))
}

pub fn installed() -> bool {
    find_browse().is_some()
}

/// Finds an installed Chromium-family browser, preferring Chrome, then Edge, then Chromium.
/// Checks PATH first within each family so test fakes override system installs.
pub fn find_browser() -> Option<BrowserBinary> {
    let home = crate::home();
    let specs: [(&'static str, &[&str], Vec<PathBuf>); 3] = {
        #[cfg(target_os = "macos")]
        {
            [
                ("Google Chrome", &["google-chrome", "google-chrome-stable", "chrome"][..], vec![
                    PathBuf::from("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
                    home.join("Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
                ]),
                ("Microsoft Edge", &["microsoft-edge", "microsoft-edge-stable"][..], vec![
                    PathBuf::from("/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"),
                    home.join("Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"),
                ]),
                ("Chromium", &["chromium", "chromium-browser"][..], vec![
                    PathBuf::from("/Applications/Chromium.app/Contents/MacOS/Chromium"),
                    home.join("Applications/Chromium.app/Contents/MacOS/Chromium"),
                ]),
            ]
        }
        #[cfg(target_os = "linux")]
        {
            let _ = &home;
            [
                ("Google Chrome", &["google-chrome", "google-chrome-stable", "chrome"][..], vec![
                    PathBuf::from("/usr/bin/google-chrome"),
                    PathBuf::from("/usr/bin/google-chrome-stable"),
                    PathBuf::from("/opt/google/chrome/chrome"),
                ]),
                ("Microsoft Edge", &["microsoft-edge", "microsoft-edge-stable"][..], vec![
                    PathBuf::from("/usr/bin/microsoft-edge"),
                    PathBuf::from("/usr/bin/microsoft-edge-stable"),
                    PathBuf::from("/opt/microsoft/msedge/msedge"),
                ]),
                ("Chromium", &["chromium", "chromium-browser"][..], vec![
                    PathBuf::from("/usr/bin/chromium"),
                    PathBuf::from("/usr/bin/chromium-browser"),
                    PathBuf::from("/snap/bin/chromium"),
                ]),
            ]
        }
        #[cfg(windows)]
        {
            let local = env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| home.join("AppData/Local"));
            let roots: Vec<PathBuf> = [env::var_os("ProgramFiles"), env::var_os("ProgramFiles(x86)")]
                .into_iter()
                .flatten()
                .map(PathBuf::from)
                .chain(std::iter::once(local))
                .collect();
            let locations = |rel: &str| roots.iter().map(|root| root.join(rel)).collect();
            [
                ("Google Chrome", &["chrome.exe", "chrome"][..], locations(r"Google\Chrome\Application\chrome.exe")),
                ("Microsoft Edge", &["msedge.exe", "msedge"][..], locations(r"Microsoft\Edge\Application\msedge.exe")),
                ("Chromium", &["chromium.exe", "chromium"][..], locations(r"Chromium\Application\chrome.exe")),
            ]
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        {
            let _ = &home;
            [
                ("Google Chrome", &["google-chrome", "google-chrome-stable", "chrome"][..], Vec::new()),
                ("Microsoft Edge", &["microsoft-edge", "microsoft-edge-stable"][..], Vec::new()),
                ("Chromium", &["chromium", "chromium-browser"][..], Vec::new()),
            ]
        }
    };
    for (name, path_names, locations) in specs {
        if let Some(path) = find_on_path(path_names) {
            return Some(BrowserBinary { name, path });
        }
        if let Some(path) = locations.into_iter().find(|path| is_executable(path)) {
            return Some(BrowserBinary { name, path });
        }
    }
    None
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn profile_dirs(profile_root: &Path) -> Vec<PathBuf> {
    if !profile_root.is_dir() {
        return Vec::new();
    }
    if let Some(state) = read_json(&profile_root.join("Local State"))
        && let Some(cache) = state.pointer("/profile/info_cache").and_then(Value::as_object)
        && !cache.is_empty()
    {
        return cache.keys().map(|dir| profile_root.join(dir)).collect();
    }
    let default = profile_root.join("Default");
    if default.is_dir() { vec![default] } else { Vec::new() }
}

pub fn extension_added(data_dir: &Path) -> bool {
    let id = store_id();
    let root = profile_dir(data_dir);
    for dir in profile_dirs(&root) {
        let setting = ["Secure Preferences", "Preferences"]
            .iter()
            .filter_map(|file| read_json(&dir.join(file)))
            .find_map(|prefs| prefs.pointer(&format!("/extensions/settings/{id}")).cloned());
        if let Some(setting) = setting {
            let enabled = match setting.get("disable_reasons") {
                Some(Value::Array(reasons)) => reasons.is_empty(),
                Some(Value::Number(number)) => number.as_u64() == Some(0),
                _ => true,
            };
            if enabled {
                return true;
            }
            continue;
        }
        if dir.join("Local Extension Settings").join(&id).is_dir() {
            return true;
        }
    }
    false
}

/// Checks whether the Browse extension's LevelDB storage in `<data dir>/browser/profile` contains `key`.
fn storage_holds(folder: &Path, needle: &[u8]) -> bool {
    const MAX_FILE: u64 = 8 << 20;
    if needle.is_empty() {
        return false;
    }
    let Ok(entries) = fs::read_dir(folder) else { return false };
    entries.flatten().any(|entry| {
        let path = entry.path();
        let data = matches!(path.extension().and_then(|ext| ext.to_str()), Some("log" | "ldb"));
        data && entry.metadata().is_ok_and(|meta| meta.is_file() && meta.len() <= MAX_FILE)
            && fs::read(&path).is_ok_and(|bytes| bytes.windows(needle.len()).any(|window| window == needle))
    })
}

fn profile_holds_key(data_dir: &Path, key: &str) -> bool {
    let id = store_id();
    let root = profile_dir(data_dir);
    profile_dirs(&root)
        .into_iter()
        .any(|dir| storage_holds(&dir.join("Local Extension Settings").join(&id), key.as_bytes()))
}

fn parse_pair_list(stdout: &str) -> Vec<PairedBrowser> {
    let mut entries = Vec::new();
    let mut current: Option<(Option<String>, Option<String>)> = None;
    for raw in stdout.lines() {
        let line = raw.trim_end();
        if line.is_empty() {
            continue;
        }
        if !line.starts_with(' ') && !line.starts_with('\t') {
            if line.starts_with("No paired browsers") || line.starts_with("The shared pairing code") {
                current = None;
                continue;
            }
            let (id, name) = match line.split_once("  ") {
                Some((id, name)) => (id.trim(), Some(name.trim().to_owned()).filter(|name| !name.is_empty())),
                None => (line.trim(), None),
            };
            let id = (id != "(not connected yet)" && !id.is_empty()).then(|| id.to_owned());
            current = Some((id, name));
        } else if let Some(rest) = line.trim_start().strip_prefix("profile")
            && let Some((id, name)) = current.take()
        {
            let profile_key = rest.trim().to_owned();
            if !profile_key.is_empty() {
                entries.push(PairedBrowser { id, name, profile_key });
            }
        }
    }
    entries
}

fn list_pairings(browse: &Path) -> Vec<PairedBrowser> {
    read_pairings(browse).unwrap_or_default()
}

fn unpaired(browse: &Path, profile: &str) -> bool {
    read_pairings(browse).is_some_and(|entries| !entries.iter().any(|entry| entry.profile_key == profile))
}

fn read_pairings(browse: &Path) -> Option<Vec<PairedBrowser>> {
    let output = std::process::Command::new(browse)
        .args(["pair", "--list"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let entries = parse_pair_list(&text);
    (output.status.success() && (!entries.is_empty() || text.starts_with("No paired browsers"))).then_some(entries)
}

fn host_pairing<'a>(data_dir: &Path, pairings: &'a [PairedBrowser]) -> Option<&'a PairedBrowser> {
    if !extension_added(data_dir) {
        return None;
    }
    pairings.iter().find(|entry| profile_holds_key(data_dir, &entry.profile_key))
}

fn known_in(data_dir: &Path, pairings: &[PairedBrowser], saved: &Saved) -> Vec<Known> {
    let host = host_pairing(data_dir, pairings).map(|entry| Known { name: HOST.to_owned(), id: entry.id.clone(), host: true });
    let remotes = saved.remotes.iter().filter_map(|remote| {
        let entry = pairings.iter().find(|entry| entry.profile_key == remote.profile)?;
        Some(Known { name: remote.name.clone(), id: entry.id.clone(), host: false })
    });
    host.into_iter().chain(remotes).collect()
}

fn known(data_dir: &Path) -> (Vec<Known>, Option<String>) {
    let saved = Saved::load(data_dir);
    let Some(browse) = find_browse().filter(|_| !saved.remotes.is_empty() || extension_added(data_dir)) else {
        return (Vec::new(), None);
    };
    let known = known_in(data_dir, &list_pairings(&browse), &saved);
    let default = default_of(&known, saved.default.as_deref()).map(|known| known.name.clone());
    (known, default)
}

fn default_of<'a>(known: &'a [Known], chosen: Option<&str>) -> Option<&'a Known> {
    chosen.and_then(|name| known.iter().find(|known| known.name == name)).or(known.first())
}

/// Whether Browse is installed and paired with Stampede's own browser profile or a browser on another computer.
pub fn ready(data_dir: &Path) -> bool {
    !known(data_dir).0.is_empty()
}

fn mcp_error(message: impl ToString) -> Value {
    json!({ "content": [{ "type": "text", "text": message.to_string() }], "isError": true })
}

struct McpClient {
    stdin: AsyncMutex<ChildStdin>,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>,
    next_id: AtomicU64,
    alive: Arc<AtomicBool>,
    _child: AsyncMutex<Child>,
}

impl McpClient {
    async fn spawn(browse: &Path) -> io::Result<Arc<Self>> {
        let mut child = Command::new(browse)
            .args(["mcp", "--tools", "plain"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let stdin = child.stdin.take().ok_or_else(|| io::Error::other("browse mcp stdin unavailable"))?;
        let stdout = child.stdout.take().ok_or_else(|| io::Error::other("browse mcp stdout unavailable"))?;
        let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>> = Arc::new(Mutex::new(HashMap::new()));
        let alive = Arc::new(AtomicBool::new(true));

        let reader_pending = Arc::clone(&pending);
        let reader_alive = Arc::clone(&alive);
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
                if let Some(id) = message.get("id").and_then(Value::as_u64)
                    && let Some(sender) = reader_pending.lock().unwrap().remove(&id)
                {
                    let _ = sender.send(message);
                }
            }
            reader_alive.store(false, Ordering::Release);
            reader_pending.lock().unwrap().clear();
        });

        let client = Arc::new(Self {
            stdin: AsyncMutex::new(stdin),
            pending,
            next_id: AtomicU64::new(1),
            alive,
            _child: AsyncMutex::new(child),
        });

        let init = client
            .request(
                "initialize",
                json!({
                    "protocolVersion": "2025-11-25",
                    "capabilities": {},
                    "clientInfo": { "name": "stampede", "version": env!("CARGO_PKG_VERSION") },
                }),
                MCP_INIT_TIMEOUT,
            )
            .await?;
        if init.get("error").is_some() {
            return Err(io::Error::other(format!("browse mcp initialize failed: {}", init["error"])));
        }
        client.notify("notifications/initialized", json!({})).await?;
        Ok(client)
    }

    fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    async fn notify(&self, method: &str, params: Value) -> io::Result<()> {
        let mut line = serde_json::to_string(&json!({ "jsonrpc": "2.0", "method": method, "params": params }))
            .map_err(io::Error::other)?;
        line.push('\n');
        let mut stdin = self.stdin.lock().await;
        stdin.write_all(line.as_bytes()).await?;
        stdin.flush().await
    }

    async fn request(&self, method: &str, params: Value, limit: Duration) -> io::Result<Value> {
        if !self.is_alive() {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "browse mcp stopped"));
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        let mut line = serde_json::to_string(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
            .map_err(io::Error::other)?;
        line.push('\n');
        let write = async {
            let mut stdin = self.stdin.lock().await;
            stdin.write_all(line.as_bytes()).await?;
            stdin.flush().await
        };
        if let Err(error) = write.await {
            self.pending.lock().unwrap().remove(&id);
            self.alive.store(false, Ordering::Release);
            return Err(error);
        }
        match timeout(limit, rx).await {
            Ok(Ok(message)) => Ok(message),
            Ok(Err(_)) => Err(io::Error::new(io::ErrorKind::UnexpectedEof, "browse mcp exited before answering")),
            Err(_) => {
                self.pending.lock().unwrap().remove(&id);
                Err(io::Error::new(io::ErrorKind::TimedOut, format!("browse mcp timed out on {method}")))
            }
        }
    }

    async fn list_tools(&self) -> io::Result<Vec<Value>> {
        let response = self.request("tools/list", json!({}), MCP_INIT_TIMEOUT).await?;
        if let Some(error) = response.get("error") {
            return Err(io::Error::other(format!("browse tools/list failed: {error}")));
        }
        let tools = response["result"]["tools"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|mut tool| {
                let name = tool.get("name")?.as_str()?.to_owned();
                tool["name"] = Value::String(format!("{PREFIX}{name}"));
                Some(tool)
            })
            .collect();
        Ok(tools)
    }

    async fn call_tool(&self, name: &str, arguments: Value) -> io::Result<Value> {
        let response = self
            .request("tools/call", json!({ "name": name, "arguments": arguments }), MCP_CALL_TIMEOUT)
            .await?;
        if let Some(error) = response.get("error") {
            let message = error["message"].as_str().map(str::to_owned).unwrap_or_else(|| error.to_string());
            return Ok(mcp_error(message));
        }
        Ok(response.get("result").cloned().unwrap_or_else(|| mcp_error("browse returned no result.")))
    }
}

#[derive(Default)]
struct Sharing {
    endpoint: Option<Endpoint>,
    pending: Option<Pending>,
}

struct Pending {
    id: String,
    profile: Option<String>,
    cancel: CancellationToken,
}

pub struct StampedeBrowser {
    data_dir: PathBuf,
    installing: AsyncMutex<()>,
    launched: AtomicBool,
    mcp: AsyncMutex<Option<Arc<McpClient>>>,
    cached_tools: AsyncMutex<Option<Vec<Value>>>,
    pub grants: Arc<Grants>,
    projects: Arc<Projects>,
    addresses: Arc<Addresses>,
    shared: AsyncMutex<Sharing>,
    remote_refusal: Mutex<Option<String>>,
}

impl StampedeBrowser {
    pub fn new(data_dir: PathBuf, projects: Arc<Projects>, addresses: Arc<Addresses>) -> Self {
        Self {
            grants: Arc::new(Grants::load(&data_dir)),
            data_dir,
            installing: AsyncMutex::new(()),
            launched: AtomicBool::new(false),
            mcp: AsyncMutex::new(None),
            cached_tools: AsyncMutex::new(None),
            projects,
            addresses,
            shared: AsyncMutex::default(),
            remote_refusal: Mutex::default(),
        }
    }

    pub fn has_remotes(&self) -> bool {
        !Saved::load(&self.data_dir).remotes.is_empty()
    }

    pub fn profile_dir(&self) -> PathBuf {
        profile_dir(&self.data_dir)
    }

    fn browser_opened(&self) -> bool {
        if self.launched.load(Ordering::Acquire) {
            return true;
        }
        let profile = self.profile_dir();
        profile.join("Local State").is_file() || profile.join("Default").is_dir()
    }

    pub fn current_status(&self) -> Status {
        let browse_installed = installed();
        let browser_name = find_browser().map(|binary| binary.name);
        let browser_opened = self.browser_opened();
        let extension_added = extension_added(&self.data_dir);
        let saved = Saved::load(&self.data_dir);
        let pairings = match find_browse() {
            Some(browse) if extension_added || !saved.remotes.is_empty() => list_pairings(&browse),
            _ => Vec::new(),
        };
        let paired = host_pairing(&self.data_dir, &pairings);
        let known = known_in(&self.data_dir, &pairings, &saved);
        Status {
            browse_installed,
            browser_name,
            browser_opened,
            extension_added: extension_added || paired.is_some(),
            paired: paired.is_some(),
            browser_id: paired.and_then(|entry| entry.id.clone()),
            store_url: store_url(),
            install_command: INSTALL_COMMAND,
            default_browser: default_of(&known, saved.default.as_deref()).map(|known| known.name.clone()),
            remotes: saved
                .remotes
                .into_iter()
                .map(|remote| RemoteStatus { paired: known.iter().any(|known| known.name == remote.name), name: remote.name })
                .collect(),
            remote_refusal: self.remote_refusal.lock().unwrap().clone(),
        }
    }

    /// Launches the Stampede-owned Chrome/Edge/Chromium profile, leaving it running.
    pub fn open(&self, url: Option<&str>) -> Result<(), String> {
        let binary = find_browser().ok_or_else(|| NO_BROWSER.to_owned())?;
        let profile = self.profile_dir();
        fs::create_dir_all(&profile).map_err(|error| format!("Could not create browser profile directory: {error}"))?;
        let mut command = std::process::Command::new(&binary.path);
        command.arg(format!("--user-data-dir={}", profile.display()));
        command.arg("--no-first-run");
        if let Some(url) = url {
            command.arg(url);
        }
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // Put the browser in its own process group so stopping Stampede leaves it running.
            command.process_group(0);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            use windows_sys::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP;
            command.creation_flags(CREATE_NEW_PROCESS_GROUP);
        }
        let mut child = command.spawn().map_err(|error| format!("Could not launch {}: {error}", binary.name))?;
        self.launched.store(true, Ordering::Release);
        // Reap the immediate launcher process if it exits quickly (e.g., forwarding to an existing window).
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }

    async fn client(&self) -> io::Result<Arc<McpClient>> {
        let mut guard = self.mcp.lock().await;
        if let Some(existing) = guard.as_ref().filter(|client| client.is_alive()) {
            return Ok(Arc::clone(existing));
        }
        let browse = find_browse().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "OpenCode Browse is not installed."))?;
        let spawned = McpClient::spawn(&browse).await?;
        *guard = Some(Arc::clone(&spawned));
        Ok(spawned)
    }

    async fn reset(&self) {
        *self.mcp.lock().await = None;
        *self.cached_tools.lock().await = None;
    }

    /// Returns Browse's tools prefixed with `browser_`, or an empty list when Browse is not installed or paired.
    pub async fn tools(&self) -> Vec<Value> {
        let data_dir = self.data_dir.clone();
        let (known, default) = tokio::task::spawn_blocking(move || known(&data_dir)).await.unwrap_or_default();
        if known.is_empty() {
            self.reset().await;
            return Vec::new();
        }
        {
            let cached = self.cached_tools.lock().await;
            let alive = self.mcp.lock().await.as_ref().is_some_and(|client| client.is_alive());
            if alive && let Some(tools) = cached.as_ref() {
                return offer(tools.clone(), &known, default.as_deref());
            }
        }
        let client = match self.client().await {
            Ok(client) => client,
            Err(_) => return Vec::new(),
        };
        match client.list_tools().await {
            Ok(tools) => {
                *self.cached_tools.lock().await = Some(tools.clone());
                offer(tools, &known, default.as_deref())
            }
            Err(_) => {
                self.reset().await;
                Vec::new()
            }
        }
    }

    /// Central pass-through for every `browser_*` tool call (stdio Agents and OpenCode HTTP route alike),
    /// forwarding a call only to a website its Chat's owner has granted.
    pub async fn call(self: &Arc<Self>, chats: &Chats, chat_id: Option<&str>, name: &str, mut arguments: Value, disconnected: impl Future<Output = ()>) -> Value {
        let Some(tool) = name.strip_prefix(PREFIX) else {
            return mcp_error(format!("Unknown browser tool: {name}"));
        };
        let Some(chat_id) = chat_id.filter(|id| chats.website_owner(id).is_some()) else {
            return mcp_error("Browser tools require a calling Stampede chat.");
        };
        let data_dir = self.data_dir.clone();
        let (known, default) = tokio::task::spawn_blocking(move || known(&data_dir)).await.unwrap_or_default();
        if known.is_empty() {
            self.reset().await;
            return mcp_error("The Stampede browser is not set up. Open Settings → Browser to install and pair OpenCode Browse.");
        }
        let chosen = if opens_tab(tool, &arguments) {
            match choose(&known, default.as_deref(), arguments.get("browser")) {
                Ok(chosen) if chosen.id.is_none() => {
                    return mcp_error(format!("The browser {} hasn't connected yet. Ask the user to open it.", chosen.name));
                }
                Ok(chosen) => Some(chosen.clone()),
                Err(message) => return mcp_error(message),
            }
        } else {
            None
        };
        let host = chosen.as_ref().map_or_else(|| known.iter().all(|known| known.host), |chosen| chosen.host);
        if host
            && !running(&self.profile_dir())
            && let Err(message) = self.open(None)
        {
            return mcp_error(message);
        }
        if !host
            && chosen.is_some()
            && let Err(message) = self.share().await
        {
            return mcp_error(format!("Stampede could not reach browsers on other computers: {message}"));
        }
        let client = match self.client().await {
            Ok(client) => client,
            Err(error) => return mcp_error(format!("Could not start OpenCode Browse: {error}")),
        };
        let needed = website_access::level(tool);
        let Some(target) = self.target(&client, tool, &arguments).await else {
            return mcp_error("Stampede could not find that tab. Call browser_tabs to list the open tabs.");
        };
        if let Target::Website(_, url) = &target
            && self.addresses.serves(url).await
        {
            return mcp_error("Agents may not use Stampede itself in the Stampede browser.");
        }
        match target {
            Target::Website(website, _) => {
                tokio::pin!(disconnected);
                loop {
                    let Some(owner) = chats.website_owner(chat_id) else { return mcp_error("The Chat has no verified location."); };
                    if self.grants.level(&owner, &website).is_some_and(|held| held >= needed) { break; }
                    let Some(reply) = chats.ask_website(chat_id, &website, needed, &owner, &mut disconnected).await else { continue };
                    match reply {
                        Ok(level) => {
                            let path = match &owner {
                                website_access::Owner::Project(id) => self.projects.list().iter().find(|project| project.id == *id).map(|project| project.path.clone()),
                                website_access::Owner::Chat(_) => None,
                            };
                            self.grants.grant(owner.clone(), &website, level, path);
                            chats.release_websites(&owner, |host| self.grants.level(&owner, host));
                        }
                        Err(instead) => return refusal(&owner, &website, needed, instead),
                    }
                }
            }
            Target::Blank if needed == Level::Read => {}
            Target::Blank => return mcp_error("Open a website first: Agents may act only on a website the user allowed."),
            Target::Elsewhere => return mcp_error("Agents may use only websites (http and https pages) in the Stampede browser."),
        }
        pin(&mut arguments, chosen.as_ref().and_then(|chosen| chosen.id.as_deref()));
        match client.call_tool(tool, arguments).await {
            Ok(result) if matches!(tool, "status" | "tabs") => named(result, &known, default.as_deref()),
            Ok(result) => result,
            Err(error) => {
                self.reset().await;
                mcp_error(format!("Browser tool call failed: {error}"))
            }
        }
    }

    /// Where a call reaches: the URL it opens, or else the page its tab shows; None for a tab Browse doesn't list.
    async fn target(&self, client: &McpClient, tool: &str, arguments: &Value) -> Option<Target> {
        let opens = tool == "navigate" || (tool == "tabs" && arguments.get("action").and_then(Value::as_str) == Some("new"));
        if opens && let Some(url) = arguments.get("url").and_then(Value::as_str) {
            return Some(website_access::target(url));
        }
        let tab = arguments.get("tab").filter(|tab| !tab.is_null());
        let Some(tab) = tab.filter(|_| tool != "tabs") else { return Some(Target::Blank) };
        let listed = client.call_tool("tabs", json!({ "action": "list" })).await.ok()?;
        let tabs: Value = serde_json::from_str(listed["content"][0]["text"].as_str()?).ok()?;
        let url = tabs["tabs"].as_array()?.iter().find(|listed| website_access::shows(tab, listed))?["url"].as_str()?;
        Some(website_access::target(url))
    }

    /// Obtains a fresh one-time pairing code and instruction from `browse pair`.
    pub async fn pair(&self) -> Result<PairingCode, String> {
        let browse = find_browse().ok_or_else(|| "OpenCode Browse is not installed.".to_owned())?;
        let mut child = Command::new(&browse)
            .args(["pair", "--wait-seconds", "1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| format!("Could not run `browse pair`: {error}"))?;
        let stdout = child.stdout.take().ok_or_else(|| "Could not read `browse pair` output.".to_owned())?;
        let mut lines = BufReader::new(stdout).lines();
        let mut code = None;
        let mut instruction = None;
        let read = timeout(PAIR_TIMEOUT, async {
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if let Some(rest) = trimmed.strip_prefix("Pairing code:") {
                    let value = rest.trim();
                    if !value.is_empty() {
                        code = Some(value.to_owned());
                    }
                } else if code.is_some() && instruction.is_none() && !trimmed.is_empty() {
                    instruction = Some(trimmed.to_owned());
                    break;
                }
            }
        })
        .await;
        let _ = child.kill().await;
        let _ = child.wait().await;
        if read.is_err() && code.is_none() {
            return Err("Timed out waiting for a pairing code from `browse pair`.".to_owned());
        }
        let Some(code) = code else {
            return Err("`browse pair` did not output a pairing code.".to_owned());
        };
        let instruction = instruction.unwrap_or_else(|| PAIR_FALLBACK_INSTRUCTION.to_owned());
        let opened = extension_added(&self.data_dir)
            && pairing_url(&code, &instruction).is_some_and(|url| self.open(Some(&url)).is_ok());
        Ok(PairingCode { code, instruction, opened })
    }

    pub async fn share(self: &Arc<Self>) -> Result<(), String> {
        let mut shared = self.shared.lock().await;
        let saved = Saved::load(&self.data_dir);
        if !saved.remotes.is_empty() && shared.pending.is_none() {
            self.expose(&mut shared, saved.port.unwrap_or(DEFAULT_RELAY_PORT)).await?;
        }
        Ok(())
    }

    async fn expose(self: &Arc<Self>, shared: &mut Sharing, port: u16) -> Result<String, String> {
        if let Some(endpoint) = shared.endpoint.as_mut()
            && endpoint.port() == port && endpoint.alive()
        {
            return Ok(address(endpoint));
        }
        // Browse binds its pairing proofs to the port the extension dialled.
        let app = Router::new().route("/extension", get(link)).with_state((Arc::downgrade(self), port));
        let endpoint = Endpoint::tailnet(port, app).await?;
        let address = address(&endpoint);
        shared.endpoint = Some(endpoint);
        Ok(address)
    }

    pub async fn pair_remote(self: &Arc<Self>, name: &str) -> Result<RemotePairing, String> {
        let mut shared = self.shared.lock().await;
        if shared.pending.is_some() {
            return Err("Another browser is waiting to pair. Finish or cancel that pairing first.".to_owned());
        }
        let name = name.trim().to_owned();
        if name.is_empty() || name.chars().count() > 40 {
            return Err("Name the browser in 40 characters or fewer.".to_owned());
        }
        if name.eq_ignore_ascii_case(HOST) || Saved::load(&self.data_dir).remotes.iter().any(|remote| remote.name.eq_ignore_ascii_case(&name)) {
            return Err(format!("A browser is already named {name}."));
        }
        let browse = find_browse().ok_or_else(|| "OpenCode Browse is not installed on the Host.".to_owned())?;
        let mut child = Command::new(&browse)
            .args(["pair", "--wait-seconds", &REMOTE_PAIR_TIMEOUT.as_secs().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| format!("Could not run `browse pair`: {error}"))?;
        let stdout = child.stdout.take().ok_or_else(|| "Could not read `browse pair` output.".to_owned())?;
        let mut lines = BufReader::new(stdout).lines();
        let (code, port) = timeout(PAIR_TIMEOUT, async {
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(code) = line.trim().strip_prefix("Pairing code:").map(str::trim).filter(|code| !code.is_empty()) {
                    let instruction = lines.next_line().await.ok()??;
                    return Some((code.to_owned(), pairing_port(&instruction)?));
                }
            }
            None
        })
        .await
        .ok()
        .flatten()
        .ok_or_else(|| "Could not read the pairing code and relay port from OpenCode Browse.".to_owned())?;
        let address = self.expose(&mut shared, port).await?;
        let id = Uuid::new_v4().to_string();
        let cancel = CancellationToken::new();
        shared.pending = Some(Pending { id: id.clone(), profile: None, cancel: cancel.clone() });
        *self.remote_refusal.lock().unwrap() = None;
        let browser = Arc::clone(self);
        tokio::spawn(async move {
            let confirmation = async {
                while let Ok(Some(line)) = lines.next_line().await {
                    if let Some(label) = line.trim().strip_prefix("✓ Paired ") {
                        let label = label.strip_suffix('.').unwrap_or(label).to_owned();
                        if child.wait().await.ok()?.success() {
                            let entries = tokio::task::spawn_blocking(move || list_pairings(&browse)).await.ok()?;
                            return Some((label, entries));
                        }
                        break;
                    }
                }
                None
            };
            let confirmed = tokio::select! {
                _ = cancel.cancelled() => return,
                result = timeout(REMOTE_PAIR_TIMEOUT, confirmation) => result.ok().flatten(),
            };
            let mut shared = browser.shared.lock().await;
            if cancel.is_cancelled() {
                return;
            }
            let Some(pending) = shared.pending.take() else { return };
            let outcome = match confirmed {
                Some((label, entries)) => adopt(&browser.data_dir, &entries, pending.profile.as_deref(), &label, name, port),
                None => Err("Pairing failed or the code expired. Add the browser again for a new code.".to_owned()),
            };
            if let Err(message) = outcome {
                cancel.cancel();
                *browser.remote_refusal.lock().unwrap() = Some(message);
                if !browser.has_remotes() {
                    shared.endpoint = None;
                }
            }
        });
        Ok(RemotePairing { id, code, address })
    }

    async fn extension_link(&self, hello: &Value) -> Option<CancellationToken> {
        let profile = hello.pointer("/params/profileId")?.as_str()?;
        let mut shared = self.shared.lock().await;
        match hello.pointer("/params/pairing/mode")?.as_str()? {
            "code" => {
                let pending = shared.pending.as_mut()?;
                let expected = pending.profile.get_or_insert_with(|| profile.to_owned());
                (expected == profile).then(|| pending.cancel.clone())
            }
            "token" if Saved::load(&self.data_dir).remotes.iter().any(|remote| remote.profile == profile) => Some(CancellationToken::new()),
            _ => None,
        }
    }

    async fn cancel_remote(&self, id: &str) {
        let mut shared = self.shared.lock().await;
        if let Some(pending) = shared.pending.take_if(|pending| pending.id == id) {
            pending.cancel.cancel();
            if !self.has_remotes() {
                shared.endpoint = None;
            }
        }
    }

    pub async fn remove_remote(&self, name: &str) -> Result<(), String> {
        let mut shared = self.shared.lock().await;
        let data_dir = self.data_dir.clone();
        let name = name.to_owned();
        let left = tokio::task::spawn_blocking(move || {
            let saved = Saved::load(&data_dir);
            let remote = saved.remotes.iter().find(|remote| remote.name == name).ok_or_else(|| format!("No browser is named {name}."))?;
            let browse = find_browse().ok_or("Install OpenCode Browse on the Host to revoke this pairing.")?;
            let status = std::process::Command::new(&browse)
                .args(["pair", "--revoke", &remote.profile])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map_err(|error| format!("Could not revoke {name}: {error}"))?;
            if !status.success() && !unpaired(&browse, &remote.profile) {
                return Err(format!("OpenCode Browse could not revoke {name}. Try removing it again."));
            }
            let saved = Saved::update(&data_dir, |saved| {
                saved.remotes.retain(|remote| remote.name != name);
                if saved.default.as_deref() == Some(name.as_str()) {
                    saved.default = None;
                }
            })
            .map_err(|error| error.to_string())?;
            Ok::<_, String>(saved.remotes.len())
        })
        .await
        .map_err(|error| error.to_string())??;
        if left == 0 && shared.pending.is_none() {
            shared.endpoint = None;
        }
        Ok(())
    }
}

fn pairing_port(instruction: &str) -> Option<u16> {
    if let Some((_, address)) = instruction.split_once("localhost:") {
        return address.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok();
    }
    env::var("OPENCODE_BROWSER_PORT").map_or(Some(DEFAULT_RELAY_PORT), |value| value.trim().parse().ok())
}

fn pairing_url(code: &str, instruction: &str) -> Option<String> {
    let code = code.replace('-', "");
    if code.len() != 8 || !code.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return None;
    }
    let port = pairing_port(instruction)?;
    // Browse accepts only its own relay ports in a pairing link.
    let suffix = match port {
        19988 => String::new(),
        19990..=19997 => format!("&port={port}"),
        _ => return None,
    };
    Some(format!("chrome-extension://{}/welcome.html#code={code}{suffix}", store_id()))
}

/// Whether Chrome or Edge is running on `profile`: on Unix it links `SingletonLock` to `<hostname>-<pid>`, and on
/// Windows it holds `lockfile` open with delete-on-close.
fn running(profile: &Path) -> bool {
    #[cfg(unix)]
    {
        use nix::{sys::signal::kill, unistd::Pid};
        fs::read_link(profile.join("SingletonLock"))
            .ok()
            .and_then(|target| target.to_str()?.rsplit_once('-')?.1.parse().ok())
            .is_some_and(|pid| kill(Pid::from_raw(pid), None).is_ok())
    }
    #[cfg(windows)]
    {
        profile.join("lockfile").exists()
    }
}

fn refusal(owner: &website_access::Owner, website: &str, needed: Level, instead: Option<String>) -> Value {
    let who = match owner {
        website_access::Owner::Project(_) => "Agents in this Project",
        website_access::Owner::Chat(_) => "this Chat",
    };
    let what = if needed == Level::Act { "act on" } else { "use" };
    let mut text = format!("The user did not allow {who} to {what} {website}. Carry on without it, or ask the user.");
    if let Some(instead) = instead {
        text = format!("{text} The user said: {instead}");
    }
    json!({ "content": [{ "type": "text", "text": text }], "isError": false })
}

fn opens_tab(tool: &str, arguments: &Value) -> bool {
    (tool == "navigate" && arguments.get("tab").is_none_or(Value::is_null))
        || (tool == "tabs" && arguments.get("action").and_then(Value::as_str) == Some("new"))
}

fn choose<'a>(known: &'a [Known], default: Option<&str>, asked: Option<&Value>) -> Result<&'a Known, String> {
    let Some(asked) = asked.filter(|asked| !asked.is_null()) else {
        return default_of(known, default).ok_or_else(|| "The Stampede browser is not set up.".to_owned());
    };
    let asked = asked.as_str().unwrap_or_default().trim();
    known.iter().find(|known| known.name.eq_ignore_ascii_case(asked)).ok_or_else(|| {
        let names: Vec<&str> = known.iter().map(|known| known.name.as_str()).collect();
        format!("No browser is named {asked}. Use one of: {}.", names.join(", "))
    })
}

/// Drops any browser an Agent names outside tab-opening calls, so no call reaches a browser paired outside Stampede.
fn pin(arguments: &mut Value, browser_id: Option<&str>) {
    if !arguments.is_object() {
        *arguments = json!({});
    }
    match browser_id {
        Some(id) => arguments["browser"] = Value::String(id.to_owned()),
        None => {
            arguments.as_object_mut().unwrap().remove("browser");
        }
    }
}

fn offer(mut tools: Vec<Value>, known: &[Known], default: Option<&str>) -> Vec<Value> {
    let names: Vec<&str> = known.iter().map(|known| known.name.as_str()).collect();
    let fallback = default_of(known, default).map_or(HOST, |known| known.name.as_str());
    for tool in &mut tools {
        let Some(properties) = tool.pointer_mut("/inputSchema/properties").and_then(Value::as_object_mut) else { continue };
        if !properties.contains_key("browser") {
            continue;
        }
        if names.len() < 2 {
            properties.remove("browser");
        } else {
            properties.insert(
                "browser".to_owned(),
                json!({ "type": "string", "enum": names, "description": format!("When opening a tab: the browser to open it in. Defaults to {fallback}.") }),
            );
        }
    }
    tools
}

fn named(mut result: Value, known: &[Known], default: Option<&str>) -> Value {
    let lookup = |id: &Value| known.iter().find(|entry| entry.id.is_some() && entry.id.as_deref() == id.as_str());
    let rename = |status: &mut Value| {
        if let Some(browsers) = status.pointer_mut("/extension/browsers").and_then(Value::as_array_mut) {
            browsers.retain_mut(|browser| {
                let Some(entry) = lookup(&browser["id"]) else { return false };
                browser["id"] = json!(entry.name);
                browser["default"] = json!(default == Some(&entry.name));
                true
            });
        }
        let rename_tab = |tab: &mut Value| {
            let Some(id) = tab.get_mut("browser") else { return true };
            let Some(entry) = lookup(id) else { return false };
            *id = json!(entry.name);
            true
        };
        if let Some(tabs) = status.get_mut("tabs").and_then(Value::as_array_mut) {
            tabs.retain_mut(rename_tab);
        }
        rename_tab(status);
    };
    if let Some(structured) = result.get_mut("structuredContent") {
        rename(structured);
    }
    if let Some(text) = result.pointer("/content/0/text").and_then(Value::as_str)
        && let Ok(mut status) = serde_json::from_str::<Value>(text)
    {
        rename(&mut status);
        result["content"][0]["text"] = Value::String(status.to_string());
    }
    result
}

fn address(endpoint: &Endpoint) -> String {
    endpoint.origin.trim_start_matches("http://").to_owned()
}

/// Passes only the extension link: the relay trusts loopback callers with its whole API.
async fn link(State((browser, port)): State<(Weak<StampedeBrowser>, u16)>, headers: HeaderMap, upgrade: WebSocketUpgrade) -> Response {
    let Some(browser) = browser.upgrade() else { return StatusCode::SERVICE_UNAVAILABLE.into_response() };
    if !browser.addresses.admits(&headers).await {
        return (StatusCode::FORBIDDEN, "This Host does not allow that Tailscale login.").into_response();
    }
    let Ok(mut request) = format!("ws://127.0.0.1:{port}/extension").into_client_request() else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    if let Some(origin) = headers.get(header::ORIGIN) {
        request.headers_mut().insert(header::ORIGIN, origin.clone());
    }
    match timeout(Duration::from_secs(5), connect_async(request)).await {
        Ok(Ok((mut relay, _))) => upgrade.on_upgrade(move |mut socket| async move {
            let handshake = async {
                loop {
                    let Message::Text(text) = socket.recv().await?.ok()? else { return None };
                    let message: Value = serde_json::from_str(&text).ok()?;
                    match message["method"].as_str()? {
                        "protocol" => relay.send(UpstreamMessage::text(text.as_str())).await.ok()?,
                        "hello" => return Some((text, browser.extension_link(&message).await?)),
                        _ => return None,
                    }
                }
            };
            let Ok(Some((hello, cancel))) = timeout(PAIR_TIMEOUT, handshake).await else { return };
            drop(browser);
            let forward = async {
                if relay.send(UpstreamMessage::text(hello.as_str())).await.is_ok() {
                    crate::browser::bridge(socket, relay).await;
                }
            };
            tokio::select! {
                _ = cancel.cancelled() => {}
                _ = forward => {}
            }
        }),
        _ => (StatusCode::BAD_GATEWAY, "OpenCode Browse's relay is not running on the Host.").into_response(),
    }
}

fn adopt(data_dir: &Path, pairings: &[PairedBrowser], profile: Option<&str>, label: &str, name: String, port: u16) -> Result<(), String> {
    // Several extensions can report the same name, even when only one profile is new.
    let entry = pairings.iter().find(|entry| {
        Some(entry.profile_key.as_str()) == profile
            && entry.name.as_deref().or(entry.id.as_deref()).unwrap_or(&entry.profile_key) == label
    }).ok_or("Stampede could not confirm which browser paired. Add the browser again.")?;
    if profile_holds_key(data_dir, &entry.profile_key) {
        return Err("That is the Host's own browser, which Agents already use.".to_owned());
    }
    let profile = entry.profile_key.clone();
    Saved::update(data_dir, |saved| {
        saved.port = Some(port);
        saved.remotes.retain(|remote| remote.profile != profile);
        saved.remotes.push(Remote { name, profile });
    })
    .map(drop)
    .map_err(|error| error.to_string())
}

pub async fn status(State(state): State<AppState>) -> Result<Json<Status>, Failure> {
    let browser = Arc::clone(&state.stampede_browser);
    if browser.has_remotes() {
        let sharing = Arc::clone(&browser);
        tokio::spawn(async move {
            let _ = sharing.share().await;
        });
    }
    let current = tokio::task::spawn_blocking(move || browser.current_status())
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok(Json(current))
}

pub async fn open(State(state): State<AppState>) -> Result<Json<Status>, Failure> {
    let browser = Arc::clone(&state.stampede_browser);
    let current = tokio::task::spawn_blocking(move || {
        browser.open(None)?;
        Ok::<_, String>(browser.current_status())
    })
    .await
    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
    .map_err(|message| (StatusCode::BAD_REQUEST, message))?;
    Ok(Json(current))
}

pub async fn extension(State(state): State<AppState>) -> Result<Json<Status>, Failure> {
    let browser = Arc::clone(&state.stampede_browser);
    let url = store_url();
    let current = tokio::task::spawn_blocking(move || {
        browser.open(Some(&url))?;
        Ok::<_, String>(browser.current_status())
    })
    .await
    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
    .map_err(|message| (StatusCode::BAD_REQUEST, message))?;
    Ok(Json(current))
}

pub async fn pair(State(state): State<AppState>) -> Result<Json<PairingCode>, Failure> {
    state
        .stampede_browser
        .pair()
        .await
        .map(Json)
        .map_err(|message| (StatusCode::BAD_REQUEST, message))
}

#[derive(Deserialize)]
pub struct Named {
    name: Option<String>,
}

pub async fn pair_remote(State(state): State<AppState>, Json(input): Json<Named>) -> Result<Json<RemotePairing>, Failure> {
    state
        .stampede_browser
        .pair_remote(input.name.as_deref().unwrap_or_default())
        .await
        .map(Json)
        .map_err(|message| (StatusCode::BAD_REQUEST, message))
}

#[derive(Deserialize)]
pub struct CancelPairing {
    id: String,
}

pub async fn cancel_remote(State(state): State<AppState>, Json(input): Json<CancelPairing>) -> Result<Json<Status>, Failure> {
    state.stampede_browser.cancel_remote(&input.id).await;
    status(State(state)).await
}

pub async fn remove_remote(State(state): State<AppState>, Segment(name): Segment<String>) -> Result<Json<Status>, Failure> {
    state.stampede_browser.remove_remote(&name).await.map_err(|message| (StatusCode::BAD_REQUEST, message))?;
    status(State(state)).await
}

pub async fn choose_default(State(state): State<AppState>, Json(input): Json<Named>) -> Result<Json<Status>, Failure> {
    let data_dir = state.stampede_browser.data_dir.clone();
    Saved::update(&data_dir, |saved| saved.default = input.name)
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    status(State(state)).await
}

pub async fn setup(State(state): State<AppState>) -> Result<Json<Status>, Failure> {
    let guard = state.stampede_browser.installing.lock().await;
    if !installed() {
        let mut command = crate::terminals::shell_command(None, INSTALL_COMMAND, false)
            .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
        command.current_dir(crate::home()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
        let result = timeout(Duration::from_secs(180), command.status()).await
            .map_err(|_| (StatusCode::REQUEST_TIMEOUT, "Installing OpenCode Browse timed out.".to_owned()))?
            .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, format!("Could not start the Browse installer: {error}")))?;
        if !result.success() || !installed() {
            return Err((StatusCode::BAD_REQUEST, "OpenCode Browse could not be installed. Run the installer in a Terminal to see the details.".to_owned()));
        }
    }
    drop(guard);
    status(State(state)).await
}

pub async fn install(State(state): State<AppState>) -> Result<Json<Value>, Failure> {
    let scrollback = state.config.borrow().scrollback;
    let terminal = state
        .terminals
        .stage(Owner::Drawer, &crate::home(), None, INSTALL_COMMAND.to_owned(), scrollback)
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, format!("Could not stage install command: {error}")))?;
    Ok(Json(json!({ "terminalId": terminal.id })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_browse_pair_list_output() {
        let output = "\
chrome-workstation  Google Chrome on workstation
  profile    11111111-1111-4111-8111-111111111111
  paired     2 min ago
  last seen  just now
(not connected yet)
  profile    22222222-2222-4222-8222-222222222222
  paired     just now
  last seen  never
";
        let entries = parse_pair_list(output);
        assert_eq!(entries, vec![
            PairedBrowser {
                id: Some("chrome-workstation".to_owned()),
                name: Some("Google Chrome on workstation".to_owned()),
                profile_key: "11111111-1111-4111-8111-111111111111".to_owned(),
            },
            PairedBrowser {
                id: None,
                name: None,
                profile_key: "22222222-2222-4222-8222-222222222222".to_owned(),
            },
        ]);
        assert!(parse_pair_list("No paired browsers. Run `browse pair` for a code.\n").is_empty());
    }

    #[test]
    fn tab_opening_calls_go_to_the_named_browser_and_others_to_none() {
        let known = [
            Known { name: HOST.to_owned(), id: Some("chrome-stampede".to_owned()), host: true },
            Known { name: "Laptop".to_owned(), id: Some("chrome-stampede-2".to_owned()), host: false },
        ];
        assert!(opens_tab("navigate", &json!({ "url": "https://example.com" })));
        assert!(!opens_tab("navigate", &json!({ "tab": 7, "url": "https://example.com" })));
        assert!(opens_tab("tabs", &json!({ "action": "new" })));
        assert!(!opens_tab("click", &json!({ "tab": 7, "ref": "e1" })));

        assert_eq!(choose(&known, None, None).unwrap().name, HOST);
        assert_eq!(choose(&known, Some("Laptop"), None).unwrap().name, "Laptop");
        assert_eq!(choose(&known, None, Some(&json!("laptop"))).unwrap().name, "Laptop");
        assert!(choose(&known, None, Some(&json!("chrome-personal"))).unwrap_err().contains("Host, Laptop"));

        let mut nav = json!({ "url": "https://example.com", "browser": "Laptop" });
        pin(&mut nav, Some("chrome-stampede-2"));
        assert_eq!(nav["browser"], "chrome-stampede-2");

        let mut click = json!({ "tab": 7, "ref": "e1", "browser": "chrome-personal" });
        pin(&mut click, None);
        assert!(click.get("browser").is_none());
    }
}
