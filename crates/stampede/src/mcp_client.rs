//! Stampede's own MCP client: connects the Host to a server, lists its tools and calls them, with no Agent involved.

use std::{collections::HashMap, env, ffi::OsString, future::Future, path::PathBuf, process::Stdio, sync::{Arc, Mutex}, time::Duration};

use futures_util::StreamExt;
use reqwest::{StatusCode, Url, header};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, process::{ChildStdin, ChildStdout, Command}, time::{Instant, sleep, timeout}};
use tokio_util::codec::{FramedRead, LinesCodec};

use crate::{files, processes::{self, AgentChild}, secrets};

const PROTOCOL: &str = "2025-11-25";
const PROTOCOLS: [&str; 4] = [PROTOCOL, "2025-06-18", "2025-03-26", "2024-11-05"];
const START: Duration = Duration::from_secs(60);
const CALL: Duration = Duration::from_secs(120);
const IDLE: Duration = Duration::from_secs(5 * 60);
const GRACE: Duration = Duration::from_secs(2);
const MESSAGE_BYTES: usize = 4 * 1024 * 1024;
const PRINTED_BYTES: usize = 300;
pub const TOOLS: usize = 200;
const TOOL_BYTES: usize = 32 * 1024;

/// All of the Host's environment that a local server gets, so no credential reaches it unasked.
const ENVIRONMENT: [&str; 24] = [
    "HOME", "LANG", "LC_ALL", "LOGNAME", "PATH", "SHELL", "TERM", "TMPDIR", "TZ", "USER",
    "APPDATA", "COMSPEC", "HOMEDRIVE", "HOMEPATH", "LOCALAPPDATA", "PATHEXT", "PROCESSOR_ARCHITECTURE", "PROGRAMFILES", "SYSTEMDRIVE", "SYSTEMROOT", "TEMP", "TMP", "USERNAME", "USERPROFILE",
];

/// The headers Stampede sets itself.
const HEADERS: [&str; 8] = ["accept", "connection", "content-length", "content-type", "host", "mcp-protocol-version", "mcp-session-id", "transfer-encoding"];
const WITHHELD: &str = "[secret withheld]";

pub fn environment() -> impl Iterator<Item = (&'static str, OsString)> {
    ENVIRONMENT.into_iter().filter_map(|name| Some((name, env::var_os(name)?)))
}

/// Whether a secret by this name would replace something every server gets.
pub fn reserved(name: &str) -> bool {
    ENVIRONMENT.iter().chain(&HEADERS).any(|other| name.eq_ignore_ascii_case(other))
}

/// What the user entered for one server alone: a program's environment variables, or a remote service's headers.
#[derive(Default)]
pub struct Credentials(Vec<(String, String)>);

impl Credentials {
    pub fn new(mut named: Vec<(String, String)>) -> Self {
        // A secret that contains another must be withheld whole.
        named.sort_by_key(|(_, value)| std::cmp::Reverse(value.len()));
        Self(named)
    }

    fn headers(&self) -> Result<header::HeaderMap, Fault> {
        self.0.iter().map(|(name, value)| {
            let refused = |_| fault(Stage::Credentials, format!("{name} can't be sent as a header. Enter it again."));
            let value = if name.eq_ignore_ascii_case("authorization") && !value.contains(' ') { format!("Bearer {value}") } else { value.clone() };
            let mut value = header::HeaderValue::from_str(&value).map_err(|_| refused(()))?;
            value.set_sensitive(true);
            Ok((header::HeaderName::from_bytes(name.as_bytes()).map_err(|_| refused(()))?, value))
        }).collect()
    }

    fn withhold(&self, text: &str) -> String {
        self.0.iter().fold(text.to_owned(), |text, (_, value)| {
            let escaped = json!(value).to_string();
            text.replace(value, WITHHELD).replace(&escaped[1..escaped.len() - 1], WITHHELD)
        })
    }

    /// Takes the secrets out of anything a server says, so it can't pass them on to an Agent, a Device or a record.
    fn clean(&self, value: Value) -> Value {
        if self.0.is_empty() { return value; }
        match value {
            Value::String(text) => Value::String(self.withhold(&text)),
            Value::Array(values) => values.into_iter().map(|value| self.clean(value)).collect(),
            Value::Object(fields) => fields.into_iter().map(|(name, value)| (self.withhold(&name), self.clean(value))).collect(),
            Value::Number(number) => {
                let (text, number) = (number.to_string(), Value::Number(number));
                let kept = self.withhold(&text);
                if kept == text { number } else { Value::String(kept) }
            }
            other => other,
        }
    }
}

pub enum Endpoint {
    Local {
        program: PathBuf,
        arguments: Vec<String>,
        cwd: PathBuf,
        /// Where it finds programs before the Host's own PATH.
        folders: Vec<PathBuf>,
        /// A copy of the program that lasts as long as the connection.
        copy: Option<tempfile::TempPath>,
    },
    Remote(Url),
}

fn loopback(url: &Url) -> bool {
    let host = url.host_str().unwrap_or_default();
    host == "localhost" || host.trim_matches(['[', ']']).parse::<std::net::IpAddr>().is_ok_and(|address| address.is_loopback())
}

/// How far a server got before it failed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stage {
    Installation,
    /// It needs a secret the Host doesn't have, so nothing was contacted.
    Credentials,
    Connection,
    Authentication,
    Discovery,
}

#[derive(Debug)]
pub struct Fault {
    pub stage: Stage,
    pub reason: String,
    /// Whether the server may have acted on the request all the same.
    pub uncertain: bool,
    /// Whether what would run is no longer what the user reviewed.
    pub altered: bool,
}

pub fn fault(stage: Stage, reason: impl ToString) -> Fault {
    Fault { stage, reason: reason.to_string(), uncertain: false, altered: false }
}

#[derive(Clone, Debug, Serialize)]
pub struct Tool {
    pub name: String,
    pub description: String,
    pub schema: Value,
    /// What the server says of the tool, which nothing verifies.
    pub read_only: bool,
    /// Names the definition, so a changed one can be told apart.
    pub digest: String,
}

impl Tool {
    fn read(value: &Value) -> Result<Self, Fault> {
        let name = value["name"].as_str().unwrap_or_default();
        if name.is_empty() || name.len() > 128 || !name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"_-./".contains(&byte)) {
            return Err(fault(Stage::Discovery, "It offers a tool whose name Stampede can't use."));
        }
        let text = value.to_string();
        if text.len() > TOOL_BYTES { return Err(fault(Stage::Discovery, format!("The definition of its tool {name} is over 32 KiB."))); }
        Ok(Self {
            name: name.to_owned(), description: value["description"].as_str().or(value["title"].as_str()).unwrap_or_default().trim().to_owned(),
            schema: value["inputSchema"].clone(), read_only: value["annotations"]["readOnlyHint"] == true, digest: files::hash(text.as_bytes()),
        })
    }
}

struct Local {
    child: Option<AgentChild>,
    input: Option<ChildStdin>,
    output: FramedRead<ChildStdout, LinesCodec>,
    /// The end of what it printed to stderr.
    printed: Arc<Mutex<Vec<u8>>>,
    credentials: Arc<Credentials>,
    _copy: Option<tempfile::TempPath>,
}

struct Remote {
    client: reqwest::Client,
    url: Url,
    session: Option<String>,
    protocol: Option<String>,
    /// Whether it was sent anything the user entered.
    trusted: bool,
}

enum Wire {
    Local(Local),
    Remote(Remote),
}

/// An initialized connection to one server.
pub struct Session {
    wire: Wire,
    credentials: Arc<Credentials>,
    requests: u64,
    /// Whether the server said its tools changed since they were listed.
    stale: bool,
}

/// What a message from the server means to a request awaiting its answer.
enum Incoming {
    Answer(Value),
    /// The server asked for something, and this is the reply.
    Reply(Value),
    Nothing,
}

fn incoming(text: &str, id: u64, stale: &mut bool) -> Incoming {
    let Ok(message) = serde_json::from_str::<Value>(text) else { return Incoming::Nothing };
    match (message["method"].as_str(), message.get("id")) {
        (None, Some(answered)) if *answered == id => Incoming::Answer(message),
        (Some("ping"), Some(asked)) => Incoming::Reply(json!({ "jsonrpc": "2.0", "id": asked, "result": {} })),
        (Some(_), Some(asked)) => Incoming::Reply(json!({ "jsonrpc": "2.0", "id": asked, "error": { "code": -32601, "message": "Method not found" } })),
        (Some("notifications/tools/list_changed"), None) => {
            *stale = true;
            Incoming::Nothing
        }
        _ => Incoming::Nothing,
    }
}

impl Local {
    fn start(program: PathBuf, arguments: Vec<String>, cwd: PathBuf, folders: Vec<PathBuf>, copy: Option<tempfile::TempPath>, credentials: Arc<Credentials>) -> Result<Self, Fault> {
        let mut command = Command::new(&program);
        command.args(arguments).current_dir(cwd).env_clear().envs(environment());
        if !folders.is_empty() {
            let path = env::join_paths(folders.into_iter().chain(env::split_paths(&env::var_os("PATH").unwrap_or_default())));
            command.env("PATH", path.map_err(|error| fault(Stage::Installation, error))?);
        }
        command.envs(credentials.0.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        let mut child = processes::spawn_grouped_async(&mut command, processes::Group::WithoutTerminal)
            .map_err(|error| fault(Stage::Connection, format!("{} couldn't start: {error}.", program.display())))?;
        let printed = Arc::new(Mutex::new(Vec::new()));
        let (mut errors, kept) = (child.stderr.take().unwrap(), Arc::clone(&printed));
        tokio::spawn(async move {
            let mut chunk = [0; 1024];
            while let Ok(read @ 1..) = errors.read(&mut chunk).await {
                let mut kept = kept.lock().unwrap();
                kept.extend_from_slice(&chunk[..read]);
                // With room for a secret, so one cut short is never within what is shown.
                let extra = kept.len().saturating_sub(PRINTED_BYTES + secrets::BYTES);
                kept.drain(..extra);
            }
        });
        Ok(Self { input: child.stdin.take(), output: FramedRead::new(child.stdout.take().unwrap(), LinesCodec::new_with_max_length(MESSAGE_BYTES)), child: Some(child), printed, credentials, _copy: copy })
    }

    fn running(&mut self) -> bool {
        self.child.as_mut().is_some_and(|child| matches!(child.try_wait(), Ok(None)))
    }

    /// A failure, with the last thing the program said about it.
    fn failed(&self, reason: &str) -> Fault {
        let printed = self.printed.lock().unwrap();
        let printed = self.credentials.withhold(&String::from_utf8_lossy(&printed));
        fault(Stage::Connection, match printed.trim().lines().last() {
            Some(line) => format!("{reason} It last printed: {}", &line[line.ceil_char_boundary(line.len().saturating_sub(PRINTED_BYTES))..].trim()),
            None => reason.to_owned(),
        })
    }

    async fn write(&mut self, message: &Value) -> Result<(), Fault> {
        let written = match &mut self.input {
            Some(input) => async { input.write_all(format!("{message}\n").as_bytes()).await?; input.flush().await }.await.is_ok(),
            None => false,
        };
        if !written {
            // What it printed on its way out can arrive after its input closes.
            sleep(Duration::from_millis(50)).await;
            return Err(self.failed("It stopped."));
        }
        Ok(())
    }

    async fn exchange(&mut self, message: &Value, id: Option<u64>, stale: &mut bool) -> Result<Value, Fault> {
        self.write(message).await?;
        let Some(id) = id else { return Ok(Value::Null) };
        loop {
            let line = match self.output.next().await {
                Some(Ok(line)) => line,
                Some(Err(_)) => return Err(Fault { uncertain: true, ..self.failed("It sent a message over 4 MiB, or one Stampede can't read.") }),
                None => {
                    sleep(Duration::from_millis(50)).await;
                    return Err(Fault { uncertain: true, ..self.failed("It stopped before answering.") });
                }
            };
            match incoming(&line, id, stale) {
                Incoming::Answer(answer) => return Ok(answer),
                Incoming::Reply(reply) => self.write(&reply).await?,
                Incoming::Nothing => {}
            }
        }
    }
}

impl Drop for Local {
    fn drop(&mut self) {
        // Closing its input asks a server to exit by itself.
        self.input = None;
        let (Some(mut child), Ok(runtime)) = (self.child.take(), tokio::runtime::Handle::try_current()) else { return };
        runtime.spawn(async move {
            let pid = child.id();
            if timeout(GRACE, child.wait()).await.is_err() { processes::end_group(&mut child, pid, GRACE).await; }
            if let Some(pid) = pid { processes::end_remaining(pid, GRACE).await; }
        });
    }
}

impl Remote {
    fn new(url: Url, credentials: &Credentials) -> Result<Self, Fault> {
        // A redirect would take the request somewhere the user never reviewed.
        let mut client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).connect_timeout(Duration::from_secs(15)).default_headers(credentials.headers()?);
        if loopback(&url) { client = client.no_proxy(); }
        let client = client.build().map_err(|error| fault(Stage::Connection, error))?;
        Ok(Self { client, url, session: None, protocol: None, trusted: !credentials.0.is_empty() })
    }

    async fn post(&self, message: &Value) -> Result<reqwest::Response, Fault> {
        let mut request = self.client.post(self.url.clone()).header(header::CONTENT_TYPE, "application/json").header(header::ACCEPT, "application/json, text/event-stream");
        if let Some(session) = &self.session { request = request.header("Mcp-Session-Id", session); }
        if let Some(protocol) = &self.protocol { request = request.header("MCP-Protocol-Version", protocol); }
        let response = request.body(message.to_string()).send().await.map_err(|error| {
            let reason = if error.is_connect() { "Nothing answered at its address." } else { "The connection broke." };
            Fault { uncertain: !error.is_connect(), ..fault(Stage::Connection, reason) }
        })?;
        match response.status() {
            status if status.is_success() => Ok(response),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(fault(Stage::Authentication, if self.trusted { "It refused the secret you entered." } else { "It asks for a sign-in or credential." })),
            status if status.is_redirection() => Err(fault(Stage::Connection, "It redirects to another address, which you haven't reviewed.")),
            status => Err(Fault { uncertain: status.is_server_error(), ..fault(Stage::Connection, format!("It answered with HTTP status {status}.")) }),
        }
    }

    async fn exchange(&mut self, message: &Value, id: Option<u64>, stale: &mut bool) -> Result<Value, Fault> {
        let mut response = self.post(message).await?;
        if let Some(session) = response.headers().get("mcp-session-id").and_then(|value| value.to_str().ok()) { self.session = Some(session.to_owned()); }
        let Some(id) = id else { return Ok(Value::Null) };
        let broken = |reason: &str| Fault { uncertain: true, ..fault(Stage::Connection, reason) };
        let events = response.headers().get(header::CONTENT_TYPE).is_some_and(|kind| kind.as_bytes().starts_with(b"text/event-stream"));
        let (mut received, mut pending, mut data) = (0, Vec::new(), String::new());
        while let Some(chunk) = response.chunk().await.map_err(|_| broken("The connection broke before it finished answering."))? {
            received += chunk.len();
            if received > MESSAGE_BYTES { return Err(broken("It sent an answer over 4 MiB.")); }
            pending.extend_from_slice(&chunk);
            while events && let Some(end) = pending.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = pending.drain(..=end).collect();
                let line = String::from_utf8_lossy(&line);
                let line = line.trim_end_matches(['\r', '\n']);
                if let Some(text) = line.strip_prefix("data:") {
                    data.push_str(text.strip_prefix(' ').unwrap_or(text));
                    data.push('\n');
                } else if line.is_empty() {
                    match incoming(&std::mem::take(&mut data), id, stale) {
                        Incoming::Answer(answer) => return Ok(answer),
                        Incoming::Reply(reply) => { self.post(&reply).await?; }
                        Incoming::Nothing => {}
                    }
                }
            }
        }
        match incoming(&String::from_utf8_lossy(&pending), id, stale) {
            Incoming::Answer(answer) => Ok(answer),
            _ => Err(broken("Its answer isn't one an MCP server gives.")),
        }
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        let (Some(session), Ok(runtime)) = (self.session.take(), tokio::runtime::Handle::try_current()) else { return };
        let request = self.client.delete(self.url.clone()).header("Mcp-Session-Id", session).timeout(GRACE);
        runtime.spawn(async move { let _ = request.send().await; });
    }
}

impl Session {
    /// Initializes the server and lists its tools, which by MCP's rules changes nothing.
    async fn connect(endpoint: Endpoint, credentials: Credentials) -> Result<(Self, Vec<Tool>), Fault> {
        let credentials = Arc::new(credentials);
        let wire = match endpoint {
            Endpoint::Local { program, arguments, cwd, folders, copy } => Wire::Local(Local::start(program, arguments, cwd, folders, copy, Arc::clone(&credentials))?),
            Endpoint::Remote(url) => Wire::Remote(Remote::new(url, &credentials)?),
        };
        let mut session = Self { wire, credentials, requests: 0, stale: false };
        let client = json!({ "name": "stampede", "version": env!("CARGO_PKG_VERSION") });
        let answer = session.request("initialize", json!({ "protocolVersion": PROTOCOL, "capabilities": {}, "clientInfo": client }), START).await?;
        let result = answer.map_err(|reason| fault(Stage::Connection, format!("It refused to connect: {reason}")))?;
        let protocol = result["protocolVersion"].as_str().unwrap_or_default();
        if !PROTOCOLS.contains(&protocol) { return Err(fault(Stage::Connection, "It speaks a version of MCP that Stampede doesn't.")); }
        if let Wire::Remote(remote) = &mut session.wire { remote.protocol = Some(protocol.to_owned()); }
        session.exchange(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }), None, START).await?;
        if !result["capabilities"]["tools"].is_object() { return Err(fault(Stage::Discovery, "It offers no tools.")); }
        let tools = session.tools().await?;
        Ok((session, tools))
    }

    async fn exchange(&mut self, message: Value, id: Option<u64>, limit: Duration) -> Result<Value, Fault> {
        let answer = match &mut self.wire {
            Wire::Local(local) => timeout(limit, local.exchange(&message, id, &mut self.stale)).await,
            Wire::Remote(remote) => timeout(limit, remote.exchange(&message, id, &mut self.stale)).await,
        };
        answer.unwrap_or_else(|_| {
            let reason = format!("It didn't answer within {} seconds.", limit.as_secs());
            let fault = match &self.wire { Wire::Local(local) => local.failed(&reason), Wire::Remote(_) => fault(Stage::Connection, reason) };
            Err(Fault { uncertain: true, ..fault })
        })
    }

    /// The server's result, or the error it answered with instead.
    async fn request(&mut self, method: &str, params: Value, limit: Duration) -> Result<Result<Value, String>, Fault> {
        self.requests += 1;
        let id = self.requests;
        let answer = self.exchange(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }), Some(id), limit).await?;
        let mut answer = self.credentials.clean(answer);
        Ok(match answer.get("error") {
            Some(error) => Err(error["message"].as_str().unwrap_or("no reason given").chars().take(PRINTED_BYTES).collect()),
            None => Ok(answer["result"].take()),
        })
    }

    async fn tools(&mut self) -> Result<Vec<Tool>, Fault> {
        self.stale = false;
        let (mut tools, mut params) = (Vec::<Tool>::new(), json!({}));
        loop {
            let answer = self.request("tools/list", params, START).await.map_err(|fault| Fault { stage: if fault.stage == Stage::Connection { Stage::Discovery } else { fault.stage }, ..fault })?;
            let page = answer.map_err(|reason| fault(Stage::Discovery, format!("It couldn't list its tools: {reason}")))?;
            let listed = page["tools"].as_array().ok_or_else(|| fault(Stage::Discovery, "It didn't list its tools."))?;
            if listed.is_empty() && page["nextCursor"].is_string() || tools.len() + listed.len() > TOOLS {
                return Err(fault(Stage::Discovery, format!("It offers more than {TOOLS} tools.")));
            }
            for tool in listed {
                let tool = Tool::read(tool)?;
                if tools.iter().any(|other| other.name == tool.name) { return Err(fault(Stage::Discovery, format!("It offers two tools called {}.", tool.name))); }
                tools.push(tool);
            }
            match page["nextCursor"].as_str() {
                Some(cursor) => params = json!({ "cursor": cursor }),
                None => return Ok(tools),
            }
        }
    }

    fn usable(&mut self) -> bool {
        match &mut self.wire {
            Wire::Local(local) => local.running(),
            Wire::Remote(_) => true,
        }
    }
}

struct Held {
    session: Session,
    used: Instant,
}

type Slot = Arc<tokio::sync::Mutex<Option<Held>>>;

/// The Host's open connections, one per key, each closed once unused for a while.
#[derive(Default)]
pub struct Client {
    slots: Mutex<HashMap<String, Slot>>,
}

/// The only use of one connection at a time.
pub struct Turn {
    slot: Slot,
    held: tokio::sync::OwnedMutexGuard<Option<Held>>,
}

impl Client {
    /// Waits for the connection named `key`, without opening it.
    pub async fn turn(&self, key: &str) -> Turn {
        let slot = Arc::clone(self.slots.lock().unwrap().entry(key.to_owned()).or_default());
        Turn { held: Arc::clone(&slot).lock_owned().await, slot }
    }

    /// Closes every connection whose key `matches`, once a call it's in the middle of ends.
    pub fn close(&self, matches: impl Fn(&str) -> bool) {
        self.slots.lock().unwrap().retain(|key, _| !matches(key));
    }
}

impl Turn {
    /// Connects unless it already is, or anew if asked. Gives the tools whenever they were listed again.
    pub async fn connect(&mut self, endpoint: impl Future<Output = Result<(Endpoint, Credentials), Fault>>, anew: bool) -> Result<Option<Vec<Tool>>, Fault> {
        if anew || self.held.as_mut().is_some_and(|held| !held.session.usable()) { *self.held = None; }
        let listed = match self.held.as_mut() {
            None => {
                let (endpoint, credentials) = endpoint.await?;
                let (session, tools) = Session::connect(endpoint, credentials).await?;
                *self.held = Some(Held { session, used: Instant::now() });
                Some(tools)
            }
            // A local server can queue a change notification while nobody reads its output.
            Some(held) if matches!(held.session.wire, Wire::Local(_)) || held.session.stale => match held.session.tools().await {
                Ok(tools) => Some(tools),
                Err(fault) => {
                    *self.held = None;
                    return Err(fault);
                }
            },
            Some(_) => None,
        };
        self.expire();
        Ok(listed)
    }

    /// Calls a tool once. A failure closes the connection, and is never retried here.
    pub async fn call(&mut self, name: &str, arguments: Value, meta: Option<Value>) -> Result<Result<Value, String>, Fault> {
        // Out of its slot, so a call dropped halfway takes the connection with it.
        let Some(mut held) = self.held.take() else { return Err(fault(Stage::Connection, "It isn't connected.")) };
        let mut params = json!({ "name": name, "arguments": arguments });
        if let Some(meta) = meta { params["_meta"] = meta; }
        let answer = held.session.request("tools/call", params, CALL).await?;
        held.used = Instant::now();
        *self.held = Some(held);
        self.expire();
        Ok(answer)
    }

    fn expire(&self) {
        let slot = Arc::downgrade(&self.slot);
        tokio::spawn(async move {
            sleep(IDLE).await;
            let Some(slot) = slot.upgrade() else { return };
            let mut held = slot.lock().await;
            if held.as_ref().is_some_and(|held| held.used.elapsed() >= IDLE) { *held = None; }
        });
    }
}
