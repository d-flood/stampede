#![allow(dead_code)]

use std::{
    env,
    ffi::OsString,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use axum::{Router, body::Bytes, extract, http::StatusCode, routing::post};
use base64ct::{Base64UrlUnpadded, Encoding};
use futures_util::{SinkExt, StreamExt};
#[cfg(unix)]
use nix::{
    sys::signal::{Signal, kill},
    unistd::Pid,
};
use libghostty_vt::{
    Terminal,
    fmt::{Extras, Format, Formatter},
    mode::Mode,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{
    net::TcpStream,
    process::{Child, Command},
    sync::mpsc,
    time::{Instant, sleep, timeout},
};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message};
use web_push_native::{Auth, decrypt, p256::SecretKey};

pub fn shell_command<'a>(unix: &'a str, windows: &'a str) -> &'a str {
    if cfg!(windows) { windows } else { unix }
}

pub fn shell_prompt(text: &str) -> bool {
    if cfg!(windows) {
        text.contains("PS ") && text.trim_end().ends_with('>')
    } else {
        text.contains('$')
    }
}

pub fn state(terminal: &Terminal) -> String {
    let modes = [
        Mode::DECCKM,
        Mode::BRACKETED_PASTE,
        Mode::NORMAL_MOUSE,
        Mode::SGR_MOUSE,
        Mode::FOCUS_EVENT,
        Mode::ALT_SCREEN_SAVE,
    ]
    .map(|mode| terminal.mode(mode).unwrap());
    format!(
        "{:?} cursor=({}, {}) scrollback={} modes={modes:?}\n{}",
        terminal.active_screen().unwrap(),
        terminal.cursor_x().unwrap(),
        terminal.cursor_y().unwrap(),
        terminal.scrollback_rows().unwrap(),
        format(terminal, Format::Vt),
    )
}

fn format(terminal: &Terminal, format: Format) -> String {
    let mut formatter = Formatter::new(terminal).unwrap();
    formatter.set_format(format).unwrap()
        .set_unwrap(true).unwrap()
        .set_trim(false).unwrap()
        .set_extras(Extras::MODES | Extras::CURSOR | Extras::STYLE).unwrap();
    let bytes = formatter.format_alloc(None).unwrap();
    String::from_utf8_lossy(&bytes).into_owned()
}

pub struct Server {
    pub port: u16,
    pub root: TempDir,
    pub env: Vec<(&'static str, OsString)>,
    child: Child,
}

impl Server {
    pub async fn start(prefix: &str) -> Self {
        Self::with_config(prefix, "").await
    }

    pub async fn with_config(prefix: &str, config: &str) -> Self {
        Self::with_env(prefix, config, Vec::new()).await
    }

    pub async fn with_env(prefix: &str, config: &str, env: Vec<(&'static str, OsString)>) -> Self {
        Self::with_prepared_root(prefix, env, |root| fs::write(root.join("config.toml"), config).unwrap()).await
    }

    pub async fn with_prepared_root(prefix: &str, env: Vec<(&'static str, OsString)>, prepare: impl FnOnce(&Path)) -> Self {
        let parent = env::var_os("STAMPEDE_E2E_ROOT").map_or_else(env::temp_dir, PathBuf::from);
        let root = tempfile::Builder::new().prefix(prefix).tempdir_in(parent).unwrap();
        fs::create_dir(root.path().join("home")).unwrap();
        prepare(root.path());
        let (child, port) = spawn(root.path(), 0, &env).await;
        Self { port, root, env, child }
    }

    pub async fn stop(&mut self) {
        self.child.kill().await.unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while TcpStream::connect(("127.0.0.1", self.port)).await.is_ok() {
            assert!(Instant::now() < deadline, "the stopped server's listener remained open");
            sleep(Duration::from_millis(10)).await;
        }
    }

    pub fn pid(&self) -> u32 {
        self.child.id().unwrap()
    }

    pub async fn restart(&mut self) {
        if self.child.try_wait().unwrap().is_none() { self.stop().await; }
        (self.child, self.port) = spawn(self.root.path(), self.port, &self.env).await;
    }
}

async fn spawn(root: &Path, port: u16, env: &[(&str, OsString)]) -> (Child, u16) {
    let mut host = command(env!("CARGO_BIN_EXE_stampede"), root);
    host.envs(env.iter().map(|(name, value)| (name, value)));
    if let Ok(log) = fs::OpenOptions::new().append(true).open(root.join("host.log")) { host.stderr(log); }
    spawn_host(root, port, host).await
}

pub async fn spawn_host(root: &Path, port: u16, mut host: Command) -> (Child, u16) {
    let ready = root.join("test-ready");
    if ready.exists() { fs::remove_file(&ready).unwrap(); }
    let mut child = host
        .args(["serve", "--port", &port.to_string(), "--data-dir"])
        .arg(root.join("data"))
        .arg("--config")
        .arg(root.join("config.toml"))
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    let port = loop {
        if let Some(status) = child.try_wait().unwrap() { panic!("the server exited during startup: {status}"); }
        if let Ok(value) = fs::read_to_string(&ready) && let Some(number) = value.strip_suffix('\n') {
            break number.parse::<u16>().unwrap();
        }
        assert!(Instant::now() < deadline, "the server never finished initialization");
        sleep(Duration::from_millis(10)).await;
    };
    let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(10)).build().unwrap();
    let version = format!("http://127.0.0.1:{port}/api/version");
    let response = client.get(&version).send().await.expect("the initialized Host did not serve its version");
    assert_eq!(response.status(), StatusCode::OK, "{version}");
    (child, port)
}

/// Runs `program` in the environment of a test server under `root`.
pub fn command(program: impl AsRef<std::ffi::OsStr>, root: &Path) -> Command {
    let pid = std::process::id();
    let started = stampede::processes::started(pid).unwrap();
    let mut command = Command::new(program);
    #[cfg(unix)]
    let fake = {
        command.env("SHELL", "/bin/bash");
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fake")
    };
    #[cfg(windows)]
    let fake = {
        command.env("USERPROFILE", root.join("home"))
            .env("APPDATA", root.join("home/AppData/Roaming"))
            .env("LOCALAPPDATA", root.join("home/AppData/Local"))
            .env("PYTHONUTF8", "1");
        let fake = root.join("fake-bin");
        fs::create_dir_all(&fake).unwrap();
        let launcher = Path::new(env!("CARGO_BIN_EXE_stampede")).parent().unwrap().join("examples/fake_agent.exe");
        for name in ["claude", "codex", "copilot", "agy", "opencode", "gh"] {
            let target = fake.join(format!("{name}.exe"));
            if !target.exists() { fs::copy(&launcher, target).unwrap(); }
        }
        fake
    };
    let path = env::join_paths(std::iter::once(fake).chain(env::split_paths(&env::var_os("PATH").unwrap()))).unwrap();
    command
        .env("PATH", path)
        .env("HOME", root.join("home"))
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_CACHE_HOME")
        .env_remove("CODEX_HOME")
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("COPILOT_HOME")
        .env_remove("OPENCODE_CLI_PATH")
        .env_remove("OPENCODE_CONFIG")
        .env_remove("OPENCODE_CONFIG_DIR")
        .env_remove("OPENCODE_CONFIG_CONTENT")
        .env_remove("OPENCODE_DB")
        .env_remove("OPENCODE_PASSWORD")
        .env_remove("OPENCODE_SERVER_PASSWORD")
        .env_remove("STAMPEDE_SCRATCH")
        .env_remove("STAMPEDE_CACHE")
        .env_remove("CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING")
        // Keeps tests out of the real login keyring.
        .env("STAMPEDE_GATE_SECRETS", root.join("secrets"))
        .env("STAMPEDE_TEST_ROOT", root)
        .env("STAMPEDE_TEST_OWNER", format!("{pid}:{started}"))
        // Tests run gate builds, which check for Releases; refuse those checks unless a test serves Releases.
        .env("STAMPEDE_RELEASES_URL", "http://127.0.0.1:9/")
        .env("STAMPEDE_AGENT_RELEASES_URL", "http://127.0.0.1:9/");
    command
}

pub async fn listening(port: u16) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while TcpStream::connect(("127.0.0.1", port)).await.is_err() {
        assert!(Instant::now() < deadline, "the server never listened");
        sleep(Duration::from_millis(50)).await;
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if std::thread::panicking() && let Ok(entries) = fs::read_dir(self.root.path().join("data/opencode")) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|extension| extension == "log") {
                    eprintln!("{}:\n{}", path.display(), fs::read_to_string(path.as_path()).unwrap_or_default());
                }
            }
        }
        let _ = self.child.start_kill();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while matches!(self.child.try_wait(), Ok(None)) && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        #[cfg(unix)]
        let _ = std::process::Command::new("python3")
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/check_cleanup.py"))
            .arg(self.root.path())
            .status();
        #[cfg(windows)]
        reboot(self.root.path());
    }
}

pub struct View {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    pub terminal_id: String,
    pub label: String,
    pub running: Vec<String>,
    channel: u32,
    pub terminal: Terminal<'static, 'static>,
}

impl View {
    pub async fn open(port: u16, device_id: &str, terminal_id: Option<&str>) -> Self {
        Self::open_url(&format!("ws://127.0.0.1:{port}/ws"), device_id, terminal_id).await
    }

    pub async fn open_url(url: &str, device_id: &str, terminal_id: Option<&str>) -> Self {
        let (mut socket, _) = connect_async(url).await.unwrap();
        control(&mut socket, json!({ "type": "hello", "deviceId": device_id })).await;
        let hello = next_control(&mut socket, "hello").await;
        let listed = match terminal_id {
            Some(id) => {
                let terminals = hello["terminals"].as_array().unwrap();
                let listed = terminals.iter().find(|terminal| terminal["id"] == id);
                listed.unwrap_or_else(|| panic!("{id} is not listed")).clone()
            }
            None => {
                control(&mut socket, json!({ "type": "project.open", "path": "~" })).await;
                let opened = next_control(&mut socket, "project.opened").await;
                let create = json!({ "type": "terminal.create", "projectId": opened["projectId"] });
                control(&mut socket, create).await;
                let created = timeout(Duration::from_secs(45), next_control(&mut socket, "terminal.created")).await.expect("Terminal creation stalled");
                created["terminal"].clone()
            }
        };
        let attach = json!({ "type": "terminal.attach", "terminalId": listed["id"] });
        control(&mut socket, attach).await;
        let attached = timeout(Duration::from_secs(45), next_control(&mut socket, "terminal.attached")).await.expect("Terminal attachment stalled");
        let mut terminal = Terminal::new(
            attached["cols"].as_u64().unwrap() as u16,
            attached["rows"].as_u64().unwrap() as u16,
        )
        .unwrap();
        terminal.set_scrollback_max_lines(Some(10_000)).unwrap();
        Self {
            socket,
            terminal_id: attached["terminalId"].as_str().unwrap().to_owned(),
            label: listed["label"].as_str().unwrap().to_owned(),
            running: running(&listed),
            channel: attached["channel"].as_u64().unwrap() as u32,
            terminal,
        }
    }

    pub async fn send(&mut self, text: &str) {
        let mut frame = vec![2];
        frame.extend_from_slice(&self.channel.to_be_bytes());
        frame.extend_from_slice(text.as_bytes());
        self.socket.send(Message::Binary(frame.into())).await.unwrap();
    }

    pub async fn close(&mut self) {
        control(&mut self.socket, json!({ "type": "terminal.close", "terminalId": self.terminal_id })).await;
    }

    pub fn text(&self) -> String {
        format(&self.terminal, Format::Plain)
    }

    pub async fn settle(&mut self, until: impl Fn(&str) -> bool) {
        self.wait(|view| until(&view.text())).await;
    }

    pub async fn wait(&mut self, until: impl Fn(&Self) -> bool) {
        self.read_until(|view, idle| idle && until(view)).await;
    }

    pub async fn read_until(&mut self, until: impl Fn(&Self, bool) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            assert!(Instant::now() < deadline, "timed out with label {:?} and screen:\n{}", self.label, self.text());
            match timeout(Duration::from_millis(500), self.socket.next()).await {
                Ok(Some(Ok(Message::Binary(frame)))) => {
                    if frame[0] == 1 && frame[1..5] == self.channel.to_be_bytes() {
                        self.terminal.vt_write(&frame[5..]);
                    }
                }
                Ok(Some(Ok(Message::Text(text)))) => {
                    let message: Value = serde_json::from_str(&text).unwrap();
                    if message["type"] == "terminal.resized" {
                        let cols = message["cols"].as_u64().unwrap() as u16;
                        let rows = message["rows"].as_u64().unwrap() as u16;
                        self.terminal.resize(cols, rows, 0, 0).unwrap();
                    } else if message["type"] == "terminal.attached" && message["terminalId"] == *self.terminal_id {
                        self.channel = message["channel"].as_u64().unwrap() as u32;
                        self.terminal.vt_write(b"\x1bc");
                        let cols = message["cols"].as_u64().unwrap() as u16;
                        let rows = message["rows"].as_u64().unwrap() as u16;
                        self.terminal.resize(cols, rows, 0, 0).unwrap();
                    } else if message["type"] == "terminal.title" && message["terminalId"] == *self.terminal_id {
                        self.label = message["label"].as_str().unwrap().to_owned();
                    } else if message["type"] == "terminals.changed"
                        && let Some(listed) = message["terminals"].as_array().unwrap().iter().find(|terminal| terminal["id"] == *self.terminal_id)
                    {
                        self.running = running(listed);
                    }
                }
                Ok(Some(Ok(_))) => {}
                Ok(other) => panic!("the socket ended: {other:?}"),
                Err(_) => {
                    if until(self, true) { return; }
                    continue;
                }
            }
            if until(self, false) { return; }
        }
    }
}

fn running(terminal: &Value) -> Vec<String> {
    terminal["running"].as_array().into_iter().flatten().map(|command| command.as_str().unwrap().to_owned()).collect()
}

pub async fn control(socket: &mut WebSocketStream<MaybeTlsStream<TcpStream>>, message: Value) {
    socket.send(Message::Text(message.to_string().into())).await.unwrap();
}

pub async fn next_control(socket: &mut WebSocketStream<MaybeTlsStream<TcpStream>>, kind: &str) -> Value {
    loop {
        if let Message::Text(text) = socket.next().await.unwrap().unwrap() {
            let message = untimed(&text);
            if message["type"] == kind {
                return message;
            }
        }
    }
}

/// Reads a message without when each Chat message was sent, which differs on every run.
fn untimed(text: &str) -> Value {
    fn strip(value: &mut Value) {
        match value {
            Value::Object(fields) => {
                if fields.get("kind").is_some_and(|kind| kind == "user" || kind == "text") { fields.remove("at"); }
                fields.values_mut().for_each(strip);
            }
            Value::Array(values) => values.iter_mut().for_each(strip),
            _ => {}
        }
    }
    let mut message = serde_json::from_str(text).unwrap();
    strip(&mut message);
    message
}

/// Waits until the open Project at `root` reports a change, which its watcher does only once it watches the whole tree.
pub async fn watching(socket: &mut WebSocketStream<MaybeTlsStream<TcpStream>>, root: &Path) {
    let started = timeout(Duration::from_secs(60), async {
        loop {
            fs::write(root.join("probe"), "probe").unwrap();
            if let Ok(changed) = timeout(Duration::from_millis(500), next_control(socket, "fs.changed")).await
                && changed["paths"].as_array().unwrap().iter().any(|path| path == "probe")
            {
                break;
            }
        }
    });
    started.await.expect("the watcher never reported the probe");
}

pub async fn next(socket: &mut WebSocketStream<MaybeTlsStream<TcpStream>>) -> Value {
    loop {
        if let Message::Text(text) = socket.next().await.unwrap().unwrap() {
            return untimed(&text);
        }
    }
}

/// Sends `text` to a Chat whose status is `status`, and gathers its statuses and items until it is done again.
pub async fn chat_turn(
    socket: &mut WebSocketStream<MaybeTlsStream<TcpStream>>,
    chat_id: &str,
    status: &Value,
    text: &str,
) -> (Vec<Value>, Vec<Value>) {
    control(socket, json!({ "type": "chat.send", "chatId": chat_id, "text": text })).await;
    let mut statuses = vec![status.clone()];
    let mut items: Vec<Value> = Vec::new();
    timeout(Duration::from_secs(20), async {
        while statuses.len() < 2 || statuses.last().unwrap() != "done" {
            let message = next(socket).await;
            if message["chatId"] != chat_id {
                continue;
            }
            match message["type"].as_str().unwrap() {
                "chat.status" => statuses.push(message["status"].clone()),
                "chat.item" | "chat.append" => apply(&mut items, &message),
                _ => {}
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the turn never ended: {statuses:?} {items:?}"));
    (statuses, items)
}

/// Asks for the whole of an item the Device was sent in brief, and returns it.
pub async fn expand(socket: &mut WebSocketStream<MaybeTlsStream<TcpStream>>, chat_id: &str, index: usize) -> Value {
    control(socket, json!({ "type": "chat.expand", "chatId": chat_id, "index": index })).await;
    loop {
        let message = next_control(socket, "chat.item").await;
        if message["chatId"] == chat_id && message["index"] == index {
            return message["item"].clone();
        }
    }
}

/// Applies a `chat.item` or `chat.append` message to a Chat's items.
pub fn apply(items: &mut Vec<Value>, message: &Value) {
    let index = message["index"].as_u64().unwrap() as usize;
    if message["type"] == "chat.append" {
        let item = &mut items[index];
        let field = if item["kind"] == "command" { "output" } else { "text" };
        item[field] = Value::String(format!("{}{}", item[field].as_str().unwrap(), message["text"].as_str().unwrap()));
        return;
    }
    assert!(index <= items.len(), "{message}");
    match items.get_mut(index) {
        Some(item) => *item = message["item"].clone(),
        None => items.push(message["item"].clone()),
    }
}

/// Closes a Chat and waits until it is unlisted, its record is gone, and nothing it ran is left.
pub async fn close_chat(socket: &mut WebSocketStream<MaybeTlsStream<TcpStream>>, root: &Path, chat_id: &str) {
    control(socket, json!({ "type": "chat.close", "chatId": chat_id })).await;
    timeout(Duration::from_secs(10), async {
        loop {
            let changed = next_control(socket, "chats.changed").await;
            if !changed["chats"].as_array().unwrap().iter().any(|chat| chat["id"] == chat_id) {
                break;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the chat never closed; running: {:?}", leftovers(root)));
    let record = root.join(format!("data/chats/{chat_id}.json"));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let saved = record.try_exists().unwrap();
        #[cfg(unix)]
        let running = leftovers(root);
        #[cfg(windows)]
        let running = chat_leftovers(root, chat_id);
        if !saved && running.is_empty() {
            break;
        }
        assert!(Instant::now() < deadline, "Chat {chat_id} record remains: {saved}, left running: {running:?}");
        sleep(Duration::from_millis(50)).await;
    }
}

#[cfg(windows)]
fn chat_leftovers(root: &Path, chat_id: &str) -> Vec<String> {
    use std::os::windows::fs::MetadataExt;
    let mut running = Vec::new();
    // Session catalogues and Usage probes have no Chat scratch directory.
    if let Ok(entries) = fs::read_dir(root.join("agent-pids").join(chat_id)) {
        for entry in entries {
            let path = entry.unwrap().path();
            let text = fs::read_to_string(&path).unwrap();
            let recorded = fs::metadata(&path).unwrap().last_write_time();
            for pid in text.lines().filter_map(|line| line.parse::<u32>().ok()) {
                // Windows reuses PIDs, so a process that started after the record isn't the agent.
                let started = stampede::processes::started(pid).map(|started| started.parse::<u64>().unwrap());
                if started.is_some_and(|started| started <= recorded) { running.push(format!("agent PID {pid}")); }
            }
        }
    }
    running.extend(leftovers(root).into_iter().filter(|command| command.contains(chat_id)));
    running
}

/// Every process but the server that names the test's root in its command line or runs inside it.
pub fn leftovers(root: &Path) -> Vec<String> {
    processes(root, false).into_iter().map(|(_, cmdline)| cmdline).collect()
}

pub fn without_storage(params: &Value) -> Value {
    let mut params = params.clone();
    if let Some(config) = params.get_mut("config").and_then(Value::as_object_mut) {
        config.remove("shell_environment_policy.set");
        config.remove("sandbox_workspace_write.writable_roots");
    }
    if let Some(policy) = params.get_mut("sandboxPolicy").and_then(Value::as_object_mut) { policy.remove("writableRoots"); }
    params
}

#[cfg(unix)]
pub fn reboot(root: &Path) {
    let mut found = processes(root, true);
    // Kill holders before their children so a dying agent cannot let its holder exit cleanly and remove its socket.
    found.sort_by_key(|(_, cmdline)| !cmdline.contains(" hold"));
    for (pid, _) in found {
        let _ = kill(Pid::from_raw(pid), Signal::SIGKILL);
    }
}

#[cfg(windows)]
pub fn reboot(root: &Path) {
    let mut found = processes(root, true);
    found.sort_by_key(|(_, cmdline)| !cmdline.contains(" hold"));
    for (pid, cmdline) in found {
        let mut command = std::process::Command::new("taskkill");
        command.args(["/PID", &pid.to_string(), "/F"]);
        if !cmdline.contains(" hold ") { command.arg("/T"); }
        let _ = command.stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
}

/// The processes `root`'s server started, with OpenCode's shared daemons only when `daemons`, since they outlive their Chats.
#[cfg(windows)]
fn processes(root: &Path, daemons: bool) -> Vec<(i32, String)> {
    let output = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command",
            "[Console]::OutputEncoding = [Text.UTF8Encoding]::new(); @(Get-CimInstance Win32_Process | Where-Object { $_.CommandLine -and $_.CommandLine.IndexOf($env:STAMPEDE_REBOOT_ROOT, [StringComparison]::OrdinalIgnoreCase) -ge 0 -and $_.Name -in @('stampede.exe', 'claude.exe', 'codex.exe', 'copilot.exe', 'agy.exe', 'opencode.exe', 'gh.exe', 'python.exe') -and ($_.CommandLine -notmatch ' serve ' -or ($env:STAMPEDE_REBOOT_DAEMONS -and $_.CommandLine -like '*opencode* serve *')) } | Select-Object ProcessId,CommandLine) | ForEach-Object { $_ } | ConvertTo-Json -Compress"])
        .env("STAMPEDE_REBOOT_ROOT", root).env("STAMPEDE_REBOOT_DAEMONS", if daemons { "1" } else { "" }).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let values = match serde_json::from_slice::<Value>(&output.stdout) {
        Ok(Value::Array(values)) => values,
        Ok(value) => vec![value],
        Err(_) if output.stdout.iter().all(u8::is_ascii_whitespace) => Vec::new(),
        Err(error) => panic!("{error}: {}", String::from_utf8_lossy(&output.stdout)),
    };
    values.into_iter().filter_map(|value| Some((value["ProcessId"].as_i64()? as i32, value["CommandLine"].as_str()?.to_owned()))).collect()
}

/// The processes `root`'s server started, with OpenCode's shared daemons only when `daemons`, since they outlive their Chats.
#[cfg(unix)]
fn processes(root: &Path, daemons: bool) -> Vec<(i32, String)> {
    let canonical = fs::canonicalize(root).unwrap();
    let root = root.to_str().unwrap();
    stampede::processes::pids()
        .into_iter()
        .filter_map(|pid| {
            let cmdline = stampede::processes::command(pid)?;
            let inside = stampede::processes::cwd(pid).is_some_and(|cwd| cwd.starts_with(&canonical));
            let daemon = daemons && cmdline.contains("opencode serve ");
            ((cmdline.contains(root) || inside) && (!cmdline.contains(" serve ") || daemon)).then_some((pid as i32, cmdline))
        })
        .collect()
}

pub struct Cli {
    pub data_dir: PathBuf,
}

impl Cli {
    pub fn run(&self, cwd: &Path, args: &[&str], stdin: &str) -> Result<String, String> {
        let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_stampede"))
            .args(args)
            .arg("--data-dir")
            .arg(&self.data_dir)
            .current_dir(cwd)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let written = child.stdin.take().unwrap().write_all(stdin.as_bytes());
        let output = child.wait_with_output().unwrap();
        if let Err(error) = written {
            assert!(!output.status.success() && error.kind() == std::io::ErrorKind::BrokenPipe, "{args:?}: {error}");
        }
        let stdout = String::from_utf8(output.stdout).unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        if output.status.success() {
            assert_eq!(stderr, "", "{args:?}");
            Ok(stdout)
        } else {
            assert_eq!(stdout, "", "{args:?}");
            Err(stderr)
        }
    }

    pub fn ok(&self, cwd: &Path, args: &[&str], stdin: &str) -> String {
        self.run(cwd, args, stdin).unwrap_or_else(|error| panic!("{args:?} failed: {error}"))
    }

    pub fn refused(&self, cwd: &Path, args: &[&str], stdin: &str) -> String {
        match self.run(cwd, args, stdin) {
            Ok(output) => panic!("{args:?} succeeded: {output}"),
            Err(error) => error,
        }
    }
}

pub fn git(dir: &Path, args: &[&str]) {
    let mut command = std::process::Command::new("git");
    command.args(["-c", "user.name=stampede", "-c", "user.email=test@stampede.invalid", "-C"]).arg(dir);
    if args.first() == Some(&"clone") {
        command.args(["clone", "--config", "core.autocrlf=false"]).args(&args[1..]);
    } else {
        command.args(args);
    }
    let status = command
        .env("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" })
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
    if args.first() == Some(&"init") && !args.contains(&"--bare") {
        git(dir, &["config", "core.autocrlf", "false"]);
    }
}

pub fn init(root: &Path, name: &str) -> PathBuf {
    let repo = root.join(name);
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "master"]);
    stampede::paths::canonicalize(repo).unwrap()
}

/// Receives the pushes for `browsers`, answering all but one named "stalled".
pub async fn subscribe(server: &Server, browsers: &[&str]) -> mpsc::UnboundedReceiver<(String, Value)> {
    let secret = SecretKey::from_slice(&[7; 32]).unwrap();
    let auth = Auth::clone_from_slice(&[9; 16]);
    let keys = json!({
        "p256dh": Base64UrlUnpadded::encode_string(&secret.public_key().to_sec1_bytes()),
        "auth": Base64UrlUnpadded::encode_string(&auth),
    });
    let (sender, pushes) = mpsc::unbounded_channel();
    let receive = move |extract::Path(browser): extract::Path<String>, body: Bytes| {
        let (secret, auth, sender) = (secret.clone(), auth, sender.clone());
        async move {
            let payload = decrypt(body.to_vec(), &secret, &auth).unwrap();
            let stalled = browser == "stalled";
            sender.send((browser, serde_json::from_slice(&payload).unwrap())).unwrap();
            if stalled { std::future::pending::<()>().await; }
            StatusCode::CREATED
        }
    };
    let endpoint = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = endpoint.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(endpoint, Router::new().route("/{browser}", post(receive))).await });
    let client = reqwest::Client::new();
    for browser in browsers {
        let subscription = json!({
            "browserId": browser,
            "subscription": { "endpoint": format!("http://127.0.0.1:{port}/{browser}"), "keys": keys },
        });
        let response = client
            .post(format!("http://127.0.0.1:{}/api/push/subscribe", server.port))
            .header("content-type", "application/json")
            .body(subscription.to_string())
            .send()
            .await
            .unwrap();
        assert!(response.status().is_success(), "{}", response.status());
    }
    pushes
}

pub async fn pushed(pushes: &mut mpsc::UnboundedReceiver<(String, Value)>) -> (String, Value) {
    timeout(Duration::from_secs(10), pushes.recv()).await.expect("no push arrived").unwrap()
}

#[cfg(windows)]
pub fn fake_program(bin: &Path, name: &str) {
    let launcher = Path::new(env!("CARGO_BIN_EXE_stampede")).parent().unwrap().join("examples/fake_agent.exe");
    fs::copy(launcher, bin.join(format!("{name}.exe"))).unwrap();
}
