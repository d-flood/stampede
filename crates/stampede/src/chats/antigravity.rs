use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    io,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};

use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, Command},
    sync::{mpsc::{self, UnboundedReceiver, UnboundedSender}, oneshot},
    time::timeout,
};
use uuid::Uuid;

use crate::{
    ipc::{self, OwnedWriteHalf},
    processes::AgentChild as Child,
};

use super::{
    AgentCommand, Answer, Builtin, CLOSING, Capabilities, Chat, Choice, CommandStatus, Context, Driver, Event, Image, Item,
    Notice, Phase, Request, RequestKind, NativeSession, Settings, Status, Tokens, ToolCall, ToolKind, delegation,
    holder::{self, Frames},
    html,
    protocol::{self, Message},
    questions, relative, shell, terminal_tools, unified, agent_words,
};
use crate::{
    config::{Agent, AgentSettings},
    usage::{Group, Reading, Window},
};

const RPC_TIMEOUT: Duration = Duration::from_secs(30);
const UNSOLICITED_AFTER_USAGE: Duration = Duration::from_millis(500);
const UNSOLICITED_IDLE: Duration = Duration::from_secs(3);
const UNSOLICITED_QUIET: Duration = Duration::from_secs(30);
const SWARM_OUTPUT_CHARS: usize = 4_000;
const SIGN_IN: &str = "Google Antigravity isn't signed in. Open Settings → Agents and sign in with Google.";
const AUTH_REQUIRED: i64 = -32000;
const ASK_SETTINGS: &str = r#"{"agentMode":"","toolPermission":"strict","permissions":{"deny":["read_file(*)","write_file(*)","command(*)","read_url(*)","execute_url(*)","download_url(*)","mcp(*)"]}}"#;

pub struct Antigravity {
    requests: UnboundedSender<Action>,
}

enum Action {
    Send(String, Vec<Image>),
    Retry,
    Interrupt,
    Answer(String, Answer),
    Run(Builtin),
    Delegated(Item),
    Close,
    Shell(String, Option<Vec<String>>),
}

enum Pending {
    Send(String, Vec<Image>),
    Action(Action),
}

impl Pending {
    fn turn(&self) -> bool {
        matches!(self, Self::Send(..))
    }
}

impl Driver for Antigravity {
    fn send(&self, text: &str, images: &[Image]) { let _ = self.requests.send(Action::Send(text.to_owned(), images.to_vec())); }
    fn retry(&self) { let _ = self.requests.send(Action::Retry); }
    fn interrupt(&self) { let _ = self.requests.send(Action::Interrupt); }
    fn answer(&self, id: &str, answer: Answer) { let _ = self.requests.send(Action::Answer(id.to_owned(), answer)); }
    fn run(&self, builtin: Builtin) { let _ = self.requests.send(Action::Run(builtin)); }
    fn delegated(&self, item: Item) { let _ = self.requests.send(Action::Delegated(item)); }
    fn close(&self) { let _ = self.requests.send(Action::Close); }
    fn shell(&self, command: &str, setting: Option<Vec<String>>) { let _ = self.requests.send(Action::Shell(command.to_owned(), setting)); }
    fn checkpoint(&self, _index: usize, reply: oneshot::Sender<Option<String>>) { let _ = reply.send(None); }
}

enum Transport {
    Direct { child: Child, stdin: ChildStdin },
    Held { writer: OwnedWriteHalf, closed: oneshot::Receiver<()> },
}

struct Connection {
    transport: Transport,
    incoming: UnboundedReceiver<Value>,
    next: u64,
    append_system_prompt: bool,
}

impl Connection {
    async fn open(cwd: &Path, env: &BTreeMap<String, String>, full_access: bool, readable: &[PathBuf]) -> io::Result<Self> {
        let mut command = Command::new(crate::programs::resolve(&executable(env), env.get("PATH").map(String::as_str)));
        command.arg("acp");
        for directory in readable { command.arg("--add-dir").arg(directory); }
        if full_access { command.arg("--dangerously-skip-permissions"); }
        command.current_dir(cwd).envs(env)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = crate::processes::spawn_agent_async(&mut command)
            .map_err(|error| match error.kind() {
                io::ErrorKind::NotFound => io::Error::new(error.kind(), "Google Antigravity isn't installed. Open Settings → Agents to set it up."),
                _ => io::Error::new(error.kind(), format!("Cannot start Google Antigravity: {error}")),
            })?;
        let (stdin, stdout) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
        let (sender, incoming) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Ok(message) = serde_json::from_str::<Value>(&line) && sender.send(message).is_err() { break; }
            }
        });
        let mut connection = Self { transport: Transport::Direct { child, stdin }, incoming, next: 0, append_system_prompt: false };
        if let Err(error) = connection.initialize().await {
            connection.close().await;
            return Err(error);
        }
        Ok(connection)
    }

    async fn open_held(data_dir: &Path, chat_id: &str, cwd: &Path, env: &BTreeMap<String, String>, full_access: bool, readable: &[PathBuf]) -> io::Result<Self> {
        // Unit tests run inside the test harness binary, which does not accept `hold-chat`.
        if cfg!(test) {
            return Self::open(cwd, env, full_access, readable).await;
        }
        let program = resolved_executable(env)?;
        let _ = ipc::remove(&holder::socket_path(data_dir, chat_id));
        let mut command = vec![program.into_os_string(), "acp".into()];
        for directory in readable {
            command.push("--add-dir".into());
            command.push(directory.as_os_str().to_owned());
        }
        if full_access { command.push("--dangerously-skip-permissions".into()); }
        let variables = env.iter().map(|(name, value)| (name.as_str(), value.as_str()));
        holder::spawn(data_dir, chat_id, cwd, variables, command).await?;
        let (frames, writer, _) = holder::connect(data_dir, chat_id).await?;
        let mut connection = Self::from_held(frames, writer, 0);
        if let Err(error) = connection.initialize().await {
            connection.close().await;
            return Err(error);
        }
        Ok(connection)
    }

    fn from_held(mut frames: Frames, writer: OwnedWriteHalf, next: u64) -> Self {
        let (sender, incoming) = mpsc::unbounded_channel();
        let (done, closed) = oneshot::channel();
        tokio::spawn(async move {
            while let Some(Ok(frame)) = frames.next().await {
                if let Ok(Some(Message::Line(line))) = protocol::decode(&frame)
                    && let Ok(message) = serde_json::from_slice::<Value>(&line)
                    && sender.send(message).is_err()
                {
                    break;
                }
            }
            let _ = done.send(());
        });
        Self { transport: Transport::Held { writer, closed }, incoming, next, append_system_prompt: false }
    }

    async fn initialize(&mut self) -> io::Result<()> {
        let initialize = json!({
            "protocolVersion": 1,
            "clientCapabilities": { "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false },
            "clientInfo": { "name": "Stampede", "version": env!("CARGO_PKG_VERSION") },
        });
        let result = self.call("initialize", initialize, &mut Vec::new()).await?;
        self.append_system_prompt = result["agentCapabilities"]["_meta"]["antigravity"]["systemPrompt"]["append"] == true;
        Ok(())
    }

    async fn write(&mut self, mut message: Value) -> io::Result<()> {
        message["jsonrpc"] = json!("2.0");
        let line = serde_json::to_vec(&message)?;
        match &mut self.transport {
            Transport::Direct { stdin, .. } => {
                let mut line = line;
                line.push(b'\n');
                stdin.write_all(&line).await?;
                stdin.flush().await
            }
            Transport::Held { writer, .. } => {
                writer.write_all(&protocol::encode(&Message::Input(line))).await
            }
        }
    }

    async fn request(&mut self, method: &str, params: Value) -> io::Result<u64> {
        let id = self.next;
        self.next += 1;
        self.write(json!({ "id": id, "method": method, "params": params })).await?;
        Ok(id)
    }

    async fn notify(&mut self, method: &str, params: Value) -> io::Result<()> {
        self.write(json!({ "method": method, "params": params })).await
    }

    async fn respond(&mut self, id: Value, result: Value) -> io::Result<()> {
        self.write(json!({ "id": id, "result": result })).await
    }

    /// Marks for a later replay where a turn ended that agy never reports ending.
    async fn turn_ended(&mut self) {
        if let Transport::Held { writer, .. } = &mut self.transport {
            let _ = writer.write_all(&protocol::encode(&Message::TurnEnded)).await;
        }
    }

    /// Waits for the answer to `method`, keeping whatever arrives meanwhile in `held`.
    async fn call(&mut self, method: &str, params: Value, held: &mut Vec<Value>) -> io::Result<Value> {
        let id = self.request(method, params).await?;
        self.await_response(id, method, held).await
    }

    async fn await_response(&mut self, id: u64, method: &str, held: &mut Vec<Value>) -> io::Result<Value> {
        timeout(RPC_TIMEOUT, async {
            loop {
                let mut message = self.incoming.recv().await.ok_or_else(|| io::Error::other(format!("Google Antigravity stopped during {method}")))?;
                if response(&message) == Some(id) {
                    return match message.get("error") {
                        Some(error) => Err(failure(error)),
                        None => Ok(message["result"].take()),
                    };
                }
                held.push(message);
            }
        }).await.map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "Google Antigravity took too long to respond"))?
    }

    async fn close(self) {
        match self.transport {
            Transport::Direct { mut child, .. } => { let _ = child.kill().await; }
            Transport::Held { mut writer, closed } => {
                let _ = writer.write_all(&protocol::encode(&Message::Hangup)).await;
                let _ = timeout(holder::RELEASED, closed).await;
            }
        }
    }
}

fn executable(env: &BTreeMap<String, String>) -> String {
    env.get("AGY_CLI_PATH").cloned().or_else(|| std::env::var("AGY_CLI_PATH").ok()).unwrap_or_else(|| "agy".to_owned())
}

fn resolved_executable(env: &BTreeMap<String, String>) -> io::Result<PathBuf> {
    let name = executable(env);
    let path = env.get("PATH").map(String::as_str);
    let resolved = crate::programs::resolve(&name, path);
    #[cfg(unix)]
    let found = crate::install::find_program(&resolved.to_string_lossy(), path).is_some();
    #[cfg(windows)]
    let found = resolved.is_file();
    if !found {
        return Err(io::Error::new(io::ErrorKind::NotFound, "Google Antigravity isn't installed. Open Settings → Agents to set it up."));
    }
    Ok(resolved)
}

fn response(message: &Value) -> Option<u64> {
    if message.get("method").is_some() { None } else { message["id"].as_u64() }
}

fn failure(error: &Value) -> io::Error {
    if error["code"].as_i64() == Some(AUTH_REQUIRED) {
        return io::Error::new(io::ErrorKind::PermissionDenied, SIGN_IN);
    }
    io::Error::other(format!("Google Antigravity: {}", error["message"].as_str().unwrap_or("the request failed")))
}

fn values(options: &[Value], id: &str) -> Vec<Value> {
    let Some(option) = options.iter().find(|option| option["id"] == id) else { return Vec::new() };
    option["options"].as_array().into_iter().flatten()
        .flat_map(|entry| entry["options"].as_array().cloned().unwrap_or_else(|| vec![entry.clone()]))
        .collect()
}

fn current(options: &[Value], id: &str) -> Option<String> {
    options.iter().find(|option| option["id"] == id)?["currentValue"].as_str().map(str::to_owned)
}

/// Reads each quota group's 5h and weekly limits with agy's `/quota`, which makes no model call.
pub async fn usage(env: &BTreeMap<String, String>) -> io::Result<Vec<Reading>> {
    let output = Command::new(crate::programs::resolve(&executable(env), env.get("PATH").map(String::as_str))).args(["-p", "/quota", "--output-format", "json"]).envs(env).current_dir(crate::home())
        .stdin(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true).output().await?;
    if !output.status.success() {
        return Err(io::Error::other(format!("agy /quota exited with {}", output.status)));
    }
    let quota: Value = serde_json::from_slice(&output.stdout)?;
    Ok(quota["command"]["data"]["groups"].as_array().into_iter().flatten().flat_map(|group| {
        group["buckets"].as_array().into_iter().flatten().filter_map(|bucket| {
            let window = match bucket["window"].as_str()? { "5h" => Window::FiveHour, "weekly" => Window::Weekly, _ => return None };
            let mut reading = Reading::new(Agent::Antigravity, window, 1.0 - bucket["remaining_fraction"].as_f64()?, bucket["reset_time"].as_str().and_then(super::epoch_ms));
            let id = bucket["id"].as_str()?;
            let short = if id.starts_with("gemini-argon") { "argon" } else if id.starts_with("gemini") { "gemini" } else { "other" };
            reading.group = Some(Group { name: group["name"].as_str()?.to_owned(), short: short.to_owned() });
            Some(reading)
        })
    }).collect())
}

pub async fn ask(env: &BTreeMap<String, String>, model: Option<&str>, effort: Option<&str>, prompt: &str) -> io::Result<String> {
    let isolated = tempfile::tempdir()?;
    let mut child = Command::new(crate::programs::resolve(&executable(env), env.get("PATH").map(String::as_str)))
        .args(["--input-format", "stream-json", "--output-format", "stream-json", "--disable-slash-commands", "--settings", ASK_SETTINGS])
        .args(model.into_iter().flat_map(|model| ["--model", model]))
        .args(effort.into_iter().flat_map(|effort| ["--effort", effort]))
        .envs(env)
        .current_dir(isolated.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut stderr = child.stderr.take().unwrap();
    let errors = tokio::spawn(async move {
        let mut text = String::new();
        let _ = tokio::io::AsyncReadExt::read_to_string(&mut stderr, &mut text).await;
        text
    });
    let mut stdin = child.stdin.take().unwrap();
    let question = json!({ "event": "user", "message": { "content": prompt } });
    let _ = stdin.write_all(format!("{question}\n").as_bytes()).await;
    drop(stdin);
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    while let Some(line) = lines.next_line().await? {
        let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
        if message["event"] != "result" {
            continue;
        }
        let result = &message["result"];
        if result["status"] == "SUCCESS" {
            return Ok(result["response"].as_str().unwrap_or_default().trim().to_owned());
        }
        let reason = result["error"].as_str().or(result["status"].as_str()).unwrap_or("Google Antigravity failed").trim().to_owned();
        return Err(io::Error::other(reason));
    }
    let errors = errors.await.unwrap_or_default();
    Err(io::Error::other(Some(errors.trim()).filter(|errors| !errors.is_empty()).unwrap_or("Google Antigravity ended without answering").to_owned()))
}

pub fn model_choice(model: &Value) -> Option<Choice> {
    let value = model["value"].as_str()?;
    let label = model["name"].as_str().unwrap_or(value);
    Some(Choice { value: value.to_owned(), label: label.to_owned(), detail: None })
}

pub async fn options(cwd: &Path, env: &BTreeMap<String, String>, settings: &AgentSettings) -> io::Result<(Vec<Value>, AgentSettings)> {
    let connection = Connection::open(cwd, env, false, &[]).await?;
    let mut connection = connection;
    let result = connection.call("session/new", json!({ "cwd": cwd, "mcpServers": [] }), &mut Vec::new()).await.map(|session| {
        let options = session["configOptions"].as_array().cloned().unwrap_or_default();
        let efforts: Vec<Value> = values(&options, "thought_level").iter().map(|effort| effort["value"].clone()).collect();
        let models = values(&options, "model").into_iter().map(|model| json!({ "value": model["value"], "name": model["name"], "efforts": efforts })).collect();
        let chosen = AgentSettings {
            model: settings.model.clone().or_else(|| current(&options, "model")),
            effort: settings.effort.clone().or_else(|| current(&options, "thought_level")),
            mode: settings.mode.clone(),
            ..AgentSettings::default()
        };
        (models, chosen)
    });
    connection.close().await;
    result
}

pub(super) struct Catalogue(Connection);

impl Catalogue {
    pub(super) async fn open(cwd: &Path, env: &BTreeMap<String, String>) -> io::Result<Self> {
        Ok(Self(Connection::open(cwd, env, false, &[]).await?))
    }

    pub(super) async fn list(&mut self) -> io::Result<Vec<NativeSession>> {
        let mut sessions = Vec::new();
        let mut params = json!({});
        let mut cursors = HashSet::new();
        loop {
            let mut page = self.0.call("session/list", params.clone(), &mut Vec::new()).await?;
            let listed = page["sessions"].as_array().ok_or_else(|| io::Error::other("Missing Antigravity Session list"))?;
            for session in listed {
                let Some(title) = session["title"].as_str().filter(|title| !title.is_empty()) else { continue };
                let (Some(id), Some(cwd), Some(updated)) = (session["sessionId"].as_str(), session["cwd"].as_str(), session["updatedAt"].as_str().and_then(super::epoch_ms)) else {
                    return Err(io::Error::other("Incomplete Antigravity Session metadata"));
                };
                sessions.push(NativeSession::new(cwd, id, title, updated));
            }
            if page["nextCursor"].is_null() { return Ok(sessions); }
            let cursor = page["nextCursor"].as_str().ok_or_else(|| io::Error::other("Invalid Antigravity Session cursor"))?;
            if !cursors.insert(cursor.to_owned()) { return Err(io::Error::other("Repeated Antigravity Session cursor")); }
            params["cursor"] = page["nextCursor"].take();
        }
    }

    pub(super) async fn snapshot(&mut self, session: &str, cwd: &Path, data: &Path) -> io::Result<Vec<Item>> {
        let mut held = Vec::new();
        self.0.call("session/load", json!({ "sessionId": session, "cwd": cwd, "mcpServers": [] }), &mut held).await?;
        let (events, received) = mpsc::unbounded_channel();
        drop(received);
        let mut transcript = Transcript::new(data, cwd, events, Settings::default());
        for message in held {
            if message["method"] == "session/update" && message["params"]["sessionId"] == session {
                transcript.update(&message["params"]["update"], true, Some(session));
            } else if message.get("id").is_some() && message.get("method").is_some() {
                return Err(io::Error::other("Unexpected request during Antigravity history replay"));
            }
        }
        transcript.stop_commands();
        transcript.finish();
        for item in &mut transcript.items {
            super::transform_item(data, cwd, item);
            item.trim_snapshot();
        }
        Ok(transcript.items)
    }

    pub(super) async fn close(self) { self.0.close().await; }
}

/// Opens the Chat's conversation, showing in the Chat why agy could not, so that the user can fix it and send again.
pub async fn start(data_dir: &Path, chat: &Chat, env: &BTreeMap<String, String>) -> (Antigravity, UnboundedReceiver<Event>) {
    let (events, received) = mpsc::unbounded_channel();
    let (requests, actions) = mpsc::unbounded_channel();
    let (progress, shells) = mpsc::unbounded_channel();
    let mut transcript = Transcript::new(data_dir, &chat.cwd, events, chat.settings.clone());
    if let Some(tokens) = chat.tokens { transcript.tokens = tokens; }
    transcript.capabilities.modes = Agent::Antigravity.modes().iter().map(|mode| Choice::mode(mode)).collect();
    let mut live = Live {
        data_dir: data_dir.to_owned(), chat_id: chat.id.clone(), routing: html::routing(chat), env: env.clone(), connection: None, session: chat.agent_session.clone(),
        loaded: false, full_access: false, prompts: HashSet::new(), unsolicited: false, settle: None, interrupting: false,
        permissions: HashMap::new(), progress, transcript,
    };
    if chat.agent_session.is_some() {
        live.open(chat.status != Status::Done, &chat.shell_context).await;
        tokio::spawn(live.drive(actions, shells, false));
    } else {
        // A restored Chat that was still starting lost its early prompts.
        if chat.status != Status::Done { live.transcript.status(Status::Done); }
        live.transcript.restore_shell_context(&chat.shell_context);
        live.transcript.report_settings();
        tokio::spawn(live.drive(actions, shells, true));
    }
    (Antigravity { requests }, received)
}

/// Reattaches to an Antigravity Chat whose `agy acp` holder outlived a Stampede restart.
pub async fn reattach(data_dir: &Path, chat: &Chat, env: &BTreeMap<String, String>) -> io::Result<(Antigravity, UnboundedReceiver<Event>)> {
    let (mut frames, writer, buffered) = holder::connect(data_dir, &chat.id).await?;
    let (events, received) = mpsc::unbounded_channel();
    let (requests, actions) = mpsc::unbounded_channel();
    let (progress, shells) = mpsc::unbounded_channel();
    let mut transcript = Transcript::new(data_dir, &chat.cwd, events, chat.settings.clone());
    if let Some(tokens) = chat.tokens { transcript.tokens = tokens; }
    transcript.capabilities.modes = Agent::Antigravity.modes().iter().map(|mode| Choice::mode(mode)).collect();
    transcript.replaying = true;
    let mut live = Live {
        data_dir: data_dir.to_owned(), chat_id: chat.id.clone(), routing: html::routing(chat), env: env.clone(), connection: None, session: chat.agent_session.clone(),
        loaded: false, full_access: chat.settings.chosen.mode.as_deref() == Some("full-access"), prompts: HashSet::new(), unsolicited: false, settle: None, interrupting: false,
        permissions: HashMap::new(), progress, transcript,
    };
    let mut state = ReplayState::default();
    for _ in 0..buffered {
        let frame = frames.next().await.ok_or(io::ErrorKind::UnexpectedEof)??;
        let (line, input) = match protocol::decode(&frame)? {
            Some(Message::Line(line)) => (line, false),
            Some(Message::Input(line)) => (line, true),
            Some(Message::TurnEnded) => { live.close_turn(); continue }
            _ => continue,
        };
        if let Ok(message) = serde_json::from_slice::<Value>(&line) {
            live.replay_frame(input, message, &mut state);
        }
    }
    let mut connection = Connection::from_held(frames, writer, state.next);
    if let Some(id) = state.open_pending {
        let mut held = Vec::new();
        if let Ok(result) = connection.await_response(id, if state.saw_load { "session/load" } else { "session/new" }, &mut held).await {
            held.push(json!({ "id": id, "result": result }));
            for message in held { live.replay_frame(false, message, &mut state); }
        }
    }
    // Without a Session no turn can be running, so a fresh agy loses nothing.
    if !live.loaded {
        connection.close().await;
        return Ok(start(data_dir, chat, env).await);
    }
    live.connection = Some(connection);
    live.transcript.replaying = false;
    for index in 0..live.transcript.items.len() { live.transcript.changed(index); }
    let tokens = if state.saw_load {
        Tokens {
            input: live.transcript.tokens.input.max(state.replayed_tokens.input),
            output: live.transcript.tokens.output.max(state.replayed_tokens.output),
        }
    } else {
        state.replayed_tokens
    };
    if tokens.input > 0 || tokens.output > 0 {
        live.transcript.tokens = tokens;
        let _ = live.transcript.events.send(Event::Meters(None, Some(tokens)));
    }
    if let Some(session) = live.session.clone() && chat.agent_session.as_deref() != Some(session.as_str()) {
        let _ = live.transcript.events.send(Event::Session(session));
    }
    live.transcript.restore_shell_context(&chat.shell_context);
    for request in state.pending_requests {
        let _ = live.transcript.events.send(Event::Request(request));
    }
    let status = if !live.permissions.is_empty() {
        Status::Waiting
    } else if !live.prompts.is_empty() || live.unsolicited {
        Status::Working
    } else {
        Status::Done
    };
    live.transcript.status(status);
    // Opening applies the Chat's settings before any prompt, so a restart may have cut that short.
    if state.prompted { live.transcript.report_settings(); } else { live.apply(chat.settings.chosen.clone()).await; }
    tokio::spawn(live.drive(actions, shells, false));
    Ok((Antigravity { requests }, received))
}

async fn establish(
    cwd: PathBuf,
    data_dir: PathBuf,
    chat_id: String,
    routing: String,
    env: BTreeMap<String, String>,
    full_access: bool,
    session: Option<String>,
) -> io::Result<(Connection, Value, Vec<Value>)> {
    let mut connection = Connection::open_held(&data_dir, &chat_id, &cwd, &env, full_access, &super::readable(&data_dir, &env)).await?;
    let config = html::config(&data_dir, &chat_id);
    let servers = json!([{ "name": html::SERVER, "command": config["command"], "args": config["args"], "env": [] }]);
    let mut params = json!({ "cwd": cwd, "mcpServers": servers });
    if connection.append_system_prompt {
        params["_meta"] = json!({ "antigravity": { "systemPrompt": { "append": routing } } });
    }
    let method = if let Some(session) = session {
        params["sessionId"] = json!(session);
        "session/load"
    } else {
        "session/new"
    };
    let mut held = Vec::new();
    match connection.call(method, params, &mut held).await {
        Ok(opened) => Ok((connection, opened, held)),
        Err(error) => { connection.close().await; Err(error) }
    }
}

#[derive(Default)]
struct ReplayState {
    next: u64,
    sent: HashMap<u64, Sent>,
    loading: Option<u64>,
    open_pending: Option<u64>,
    prompted: bool,
    pending_requests: Vec<Request>,
    replayed_tokens: Tokens,
    saw_load: bool,
}

enum Sent {
    Open { load: bool },
    Prompt,
    SetOption { id: String, value: String },
    SetMode { mode: String },
}

struct Live {
    data_dir: PathBuf,
    chat_id: String,
    routing: String,
    env: BTreeMap<String, String>,
    connection: Option<Connection>,
    session: Option<String>,
    /// Whether this driver has shown the session's history, so a reconnect skips its replay.
    loaded: bool,
    full_access: bool,
    prompts: HashSet<u64>,
    /// True when agy streamed updates without an open `session/prompt`, such as a background-task wakeup.
    unsolicited: bool,
    settle: Option<tokio::time::Instant>,
    interrupting: bool,
    permissions: HashMap<String, (Value, Vec<Value>)>,
    progress: UnboundedSender<shell::Progress>,
    transcript: Transcript,
}

impl Live {
    async fn open(&mut self, unfinished: bool, shell_context: &[String]) {
        if let Err(error) = self.connect().await { self.transcript.error(error.to_string()); }
        self.transcript.capabilities.ready = true;
        self.transcript.stop_commands();
        if unfinished {
            self.transcript.push(Item::interrupted());
            let _ = self.transcript.events.send(Event::Recoverable);
        }
        self.transcript.finish();
        self.transcript.restore_shell_context(shell_context);
        self.transcript.report_settings();
    }

    async fn drive(mut self, mut actions: UnboundedReceiver<Action>, mut shells: UnboundedReceiver<shell::Progress>, connect: bool) {
        let mut open = true;
        if connect {
            match self.connect_background(&mut actions, &mut shells).await {
                Some(pending) => {
                    let mut pending = VecDeque::from(pending);
                    while let Some(item) = pending.pop_front() {
                        let result = match item {
                            Pending::Send(text, images) => match self.connect().await {
                                Ok(()) => self.dispatch_send(text, images).await,
                                Err(error) => Err(error),
                            },
                            Pending::Action(action) => self.act(action).await,
                        };
                        match result {
                            Ok(()) => {}
                            Err(error) if pending.iter().any(Pending::turn) => self.transcript.error(error.to_string()),
                            Err(error) => self.fail(error.to_string()).await,
                        }
                    }
                }
                None => open = false,
            }
        }
        while open {
            tokio::select! {
                action = actions.recv() => match action {
                    Some(Action::Close) | None => break,
                    Some(action) => if let Err(error) = self.act(action).await { self.fail(error.to_string()).await; },
                },
                message = next(&mut self.connection) => match message {
                    Some(message) => self.handle(message, false).await,
                    None => {
                        if let Some(connection) = self.connection.take() { connection.close().await; }
                        self.prompts.clear();
                        self.unsolicited = false;
                        self.fail("Google Antigravity stopped unexpectedly.".to_owned()).await;
                    }
                },
                _ = until(self.settle) => self.end_turn().await,
                Some(progress) = shells.recv() => self.transcript.shell_progress(progress),
            }
        }
        self.transcript.stop_shells();
        self.cancel_permissions().await;
        if let Some(mut connection) = self.connection.take() {
            if let (false, Some(session)) = (self.prompts.is_empty(), &self.session) {
                let _ = timeout(CLOSING, connection.notify("session/cancel", json!({ "sessionId": session }))).await;
            }
            connection.close().await;
        }
        self.transcript.stop_commands();
        self.transcript.finish();
    }

    /// Connects a fresh Chat off the creation path, holding the actions that arrive meanwhile.
    async fn connect_background(&mut self, actions: &mut UnboundedReceiver<Action>, shells: &mut UnboundedReceiver<shell::Progress>) -> Option<Vec<Pending>> {
        let full_access = self.transcript.settings.chosen.mode.as_deref() == Some("full-access");
        let connecting = establish(
            self.transcript.cwd.clone(), self.data_dir.clone(), self.chat_id.clone(), self.routing.clone(),
            self.env.clone(), full_access, self.session.clone(),
        );
        tokio::pin!(connecting);
        let mut pending = Vec::new();
        let established = loop {
            tokio::select! {
                result = &mut connecting => break result,
                action = actions.recv() => if !self.early(action, &mut pending).await { return None },
                Some(progress) = shells.recv() => self.transcript.shell_progress(progress),
            }
        };
        match established {
            Ok((connection, opened, held)) => {
                self.attach(connection, full_access, opened, held).await;
                // Applying the Rig's settings doesn't read actions, so a Stop or Close may be waiting.
                while let Ok(action) = actions.try_recv() {
                    if !self.early(Some(action), &mut pending).await { return None }
                }
                if pending.iter().any(Pending::turn) { let _ = self.transcript.events.send(Event::Activity(None)); }
            }
            Err(error) => {
                self.transcript.error(error.to_string());
                if pending.iter().any(Pending::turn) {
                    pending.retain(|item| !item.turn());
                    self.end_turn().await;
                }
                self.transcript.capabilities.ready = true;
                self.transcript.report_settings();
            }
        }
        Some(pending)
    }

    /// Handles an action that arrives before agy is ready, giving false on Close.
    async fn early(&mut self, action: Option<Action>, pending: &mut Vec<Pending>) -> bool {
        match action {
            Some(Action::Close) | None => return false,
            Some(Action::Shell(command, setting)) => self.transcript.run_shell(command, setting.as_deref(), &self.progress, &self.env),
            Some(Action::Delegated(item)) => self.transcript.delegated(item),
            Some(Action::Send(text, images)) => self.queue_send(pending, text, images),
            Some(Action::Retry) => if let Some((text, images)) = self.transcript.last_input.clone() {
                self.queue_send(pending, text, images);
            },
            Some(Action::Interrupt) => {
                self.transcript.stop_shells();
                if pending.iter().any(Pending::turn) {
                    pending.retain(|item| !item.turn());
                    self.interrupting = true;
                    self.end_turn().await;
                }
            }
            Some(Action::Run(Builtin::Mode(mode))) if Agent::Antigravity.modes().contains(&mode.as_str()) && !pending.iter().any(Pending::turn) => {
                self.transcript.settings.chosen.mode = Some(mode.clone());
                self.transcript.report_settings();
                pending.push(Pending::Action(Action::Run(Builtin::Mode(mode))));
            }
            Some(action) => pending.push(Pending::Action(action)),
        }
        true
    }

    fn queue_send(&mut self, pending: &mut Vec<Pending>, text: String, images: Vec<Image>) {
        self.record_send(&text, &images);
        let _ = self.transcript.events.send(Event::Activity(Some("Starting…".to_owned())));
        pending.push(Pending::Send(text, images));
    }

    async fn fail(&mut self, text: String) {
        self.transcript.error(text);
        if self.prompts.is_empty() && !self.unsolicited { self.end_turn().await; }
    }

    async fn connect(&mut self) -> io::Result<()> {
        if self.connection.is_some() { return Ok(()); }
        let full_access = self.transcript.settings.chosen.mode.as_deref() == Some("full-access");
        let (connection, opened, held) = establish(
            self.transcript.cwd.clone(), self.data_dir.clone(), self.chat_id.clone(), self.routing.clone(),
            self.env.clone(), full_access, self.session.clone(),
        ).await?;
        self.attach(connection, full_access, opened, held).await;
        Ok(())
    }

    async fn attach(&mut self, connection: Connection, full_access: bool, opened: Value, held: Vec<Value>) {
        if let Some(session) = opened["sessionId"].as_str() {
            self.session = Some(session.to_owned());
            let _ = self.transcript.events.send(Event::Session(session.to_owned()));
        }
        self.connection = Some(connection);
        self.full_access = full_access;
        if !self.loaded {
            for message in held { self.handle(message, true).await; }
            self.transcript.delegations = None;
        }
        self.loaded = true;
        let chosen = self.transcript.settings.chosen.clone();
        self.transcript.configure(&opened);
        self.apply(chosen).await;
    }

    /// Brings agy's model, effort and mode in line with the Chat's.
    async fn apply(&mut self, chosen: AgentSettings) {
        self.transcript.settings.chosen.mode = chosen.mode.clone();
        for (id, value) in [("model", chosen.model), ("thought_level", chosen.effort)] {
            if let Some(value) = value && current(&self.transcript.options, id).as_ref() != Some(&value)
                && let Err(error) = self.set_option(id, &value).await
            {
                self.transcript.error(error.to_string());
            }
        }
        let mode = agy_mode(chosen.mode.as_deref());
        if self.transcript.mode.as_deref() != Some(mode) && let Err(error) = self.set_mode(mode).await {
            self.transcript.error(error.to_string());
        }
        self.transcript.report_settings();
    }

    async fn call(&mut self, method: &str, mut params: Value) -> io::Result<Value> {
        let session = self.session.clone().ok_or_else(|| io::Error::other("Google Antigravity has no conversation yet"))?;
        let connection = self.connection.as_mut().ok_or_else(|| io::Error::other("Google Antigravity isn't running"))?;
        params["sessionId"] = json!(session);
        let mut held = Vec::new();
        let result = connection.call(method, params, &mut held).await;
        for message in held { self.handle(message, false).await; }
        result
    }

    async fn set_option(&mut self, id: &str, value: &str) -> io::Result<()> {
        let result = self.call("session/set_config_option", json!({ "configId": id, "value": value })).await?;
        match result["configOptions"].as_array() {
            Some(options) => self.transcript.options = options.clone(),
            None => if let Some(option) = self.transcript.options.iter_mut().find(|option| option["id"] == id) { option["currentValue"] = json!(value); },
        }
        self.transcript.adopt_options();
        Ok(())
    }

    async fn set_mode(&mut self, mode: &str) -> io::Result<()> {
        self.call("session/set_mode", json!({ "modeId": mode })).await?;
        self.transcript.mode = Some(mode.to_owned());
        Ok(())
    }

    async fn act(&mut self, action: Action) -> io::Result<()> {
        match action {
            Action::Send(text, images) => self.send(text, images).await,
            Action::Retry => {
                self.connect().await?;
                match self.transcript.last_input.clone() {
                    Some((text, images)) => self.send(text, images).await,
                    None => { self.transcript.finish(); Ok(()) }
                }
            }
            Action::Interrupt => {
                self.transcript.stop_shells();
                self.cancel_permissions().await;
                if let (true, Some(session), Some(connection)) = (!self.prompts.is_empty() || self.unsolicited, &self.session, &mut self.connection) {
                    self.interrupting = true;
                    connection.notify("session/cancel", json!({ "sessionId": session })).await?;
                    if self.prompts.is_empty() { self.end_turn().await; }
                }
                Ok(())
            }
            Action::Answer(id, answer) => self.answer(&id, answer).await,
            Action::Run(builtin) => self.run(builtin).await,
            Action::Delegated(item) => { self.transcript.delegated(item); Ok(()) }
            Action::Shell(command, setting) => { self.transcript.run_shell(command, setting.as_deref(), &self.progress, &self.env); Ok(()) }
            Action::Close => Ok(()),
        }
    }

    async fn send(&mut self, text: String, images: Vec<Image>) -> io::Result<()> {
        self.connect().await?;
        self.record_send(&text, &images);
        self.dispatch_send(text, images).await
    }

    fn record_send(&mut self, text: &str, images: &[Image]) {
        self.transcript.close();
        if std::mem::take(&mut self.unsolicited) {
            self.settle = None;
            self.transcript.conclude();
        }
        if std::mem::take(&mut self.interrupting) {
            self.transcript.stop_commands();
            self.transcript.push(Item::interrupted());
        }
        self.transcript.user(text, images, false);
        self.transcript.last_input = Some((text.to_owned(), images.to_vec()));
        self.transcript.status(Status::Working);
    }

    async fn dispatch_send(&mut self, text: String, images: Vec<Image>) -> io::Result<()> {
        let connection = self.connection.as_mut().ok_or_else(|| io::Error::other("Google Antigravity isn't running"))?;
        let mut prompt = Vec::new();
        if let Some(context) = self.transcript.take_shell_context() { prompt.push(json!({ "type": "text", "text": context })); }
        if !text.is_empty() { prompt.push(json!({ "type": "text", "text": text })); }
        prompt.extend(images.iter().map(|image| json!({ "type": "image", "mimeType": image.media_type, "data": image.data })));
        let session = self.session.clone().unwrap_or_default();
        let id = connection.request("session/prompt", json!({ "sessionId": session, "prompt": prompt })).await?;
        self.prompts.insert(id);
        Ok(())
    }

    async fn answer(&mut self, id: &str, answer: Answer) -> io::Result<()> {
        let Some((rpc, options)) = self.permissions.remove(id) else { return Ok(()) };
        let allow = matches!(answer, Answer::Allow | Answer::Rules(_));
        let kinds: &[&str] = if allow { &["allow_once", "allow_always"] } else { &["reject_once", "reject_always"] };
        let chosen = kinds.iter().find_map(|kind| options.iter().find(|option| option["kind"] == *kind)).map(|option| option["optionId"].clone());
        let outcome = match chosen {
            Some(option) => json!({ "outcome": "selected", "optionId": option }),
            None => json!({ "outcome": "cancelled" }),
        };
        let _ = self.transcript.events.send(Event::Resolved(id.to_owned()));
        self.transcript.status(if self.permissions.is_empty() { Status::Working } else { Status::Waiting });
        if let Some(connection) = &mut self.connection { connection.respond(rpc, json!({ "outcome": outcome })).await?; }
        if let Answer::Deny { instead: Some(text) } = answer { self.send(text, Vec::new()).await?; }
        Ok(())
    }

    async fn cancel_permissions(&mut self) {
        for (id, (rpc, _)) in std::mem::take(&mut self.permissions) {
            let _ = self.transcript.events.send(Event::Resolved(id));
            if let Some(connection) = &mut self.connection {
                let _ = connection.respond(rpc, json!({ "outcome": { "outcome": "cancelled" } })).await;
            }
        }
    }

    async fn run(&mut self, builtin: Builtin) -> io::Result<()> {
        match builtin {
            Builtin::Model(model) => {
                self.transcript.settings.chosen.model = Some(model.clone());
                if self.connection.is_some() { self.set_option("model", &model).await?; }
            }
            Builtin::Effort(effort) => {
                self.transcript.settings.chosen.effort = Some(effort.clone());
                if self.connection.is_some() { self.set_option("thought_level", &effort).await?; }
            }
            Builtin::Mode(mode) if Agent::Antigravity.modes().contains(&mode.as_str()) => {
                let full_access = mode == "full-access";
                if self.connection.is_some() && full_access != self.full_access {
                    if !self.prompts.is_empty() || self.unsolicited {
                        return Err(io::Error::other("Wait for the turn to finish before switching to or from full access."));
                    }
                    if let Some(connection) = self.connection.take() { connection.close().await; }
                }
                self.transcript.settings.chosen.mode = Some(mode.clone());
                if self.connection.is_none() {
                    if self.session.is_some() { self.connect().await?; }
                } else {
                    self.set_mode(agy_mode(Some(&mode))).await?;
                }
            }
            _ => return Err(io::Error::other("Google Antigravity does not support this command")),
        }
        self.transcript.report_settings();
        Ok(())
    }

    async fn handle(&mut self, message: Value, history: bool) {
        match (message["method"].as_str(), message.get("id")) {
            (Some("session/update"), None) => {
                let update = &message["params"]["update"];
                if update["sessionUpdate"] == "current_mode_update" {
                    if let Some(mode) = update["currentModeId"].as_str() {
                        self.entered(mode);
                        self.transcript.report_settings();
                    }
                } else {
                    self.transcript.update(update, history, self.session.as_deref());
                    if !history && self.prompts.is_empty() { self.track_unsolicited(update); }
                }
            }
            (Some("session/request_permission"), Some(id)) => self.permission(id.clone(), &message["params"]).await,
            (Some(_), Some(id)) => {
                if let Some(connection) = &mut self.connection {
                    let _ = connection.write(json!({ "id": id, "error": { "code": -32601, "message": "Method not found" } })).await;
                }
            }
            (Some(_), None) => {}
            (None, _) => if let Some(id) = response(&message) && self.prompts.remove(&id) { self.prompted(&message).await },
        }
    }

    fn entered(&mut self, mode: &str) {
        self.transcript.mode = Some(mode.to_owned());
        self.transcript.settings.chosen.mode = Some(if self.full_access { "full-access" } else { mode }.to_owned());
    }

    fn track_unsolicited(&mut self, update: &Value) {
        let kind = update["sessionUpdate"].as_str();
        let active = match kind {
            Some("agent_thought_chunk" | "agent_message_chunk") => {
                update["content"]["type"] == "text" && !update["content"]["text"].as_str().unwrap_or_default().is_empty()
            }
            Some("tool_call") => true,
            // A late update to a call from an ended turn isn't new work.
            Some("tool_call_update") => update["toolCallId"].as_str().is_some_and(|id| self.transcript.tools.contains_key(id)),
            _ => false,
        };
        if active {
            self.unsolicited = true;
            if self.transcript.status == Status::Done { self.transcript.status(Status::Working); }
        }
        if !self.unsolicited { return; }
        if !self.permissions.is_empty() || self.transcript.has_running_tools() {
            self.settle = None;
            return;
        }
        let now = tokio::time::Instant::now();
        let replied = matches!(self.transcript.open, Some((Chunk::Text, _)));
        self.settle = match kind {
            Some("agent_message_chunk") if replied => Some(now + UNSOLICITED_IDLE),
            Some("usage_update") if replied => {
                let soon = now + UNSOLICITED_AFTER_USAGE;
                Some(self.settle.map_or(soon, |current| current.min(soon)))
            }
            _ if active => Some(now + UNSOLICITED_QUIET),
            _ => self.settle.or(Some(now + UNSOLICITED_QUIET)),
        };
    }

    fn replay_frame(&mut self, input: bool, message: Value, state: &mut ReplayState) {
        if input {
            if let Some(method) = message["method"].as_str() {
                if let Some(id) = message["id"].as_u64() {
                    state.next = state.next.max(id + 1);
                    match method {
                        "session/new" => {
                            state.sent.insert(id, Sent::Open { load: false });
                            state.open_pending = Some(id);
                        }
                        "session/load" => {
                            state.sent.insert(id, Sent::Open { load: true });
                            state.loading = Some(id);
                            state.open_pending = Some(id);
                            state.saw_load = true;
                        }
                        "session/prompt" => {
                            state.sent.insert(id, Sent::Prompt);
                            state.prompted = true;
                            self.prompts.insert(id);
                            let mut text_parts = Vec::new();
                            let mut images = Vec::new();
                            for block in message["params"]["prompt"].as_array().into_iter().flatten() {
                                match block["type"].as_str() {
                                    Some("text") => {
                                        let raw = block["text"].as_str().unwrap_or_default();
                                        let (parts, rest) = shell::parse(raw);
                                        if !parts.is_empty() { self.transcript.shells(parts); }
                                        if !rest.is_empty() { text_parts.push(rest.to_owned()); }
                                    }
                                    Some("image") => images.push(Image {
                                        media_type: block["mimeType"].as_str().unwrap_or_default().to_owned(),
                                        data: block["data"].as_str().unwrap_or_default().to_owned(),
                                    }),
                                    _ => {}
                                }
                            }
                            self.record_send(&text_parts.join("\n"), &images);
                        }
                        "session/set_config_option" => {
                            let config_id = message["params"]["configId"].as_str().unwrap_or_default().to_owned();
                            let value = message["params"]["value"].as_str().unwrap_or_default().to_owned();
                            state.sent.insert(id, Sent::SetOption { id: config_id, value });
                        }
                        "session/set_mode" => {
                            let mode = message["params"]["modeId"].as_str().unwrap_or_default().to_owned();
                            state.sent.insert(id, Sent::SetMode { mode });
                        }
                        _ => {}
                    }
                } else if method == "session/cancel" {
                    self.interrupting = true;
                }
            } else if let Some(rpc) = message.get("id")
                && let Some(id) = self.permissions.iter().find(|(_, (pending, _))| pending == rpc).map(|(id, _)| id.clone())
            {
                self.permissions.remove(&id);
                state.pending_requests.retain(|request| request.id() != id);
            }
            return;
        }
        match (message["method"].as_str(), message.get("id")) {
            (Some("session/update"), None) => {
                let history = state.loading.is_some();
                let update = &message["params"]["update"];
                if update["sessionUpdate"] == "current_mode_update" {
                    if let Some(mode) = update["currentModeId"].as_str() { self.entered(mode); }
                } else {
                    self.transcript.update(update, history, self.session.as_deref());
                    if !history && self.prompts.is_empty() { self.track_unsolicited(update); }
                }
            }
            (Some("session/request_permission"), Some(id)) => {
                let request = self.record_permission(id.clone(), &message["params"]);
                state.pending_requests.push(request);
            }
            (None, _) => if let Some(id) = response(&message) && let Some(sent) = state.sent.remove(&id) {
                match sent {
                    Sent::Open { load } => {
                        if state.open_pending == Some(id) { state.open_pending = None; }
                        if state.loading == Some(id) { state.loading = None; }
                        if message.get("error").is_none() {
                            let result = &message["result"];
                            if let Some(session) = result["sessionId"].as_str() { self.session = Some(session.to_owned()); }
                            if load { self.transcript.delegations = None; }
                            self.loaded = true;
                            self.transcript.configure(result);
                        }
                    }
                    Sent::SetOption { id: config_id, value } if message.get("error").is_none() => {
                        match message["result"]["configOptions"].as_array() {
                            Some(options) => self.transcript.options = options.clone(),
                            None => if let Some(option) = self.transcript.options.iter_mut().find(|option| option["id"] == config_id) { option["currentValue"] = json!(value); },
                        }
                        self.transcript.adopt_options();
                    }
                    Sent::SetMode { mode } if message.get("error").is_none() => self.entered(&mode),
                    Sent::Prompt if self.prompts.remove(&id) => {
                        if let Some(error) = message.get("error") { self.transcript.error(failure(error).to_string()); }
                        let result = &message["result"];
                        if let Some(usage) = result.get("usage") {
                            state.replayed_tokens.input += usage["inputTokens"].as_u64().unwrap_or(0);
                            state.replayed_tokens.output += usage["outputTokens"].as_u64().unwrap_or(0);
                        }
                        if self.prompts.is_empty() {
                            let ending = match result["stopReason"].as_str() {
                                Some("refusal") => Some("Google Antigravity refused to continue."),
                                Some("max_tokens") => Some("Google Antigravity reached its output limit."),
                                Some("max_turn_requests") => Some("Google Antigravity reached its limit of requests in one turn."),
                                _ => None,
                            };
                            if let Some(text) = ending { self.transcript.error(text.to_owned()); }
                            self.interrupting |= result["stopReason"] == "cancelled";
                            self.permissions.clear();
                            state.pending_requests.clear();
                            self.close_turn();
                        }
                    }
                    _ => {}
                }
            },
            _ => {}
        }
    }

    async fn permission(&mut self, rpc: Value, params: &Value) {
        let request = self.record_permission(rpc, params);
        let _ = self.transcript.events.send(Event::Request(request));
        self.transcript.status(Status::Waiting);
    }

    fn record_permission(&mut self, rpc: Value, params: &Value) -> Request {
        let id = Uuid::new_v4().to_string();
        if self.prompts.is_empty() { self.unsolicited = true; }
        self.settle = None;
        let call = self.transcript.merged(&params["toolCall"]);
        let input = &call["rawInput"];
        let kind = match call["kind"].as_str() {
            Some("execute") => {
                let command = command(&call);
                RequestKind::Command {
                    id: id.clone(), words: agent_words(&command), command, suggestion: Vec::new(), session_prefixes: false, allow_rules: Some(false), powershell: cfg!(windows),
                }
            }
            _ if let Some(change) = diff(&call) => RequestKind::Edit {
                id: id.clone(), path: relative(&self.transcript.cwd, change["path"].as_str().unwrap_or_default()),
                diff: unified(change["oldText"].as_str().unwrap_or_default(), change["newText"].as_str().unwrap_or_default()),
                targets: if params["options"].as_array().is_some_and(|options| options.iter().any(|option| option["kind"] == "allow_once")) {
                    call["content"].as_array().into_iter().flatten().filter(|entry| entry["type"] == "diff")
                        .chain(call["locations"].as_array().into_iter().flatten())
                        .map(|entry| entry["path"].as_str().unwrap_or_default().to_owned()).collect()
                } else { Vec::new() },
            },
            _ if let Some(swarm) = swarm_call(&call) => RequestKind::Other {
                id: id.clone(), title: format!("Google Antigravity: {}", swarm.name), detail: input.to_string(),
            },
            _ => RequestKind::Other {
                id: id.clone(), title: "Google Antigravity requests permission".to_owned(),
                detail: call["title"].as_str().map(str::to_owned).unwrap_or_else(|| input.to_string()),
            },
        };
        let options = params["options"].as_array().cloned().unwrap_or_default();
        self.permissions.insert(id, (rpc, options));
        Request { kind, subagent: None }
    }

    async fn prompted(&mut self, message: &Value) {
        if let Some(error) = message.get("error") { self.transcript.error(failure(error).to_string()); }
        let result = &message["result"];
        if let Some(usage) = result.get("usage") {
            self.transcript.tokens.input += usage["inputTokens"].as_u64().unwrap_or(0);
            self.transcript.tokens.output += usage["outputTokens"].as_u64().unwrap_or(0);
            let _ = self.transcript.events.send(Event::Meters(None, Some(self.transcript.tokens)));
        }
        if !self.prompts.is_empty() { return; }
        let ending = match result["stopReason"].as_str() {
            Some("refusal") => Some("Google Antigravity refused to continue."),
            Some("max_tokens") => Some("Google Antigravity reached its output limit."),
            Some("max_turn_requests") => Some("Google Antigravity reached its limit of requests in one turn."),
            _ => None,
        };
        if let Some(text) = ending { self.transcript.error(text.to_owned()); }
        self.interrupting |= result["stopReason"] == "cancelled";
        self.end_turn().await;
    }

    async fn end_turn(&mut self) {
        self.cancel_permissions().await;
        if self.unsolicited && let Some(connection) = &mut self.connection { connection.turn_ended().await; }
        self.close_turn();
    }

    fn close_turn(&mut self) {
        self.unsolicited = false;
        self.settle = None;
        self.transcript.tools.clear();
        self.transcript.stop_commands();
        if std::mem::take(&mut self.interrupting) { self.transcript.push(Item::interrupted()); }
        self.transcript.finish();
    }
}

async fn next(connection: &mut Option<Connection>) -> Option<Value> {
    match connection {
        Some(connection) => connection.incoming.recv().await,
        None => std::future::pending().await,
    }
}

async fn until(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

/// Agy has no full-access mode of its own: Stampede starts it skipping permissions instead.
fn agy_mode(mode: Option<&str>) -> &str {
    match mode {
        None | Some("full-access") => "default",
        Some(mode) => mode,
    }
}

fn command(call: &Value) -> String {
    let input = &call["rawInput"];
    input["command"].as_str().or(input["CommandLine"].as_str()).or(call["title"].as_str()).unwrap_or("Shell command").to_owned()
}

fn diff(call: &Value) -> Option<&Value> {
    call["content"].as_array()?.iter().find(|content| content["type"] == "diff")
}

fn texts(call: &Value) -> Vec<&str> {
    call["content"].as_array().into_iter().flatten()
        .filter(|content| content["type"] == "content" && content["content"]["type"] == "text")
        .filter_map(|content| content["content"]["text"].as_str()).collect()
}

fn output(call: &Value) -> String {
    let raw = &call["rawOutput"];
    raw["output"].as_str().or(raw.as_str()).map(str::to_owned).unwrap_or_else(|| texts(call).join("\n"))
}

/// The tool's result as MCP shaped it, for the Items that render Stampede's own tools.
fn result(call: &Value) -> Value {
    let raw = &call["rawOutput"];
    if raw.get("content").is_some() || raw.get("structuredContent").is_some() { return raw.clone(); }
    json!({ "content": texts(call).iter().map(|text| json!({ "type": "text", "text": text })).collect::<Vec<_>>() })
}

fn cap_chars(text: &str, limit: usize) -> String {
    let mut chars = text.chars();
    let kept: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() { format!("{kept}…") } else { kept }
}

fn swarm_output(call: &Value) -> Option<Value> {
    let raw = &call["rawOutput"];
    if !raw.is_null() {
        return Some(match raw.as_str() {
            Some(text) => Value::String(cap_chars(text, SWARM_OUTPUT_CHARS)),
            None => {
                let serialized = raw.to_string();
                if serialized.chars().count() > SWARM_OUTPUT_CHARS {
                    Value::String(cap_chars(&serialized, SWARM_OUTPUT_CHARS))
                } else {
                    raw.clone()
                }
            }
        });
    }
    let output = texts(call).join("\n");
    (!output.is_empty()).then(|| Value::String(cap_chars(&output, SWARM_OUTPUT_CHARS)))
}

fn swarm_call(call: &Value) -> Option<ToolCall> {
    if call["kind"] != "other" { return None; }
    let input = &call["rawInput"];
    let worker = input["name"].as_str().filter(|name| !name.is_empty()).map(|name| format!(" @{name}")).unwrap_or_default();
    let tool_name = call["name"].as_str().or_else(|| call["title"].as_str().and_then(|title| title.strip_prefix("Run ")))?;
    let name = match tool_name {
        "swarm" => match input["action"].as_str() {
            Some("title") => "Name swarm".to_owned(),
            Some("add") => format!("Add swarm worker{worker}"),
            Some("kill") => format!("Stop swarm worker{worker}"),
            Some("model") => format!("Change swarm worker model{worker}"),
            Some("status") => "Check swarm status".to_owned(),
            Some("models") => "List swarm models".to_owned(),
            _ => "Coordinate swarm".to_owned(),
        },
        "post_message" => "Post to swarm board".to_owned(),
        "read_board" => "Read swarm board".to_owned(),
        "swarm_wait" => "Wait for swarm messages".to_owned(),
        _ => return None,
    };
    let detail = if let Some(output) = swarm_output(call) {
        json!({ "input": input, "output": output }).to_string()
    } else if tool_name == "post_message" && input.as_object().is_some_and(|args| args.len() == 1) {
        input["text"].as_str().map(str::to_owned).unwrap_or_else(|| input.to_string())
    } else {
        input.to_string()
    };
    let mut tool = ToolCall::new(ToolKind::Swarm, name, detail);
    tool.status = Some(match call["status"].as_str() {
        Some("completed") => CommandStatus::Ok,
        Some("failed") => CommandStatus::Failed,
        _ => CommandStatus::Running,
    });
    Some(tool)
}

/// Which of Stampede's tools a call is, read from its title since ACP names no MCP server.
fn stampede(call: &Value) -> Option<&'static str> {
    if matches!(call["kind"].as_str(), Some("read" | "edit" | "delete" | "move" | "search" | "execute")) { return None; }
    let title = call["title"].as_str()?;
    [questions::TOOL, html::TOOL, crate::media::TOOL, crate::automations::TOOL, crate::assistants::home::TOOL, crate::assistants::linked::TOOL, crate::assistants::memory::TOOL, crate::assistants::integrations::TOOL, delegation::TOOL, terminal_tools::STAGE, terminal_tools::READ].into_iter().find(|tool| title.contains(tool))
}

#[derive(Clone, Copy, PartialEq)]
enum Chunk {
    User,
    Text,
    Thought,
}

struct Running {
    item: Item,
    stdout: shell::Capture,
    stderr: shell::Capture,
    stop: Option<oneshot::Sender<()>>,
}

struct Transcript {
    data_dir: PathBuf,
    cwd: PathBuf,
    events: UnboundedSender<Event>,
    items: Vec<Item>,
    open: Option<(Chunk, usize)>,
    thinking: Option<Instant>,
    activity: super::Activity,
    tools: HashMap<String, (usize, Value, Option<u64>)>,
    delegations: Option<delegation::Replay>,
    settings: Settings,
    capabilities: Capabilities,
    options: Vec<Value>,
    mode: Option<String>,
    status: Status,
    replaying: bool,
    tokens: Tokens,
    last_input: Option<(String, Vec<Image>)>,
    running: HashMap<usize, Running>,
    shell: Option<(usize, Item)>,
    shell_context: Vec<(usize, Item, String)>,
}

impl Transcript {
    fn new(data_dir: &Path, cwd: &Path, events: UnboundedSender<Event>, settings: Settings) -> Self {
        Self {
            data_dir: data_dir.to_owned(), cwd: cwd.to_owned(), events, items: Vec::new(), open: None, thinking: None, activity: super::Activity::default(), tools: HashMap::new(), delegations: None,
            settings, capabilities: Capabilities::default(), options: Vec::new(), mode: None, status: Status::Done, replaying: false, tokens: Tokens { input: 0, output: 0 },
            last_input: None, running: HashMap::new(), shell: None, shell_context: Vec::new(),
        }
    }

    fn push(&mut self, item: Item) -> usize {
        let index = self.items.len();
        self.items.push(item);
        self.changed(index);
        index
    }

    /// Silent during a replay: nothing reads events until it ends, so every streamed chunk would queue another copy.
    fn changed(&self, index: usize) {
        if !self.replaying { let _ = self.events.send(Event::Item(index, self.items[index].clone())); }
    }
    fn status(&mut self, status: Status) {
        if status == Status::Done { self.activity.clear(&self.events); }
        self.status = status;
        if !self.replaying { let _ = self.events.send(Event::Status(status)); }
    }
    fn error(&mut self, text: String) { self.close(); self.push(Item::Notice { notice: Notice::Error, text }); }

    fn configure(&mut self, session: &Value) {
        self.capabilities.ready = true;
        if let Some(options) = session["configOptions"].as_array() { self.options = options.clone(); }
        if let Some(mode) = session["modes"]["currentModeId"].as_str() { self.mode = Some(mode.to_owned()); }
        self.adopt_options();
    }

    fn adopt_options(&mut self) {
        self.capabilities.models = values(&self.options, "model").iter().filter_map(model_choice).collect();
        self.capabilities.efforts = values(&self.options, "thought_level").iter().filter_map(|effort| effort["value"].as_str().map(str::to_owned)).collect();
        self.settings.chosen.model = current(&self.options, "model").or(self.settings.chosen.model.take());
        self.settings.chosen.effort = current(&self.options, "thought_level").or(self.settings.chosen.effort.take());
    }

    fn report_settings(&self) {
        if self.replaying { return; }
        let _ = self.events.send(Event::Settings(self.settings.clone()));
        let _ = self.events.send(Event::Capabilities(self.capabilities.clone()));
    }

    /// Ends the streaming chunk, so that the next one starts its own Item.
    fn close(&mut self) {
        match self.open.take() {
            Some((Chunk::Text, index)) => if let Item::Text { streaming, .. } = &mut self.items[index] && *streaming {
                *streaming = false;
                self.changed(index);
            }
            Some((Chunk::Thought, index)) => if let Item::Thinking { seconds, .. } = &mut self.items[index] {
                *seconds = self.thinking.take().map_or(0, |started| started.elapsed().as_secs());
                self.changed(index);
            }
            _ => {}
        }
    }

    fn has_running_tools(&self) -> bool {
        self.tools.values().any(|(_, call, _)| !matches!(call["status"].as_str(), Some("completed" | "failed")))
    }

    /// Marks the turn's last reply as addressed to the user.
    fn conclude(&mut self) {
        if let Some(index) = self.items.iter().rposition(|item| matches!(item, Item::Text { .. }))
            && let Item::Text { phase, .. } = &mut self.items[index] && *phase != Phase::Final
        {
            *phase = Phase::Final;
            self.changed(index);
        }
    }

    fn presented(&mut self) {
        for index in (0..self.items.len()).rev() {
            match &mut self.items[index] {
                Item::Text { phase, .. } => *phase = Phase::Final,
                Item::Thinking { .. } => continue,
                _ => break,
            }
            self.changed(index);
        }
    }

    fn finish(&mut self) {
        self.close();
        for index in 0..self.items.len() {
            if let Item::Text { streaming, .. } = &mut self.items[index] && *streaming { *streaming = false; self.changed(index); }
        }
        self.conclude();
        self.activity.clear(&self.events);
        let _ = self.events.send(Event::Activity(None));
        self.status(Status::Done);
    }

    fn stop_commands(&mut self) {
        for index in 0..self.items.len() {
            match &mut self.items[index] {
                Item::Command { status, started_at, .. } if *status == CommandStatus::Running => {
                    *status = CommandStatus::Failed;
                    *started_at = None;
                    self.changed(index);
                }
                Item::Tools { calls } if calls.iter().any(|call| call.status == Some(CommandStatus::Running)) => {
                    for call in calls {
                        if call.status == Some(CommandStatus::Running) { call.status = Some(CommandStatus::Failed); }
                    }
                    self.changed(index);
                }
                _ => {}
            }
        }
    }

    fn user(&mut self, text: &str, images: &[Image], history: bool) -> usize {
        if history { self.conclude(); }
        let image_urls = images.iter().map(|image| format!("data:{};base64,{}", image.media_type, image.data)).collect();
        self.push(Item::User { text: text.to_owned(), images: images.len(), image_urls, template: None, rewind_from: None, at: None })
    }

    fn update(&mut self, update: &Value, history: bool, session: Option<&str>) {
        match update["sessionUpdate"].as_str() {
            Some("user_message_chunk") => self.chunk(Chunk::User, &update["content"], history),
            Some("agent_message_chunk") => self.chunk(Chunk::Text, &update["content"], history),
            Some("agent_thought_chunk") => self.chunk(Chunk::Thought, &update["content"], history),
            Some("tool_call" | "tool_call_update") => self.tool(update, history, session),
            Some("usage_update") => {
                if let (Some(used), Some(window)) = (update["used"].as_u64(), update["size"].as_u64()) {
                    let _ = self.events.send(Event::Meters(Some(Context { used, window, cache: None }), None));
                }
            }
            Some("session_info_update") => {
                if let Some(title) = update["title"].as_str().filter(|title| !title.is_empty()) { let _ = self.events.send(Event::Title(title.to_owned())); }
            }
            Some("available_commands_update") => {
                self.capabilities.commands = update["availableCommands"].as_array().into_iter().flatten().filter_map(|command| Some(AgentCommand {
                    name: command["name"].as_str()?.to_owned(),
                    description: command["description"].as_str().unwrap_or_default().to_owned(),
                    hint: command["input"]["hint"].as_str().unwrap_or_default().to_owned(),
                })).collect();
                self.report_settings();
            }
            Some("config_option_update") => {
                if let Some(options) = update["configOptions"].as_array() { self.options = options.clone(); }
                self.adopt_options();
                self.report_settings();
            }
            _ => {}
        }
    }

    fn chunk(&mut self, kind: Chunk, content: &Value, history: bool) {
        let open = self.open.filter(|(open, _)| *open == kind).map(|(_, index)| index);
        if open.is_none() { self.close(); }
        let text = content["text"].as_str().unwrap_or_default();
        let index = match (kind, open) {
            (Chunk::User, _) => return self.user_chunk(content, open, history),
            (_, _) if content["type"] != "text" || text.is_empty() => return,
            (_, Some(index)) => index,
            (Chunk::Text, None) => self.push(Item::Text { text: String::new(), streaming: !history, phase: Phase::Commentary, at: None }),
            (Chunk::Thought, None) => {
                self.thinking = (!history).then(Instant::now);
                self.push(Item::Thinking { elided: false, seconds: 0, text: Some(String::new()) })
            }
        };
        match &mut self.items[index] {
            Item::Text { text: existing, .. } | Item::Thinking { text: Some(existing), .. } => existing.push_str(text),
            _ => return,
        }
        self.changed(index);
        self.open = Some((kind, index));
    }

    fn user_chunk(&mut self, content: &Value, open: Option<usize>, history: bool) {
        let image = (content["type"] == "image").then(|| Image {
            media_type: content["mimeType"].as_str().unwrap_or_default().to_owned(), data: content["data"].as_str().unwrap_or_default().to_owned(),
        });
        let (parts, text) = shell::parse(content["text"].as_str().unwrap_or_default());
        if open.is_none() { self.shells(parts); }
        if text.is_empty() && image.is_none() { return; }
        let images: Vec<Image> = image.into_iter().collect();
        let index = match open {
            Some(index) => {
                if let Item::User { text: existing, images: count, image_urls, .. } = &mut self.items[index] {
                    existing.push_str(text);
                    *count += images.len();
                    image_urls.extend(images.iter().map(|image| format!("data:{};base64,{}", image.media_type, image.data)));
                }
                self.changed(index);
                if let Some((existing, kept)) = &mut self.last_input { existing.push_str(text); kept.extend(images); }
                index
            }
            None => {
                let index = self.user(text, &images, history);
                self.last_input = Some((text.to_owned(), images));
                index
            }
        };
        self.open = Some((Chunk::User, index));
    }

    /// The call as last reported, with `update`'s fields on top.
    fn merged(&self, update: &Value) -> Value {
        let known = update["sessionUpdate"] != "tool_call";
        let mut call = update["toolCallId"].as_str().and_then(|id| self.tools.get(id)).filter(|_| known).map(|(_, call, _)| call.clone()).unwrap_or_else(|| json!({}));
        for (key, value) in update.as_object().into_iter().flatten().filter(|(key, value)| *key != "sessionUpdate" && !value.is_null()) {
            call[key] = value.clone();
        }
        call
    }

    fn tool(&mut self, update: &Value, history: bool, session: Option<&str>) {
        self.close();
        let Some(id) = update["toolCallId"].as_str() else { return };
        let call = self.merged(update);
        // Agy numbers tool calls afresh each turn, so a new call replaces any earlier one of its id.
        let (index, started_at) = if update["sessionUpdate"] == "tool_call" {
            self.tools.remove(id);
            let tool = stampede(&call);
            if tool.is_some_and(|tool| super::presents(html::SERVER, tool)) { self.presented(); }
            if tool == Some(questions::TOOL) { return; }
            (self.push(Item::Tools { calls: Vec::new() }), (!history).then(super::now))
        } else {
            let Some((index, _, started_at)) = self.tools.get(id) else { return };
            (*index, *started_at)
        };
        if !history {
            if matches!(call["status"].as_str(), Some("completed" | "failed")) {
                self.activity.finish(id, &self.events);
            } else if let Some(label) = self.tool_activity(&call) {
                self.activity.start(id, label, &self.events);
            }
        }
        if !matches!(self.items[index], Item::Subagent { .. }) {
            self.items[index] = self.item(&call, started_at, session.filter(|_| history));
            self.changed(index);
        }
        self.tools.insert(id.to_owned(), (index, call, started_at));
    }

    fn tool_activity(&self, call: &Value) -> Option<String> {
        if stampede(call) == Some(questions::TOOL) { return None; }
        if let Some(swarm) = swarm_call(call) { return Some(swarm.name); }
        if call["kind"] == "execute" { return Some(format!("Running {}", command(call))); }
        let title = call["title"].as_str().unwrap_or("Tool");
        let location = call["locations"][0]["path"].as_str().map(|path| relative(&self.cwd, path));
        Some(match call["kind"].as_str() {
            Some("read") => format!("Reading {}", location.as_deref().unwrap_or(title)),
            Some("edit" | "delete" | "move") => format!("Editing {}", location.as_deref().unwrap_or(title)),
            Some("search") => format!("Searching {title}"),
            Some("fetch") => format!("Fetching {}", call["rawInput"]["url"].as_str().unwrap_or(title)),
            _ => format!("Using {title}"),
        })
    }

    fn item(&mut self, call: &Value, started_at: Option<u64>, history_session: Option<&str>) -> Item {
        let status = call["status"].as_str();
        if let Some(swarm) = swarm_call(call) { return Item::Tools { calls: vec![swarm] }; }
        if call["kind"] == "execute" {
            let status = match status { Some("completed") => CommandStatus::Ok, Some("failed") => CommandStatus::Failed, _ => CommandStatus::Running };
            let started_at = started_at.filter(|_| status == CommandStatus::Running);
            return Item::Command { elided: false, command: command(call), status, output: output(call), started_at, powershell: cfg!(windows) };
        }
        if status == Some("completed") && let Some(change) = diff(call) && let Some(path) = change["path"].as_str() {
            let new = change["newText"].as_str().unwrap_or_default();
            return Item::edit(relative(&self.cwd, path), unified(change["oldText"].as_str().unwrap_or_default(), new), change["oldText"].is_null());
        }
        let tool = stampede(call);
        let rendered = match tool {
            Some(html::TOOL) if status == Some("completed") && call["rawOutput"]["isError"] != true && call["rawOutput"]["is_error"] != true => {
                // Agy adds toolSummary to rawInput.
                let mut input = call["rawInput"].clone();
                if let Some(map) = input.as_object_mut() { map.remove("toolSummary"); }
                html::item(&input)
            }
            Some(delegation::TOOL) if matches!(status, Some("completed" | "failed")) => {
                delegation::item(&result(call), Some(&self.data_dir)).or_else(|| {
                    let session = history_session.filter(|_| status == Some("failed"))?;
                    self.delegations.get_or_insert_with(|| delegation::Replay::load(&self.data_dir, session))
                        .recover(&call["rawInput"], &self.items)
                })
            },
            Some(tool) if status == Some("completed") => html::shown(tool, &result(call)),
            _ => None,
        };
        if let Some(item) = rendered { return item; }
        let title = call["title"].as_str().unwrap_or("Tool").to_owned();
        let location = call["locations"][0]["path"].as_str().map(|path| relative(&self.cwd, path));
        let (kind, detail) = match call["kind"].as_str() {
            Some("read") => (ToolKind::Read, location.unwrap_or_else(|| title.clone())),
            Some("search") => (ToolKind::Search, title.clone()),
            Some("fetch") => (ToolKind::Fetch, call["rawInput"]["url"].as_str().map(str::to_owned).unwrap_or_else(|| title.clone())),
            _ => (if tool.is_some() { ToolKind::Mcp } else { ToolKind::Other }, if call["rawInput"].is_null() { title.clone() } else { call["rawInput"].to_string() }),
        };
        Item::Tools { calls: vec![ToolCall::new(kind, title, detail)] }
    }

    fn delegated(&mut self, item: Item) {
        let Item::Subagent { id, .. } = &item else {
            self.push(item);
            return;
        };
        let index = self.items.iter().position(|item| matches!(item, Item::Subagent { id: existing, .. } if existing == id))
            .or_else(|| self.tools.values().find_map(|(index, call, _)| {
                (stampede(call) == Some(delegation::TOOL)
                    && !matches!(call["status"].as_str(), Some("completed" | "failed"))
                    && delegation::started(&call["rawInput"], &item, &self.items)
                    && !matches!(self.items[*index], Item::Subagent { .. })).then_some(*index)
            }));
        match index {
            Some(index) => { self.items[index] = item; self.changed(index); }
            None => { self.push(item); }
        }
    }

    fn run_shell(&mut self, command: String, setting: Option<&[String]>, progress: &UnboundedSender<shell::Progress>, env: &BTreeMap<String, String>) {
        let item = Item::Shell { elided: false, command: command.clone(), status: CommandStatus::Running, output: String::new(), pending: false, started_at: Some(super::now()) };
        let index = self.push(item.clone());
        match shell::spawn(index, &command, setting, &self.cwd, env, progress.clone()) {
            Ok(stop) => { self.running.insert(index, Running { item, stdout: shell::Capture::default(), stderr: shell::Capture::default(), stop: Some(stop) }); }
            Err(error) => {
                self.items[index] = Item::Shell { elided: false, command, status: CommandStatus::Failed, output: error.to_string(), pending: false, started_at: None };
                self.changed(index);
            }
        }
    }

    fn shell_progress(&mut self, progress: shell::Progress) {
        match progress {
            shell::Progress::Output { index, text, error } => {
                let Some(running) = self.running.get_mut(&index) else { return };
                if error { running.stderr.push(&text) } else { running.stdout.push(&text) }
                if let Item::Shell { output, .. } = &mut running.item && output.len() < shell::SHOWN {
                    output.push_str(&text);
                    if output.len() >= shell::SHOWN { output.push_str("\n… output truncated …"); }
                    self.items[index] = running.item.clone();
                    self.changed(index);
                }
            }
            shell::Progress::Exit { index, code } => {
                let Some(Running { mut item, stdout, stderr, .. }) = self.running.remove(&index) else { return };
                let Item::Shell { command, status, pending, started_at, .. } = &mut item else { return };
                *status = if code == Some(0) { CommandStatus::Ok } else { CommandStatus::Failed };
                *pending = true;
                *started_at = None;
                let block = shell::block(command, &stdout.text(), &stderr.text(), code);
                self.items[index] = item.clone();
                self.changed(index);
                self.shell_context.push((index, item, block));
                self.report_shell_context();
            }
        }
    }

    fn stop_shells(&mut self) {
        for running in self.running.values_mut() {
            if let Some(stop) = running.stop.take() { let _ = stop.send(()); }
        }
    }

    fn report_shell_context(&self) {
        let _ = self.events.send(Event::ShellContext(self.shell_context.iter().map(|(_, _, block)| block.clone()).collect()));
    }

    fn take_shell_context(&mut self) -> Option<String> {
        if self.shell_context.is_empty() { return None; }
        let blocks = std::mem::take(&mut self.shell_context).into_iter().map(|(index, mut item, block)| {
            if let Item::Shell { pending, .. } = &mut item { *pending = false; }
            self.items[index] = item;
            self.changed(index);
            block
        }).collect::<Vec<_>>();
        self.report_shell_context();
        Some(blocks.join("\n"))
    }

    /// Shows `!` commands sent with an earlier prompt, whose input and output arrive as separate parts.
    fn shells(&mut self, parts: Vec<shell::Part>) {
        for part in parts {
            if let shell::Part::Input(command) = part {
                let item = Item::Shell { elided: false, command, status: CommandStatus::Ok, output: String::new(), pending: false, started_at: None };
                self.shell = Some((self.push(item.clone()), item));
                continue;
            }
            let Some((index, Item::Shell { output, status, .. })) = &mut self.shell else { continue };
            match part {
                shell::Part::Output(text) => output.push_str(&text),
                _ => *status = CommandStatus::Failed,
            }
            let index = *index;
            self.items[index] = self.shell.as_ref().unwrap().1.clone();
            self.changed(index);
        }
    }

    fn restore_shell_context(&mut self, blocks: &[String]) {
        for block in blocks {
            self.shells(shell::parse(block).0);
            let Some((index, mut item)) = self.shell.take() else { continue };
            if let Item::Shell { pending, .. } = &mut item { *pending = true; }
            self.items[index] = item.clone();
            self.changed(index);
            self.shell_context.push((index, item, block.clone()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_live(root: &Path) -> (Live, UnboundedReceiver<Event>) {
        let (events, received) = mpsc::unbounded_channel();
        let (progress, _) = mpsc::unbounded_channel();
        let live = Live {
            data_dir: root.to_owned(), chat_id: "test".to_owned(), routing: String::new(), env: BTreeMap::new(), connection: None, session: None,
            loaded: false, full_access: true, prompts: HashSet::new(), unsolicited: false, settle: None, interrupting: false,
            permissions: HashMap::new(), progress, transcript: Transcript::new(root, root, events, Settings::default()),
        };
        (live, received)
    }

    fn session_update(update: Value) -> Value {
        json!({ "method": "session/update", "params": { "update": update } })
    }

    #[tokio::test]
    async fn swarm_activity_and_approvals_preserve_operations_across_live_and_history() {
        let root = tempfile::tempdir().unwrap();
        let recording = include_str!("../../tests/fixtures/chats/antigravity/swarm.synthetic.jsonl");
        for history in [false, true] {
            let (mut live, mut received) = test_live(root.path());
            let mut approvals = 0;
            for step in recording.lines().map(|line| serde_json::from_str::<Value>(line).unwrap()) {
                if let Some(update) = step.get("update") {
                    live.handle(session_update(update.clone()), history).await;
                    if update["status"] == "pending" {
                        assert!(matches!(live.transcript.items.last(), Some(Item::Tools { calls }) if calls[0].status == Some(CommandStatus::Running)));
                    }
                } else if !history && let Some(permission) = step.get("permission") {
                    approvals += 1;
                    live.handle(json!({ "method": "session/request_permission", "id": approvals, "params": permission }), false).await;
                    let request = std::iter::from_fn(|| received.try_recv().ok()).find_map(|event| match event {
                        Event::Request(request) => Some(request),
                        _ => None,
                    }).unwrap();
                    let RequestKind::Other { id, title, detail } = request.kind else { panic!("Expected a swarm approval"); };
                    let action = if approvals == 1 { "Add swarm worker @parser" } else { "Post to swarm board" };
                    assert_eq!(title, format!("Google Antigravity: {action}"));
                    assert_eq!(serde_json::from_str::<Value>(&detail).unwrap(), permission["toolCall"]["rawInput"]);
                    assert_eq!(live.permissions[&id].0, json!(approvals));
                    live.answer(&id, Answer::Allow).await.unwrap();
                }
            }
            if !history { assert_eq!(approvals, 2); }
            assert!(!std::iter::from_fn(|| received.try_recv().ok()).any(|event| matches!(event, Event::Request(_))));
            assert!(live.permissions.is_empty());
            let calls: Vec<_> = live.transcript.items.iter().filter_map(|item| match item {
                Item::Tools { calls } => Some(&calls[0]),
                _ => None,
            }).collect();
            assert_eq!(calls.iter().map(|call| (&call.kind, call.name.as_str(), call.status)).collect::<Vec<_>>(), [
                (&ToolKind::Swarm, "Add swarm worker @parser", Some(CommandStatus::Ok)),
                (&ToolKind::Swarm, "Post to swarm board", Some(CommandStatus::Ok)),
                (&ToolKind::Swarm, "Read swarm board", Some(CommandStatus::Failed)),
            ]);
            assert_eq!(calls[1].detail, "@coordinator [done] Parser review found two issues.");
            assert_eq!(serde_json::from_str::<Value>(&calls[2].detail).unwrap()["output"], "Board temporarily unavailable.");
            assert_eq!(live.transcript.capabilities.commands.iter().map(|command| command.name.as_str()).collect::<Vec<_>>(), ["swarm", "boost", "teamwork", "run-workflow"]);

            // An unfinished swarm call (even with omitted status) settles to Failed when the turn ends.
            live.handle(session_update(json!({
                "sessionUpdate": "tool_call", "toolCallId": "call_4", "name": "swarm_wait",
                "kind": "other", "title": "Run swarm_wait", "rawInput": { "timeout": 30 },
            })), history).await;
            assert!(matches!(live.transcript.items.last(), Some(Item::Tools { calls }) if calls[0].status == Some(CommandStatus::Running)));
            if history {
                live.transcript.stop_commands();
                live.transcript.finish();
            } else {
                live.end_turn().await;
            }
            assert!(matches!(live.transcript.items.last(), Some(Item::Tools { calls }) if calls[0].status == Some(CommandStatus::Failed)));
        }
    }

    #[tokio::test]
    async fn a_cancelled_prompt_reports_the_interruption_before_done() {
        let root = tempfile::tempdir().unwrap();
        let (mut live, mut received) = test_live(root.path());
        live.record_send("Work", &[]);
        live.prompted(&json!({ "result": { "stopReason": "cancelled" } })).await;
        let mut interrupted = false;
        loop {
            match received.try_recv().expect("missing completion") {
                Event::Item(_, Item::Notice { notice: Notice::Interrupted, .. }) => interrupted = true,
                Event::Status(Status::Done) => break,
                _ => {}
            }
        }
        assert!(interrupted);
    }

    #[tokio::test]
    async fn full_access_survives_agent_mode_updates() {
        let root = tempfile::tempdir().unwrap();
        let (mut live, _received) = test_live(root.path());
        live.transcript.settings.chosen.mode = Some("full-access".to_owned());
        for mode in ["plan", "default"] {
            live.handle(session_update(json!({ "sessionUpdate": "current_mode_update", "currentModeId": mode })), false).await;
            assert_eq!(live.transcript.settings.chosen.mode.as_deref(), Some("full-access"));
            assert_eq!(live.transcript.mode.as_deref(), Some(mode));
        }
    }

    #[tokio::test]
    async fn unsolicited_wakeup_stops_mid_turn_streaming_and_concludes_when_idle() {
        let root = tempfile::tempdir().unwrap();
        let (mut live, mut received) = test_live(root.path());

        // Commentary followed by a tool call stops streaming immediately and holds off settling while the tool runs.
        live.handle(session_update(json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": "Checking diff." } })), false).await;
        assert_eq!(live.transcript.status, Status::Working);
        assert!(live.settle.is_some());
        live.handle(session_update(json!({ "sessionUpdate": "tool_call", "toolCallId": "1", "status": "in_progress", "kind": "execute", "title": "git diff" })), false).await;
        assert!(matches!(&live.transcript.items[0], Item::Text { text, streaming: false, phase: Phase::Commentary, .. } if text == "Checking diff."));
        assert!(live.settle.is_none());

        live.handle(session_update(json!({ "sessionUpdate": "tool_call_update", "toolCallId": "1", "status": "completed", "rawOutput": { "output": "" } })), false).await;
        assert_eq!(live.transcript.status, Status::Working);
        assert!(live.settle.is_some());
        live.fail("Boom".to_owned()).await;
        assert_eq!(live.transcript.status, Status::Working);

        // Final reply text streams, tightens its settle timer on usage_update, then drive() concludes it as Final + Done.
        live.handle(session_update(json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": "All clean." } })), false).await;
        let idle = live.settle.expect("idle settle deadline");
        live.handle(session_update(json!({ "sessionUpdate": "usage_update", "used": 1000, "size": 100000 })), false).await;
        let soon = live.settle.expect("post-usage settle deadline");
        assert!(soon < idle);

        let (actions_tx, actions_rx) = mpsc::unbounded_channel();
        let (_shells_tx, shells_rx) = mpsc::unbounded_channel();
        let driver = tokio::spawn(live.drive(actions_rx, shells_rx, false));
        let mut finalized = false;
        timeout(Duration::from_secs(2), async {
            loop {
                match received.recv().await.expect("Agent stopped before settling the turn") {
                    Event::Item(3, Item::Text { text, streaming: false, phase: Phase::Final, .. }) if text == "All clean." => finalized = true,
                    Event::Status(Status::Done) => break,
                    _ => {}
                }
            }
        }).await.expect("unsolicited turn never settled");
        assert!(finalized);
        actions_tx.send(Action::Close).unwrap();
        driver.await.unwrap();
    }

    #[tokio::test]
    async fn timed_out_delegation_replays_its_saved_report() {
        let root = tempfile::tempdir().unwrap();
        let (mut live, _received) = test_live(root.path());
        live.session = Some("parent-session".to_owned());
        let directory = root.path().join("delegations");
        std::fs::create_dir(&directory).unwrap();
        for (id, parent, started_at) in [
            ("0123456789abcdef", "other-session", 1),
            ("1123456789abcdef", "parent-session", 2),
            ("2123456789abcdef", "parent-session", 3),
            ("3123456789abcdef", "parent-session", 4),
        ] {
            let mut report = json!({ "id": id, "parent_session": parent, "rig": "Fable", "agent": "claude-code",
                "task": "Review this", "model": "fable", "started_at": started_at, "outcome": "completed",
                "report": id, "totals": { "durationMs": 1000, "tools": 1 } });
            if started_at == 4 { report["conversation"] = json!("2123456789abcdef"); }
            std::fs::write(directory.join(format!("{id}.json")), report.to_string()).unwrap();
        }
        let (first, again) = (json!({ "rig": "Fable", "task": "Review this" }), json!({ "subagent": "2123456789abcdef", "task": "Review this" }));
        for (tool_id, input) in [("call_0", &again), ("call_1", &first), ("call_2", &first), ("call_3", &again)] {
            live.handle(session_update(json!({
                "sessionUpdate": "tool_call", "toolCallId": tool_id, "status": "failed",
                "kind": "other", "title": "mcp_stampede_chat_delegate_to_rig",
                "rawInput": input,
                "rawOutput": { "output": "MCP tool call timed out after 3m0s: context deadline exceeded" },
            })), true).await;
        }
        let ids: Vec<_> = live.transcript.items.iter().filter_map(|item| match item {
            Item::Subagent { id, report: Some(report), .. } if id == report => Some(id.as_str()),
            _ => None,
        }).collect();
        assert_eq!(ids, ["3123456789abcdef", "1123456789abcdef", "2123456789abcdef"]);
    }

    #[tokio::test]
    async fn render_html_renders_with_tool_summary_only_when_completed_without_error() {
        let root = tempfile::tempdir().unwrap();
        let (mut live, _received) = test_live(root.path());
        let input = json!({ "title": "Preview", "html": "<p>Hi</p>", "toolSummary": "Render preview" });

        live.handle(session_update(json!({
            "sessionUpdate": "tool_call", "toolCallId": "call_1", "status": "in_progress",
            "kind": "other", "title": "mcp_stampede_chat_render_html", "rawInput": input,
        })), false).await;
        assert!(matches!(&live.transcript.items[0], Item::Tools { .. }));

        live.handle(session_update(json!({
            "sessionUpdate": "tool_call_update", "toolCallId": "call_1", "status": "completed",
            "rawOutput": { "output": "Rendered HTML in the chat." },
        })), false).await;
        assert_eq!(live.transcript.items[0], Item::Html { elided: false, title: "Preview".to_owned(), html: "<p>Hi</p>".to_owned() });

        live.handle(session_update(json!({
            "sessionUpdate": "tool_call", "toolCallId": "call_2", "status": "completed",
            "kind": "other", "title": "mcp_stampede_chat_render_html", "rawInput": input,
            "rawOutput": { "content": [{ "type": "text", "text": "This tool is turned off for this Rig." }], "isError": true },
        })), false).await;
        assert!(matches!(&live.transcript.items[1], Item::Tools { .. }));
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn new_chat_opens_without_waiting_for_agy_startup() {
        use crate::chats::startup_tests;
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        let script = root.path().join("slow-agy");
        std::fs::write(&script, r#"#!/usr/bin/env python3
import json, os, sys, time
for line in sys.stdin:
    req = json.loads(line)
    method = req.get("method")
    if method == "initialize":
        while not os.path.exists("ready"):
            time.sleep(0.01)
        resp = {"jsonrpc": "2.0", "id": req["id"], "result": {"protocolVersion": 1}}
    elif method == "session/new":
        resp = {"jsonrpc": "2.0", "id": req["id"], "result": {
            "sessionId": "slow-session",
            "modes": {"currentModeId": "default", "availableModes": [{"id": "default"}]},
            "configOptions": [],
        }}
    elif method == "session/prompt":
        sys.stdout.write(json.dumps({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": "slow-session",
            "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Ready."}},
        }}) + "\n")
        sys.stdout.flush()
        resp = {"jsonrpc": "2.0", "id": req["id"], "result": {"stopReason": "end_turn"}}
    else:
        resp = {"jsonrpc": "2.0", "id": req["id"], "result": {}}
    sys.stdout.write(json.dumps(resp) + "\n")
    sys.stdout.flush()
"#).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let env = BTreeMap::from([("AGY_CLI_PATH".to_owned(), script.display().to_string())]);
        let ready = root.path().join("ready");
        timeout(Duration::from_secs(5), async {
            let chat = startup_tests::chat(root.path(), Agent::Antigravity);
            let (driver, mut events) = start(root.path(), &chat, &env).await;
            startup_tests::send_early(&driver, &mut events).await;
            std::fs::write(&ready, "").unwrap();
            let mut saw_reply = false;
            loop {
                match events.recv().await.expect("Agent stopped before completing the prompt") {
                    Event::Item(_, Item::Text { text, streaming: false, phase: Phase::Final, .. }) if text == "Ready." => saw_reply = true,
                    Event::Status(Status::Done) => break,
                    _ => {}
                }
            }
            assert!(saw_reply);
            driver.close();
            while events.recv().await.is_some() {}
        }).await.expect("early prompt never finished");

        std::fs::remove_file(ready).unwrap();
        timeout(Duration::from_secs(2), async {
            let chat = startup_tests::chat(root.path(), Agent::Antigravity);
            let (driver, mut events) = start(root.path(), &chat, &env).await;
            driver.close();
            while events.recv().await.is_some() {}
        }).await.expect("closing mid-startup hung");
    }
}
