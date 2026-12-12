use std::{
    collections::HashMap,
    env, fs, io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use axum::{Json, extract::State, http::StatusCode};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, Command},
    sync::{Mutex as AsyncMutex, oneshot},
    time::timeout,
};

use crate::{
    AppState,
    addresses::Addresses,
    chats::Chats,
    files::Failure,
    holder::Owner,
    projects::Projects,
    website_access::{self, Grants, Level, Target},
};

pub const TOOL: &str = "browser";
pub const PREFIX: &str = "browser_";
pub const CLAUDE_TOOL: &str = "mcp__stampede_chat__*";
pub const STORE_ID: &str = "mfnicocicmmlkpjnaffgihfjhdgjkdjg";

#[cfg(unix)]
pub const INSTALL_COMMAND: &str = "curl -fsSL https://opencode.ai/browse/install | bash -s -- --no-setup";
#[cfg(windows)]
pub const INSTALL_COMMAND: &str = "& ([scriptblock]::Create((irm https://opencode.ai/browse/install.ps1))) --no-setup";

const NO_BROWSER: &str = "No Chrome or Edge browser was found. Install Google Chrome or Microsoft Edge, then try again.";
const PAIR_FALLBACK_INSTRUCTION: &str = "Open Extensions → browse → Options, expand advanced (or click Pair with a code), enter the pairing code, then click Connect.";
const MCP_INIT_TIMEOUT: Duration = Duration::from_secs(15);
const MCP_CALL_TIMEOUT: Duration = Duration::from_secs(600);
const PAIR_TIMEOUT: Duration = Duration::from_secs(15);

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
    let Ok(output) = std::process::Command::new(browse)
        .args(["pair", "--list"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    parse_pair_list(&String::from_utf8_lossy(&output.stdout))
}

/// Returns the paired Browse entry belonging to `<data dir>/browser/profile`, if Browse is installed and paired to it.
pub fn paired_browser(data_dir: &Path) -> Option<PairedBrowser> {
    let browse = find_browse()?;
    if !extension_added(data_dir) {
        return None;
    }
    let pairings = list_pairings(&browse);
    pairings.into_iter().find(|entry| profile_holds_key(data_dir, &entry.profile_key))
}

/// Whether Browse is installed and paired with Stampede's own browser profile.
pub fn ready(data_dir: &Path) -> bool {
    paired_browser(data_dir).is_some()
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

pub struct StampedeBrowser {
    data_dir: PathBuf,
    installing: AsyncMutex<()>,
    launched: AtomicBool,
    mcp: AsyncMutex<Option<Arc<McpClient>>>,
    cached_tools: AsyncMutex<Option<Vec<Value>>>,
    pub grants: Arc<Grants>,
    projects: Arc<Projects>,
    addresses: Arc<Addresses>,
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
        }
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
        let paired = if browse_installed && extension_added {
            paired_browser(&self.data_dir)
        } else {
            None
        };
        Status {
            browse_installed,
            browser_name,
            browser_opened,
            extension_added: extension_added || paired.is_some(),
            paired: paired.is_some(),
            browser_id: paired.and_then(|entry| entry.id),
            store_url: store_url(),
            install_command: INSTALL_COMMAND,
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
        let paired = tokio::task::spawn_blocking(move || paired_browser(&data_dir)).await.ok().flatten();
        if paired.is_none() {
            self.reset().await;
            return Vec::new();
        }
        {
            let cached = self.cached_tools.lock().await;
            let alive = self.mcp.lock().await.as_ref().is_some_and(|client| client.is_alive());
            if alive && let Some(tools) = cached.as_ref() {
                return tools.clone();
            }
        }
        let client = match self.client().await {
            Ok(client) => client,
            Err(_) => return Vec::new(),
        };
        match client.list_tools().await {
            Ok(tools) => {
                *self.cached_tools.lock().await = Some(tools.clone());
                tools
            }
            Err(_) => {
                self.reset().await;
                Vec::new()
            }
        }
    }

    /// Central pass-through for every `browser_*` tool call (stdio Agents and OpenCode HTTP route alike),
    /// forwarding a call only to a website its Chat's owner has granted.
    pub async fn call(&self, chats: &Chats, chat_id: Option<&str>, name: &str, mut arguments: Value, disconnected: impl Future<Output = ()>) -> Value {
        let Some(tool) = name.strip_prefix(PREFIX) else {
            return mcp_error(format!("Unknown browser tool: {name}"));
        };
        let Some((owner, chat_id)) = chat_id.and_then(|id| Some((chats.website_owner(id)?, id))) else {
            return mcp_error("Browser tools require a calling Stampede chat.");
        };
        let data_dir = self.data_dir.clone();
        let paired = tokio::task::spawn_blocking(move || paired_browser(&data_dir)).await.ok().flatten();
        let Some(paired) = paired else {
            self.reset().await;
            return mcp_error("The Stampede browser is not set up. Open Settings → Browser to install and pair OpenCode Browse.");
        };
        if !running(&self.profile_dir())
            && let Err(message) = self.open(None)
        {
            return mcp_error(message);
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
                if self.grants.level(&owner, &website).is_none_or(|held| held < needed) {
                    let drawer = matches!(owner, website_access::Owner::Chat(_));
                    match chats.ask_website(chat_id, &website, needed, drawer, disconnected).await {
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
        pin_browser(tool, &mut arguments, paired.id.as_deref());
        match client.call_tool(tool, arguments).await {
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
}

fn pairing_url(code: &str, instruction: &str) -> Option<String> {
    let code = code.replace('-', "");
    if code.len() != 8 || !code.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return None;
    }
    let port = if let Some((_, address)) = instruction.split_once("localhost:") {
        address.split(|c: char| !c.is_ascii_digit()).next()?.parse::<u16>().ok()?
    } else {
        env::var("OPENCODE_BROWSER_PORT").as_deref().unwrap_or("19988").parse().ok()?
    };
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

/// Pins tab-opening Browse calls to Stampede's paired browser so calls never act on another browser.
fn pin_browser(tool: &str, arguments: &mut Value, browser_id: Option<&str>) {
    let Some(browser_id) = browser_id else { return };
    let opens_tab = (tool == "navigate" && arguments.get("tab").is_none_or(Value::is_null))
        || (tool == "tabs" && arguments.get("action").and_then(Value::as_str) == Some("new"));
    if opens_tab {
        if !arguments.is_object() {
            *arguments = json!({});
        }
        arguments["browser"] = Value::String(browser_id.to_owned());
    }
}

pub async fn status(State(state): State<AppState>) -> Result<Json<Status>, Failure> {
    let browser = Arc::clone(&state.stampede_browser);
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
        .stage(Owner::Drawer, &crate::home(), "", INSTALL_COMMAND.to_owned(), scrollback)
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
    fn pins_browser_only_for_tab_opening_calls() {
        let mut nav = json!({ "url": "https://example.com" });
        pin_browser("navigate", &mut nav, Some("chrome-stampede"));
        assert_eq!(nav["browser"], "chrome-stampede");

        let mut nav_tab = json!({ "tab": 7, "url": "https://example.com" });
        pin_browser("navigate", &mut nav_tab, Some("chrome-stampede"));
        assert!(nav_tab.get("browser").is_none());

        let mut tabs_new = json!({ "action": "new", "url": "https://example.com" });
        pin_browser("tabs", &mut tabs_new, Some("chrome-stampede"));
        assert_eq!(tabs_new["browser"], "chrome-stampede");

        let mut click = json!({ "tab": 7, "ref": "e1" });
        pin_browser("click", &mut click, Some("chrome-stampede"));
        assert!(click.get("browser").is_none());
    }
}
