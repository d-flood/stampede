use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    fs, io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

#[cfg(unix)]
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::{
    process::{ChildStdin, ChildStdout, Command},
    sync::{mpsc::{self, UnboundedReceiver, UnboundedSender}, oneshot},
    time::{Instant, interval, sleep, timeout},
};
#[cfg(unix)]
use tokio_tungstenite::{
    WebSocketStream, client_async_with_config,
    tungstenite::{Message, protocol::WebSocketConfig},
};

#[cfg(unix)]
use tokio::io::Join;
#[cfg(windows)]
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use crate::processes::AgentChild as Child;

use super::{
    AgentCommand, Answer, Builtin, CLOSING, Cache, Capabilities, Chat, Choice, CommandStatus, Context, Driver, Event, Item, Notice, Outcome, Phase, Setting,
    Settings, Subagent, Todo, TodoStatus, Tokens, ToolCall, ToolKind, Image, Question, Scope, diff, relative, seconds, unified, words,
    html, HOUR, Lapse, SideOutcome, side_run,
};
use crate::{
    config::{Agent, AgentSettings, codex_policy},
    chats::Status,
    usage::{Reading, ResetCredits, ResetOutcome, Snapshot, Window},
};

const HEARTBEAT: Duration = Duration::from_secs(5);
const RECONNECTING: Duration = Duration::from_secs(30);
const REPLAY: Duration = Duration::from_secs(5);
const LISTING: Duration = Duration::from_secs(5);

const SOURCES: [&str; 5] = ["cli", "vscode", "exec", "appServer", "unknown"];
const STANDARD: &str = "default";

pub struct Codex {
    requests: UnboundedSender<Request>,
}

enum Request {
    Send(String, Vec<Image>),
    Retry,
    Interrupt,
    Answer(String, Answer),
    Run(Builtin),
    Close,
    Delegated(Item),
    Shell(String),
    Checkpoint(usize, oneshot::Sender<Option<String>>),
}

enum EarlyRequest {
    Send(String, Vec<Image>),
    Retry(Value),
    Shell(String),
    Choose(Setting, String),
}

impl EarlyRequest {
    fn turn(&self) -> bool {
        matches!(self, Self::Send(..) | Self::Retry(_))
    }
}

impl Driver for Codex {
    fn send(&self, text: &str, images: &[Image]) {
        let _ = self.requests.send(Request::Send(text.to_owned(), images.to_vec()));
    }

    fn retry(&self) {
        let _ = self.requests.send(Request::Retry);
    }

    fn interrupt(&self) {
        let _ = self.requests.send(Request::Interrupt);
    }

    fn answer(&self, request_id: &str, answer: Answer) {
        let _ = self.requests.send(Request::Answer(request_id.to_owned(), answer));
    }

    fn run(&self, builtin: Builtin) {
        let _ = self.requests.send(Request::Run(builtin));
    }

    fn delegated(&self, item: Item) {
        let _ = self.requests.send(Request::Delegated(item));
    }

    fn close(&self) {
        let _ = self.requests.send(Request::Close);
    }

    fn shell(&self, command: &str, _setting: Option<Vec<String>>) {
        let _ = self.requests.send(Request::Shell(command.to_owned()));
    }

    fn checkpoint(&self, index: usize, reply: oneshot::Sender<Option<String>>) {
        let _ = self.requests.send(Request::Checkpoint(index, reply));
    }
}

pub async fn start(data_dir: &Path, chat: &Chat, env: &BTreeMap<String, String>) -> io::Result<(Codex, UnboundedReceiver<Event>)> {
    let (events, received) = mpsc::unbounded_channel();
    let mut transcript = Transcript::new("", &chat.cwd, events);
    transcript.data_dir = Some(data_dir.to_owned());
    transcript.chat_tools = ChatTools::new(chat);
    transcript.settings = Settings { chosen: chat.settings.chosen.clone(), pending: Vec::new() };
    // Runs give up a Claim when its Chat can't start, so they wait for Codex.
    if chat.duty.is_some() {
        let (connection, proxy, thread, started) = establish(data_dir.to_owned(), transcript.chat_tools.clone(), chat.cwd.clone(), env.clone(), chat.settings.chosen.clone()).await?;
        transcript.connected(thread, &started);
        return Ok((run(connection, proxy, transcript, data_dir, &chat.cwd, env), received));
    }
    let (requests, pending) = mpsc::unbounded_channel();
    transcript.storage_roots = writable_roots(data_dir, env);
    // A restored Chat that was still starting lost its early prompts.
    if chat.status != Status::Done { transcript.report(Status::Done); }
    transcript.report_settings();
    tokio::spawn(boot(pending, transcript, data_dir.to_owned(), chat.cwd.clone(), env.clone()));
    Ok((Codex { requests }, received))
}

async fn establish(
    data_dir: PathBuf,
    chat_tools: ChatTools,
    cwd: PathBuf,
    env: BTreeMap<String, String>,
    settings: AgentSettings,
) -> io::Result<(Connection, Child, String, Value)> {
    let (mut connection, proxy, mut params) = chat_tools.connect(&data_dir, &cwd, &env).await?;
    apply_settings(&mut params, &settings);
    let started = connection.call("thread/start", params).await?;
    let thread = started["thread"]["id"].as_str().ok_or_else(|| io::Error::other("thread/start gave no thread"))?.to_owned();
    Ok((connection, proxy, thread, started))
}

/// Connects a fresh Codex Chat off the creation path, holding the requests that arrive meanwhile.
async fn boot(mut pending: UnboundedReceiver<Request>, mut transcript: Transcript, data_dir: PathBuf, cwd: PathBuf, env: BTreeMap<String, String>) {
    let mut queued = Vec::new();
    loop {
        transcript.ready = false;
        transcript.declare();
        let opening = establish(data_dir.clone(), transcript.chat_tools.clone(), cwd.clone(), env.clone(), transcript.settings.chosen.clone());
        tokio::pin!(opening);
        let opened = loop {
            tokio::select! {
                result = &mut opening => break result,
                request = pending.recv() => if !early(&mut transcript, &mut queued, request) { return },
            }
        };
        match opened {
            Ok((connection, proxy, thread, started)) => {
                transcript.connected(thread, &started);
                return drive(connection, proxy, transcript, pending, data_dir, cwd, env, queued).await;
            }
            Err(error) => {
                let turn = queued.iter().any(EarlyRequest::turn);
                drop_turns(&mut transcript, &mut queued);
                transcript.push(Item::Notice { notice: Notice::Error, text: error.to_string() });
                if turn { transcript.report(Status::Done); }
                transcript.ready = true;
                transcript.declare();
                // Stay open so the user can see the startup error, fix Codex, and send or run a command again.
                let held = queued.len();
                while queued.len() == held {
                    if !early(&mut transcript, &mut queued, pending.recv().await) { return }
                }
            }
        }
    }
}

/// Handles a request that arrives before Codex is ready, giving false on Close.
fn early(transcript: &mut Transcript, queued: &mut Vec<EarlyRequest>, request: Option<Request>) -> bool {
    match request {
        Some(Request::Close) | None => return false,
        Some(Request::Send(text, images)) => {
            transcript.push_provisional_user(&text, &images);
            transcript.booting();
            queued.push(EarlyRequest::Send(text, images));
        }
        Some(Request::Retry) => if let Some(input) = transcript.last_input.clone() {
            transcript.booting();
            queued.push(EarlyRequest::Retry(input));
        },
        Some(Request::Interrupt) => if queued.iter().any(EarlyRequest::turn) {
            drop_turns(transcript, queued);
            queued.clear();
            transcript.push(Item::interrupted());
            transcript.report(Status::Done);
        },
        Some(Request::Run(Builtin::Model(model))) => choose_early(transcript, queued, Setting::Model, model),
        Some(Request::Run(Builtin::Effort(effort))) => choose_early(transcript, queued, Setting::Effort, effort),
        Some(Request::Run(Builtin::Speed(speed))) => choose_early(transcript, queued, Setting::Speed, speed),
        Some(Request::Run(Builtin::Mode(mode))) => choose_early(transcript, queued, Setting::Mode, mode),
        Some(Request::Delegated(item)) => transcript.delegated(item),
        Some(Request::Checkpoint(_, reply)) => { let _ = reply.send(None); }
        Some(Request::Shell(command)) => queued.push(EarlyRequest::Shell(command)),
        Some(_) => {}
    }
    true
}

/// Holds a setting changed after an early prompt for the turn after it, as Codex would mid-turn.
fn choose_early(transcript: &mut Transcript, queued: &mut Vec<EarlyRequest>, setting: Setting, value: String) {
    if queued.iter().any(EarlyRequest::turn) {
        queued.push(EarlyRequest::Choose(setting, value));
    } else {
        transcript.choose(setting, value);
    }
}

/// Drops early prompts, applying the setting changes held for them.
fn drop_turns(transcript: &mut Transcript, queued: &mut Vec<EarlyRequest>) {
    transcript.provisional_users.clear();
    for item in std::mem::take(queued) {
        match item {
            EarlyRequest::Send(..) | EarlyRequest::Retry(_) => {}
            EarlyRequest::Choose(setting, value) => transcript.choose(setting, value),
            shell => queued.push(shell),
        }
    }
}

pub async fn resume(data_dir: &Path, chat: &Chat, env: &BTreeMap<String, String>) -> io::Result<(Codex, UnboundedReceiver<Event>)> {
    let thread = chat.agent_session.as_deref().ok_or_else(|| io::Error::other("the chat has no thread"))?;
    let (events, received) = mpsc::unbounded_channel();
    let mut transcript = Transcript::new(thread, &chat.cwd, events);
    transcript.data_dir = Some(data_dir.to_owned());
    transcript.chat_tools = ChatTools::new(chat);
    transcript.status = chat.status;
    transcript.settings = chat.settings.clone();
    transcript.plan_resolved = chat.plan_resolved.clone();
    let (connection, proxy) = rejoin(data_dir, env, &mut transcript, chat.restore_settings).await?;
    Ok((run(connection, proxy, transcript, data_dir, &chat.cwd, env), received))
}

/// Copies `source`, or with `turn` only through the turn before it, into a thread for `chat` with its settings, giving `None` when `turn` is the first.
pub async fn fork(data_dir: &Path, chat: &Chat, env: &BTreeMap<String, String>, source: &str, turn: Option<&str>) -> io::Result<Option<String>> {
    let (mut connection, _proxy, mut params) = ChatTools::new(chat).connect(data_dir, &chat.cwd, env).await?;
    apply_settings(&mut params, &chat.settings.chosen);
    params["threadId"] = json!(source);
    params["excludeTurns"] = json!(true);
    if let Some(turn) = turn {
        let listed = json!({ "threadId": source, "sortDirection": "asc", "itemsView": "notLoaded" });
        let turns = connection.pages("thread/turns/list", listed, &mut Vec::new()).await?;
        let position = turns.iter().position(|listed| listed["id"] == turn).ok_or_else(|| io::Error::other("The message's turn is no longer in the thread."))?;
        let Some(last) = position.checked_sub(1).map(|previous| &turns[previous]["id"]) else { return Ok(None) };
        params["lastTurnId"] = last.clone();
    }
    let forked = connection.call("thread/fork", params).await?;
    let id = forked["thread"]["id"].as_str().ok_or_else(|| io::Error::other("thread/fork gave no thread"))?.to_owned();
    let _ = connection.call("thread/unsubscribe", json!({ "threadId": id })).await;
    Ok(Some(id))
}

pub async fn side_question(data_dir: &Path, chat: &Chat, env: &BTreeMap<String, String>, prompt: &str, cancel: &mut oneshot::Receiver<()>) -> SideOutcome {
    let fork = async {
        let source = chat.agent_session.as_deref().ok_or_else(|| io::Error::other("the chat has no thread"))?;
        let (mut connection, proxy, mut params) = ChatTools::new(chat).connect(data_dir, &chat.cwd, env).await?;
        apply_settings(&mut params, &chat.settings.chosen);
        params["threadId"] = json!(source);
        params["ephemeral"] = json!(true);
        params["excludeTurns"] = json!(true);
        params["sandbox"] = json!("read-only");
        params["approvalPolicy"] = json!("on-request");
        params["approvalsReviewer"] = json!("user");
        let forked = connection.call("thread/fork", params).await?;
        let id = forked["thread"]["id"].as_str().ok_or_else(|| io::Error::other("thread/fork gave no thread"))?.to_owned();
        Ok::<_, io::Error>((connection, proxy, id))
    };
    let (mut connection, _proxy, id) = match fork.await {
        Ok(forked) => forked,
        Err(_) => return SideOutcome::Unsupported,
    };
    let outcome = if matches!(cancel.try_recv(), Err(oneshot::error::TryRecvError::Empty)) {
        match connection.side_turn(&id, prompt, cancel).await {
            Ok(outcome) => outcome,
            Err(error) => SideOutcome::Failed(error.to_string()),
        }
    } else {
        SideOutcome::Cancelled
    };
    let _ = timeout(CLOSING, connection.call("thread/unsubscribe", json!({ "threadId": id }))).await;
    outcome
}

async fn rejoin(
    data_dir: &Path,
    env: &BTreeMap<String, String>,
    transcript: &mut Transcript,
    restore_settings: bool,
) -> io::Result<(Connection, Child)> {
    let (mut connection, proxy, mut params) = transcript.chat_tools.connect(data_dir, &transcript.cwd, env).await?;
    params["threadId"] = json!(transcript.thread);
    params["excludeTurns"] = json!(true);
    let id = connection.request("thread/resume", params).await?;
    let mut replay = Vec::new();
    let resumed = loop {
        let mut message = connection.next().await.ok_or_else(|| io::Error::other("codex hung up during thread/resume"))?;
        if response(&message) == Some(id) {
            if let Some(error) = message.get("error") {
                if error["message"].as_str().is_some_and(|message| message.starts_with("no rollout found for thread id")) {
                    return Err(io::Error::other(super::Unresumable::Missing));
                }
                return Err(io::Error::other(format!("thread/resume: {error}")));
            }
            break message["result"].take();
        }
        if message.get("method").is_some() && message.get("id").is_some() {
            replay.push(message);
        }
    };
    let mut held = Vec::new();
    let turns = connection.history(&transcript.thread, &mut held).await?;
    let mut done = HashSet::new();
    finished(&turns, &mut done);
    let saved = std::mem::replace(&mut transcript.settings, current(&resumed));
    for setting in [Setting::Model, Setting::Effort, Setting::Speed, Setting::Mode] {
        let value = saved.get(setting);
        if saved.pending.contains(&setting) || restore_settings && value.is_some() && value != transcript.settings.get(setting) {
            *transcript.settings.get_mut(setting) = value.clone();
            transcript.settings.mark_pending(setting);
        }
    }
    transcript.report_settings();
    if let Some(name) = resumed["thread"]["name"].as_str() {
        let _ = transcript.events.send(Event::Title(name.to_owned()));
    }
    let status = transcript.resumed(&turns);
    transcript.status = status;
    for child in transcript.subagents.keys().cloned().collect::<Vec<_>>() {
        let read = connection.hold("thread/read", json!({ "threadId": child }), &mut held).await.unwrap_or_default();
        let turns = connection.history(&child, &mut held).await.unwrap_or_default();
        finished(&turns, &mut done);
        transcript.rejoined(&child, &read["thread"], &turns);
    }
    transcript.unread.clear();
    transcript.lists.retain(|_, list| !matches!(list, List::Thread(_)));
    replay.extend(held.into_iter().filter(|message| !stale(message, &done)));
    for message in replay {
        transcript.read(&message);
    }
    if resumed["thread"]["status"]["activeFlags"].as_array().is_some_and(|flags| !flags.is_empty())
        && transcript.asked.is_empty()
    {
        let _ = timeout(REPLAY, async {
            while let Some(message) = connection.next().await {
                transcript.read(&message);
                if !transcript.asked.is_empty() || transcript.turn.is_none() {
                    break;
                }
            }
        })
        .await;
    }
    let _ = timeout(REPLAY, connection.shells(transcript, true)).await;
    transcript.report(transcript.status);
    if transcript.turn.is_none() { transcript.propose(); }
    Ok((connection, proxy))
}

/// Names a Codex Subagent by its nickname, keeping its role beside it, or else by its role.
fn identify(subagent: &mut Subagent, thread: &Value) {
    let role = thread["agentRole"].as_str().map(str::to_owned);
    match thread["agentNickname"].as_str() {
        Some(nickname) => (subagent.name, subagent.role) = (Some(nickname.to_owned()), role),
        None if role.is_some() => subagent.name = role,
        None => {}
    }
}

/// Adds the ids of the turns and items `turns` holds finished.
fn finished(turns: &[Value], done: &mut HashSet<String>) {
    for turn in turns {
        for value in std::iter::once(turn).chain(turn["items"].as_array().into_iter().flatten()) {
            if value["status"] != "inProgress" && let Some(id) = value["id"].as_str() {
                done.insert(id.to_owned());
            }
        }
    }
}

/// Whether `message`, which arrived while history was paged in, notifies of something that history already holds finished.
fn stale(message: &Value, done: &HashSet<String>) -> bool {
    let params = &message["params"];
    let ids = [&params["item"]["id"], &params["itemId"], &params["turn"]["id"]];
    message.get("id").is_none() && ids.into_iter().any(|id| id.as_str().is_some_and(|id| done.contains(id)))
}

async fn reconnect(
    data_dir: &Path,
    env: &BTreeMap<String, String>,
    transcript: &mut Transcript,
) -> Option<(Connection, Child)> {
    let deadline = Instant::now() + RECONNECTING;
    loop {
        match rejoin(data_dir, env, transcript, false).await {
            Ok(rejoined) => return Some(rejoined),
            Err(_) if Instant::now() < deadline => sleep(Duration::from_secs(1)).await,
            Err(error) => {
                eprintln!("cannot reconnect to codex thread {}: {error}", transcript.thread);
                return None;
            }
        }
    }
}

/// This cwd's threads, non-interactive ones included.
pub(super) struct Catalogue {
    connection: Connection,
    proxy: Child,
}

impl Catalogue {
    pub(super) async fn open(cwd: &Path, env: &BTreeMap<String, String>) -> io::Result<Self> {
        let (connection, proxy) = timeout(RECONNECTING, connect(cwd, env)).await??;
        Ok(Self { connection, proxy })
    }

    pub(super) async fn list(&mut self) -> io::Result<Vec<Value>> {
        let params = json!({ "sourceKinds": SOURCES, "sortKey": "updated_at", "modelProviders": [] });
        timeout(RECONNECTING, self.connection.pages("thread/list", params, &mut Vec::new())).await?
    }

    pub(super) async fn snapshot(&mut self, session: &str, cwd: &Path, data: &Path) -> io::Result<Vec<Item>> {
        let turns = timeout(RECONNECTING, self.connection.history(session, &mut Vec::new())).await??;
        let (events, mut received) = mpsc::unbounded_channel();
        let mut transcript = Transcript::new(session, cwd, events);
        transcript.data_dir = Some(data.to_owned());
        transcript.resumed(&turns);
        let mut items = Vec::new();
        while let Ok(event) = received.try_recv() {
            match event {
                Event::Item(index, mut item) => {
                    super::transform_item(data, cwd, &mut item);
                    item.trim_snapshot();
                    if let Some(existing) = items.get_mut(index) { *existing = item; } else { items.push(item); }
                }
                Event::Truncate(len) => items.truncate(len),
                _ => (),
            }
        }
        Ok(items)
    }

    pub(super) async fn close(mut self) {
        drop(self.connection);
        let _ = self.proxy.kill().await;
    }
}

pub async fn options(cwd: &Path, env: &BTreeMap<String, String>, settings: &AgentSettings) -> io::Result<(Vec<Value>, AgentSettings)> {
    let (mut connection, mut proxy) = connect(cwd, env).await?;
    let result = async {
        let mut models = Vec::new();
        let mut cursor = Value::Null;
        loop {
            let listed = connection.call("model/list", json!({ "cursor": cursor })).await?;
            models.extend(listed["data"].as_array().into_iter().flatten().cloned());
            cursor = listed["nextCursor"].clone();
            if cursor.is_null() { break; }
        }
        let config = connection.config(cwd).await?;
        let default = models.iter().find(|model| model["isDefault"] == true);
        let model = settings.model.as_deref().or(config["model"].as_str())
            .or_else(|| default.and_then(|model| model["model"].as_str()));
        let listed = models.iter().find(|listed| listed["model"].as_str() == model);
        let effort = settings.effort.as_deref().or(config["model_reasoning_effort"].as_str())
            .or_else(|| listed.and_then(|model| model["defaultReasoningEffort"].as_str()));
        let settings = AgentSettings { model: model.map(str::to_owned), effort: effort.map(str::to_owned), ..settings.clone() };
        Ok((models, settings))
    }.await;
    let _ = proxy.kill().await;
    result
}

pub(crate) async fn account(env: &BTreeMap<String, String>) -> io::Result<Value> {
    let (mut connection, mut proxy) = connect(&crate::home(), env).await?;
    let result = connection.call("account/read", json!({})).await;
    let _ = proxy.kill().await;
    result
}

pub(crate) async fn logout(env: &BTreeMap<String, String>) -> io::Result<()> {
    let (mut connection, mut proxy) = connect(&crate::home(), env).await?;
    let result = connection.call("account/logout", json!({})).await.map(|_| ());
    let _ = proxy.kill().await;
    result
}

pub(crate) async fn login_session(
    env: &BTreeMap<String, String>,
    device_code: bool,
    mut cancel: tokio::sync::watch::Receiver<bool>,
    mut on_prompt: impl FnMut(crate::toolkit::AuthPrompt),
) -> io::Result<()> {
    let home = crate::home();
    let (mut connection, mut proxy) = tokio::select! {
        connected = connect(&home, env) => connected?,
        () = crate::toolkit::auth::cancelled(&mut cancel) => return Err(io::ErrorKind::Interrupted.into()),
    };
    let outcome = async {
        let params = if device_code { json!({ "type": "chatgptDeviceCode" }) } else { json!({ "type": "chatgpt" }) };
        let login = connection.call("account/login/start", params).await?;
        let login_id = login["loginId"].clone();
        if *cancel.borrow() {
            // The loop below ends the login Codex has just started.
        } else if device_code {
            let url = login["verificationUrl"].as_str().filter(|url| url.starts_with("https://"))
                .ok_or_else(|| io::Error::other("Codex did not return a verification link"))?.to_owned();
            let code = login["userCode"].as_str().filter(|code| !code.is_empty())
                .ok_or_else(|| io::Error::other("Codex did not return a verification code"))?.to_owned();
            on_prompt(crate::toolkit::AuthPrompt::DeviceCode { url, code });
        } else {
            let url = login["authUrl"].as_str().filter(|url| url.starts_with("https://"))
                .ok_or_else(|| io::Error::other("Codex did not return a sign-in link"))?.to_owned();
            let open = url.clone();
            let opened = tokio::task::spawn_blocking(move || crate::install::open_url(&open)).await
                .ok().and_then(Result::ok).is_some();
            on_prompt(crate::toolkit::AuthPrompt::Browser { url: Some(url), opened_on_host: opened, can_use_code: true });
        }
        loop {
            tokio::select! {
                () = crate::toolkit::auth::cancelled(&mut cancel) => {
                    if let Some(id) = login_id.as_str() {
                        let _ = timeout(Duration::from_secs(3), connection.call("account/login/cancel", json!({ "loginId": id }))).await;
                    }
                    return Err(io::ErrorKind::Interrupted.into());
                }
                message = connection.next() => {
                    let Some(message) = message else {
                        return Err(io::Error::other("Codex closed before sign-in finished."));
                    };
                    if message["method"] == "account/login/completed" && message["params"]["loginId"] == login_id {
                        if message["params"]["success"] == true { return Ok(()); }
                        let reason = message["params"]["error"].as_str().filter(|text| !text.trim().is_empty())
                            .unwrap_or("Codex sign-in did not finish.");
                        return Err(io::Error::other(reason.to_owned()));
                    }
                }
            }
        }
    }.await;
    let _ = proxy.kill().await;
    outcome
}

async fn connect(cwd: &Path, env: &BTreeMap<String, String>) -> io::Result<(Connection, Child)> {
    let (mut connection, proxy) = transport(cwd, env).await?;
    let client = json!({ "name": "stampede", "title": "Stampede", "version": env!("CARGO_PKG_VERSION") });
    let initialize = json!({ "clientInfo": client, "capabilities": { "experimentalApi": true } });
    connection.call("initialize", initialize).await?;
    connection.write(json!({ "method": "initialized" })).await?;
    Ok((connection, proxy))
}

#[cfg(unix)]
async fn transport(cwd: &Path, env: &BTreeMap<String, String>) -> io::Result<(Connection, Child)> {
    let mut daemon = codex(cwd, env);
    if env.contains_key("STAMPEDE_SCRATCH") {
        for name in crate::storage::ENVIRONMENT { daemon.env_remove(name); }
    }
    let daemon = daemon.args(["app-server", "daemon", "start"]).stdout(Stdio::null()).kill_on_drop(true).status().await?;
    if !daemon.success() {
        return Err(io::Error::other(format!("codex app-server daemon start: {daemon}")));
    }
    let mut proxy = codex(cwd, env)
        .args(["app-server", "proxy"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    // The proxy relays raw bytes to the daemon's control socket, which speaks WebSocket.
    let stdio = tokio::io::join(proxy.stdout.take().unwrap(), proxy.stdin.take().unwrap());
    // A page of history holding generated images can exceed tungstenite's default frame and message limits.
    let config = WebSocketConfig::default().max_frame_size(None).max_message_size(None);
    let (socket, _) = client_async_with_config("ws://localhost/", stdio, Some(config)).await.map_err(io::Error::other)?;
    Ok((Connection { socket, next: 0 }, proxy))
}

#[cfg(windows)]
async fn transport(cwd: &Path, env: &BTreeMap<String, String>) -> io::Result<(Connection, Child)> {
    let mut command = codex(cwd, env);
    command.args(["app-server", "--stdio"]).stdin(Stdio::piped()).stdout(Stdio::piped()).kill_on_drop(true);
    let mut child = crate::processes::spawn_agent_async(&mut command)?;
    let incoming = BufReader::new(child.stdout.take().unwrap()).lines();
    let stdin = child.stdin.take().unwrap();
    Ok((Connection { incoming, stdin, next: 0 }, child))
}

fn run(
    connection: Connection,
    proxy: Child,
    mut transcript: Transcript,
    data_dir: &Path,
    cwd: &Path,
    env: &BTreeMap<String, String>,
) -> Codex {
    let (requests, pending) = mpsc::unbounded_channel();
    let (data_dir, cwd, env) = (data_dir.to_owned(), cwd.to_owned(), env.clone());
    transcript.storage_roots = writable_roots(&data_dir, &env);
    tokio::spawn(drive(connection, proxy, transcript, pending, data_dir, cwd, env, Vec::new()));
    Codex { requests }
}

async fn drive(
    mut connection: Connection,
    mut proxy: Child,
    mut transcript: Transcript,
    mut pending: UnboundedReceiver<Request>,
    data_dir: PathBuf,
    cwd: PathBuf,
    env: BTreeMap<String, String>,
    mut queued: Vec<EarlyRequest>,
) {
    // The proxy outlives a daemon that has gone until it next relays something.
    let mut heartbeat = interval(HEARTBEAT);
    transcript.report_settings();
    transcript.declare();
    let lists = [("model/list", json!({}), List::Models), ("skills/list", json!({ "cwds": [cwd] }), List::Skills)];
    for (method, params, list) in lists {
        if let Ok(id) = connection.request(method, params).await {
            transcript.lists.insert(id, list);
        }
    }
    if queued.iter().any(EarlyRequest::turn) {
        // Early prompts may name skills, and the settings held for them need the models.
        let overdue = sleep(LISTING);
        tokio::pin!(overdue);
        while !transcript.lists.is_empty() && queued.iter().any(EarlyRequest::turn) {
            tokio::select! {
                message = connection.next() => match message {
                    Some(message) => transcript.live(&message).await,
                    None => break,
                },
                request = pending.recv() => if !early(&mut transcript, &mut queued, request) {
                    let _ = timeout(CLOSING, connection.close(&mut transcript)).await;
                    let _ = proxy.kill().await;
                    return;
                },
                _ = &mut overdue => break,
            }
        }
        let _ = transcript.events.send(Event::Activity(None));
    }
    for item in queued {
        match item {
            EarlyRequest::Send(text, images) => {
                let mut input = vec![json!({ "type": "text", "text": text, "text_elements": [] })];
                input.extend(images.iter().map(|image| json!({ "type": "image", "url": format!("data:{};base64,{}", image.media_type, image.data) })));
                input.extend(transcript.skill(&text));
                let _ = connection.send(&mut transcript, Value::Array(input)).await;
            }
            EarlyRequest::Retry(input) => {
                let _ = connection.send(&mut transcript, input).await;
            }
            EarlyRequest::Shell(command) => {
                let _ = connection.request("thread/shellCommand", json!({ "threadId": transcript.thread, "command": command })).await;
            }
            EarlyRequest::Choose(setting, value) => transcript.choose(setting, value),
        }
    }
    loop {
            tokio::select! {
                request = pending.recv() => match request {
                    Some(Request::Send(text, images)) => {
                        let mut input = vec![json!({ "type": "text", "text": text, "text_elements": [] })];
                        input.extend(images.iter().map(|image| json!({ "type": "image", "url": format!("data:{};base64,{}", image.media_type, image.data) })));
                        input.extend(transcript.skill(&text));
                        let _ = connection.send(&mut transcript, Value::Array(input)).await;
                    }
                    Some(Request::Delegated(item)) => transcript.delegated(item),
                    Some(Request::Checkpoint(index, reply)) => { let _ = reply.send(transcript.checkpoints.get(&index).cloned()); }
                    Some(Request::Shell(command)) => {
                        let _ = connection.request("thread/shellCommand", json!({ "threadId": transcript.thread, "command": command })).await;
                    }
                    Some(Request::Retry) => {
                        if let Some(input) = transcript.last_input.clone() {
                            let _ = connection.send(&mut transcript, input).await;
                        }
                    }
                    Some(Request::Interrupt) => {
                        let _ = connection.interrupt(&mut transcript).await;
                    }
                    Some(Request::Answer(id, answer)) => {
                        if transcript.plan.as_ref().is_some_and(|(plan, _)| plan == &id) {
                            transcript.plan = None;
                            transcript.plan_resolved = Some(id.clone());
                            let _ = transcript.events.send(Event::PlanResolved(id.clone()));
                            let text = match answer {
                                Answer::Allow => {
                                    transcript.choose(Setting::Mode, "default".to_owned());
                                    Some("Implement the plan.".to_owned())
                                }
                                Answer::Deny { instead } => instead,
                                _ => None,
                            };
                            if let Some(text) = text {
                                let input = json!([{ "type": "text", "text": text, "text_elements": [] }]);
                                let _ = connection.send(&mut transcript, input).await;
                            }
                            continue;
                        }
                        let Some((rpc, grant)) = transcript.resolved(&id) else { continue };
                        let questions = transcript.questions.remove(&id);
                        let question = questions.is_some();
                        let result = if let Some(questions) = questions {
                            let answers = match &answer {
                                Answer::Answers(answers) => answers.clone(),
                                Answer::Deny { instead: Some(text) } => vec![vec![text.clone()]; questions.len()],
                                _ => vec![Vec::new(); questions.len()],
                            };
                            let mapped = questions.iter().zip(answers).map(|(q, answers)| (q.id.clone(), json!({ "answers": answers }))).collect::<serde_json::Map<_, _>>();
                            json!({ "answers": mapped })
                        } else { match (&answer, grant) {
                            (Answer::Allow, Some(permissions)) => json!({ "permissions": permissions, "scope": "turn" }),
                            (Answer::Deny { .. }, Some(_)) => json!({ "permissions": {}, "scope": "turn" }),
                            (Answer::Allow, None) => json!({ "decision": "accept" }),
                            (Answer::Rules(_), None) if cfg!(windows) => json!({ "decision": "decline" }),
                            (Answer::Rules(rules), None) if rules.iter().all(|rule| rule.scope == Scope::Chat) => json!({ "decision": "acceptForSession" }),
                            (Answer::Rules(rules), None) => {
                                match persist_extra_rules(&env, rules) {
                                    Ok(()) => {
                                        json!({ "decision": { "acceptWithExecpolicyAmendment": { "execpolicy_amendment": rules[0].prefix } } })
                                    }
                                    Err(error) => {
                                        transcript.push(Item::Notice { notice: Notice::Error, text: format!("Could not save approval rules: {error}") });
                                        json!({ "decision": "decline" })
                                    }
                                }
                            },
                            (Answer::Deny { instead: None }, None) => json!({ "decision": "cancel" }),
                            _ => json!({ "decision": "decline" }),
                        }};
                        if connection.write(json!({ "id": rpc, "result": result })).await.is_err() {
                            continue;
                        }
                        if question { continue; }
                        let Answer::Deny { instead: Some(text) } = answer else { continue };
                        let input = json!([{ "type": "text", "text": text, "text_elements": [] }]);
                        let _ = connection.send(&mut transcript, input).await;
                    }
                    Some(Request::Run(Builtin::Rewind(mut rewind))) if transcript.idle() => {
                        if let Some(turn) = transcript.checkpoints.get(&rewind.index).cloned() {
                            let boundary = transcript.checkpoints.iter().filter(|(_, id)| **id == turn).map(|(index, _)| *index).min().unwrap_or(rewind.index);
                            let params = json!({ "threadId": transcript.thread, "beforeTurnId": turn });
                            transcript.report(Status::Working);
                            if !rewind.restore_files().await { transcript.report(Status::Done); continue; }
                            match connection.call("thread/revert", params).await {
                                Ok(_) => {
                                    let turns = connection.history(&transcript.thread, &mut Vec::new()).await;
                                    let _ = transcript.events.send(Event::QuestionsTruncated(boundary));
                                    transcript.status = Status::Done;
                                    transcript.resumed(turns.as_deref().unwrap_or_default());
                                    let _ = transcript.events.send(Event::Reset);
                                    if let Err(error) = turns {
                                        transcript.push(Item::Notice { notice: Notice::Error, text: error.to_string() });
                                    }
                                    transcript.push(rewind.completed());
                                }
                                Err(error) => { transcript.push(Item::Notice { notice: Notice::Error, text: error.to_string() }); }
                            }
                            transcript.report(Status::Done);
                        } else {
                            transcript.push(Item::Notice { notice: Notice::Error, text: "This message has no rewind checkpoint. Choose another user message.".to_owned() });
                        }
                    }
                    Some(Request::Run(Builtin::Compact)) if transcript.idle() => {
                        transcript.report(Status::Working);
                        let compact = json!({ "threadId": transcript.thread });
                        match connection.request("thread/compact/start", compact).await {
                            Ok(id) => transcript.compacting = Some(id),
                            Err(_) => break,
                        }
                    }
                    Some(Request::Run(Builtin::Model(model))) => transcript.choose(Setting::Model, model),
                    Some(Request::Run(Builtin::Effort(effort))) => transcript.choose(Setting::Effort, effort),
                    Some(Request::Run(Builtin::Speed(speed))) => transcript.choose(Setting::Speed, speed),
                    Some(Request::Run(Builtin::Mode(mode))) => transcript.choose(Setting::Mode, mode),
                    Some(Request::Run(_)) => {}
                    Some(Request::Close) | None => {
                        let _ = timeout(CLOSING, connection.close(&mut transcript)).await;
                        break;
                    }
                },
                message = connection.next() => match message {
                    Some(message) => transcript.live(&message).await,
                    None => {
                        let _ = proxy.kill().await;
                        match reconnect(&data_dir, &env, &mut transcript).await {
                            Some(rejoined) => (connection, proxy) = rejoined,
                            None => return,
                        }
                    }
                },
                _ = heartbeat.tick() => {
                    let _ = connection.ping().await;
                    let _ = timeout(HEARTBEAT, connection.shells(&mut transcript, false)).await;
                }
            }
            if let Some(input) = transcript.unsteered.take() {
                let _ = connection.start(&mut transcript, input).await;
            }
            for child in std::mem::take(&mut transcript.unread) {
                if let Ok(id) = connection.request("thread/read", json!({ "threadId": child })).await {
                    transcript.lists.insert(id, List::Thread(child));
                }
            }
        }
        let _ = proxy.kill().await;
}

fn persist_extra_rules(env: &BTreeMap<String, String>, rules: &[super::Rule]) -> io::Result<()> {
    if rules.len() < 2 { return Ok(()); }
    let home = env.get("CODEX_HOME").map(PathBuf::from)
        .or_else(|| std::env::var_os("CODEX_HOME").map(PathBuf::from))
        .unwrap_or_else(|| crate::home().join(".codex"));
    let directory = home.join("rules");
    fs::create_dir_all(&directory)?;
    let content = rules.iter().skip(1).map(|rule| {
        let pattern = serde_json::to_string(&rule.prefix).unwrap();
        format!("prefix_rule(pattern={pattern}, decision=\"allow\")\n")
    }).collect::<String>();
    fs::write(directory.join(format!("stampede-{}.rules", uuid::Uuid::new_v4())), content)
}

/// Reads the account's windows from the daemon, which answers without a thread.
pub async fn usage(env: &BTreeMap<String, String>) -> io::Result<Snapshot> {
    let (mut connection, mut proxy) = connect(&crate::home(), env).await?;
    let read = connection.call("account/rateLimits/read", json!({ "excludeResetCreditDetails": false })).await;
    let _ = proxy.kill().await;
    Ok(usage_snapshot(&read?))
}

pub async fn consume_reset(env: &BTreeMap<String, String>, key: &str, credit: Option<&str>) -> io::Result<(ResetOutcome, Snapshot)> {
    let (mut connection, mut proxy) = connect(&crate::home(), env).await?;
    let result = async {
        let redeemed = connection.call("account/rateLimitResetCredit/consume", json!({ "idempotencyKey": key, "creditId": credit })).await?;
        let outcome = serde_json::from_value(redeemed["outcome"].clone()).map_err(io::Error::other)?;
        let read = connection.call("account/rateLimits/read", json!({ "excludeResetCreditDetails": false })).await?;
        Ok((outcome, usage_snapshot(&read)))
    }.await;
    let _ = proxy.kill().await;
    result
}

fn usage_snapshot(read: &Value) -> Snapshot {
    let credits = &read["rateLimitResetCredits"];
    let next = credits["credits"].as_array().into_iter().flatten()
        .filter(|credit| credit["status"] == "available" && credit["resetType"] == "codexRateLimits")
        .min_by_key(|credit| credit["expiresAt"].as_u64().unwrap_or(u64::MAX));
    let codex_resets = credits["availableCount"].as_u64().map(|available_count| ResetCredits {
        available_count,
        expires_at: next.and_then(|credit| credit["expiresAt"].as_u64()).map(|seconds| seconds.saturating_mul(1000)),
        credit_id: next.and_then(|credit| credit["id"].as_str()).map(str::to_owned),
    });
    let snapshot = read["rateLimitsByLimitId"].get("codex").unwrap_or(&read["rateLimits"]);
    Snapshot { readings: readings(snapshot), codex_resets }
}

/// The windows of a rate-limit snapshot, which may come from another metered limit than Codex's own.
fn readings(snapshot: &Value) -> Vec<Reading> {
    if !(snapshot["limitId"].is_null() || snapshot["limitId"] == "codex") {
        return Vec::new();
    }
    let windows = [&snapshot["primary"], &snapshot["secondary"]].into_iter().filter_map(|window| {
        let kind = match window["windowDurationMins"].as_u64()? {
            300 => Window::FiveHour,
            10_080 => Window::Weekly,
            _ => return None,
        };
        let used = window["usedPercent"].as_f64()? / 100.0;
        Some(Reading::new(Agent::Codex, kind, used, window["resetsAt"].as_u64().map(|seconds| seconds * 1000)))
    });
    windows.collect()
}

#[derive(Clone, Default)]
struct ChatTools {
    chat_id: String,
    routing: String,
    errand: Option<super::errand::Errand>,
}

impl ChatTools {
    fn new(chat: &Chat) -> Self {
        Self { chat_id: chat.id.clone(), routing: html::routing(chat), errand: chat.errand.clone() }
    }

    async fn connect(&self, data_dir: &Path, cwd: &Path, env: &BTreeMap<String, String>) -> io::Result<(Connection, Child, Value)> {
        let (mut connection, proxy) = connect(cwd, env).await?;
        let config = connection.config(cwd).await?;
        let mut instructions = config["developer_instructions"].as_str().unwrap_or_default().to_owned();
        if !instructions.is_empty() { instructions.push_str("\n\n"); }
        instructions.push_str(&self.routing);
        let mut params = json!({ "cwd": cwd, "config": tool_config(data_dir, &self.chat_id, env), "developerInstructions": instructions });
        if let Some(errand) = &self.errand { confine(&mut params, &config, errand.alone); }
        Ok((connection, proxy, params))
    }
}

/// Leaves a thread nothing but Stampede's own tools: no directory to work in, no server or plugin of the user's, and no tool that acts.
fn confine(params: &mut Value, config: &Value, alone: bool) {
    if alone {
        params["config"]["mcp_servers.stampede_chat"]["enabled"] = json!(false);
        params["config"]["tools.update_plan"]["enabled"] = json!(false);
    }
    params["environments"] = json!([]);
    params["config"]["web_search"] = json!("disabled");
    for feature in ["apps", "plugins", "hooks", "shell_tool", "multi_agent", "image_generation", "browser_use", "browser_use_external", "computer_use", "goals", "tool_suggest"] {
        params["config"][format!("features.{feature}")] = json!(false);
    }
    for server in config["mcp_servers"].as_object().into_iter().flat_map(|servers| servers.keys()).filter(|server| *server != html::SERVER) {
        params["config"][format!("mcp_servers.{server}.enabled")] = json!(false);
    }
}

fn apply_settings(params: &mut Value, settings: &AgentSettings) {
    if let Some(model) = &settings.model {
        params["model"] = json!(model);
    }
    if let Some(effort) = &settings.effort {
        params["config"]["model_reasoning_effort"] = json!(effort);
    }
    if let Some(speed) = &settings.speed {
        params["serviceTier"] = json!(speed);
    }
    if let Some((approval, sandbox, reviewer)) = settings.mode.as_deref().and_then(codex_policy) {
        params["approvalPolicy"] = json!(approval);
        params["sandbox"] = json!(sandbox);
        params["approvalsReviewer"] = json!(reviewer);
    }
}

fn tool_config(data_dir: &Path, chat_id: &str, env: &BTreeMap<String, String>) -> Value {
    let mut config = html::config(data_dir, chat_id);
    config["tool_timeout_sec"] = json!(86400);
    let environment: BTreeMap<_, _> = crate::storage::ENVIRONMENT.into_iter().chain(["PATH"]).filter_map(|name| env.get(name).map(|value| (name, value))).collect();
    let mut config = json!({ "tools.update_plan": { "enabled": true }, "tools.experimental_request_user_input": { "enabled": false }, "mcp_servers.stampede_chat": config });
    if !environment.is_empty() {
        config["shell_environment_policy.set"] = json!(environment);
        config["sandbox_workspace_write.writable_roots"] = json!(writable_roots(data_dir, env));
    }
    config
}

/// Codex's sandbox refuses to run any command while a writable root is missing.
fn writable_roots(data_dir: &Path, env: &BTreeMap<String, String>) -> Vec<String> {
    ["STAMPEDE_SCRATCH", "STAMPEDE_CACHE", "CARGO_TARGET_DIR"].into_iter()
        .filter_map(|name| env.get(name)).filter(|path| Path::new(path).is_absolute() && Path::new(path).is_dir()).cloned()
        .chain([super::folders(data_dir).display().to_string()]).collect()
}

fn codex(cwd: &Path, env: &BTreeMap<String, String>) -> Command {
    let mut command = Command::new(crate::programs::resolve("codex", env.get("PATH").map(String::as_str)));
    command.current_dir(cwd).envs(env).stdin(Stdio::null()).stderr(Stdio::null());
    command
}

struct Connection {
    #[cfg(unix)]
    socket: WebSocketStream<Join<ChildStdout, ChildStdin>>,
    #[cfg(windows)]
    incoming: Lines<BufReader<ChildStdout>>,
    #[cfg(windows)]
    stdin: ChildStdin,
    next: u64,
}

impl Connection {
    async fn side_turn(&mut self, thread: &str, prompt: &str, cancel: &mut oneshot::Receiver<()>) -> io::Result<SideOutcome> {
        let mut held = Vec::new();
        let started = self.hold("turn/start", json!({ "threadId": thread, "input": [{ "type": "text", "text": prompt, "text_elements": [] }] }), &mut held).await?;
        let turn = started["turn"]["id"].as_str().ok_or_else(|| io::Error::other("turn/start gave no turn"))?;
        let mut held = VecDeque::from(held);
        let mut text = String::new();
        let mut message_text = String::new();
        let mut stopped = None;
        let overdue = sleep(CLOSING);
        tokio::pin!(overdue);
        loop {
            let message = if let Some(message) = held.pop_front() { Some(message) } else {
                tokio::select! {
                    biased;
                    _ = &mut *cancel, if stopped.is_none() => {
                        stopped = Some(SideOutcome::Cancelled);
                        self.request("turn/interrupt", json!({ "threadId": thread, "turnId": turn })).await?;
                        overdue.as_mut().reset(Instant::now() + CLOSING);
                        continue;
                    }
                    _ = &mut overdue, if stopped.is_some() => return Ok(stopped.unwrap()),
                    message = self.next() => message,
                }
            };
            let Some(message) = message else {
                return stopped.ok_or_else(|| io::Error::other("Codex disconnected before answering."));
            };
            let params = &message["params"];
            let item = &params["item"];
            let method = message["method"].as_str().unwrap_or_default();
            if params["threadId"].as_str().is_some_and(|id| id != thread) { continue; }
            if message.get("id").is_some() && message.get("method").is_some() {
                self.decline_side_request(&message).await?;
            }
            if params["threadId"] != thread || params["turnId"].as_str().is_some_and(|id| id != turn) { continue; }
            if method == "turn/completed" && params["turn"]["id"] == turn {
                if let Some(outcome) = stopped { return Ok(outcome); }
                if params["turn"]["status"] != "completed" {
                    return Ok(SideOutcome::Failed(params["turn"]["error"]["message"].as_str().unwrap_or("Codex did not finish answering.").to_owned()));
                }
                if !text.is_empty() && !message_text.is_empty() { text.push_str("\n\n"); }
                text.push_str(&message_text);
                return Ok(side_run::answered(text));
            }
            if stopped.is_some() { continue; }
            match method {
                "item/started" if item["type"] == "agentMessage" => {
                    message_text = item["text"].as_str().unwrap_or_default().to_owned();
                }
                "item/agentMessage/delta" => message_text.push_str(params["delta"].as_str().unwrap_or_default()),
                "item/completed" if item["type"] == "agentMessage" => {
                    let message = item["text"].as_str().unwrap_or(&message_text);
                    if !text.is_empty() && !message.is_empty() { text.push_str("\n\n"); }
                    text.push_str(message);
                    message_text.clear();
                }
                "item/started" | "item/tool/call" | "item/tool/requestUserInput" | "turn/plan/updated" if method != "item/started"
                    || !matches!(item["type"].as_str(), Some("userMessage" | "hookPrompt" | "reasoning" | "agentMessage" | "plan" | "contextCompaction")) => {
                    if !text.is_empty() && !message_text.is_empty() { text.push_str("\n\n"); }
                    text.push_str(&message_text);
                    stopped = Some(side_run::tool_stopped(std::mem::take(&mut text)));
                    self.request("turn/interrupt", json!({ "threadId": thread, "turnId": turn })).await?;
                    overdue.as_mut().reset(Instant::now() + CLOSING);
                }
                _ => {}
            }
        }
    }

    async fn decline_side_request(&mut self, message: &Value) -> io::Result<()> {
        let result = match message["method"].as_str().unwrap_or_default() {
            "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => json!({ "decision": "decline" }),
            "item/permissions/requestApproval" => json!({ "permissions": {}, "scope": "turn" }),
            "item/tool/requestUserInput" => json!({ "answers": {} }),
            "mcpServer/elicitation/request" => json!({ "action": "decline", "content": null }),
            "item/tool/call" => json!({ "success": false, "contentItems": [] }),
            _ => return self.write(json!({ "id": message["id"], "error": { "code": -32601, "message": side_run::NO_TOOLS } })).await,
        };
        self.write(json!({ "id": message["id"], "result": result })).await
    }

    async fn shells(&mut self, transcript: &mut Transcript, replaying: bool) -> io::Result<()> {
        let mut threads = Vec::new();
        transcript.shell_threads(&mut threads);
        for (thread, candidates) in threads {
            let mut live = HashSet::new();
            let mut cursor = Value::Null;
            loop {
                let id = self.request("thread/backgroundTerminals/list", json!({ "threadId": thread, "cursor": cursor })).await?;
                let listed = loop {
                    let message = self.next().await.ok_or(io::ErrorKind::UnexpectedEof)?;
                    if response(&message) == Some(id) {
                        if let Some(error) = message.get("error") { return Err(io::Error::other(error.to_string())); }
                        break message["result"].clone();
                    }
                    if replaying { transcript.read(&message); } else { transcript.live(&message).await; }
                };
                let data = listed["data"].as_array().ok_or_else(|| io::Error::other("background terminals list gave no data"))?;
                live.extend(data.iter().filter_map(|item| item["itemId"].as_str().map(str::to_owned)));
                cursor = listed["nextCursor"].clone();
                if cursor.is_null() { break; }
            }
            transcript.reconcile_shells(&thread, &candidates, &live);
        }
        Ok(())
    }

    #[cfg(unix)]
    async fn write(&mut self, message: Value) -> io::Result<()> {
        self.socket.send(Message::text(message.to_string())).await.map_err(io::Error::other)
    }

    #[cfg(windows)]
    async fn write(&mut self, message: Value) -> io::Result<()> {
        self.stdin.write_all(format!("{message}\n").as_bytes()).await
    }

    #[cfg(windows)]
    async fn ping(&mut self) -> io::Result<()> { Ok(()) }

    #[cfg(unix)]
    async fn ping(&mut self) -> io::Result<()> {
        self.socket.send(Message::Ping(Default::default())).await.map_err(io::Error::other)
    }

    async fn request(&mut self, method: &str, params: Value) -> io::Result<u64> {
        let id = self.next;
        self.next += 1;
        self.write(json!({ "method": method, "id": id, "params": params })).await?;
        Ok(id)
    }

    async fn config(&mut self, cwd: &Path) -> io::Result<Value> {
        let mut result = self.call("config/read", json!({ "includeLayers": false, "cwd": cwd })).await?;
        Ok(result["config"].take())
    }

    async fn call(&mut self, method: &str, params: Value) -> io::Result<Value> {
        self.hold(method, params, &mut Vec::new()).await
    }

    /// Like `call`, keeping whatever arrives meanwhile in `held`.
    async fn hold(&mut self, method: &str, params: Value, held: &mut Vec<Value>) -> io::Result<Value> {
        let id = self.request(method, params).await?;
        loop {
            let mut message = self.next().await.ok_or_else(|| io::Error::other(format!("codex hung up during {method}")))?;
            if response(&message) == Some(id) {
                return match message.get("error") {
                    Some(error) => Err(io::Error::other(format!("{method}: {error}"))),
                    None => Ok(message["result"].take()),
                };
            }
            held.push(message);
        }
    }

    async fn pages(&mut self, method: &str, mut params: Value, held: &mut Vec<Value>) -> io::Result<Vec<Value>> {
        let mut data = Vec::new();
        loop {
            let mut page = self.hold(method, params.clone(), held).await?;
            let Value::Array(entries) = page["data"].take() else { return Err(io::Error::other(format!("{method}: missing page data"))); };
            data.extend(entries);
            if page["nextCursor"].is_null() { return Ok(data); }
            params["cursor"] = page["nextCursor"].take();
        }
    }

    /// A thread's turns with their items, paged in item by item since a long thread's whole history is too large for one reply.
    async fn history(&mut self, thread: &str, held: &mut Vec<Value>) -> io::Result<Vec<Value>> {
        let mut items: HashMap<String, Vec<Value>> = HashMap::new();
        for mut entry in self.pages("thread/items/list", json!({ "threadId": thread, "sortDirection": "asc" }), held).await? {
            if let Some(turn) = entry["turnId"].as_str().map(str::to_owned) {
                let mut item = entry["item"].take();
                for time in ["startedAtMs", "completedAtMs"] { item[time] = entry[time].take(); }
                items.entry(turn).or_default().push(item);
            }
        }
        // Listed after the items, so that every item's turn is among them.
        let params = json!({ "threadId": thread, "sortDirection": "asc", "itemsView": "notLoaded" });
        let mut turns = self.pages("thread/turns/list", params, held).await?;
        for turn in &mut turns {
            turn["items"] = Value::Array(turn["id"].as_str().and_then(|id| items.remove(id)).unwrap_or_default());
        }
        Ok(turns)
    }

    #[cfg(windows)]
    async fn next(&mut self) -> Option<Value> {
        while let Ok(Some(line)) = self.incoming.next_line().await {
            if let Ok(message) = serde_json::from_str(&line) { return Some(message); }
        }
        None
    }

    #[cfg(unix)]
    async fn next(&mut self) -> Option<Value> {
        while let Some(Ok(message)) = self.socket.next().await {
            if let Message::Text(text) = message
                && let Ok(message) = serde_json::from_str(&text)
            {
                return Some(message);
            }
        }
        None
    }

    async fn started(&mut self, transcript: &mut Transcript) -> io::Result<()> {
        while transcript.starting.is_some() {
            let message = self.next().await.ok_or(io::ErrorKind::UnexpectedEof)?;
            transcript.live(&message).await;
        }
        Ok(())
    }

    async fn start(&mut self, transcript: &mut Transcript, input: Value) -> io::Result<()> {
        if transcript.status != Status::Working { transcript.report(Status::Working); }
        let mut turn = json!({ "threadId": transcript.thread, "input": input });
        transcript.overrides(&mut turn);
        let id = self.request("turn/start", turn).await?;
        transcript.starting = Some(id);
        Ok(())
    }

    async fn send(&mut self, transcript: &mut Transcript, input: Value) -> io::Result<()> {
        self.started(transcript).await?;
        let Some(turn) = &transcript.turn else { return self.start(transcript, input).await };
        let steer = json!({ "threadId": transcript.thread, "input": input, "expectedTurnId": turn });
        let id = self.request("turn/steer", steer).await?;
        transcript.steering.insert(id, input);
        Ok(())
    }

    async fn interrupt(&mut self, transcript: &mut Transcript) -> io::Result<()> {
        self.started(transcript).await?;
        if let Some(turn) = &transcript.turn {
            self.request("turn/interrupt", json!({ "threadId": transcript.thread, "turnId": turn })).await?;
        }
        Ok(())
    }

    async fn close(&mut self, transcript: &mut Transcript) {
        if self.started(transcript).await.is_err() {
            return;
        }
        if let Some(turn) = transcript.turn.take() {
            let _ = self.call("turn/interrupt", json!({ "threadId": transcript.thread, "turnId": turn })).await;
        }
        let _ = self.call("thread/unsubscribe", json!({ "threadId": transcript.thread })).await;
    }
}

fn response(message: &Value) -> Option<u64> {
    match message.get("method") {
        Some(_) => None,
        None => message["id"].as_u64(),
    }
}

struct Transcript {
    data_dir: Option<PathBuf>,
    last_input: Option<Value>,
    thread: String,
    chat_tools: ChatTools,
    cwd: PathBuf,
    settings_at: Option<u64>,
    storage_roots: Vec<String>,
    events: UnboundedSender<Event>,
    len: usize,
    checkpoints: HashMap<usize, String>,
    provisional_users: VecDeque<usize>,
    starting: Option<u64>,
    turn: Option<String>,
    streaming: HashMap<String, (usize, String, Phase)>,
    said: Option<(usize, String, Option<u64>)>,
    thinking: HashMap<String, (usize, BTreeMap<u64, String>)>,
    tools: Option<(usize, Vec<ToolCall>)>,
    activity: super::Activity,
    commands: HashMap<String, (usize, Item, Option<String>)>,
    subagents: HashMap<String, (Subagent, Transcript)>,
    delegated: HashMap<String, usize>,
    previous: u64,
    steering: HashMap<u64, Value>,
    /// A steer that reached the daemon after its turn had ended, to start a turn with instead.
    unsteered: Option<Value>,
    status: Status,
    asked: HashMap<String, (Value, Option<Value>, Option<String>)>,
    edits: HashMap<String, Value>,
    settings: Settings,
    models: Vec<Value>,
    ready: bool,
    skills: Vec<Value>,
    compacting: Option<u64>,
    applying: Vec<(Setting, Option<String>)>,
    lists: HashMap<u64, List>,
    /// Spawned Subagents whose threads have yet to be read for their names.
    unread: Vec<String>,
    questions: HashMap<String, Vec<Question>>,
    plan: Option<(String, String)>,
    plan_resolved: Option<String>,
}

enum List {
    Models,
    Skills,
    Thread(String),
}

fn enabled(skills: &Value) -> Vec<Value> {
    let listed = skills["data"].as_array().into_iter().flatten();
    let skills = listed.flat_map(|listed| listed["skills"].as_array()).flatten();
    skills.filter(|skill| skill["enabled"] != false).cloned().collect()
}

pub fn model_choice(model: &Value) -> Option<Choice> {
    let value = model["model"].as_str()?;
    let label = model["displayName"].as_str().unwrap_or(value);
    let detail = efforts(model).any(|effort| effort == "persistent").then(|| "∞ persistent available".to_owned());
    Some(Choice { value: value.to_owned(), label: label.to_owned(), detail })
}

pub fn efforts(model: &Value) -> impl Iterator<Item = &str> {
    model["supportedReasoningEfforts"].as_array().into_iter().flatten().filter_map(|effort| effort["reasoningEffort"].as_str())
}

pub fn speeds(model: &Value) -> Vec<Choice> {
    let tiers = model["serviceTiers"].as_array().into_iter().flatten().filter_map(|tier| {
        Some(Choice::speed(tier["id"].as_str()?, tier["name"].as_str()?, tier["description"].as_str()))
    });
    let tiers: Vec<Choice> = tiers.collect();
    if tiers.is_empty() {
        return tiers;
    }
    std::iter::once(Choice::speed(STANDARD, "standard", None)).chain(tiers).collect()
}

fn current(thread: &Value) -> Settings {
    let policy = |mode: &&str| {
        let (approval, sandbox, reviewer) = codex_policy(mode).unwrap();
        thread["approvalPolicy"] == approval && thread["sandbox"]["type"] == policy_type(sandbox)
            && thread["approvalsReviewer"].as_str().unwrap_or("user") == reviewer
    };
    let mode = match thread["collaborationMode"]["mode"] == "plan" {
        true => Some("plan"),
        false => Agent::Codex.modes().iter().copied().find(policy),
    };
    let chosen = AgentSettings {
        model: thread["model"].as_str().map(str::to_owned),
        effort: thread["reasoningEffort"].as_str().map(str::to_owned),
        speed: thread["serviceTier"].as_str().filter(|tier| *tier != STANDARD).map(str::to_owned),
        mode: mode.map(str::to_owned),
        ..AgentSettings::default()
    };
    Settings { chosen, pending: Vec::new() }
}

/// The type of a sandbox policy, as `turn/start` takes it, from the sandbox mode its `thread/start` takes.
fn policy_type(sandbox: &str) -> String {
    let mut words = sandbox.split('-');
    let first = words.next().unwrap_or_default().to_owned();
    words.fold(first, |camel, word| camel + &word[..1].to_uppercase() + &word[1..])
}

impl Transcript {
    fn shell_threads(&self, threads: &mut Vec<(String, HashSet<String>)>) {
        let candidates: HashSet<_> = self.commands.iter()
            .filter(|(_, (_, _, turn))| self.turn.is_none() || *turn != self.turn)
            .map(|(id, _)| id.clone()).collect();
        if !candidates.is_empty() { threads.push((self.thread.clone(), candidates)); }
        for (_, transcript) in self.subagents.values() { transcript.shell_threads(threads); }
    }

    fn reconcile_shells(&mut self, thread: &str, candidates: &HashSet<String>, live: &HashSet<String>) {
        if self.thread == thread {
            for id in candidates.difference(live) {
                if let Some((index, mut item, _)) = self.commands.remove(id) {
                    if let Item::Command { status, started_at, .. } | Item::Shell { status, started_at, .. } = &mut item { *status = CommandStatus::Failed; *started_at = None; }
                    let _ = self.events.send(Event::Item(index, item));
                }
            }
        } else {
            for (subagent, transcript) in self.subagents.values_mut() {
                transcript.reconcile_shells(thread, candidates, live);
                if subagent.update() { let _ = self.events.send(Event::Item(subagent.index, subagent.item())); }
            }
        }
    }

    fn new(thread: &str, cwd: &Path, events: UnboundedSender<Event>) -> Self {
        Self {
            data_dir: None,
            last_input: None,
            thread: thread.to_owned(),
            chat_tools: ChatTools::default(),
            cwd: cwd.to_owned(),
            settings_at: None,
            storage_roots: Vec::new(),
            events,
            len: 0,
            checkpoints: HashMap::new(),
            provisional_users: VecDeque::new(),
            starting: None,
            turn: None,
            streaming: HashMap::new(),
            said: None,
            thinking: HashMap::new(),
            tools: None,
            activity: super::Activity::default(),
            commands: HashMap::new(),
            subagents: HashMap::new(),
            delegated: HashMap::new(),
            previous: 0,
            steering: HashMap::new(),
            unsteered: None,
            status: Status::Done,
            asked: HashMap::new(),
            edits: HashMap::new(),
            settings: Settings::default(),
            models: Vec::new(),
            ready: false,
            skills: Vec::new(),
            compacting: None,
            applying: Vec::new(),
            lists: HashMap::new(),
            unread: Vec::new(),
            questions: HashMap::new(),
            plan: None,
            plan_resolved: None,
        }
    }

    fn idle(&self) -> bool {
        self.starting.is_none() && self.turn.is_none() && self.compacting.is_none()
    }

    fn listed(&self) -> Option<&Value> {
        self.models.iter().find(|listed| listed["model"].as_str() == self.settings.chosen.model.as_deref())
    }

    fn efforts(&self) -> Vec<String> {
        self.listed().into_iter().flat_map(efforts).map(str::to_owned).collect()
    }

    fn declare(&self) {
        let commands = self.skills.iter().map(|skill| {
            let short = skill["interface"]["shortDescription"].as_str().or(skill["shortDescription"].as_str());
            AgentCommand {
                name: skill["name"].as_str().unwrap_or_default().to_owned(),
                description: short.or(skill["description"].as_str()).unwrap_or_default().to_owned(),
                hint: String::new(),
            }
        });
        let capabilities = Capabilities {
            ready: self.ready,
            forks: true,
            rewinds: true,
            compacts: true,
            models: self.models.iter().filter_map(model_choice).collect(),
            efforts: self.efforts(),
            speeds: self.listed().map(speeds).unwrap_or_default(),
            ultracode: false,
            modes: Agent::Codex.chat_modes().into_iter().map(Choice::mode).collect(),
            commands: commands.collect(),
            ..Capabilities::default()
        };
        let _ = self.events.send(Event::Capabilities(capabilities));
    }

    fn report_settings(&self) {
        let _ = self.events.send(Event::Settings(self.settings.clone()));
    }

    fn choose(&mut self, setting: Setting, value: String) {
        *self.settings.get_mut(setting) = Some(value);
        self.settings.mark_pending(setting);
        if setting == Setting::Model {
            self.fit();
            self.declare();
        }
        self.report_settings();
    }

    /// Resets an effort or speed the chosen model lacks, once the models have been listed.
    fn fit(&mut self) {
        if self.models.is_empty() {
            return;
        }
        let efforts = self.efforts();
        if self.settings.chosen.effort.as_ref().is_some_and(|effort| !efforts.contains(effort)) {
            let fallback = self.listed().and_then(|listed| listed["defaultReasoningEffort"].as_str());
            self.settings.chosen.effort = fallback.map(str::to_owned);
            self.settings.mark_pending(Setting::Effort);
        }
        let tiers = self.listed().map(speeds).unwrap_or_default();
        if self.settings.chosen.speed.as_ref().is_some_and(|speed| !tiers.iter().any(|tier| tier.value == *speed)) {
            self.settings.chosen.speed = Some(STANDARD.to_owned());
            self.settings.mark_pending(Setting::Speed);
        }
    }

    fn booting(&mut self) {
        self.report(Status::Working);
        let _ = self.events.send(Event::Activity(Some("Starting…".to_owned())));
    }

    /// Adopts a new thread's settings, keeping the changes chosen before it started.
    fn connected(&mut self, thread: String, started: &Value) {
        self.thread = thread.clone();
        let _ = self.events.send(Event::Session(thread));
        let chosen = std::mem::replace(&mut self.settings, current(started));
        for &setting in &chosen.pending {
            *self.settings.get_mut(setting) = chosen.get(setting).clone();
            self.settings.mark_pending(setting);
        }
    }

    fn overrides(&mut self, turn: &mut Value) {
        if self.settings.pending.is_empty() {
            return;
        }
        let Settings { chosen: AgentSettings { model, effort, speed, mode, .. }, pending } = &self.settings;
        turn["model"] = json!(model);
        turn["effort"] = json!(effort);
        if pending.contains(&Setting::Speed) {
            turn["serviceTier"] = json!(speed.as_deref().unwrap_or(STANDARD));
        }
        let collaboration = if mode.as_deref() == Some("plan") { "plan" } else { "default" };
        let settings = json!({ "model": model, "reasoning_effort": effort, "developer_instructions": null });
        turn["collaborationMode"] = json!({ "mode": collaboration, "settings": settings });
        if let Some((approval, sandbox, reviewer)) = mode.as_deref().and_then(codex_policy) {
            turn["approvalPolicy"] = json!(approval);
            turn["sandboxPolicy"] = json!({ "type": policy_type(sandbox) });
            if sandbox == "workspace-write" && !self.storage_roots.is_empty() {
                turn["sandboxPolicy"]["writableRoots"] = json!(self.storage_roots);
            }
            turn["approvalsReviewer"] = json!(reviewer);
        }
        self.applying = pending.iter().map(|&setting| (setting, self.settings.get(setting).clone())).collect();
    }

    fn skill(&self, text: &str) -> Option<Value> {
        let name = text.strip_prefix('/')?.split_whitespace().next()?;
        let skill = self.skills.iter().find(|skill| skill["name"] == name)?;
        Some(json!({ "type": "skill", "name": name, "path": skill["path"] }))
    }

    fn report(&mut self, status: Status) {
        if status == Status::Done { self.activity.clear(&self.events); }
        self.status = status;
        let _ = self.events.send(Event::Status(status));
    }

    fn delegated(&mut self, item: Item) {
        let Item::Subagent { id, .. } = &item else {
            self.push(item);
            return;
        };
        if let Some(&index) = self.delegated.get(id) {
            let _ = self.events.send(Event::Item(index, item));
        } else {
            let id = id.clone();
            let index = self.push(item);
            self.delegated.insert(id, index);
        }
    }

    fn push(&mut self, item: Item) -> usize {
        let index = self.len;
        self.len += 1;
        self.tools = None;
        self.said = None;
        let _ = self.events.send(Event::Item(index, item));
        index
    }

    fn presented(&mut self, call: &Value) {
        let said = self.said.take();
        if let Some((index, text, at)) = said.filter(|_| super::presents(call["server"].as_str().unwrap_or_default(), call["tool"].as_str().unwrap_or_default())) {
            let _ = self.events.send(Event::Item(index, Item::Text { text, streaming: false, phase: Phase::Final, at }));
        }
    }

    fn stream(&mut self, id: &str, text: &str, phase: Phase) {
        let index = self.push(Item::Text { text: text.to_owned(), streaming: true, phase, at: None });
        self.streaming.insert(id.to_owned(), (index, text.to_owned(), phase));
    }

    fn resumed(&mut self, turns: &[Value]) -> Status {
        self.activity.clear(&self.events);
        let _ = self.events.send(Event::Truncate(0));
        self.len = 0;
        self.tools = None;
        self.starting = None;
        self.streaming.clear();
        self.said = None;
        self.thinking.clear();
        self.commands.clear();
        self.subagents.clear();
        self.delegated.clear();
        self.steering.clear();
        self.unsteered = None;
        self.asked.clear();
        self.edits.clear();
        self.checkpoints.clear();
        self.provisional_users.clear();
        self.plan = None;
        for turn in turns {
            self.turn = turn["id"].as_str().map(str::to_owned);
            let active = turn["status"] == "inProgress";
            for item in turn["items"].as_array().into_iter().flatten() {
                if active && item["status"] == "inProgress"
                    && let Some(id) = item["id"].as_str()
                    && let Some(label) = item_activity(item)
                {
                    self.activity.start(id, label, &self.events);
                }
                match item["type"].as_str() {
                    Some("userMessage") => {
                        self.last_input = Some(item["content"].clone());
                        self.push_user(item, item["startedAtMs"].as_u64());
                    }
                    Some("fileChange") if item["status"] == "inProgress" => self.edited(item),
                    _ => self.completed(item, 0, item["completedAtMs"].as_u64()),
                }
            }
        }
        let last = turns.last();
        let running = last.filter(|turn| turn["status"] == "inProgress");
        self.turn = running.and_then(|turn| turn["id"].as_str()).map(str::to_owned);
        if self.status != Status::Done && running.is_none() && !last.is_some_and(|turn| turn["status"] == "completed") {
            if self.status == Status::Working { let _ = self.events.send(Event::Recoverable); }
            self.push(Item::interrupted());
        }
        if self.turn.is_some() { Status::Working } else { Status::Done }
    }

    /// Rebuilds a Subagent from its thread and its history.
    fn rejoined(&mut self, child: &str, thread: &Value, turns: &[Value]) {
        let Some((subagent, transcript)) = self.subagents.get_mut(child) else { return };
        for turn in turns {
            transcript.turn = turn["id"].as_str().map(str::to_owned);
            let active = turn["status"] == "inProgress";
            for item in turn["items"].as_array().into_iter().flatten() {
                if active && item["status"] == "inProgress"
                    && let Some(id) = item["id"].as_str()
                    && let Some(label) = item_activity(item)
                {
                    transcript.activity.start(id, label, &transcript.events);
                }
                transcript.completed(item, 0, item["completedAtMs"].as_u64());
            }
        }
        transcript.turn = turns.last().filter(|turn| turn["status"] == "inProgress")
            .and_then(|turn| turn["id"].as_str()).map(str::to_owned);
        subagent.update();
        identify(subagent, thread);
        if subagent.model.is_none() {
            subagent.model = thread["model"].as_str().map(str::to_owned);
        }
        if let Some(created) = thread["createdAt"].as_u64() {
            subagent.started_at = created * 1000;
        }
        let durations = turns.iter().filter_map(|turn| turn["durationMs"].as_u64());
        subagent.duration = durations.reduce(|total, duration| total + duration).or(subagent.duration);
        let _ = self.events.send(Event::Item(subagent.index, subagent.item()));
    }

    fn propose(&self) {
        if self.settings.chosen.mode.as_deref() == Some("plan")
            && let Some((id, plan)) = &self.plan
            && self.plan_resolved.as_ref() != Some(id)
        {
            self.raise(super::RequestKind::Plan { id: id.clone(), plan: plan.clone() });
        }
    }

    fn checkpoint(&mut self) {
        if let Some(turn) = &self.turn { self.checkpoints.insert(self.len, turn.clone()); }
    }

    fn push_provisional_user(&mut self, text: &str, images: &[Image]) {
        let mut input = vec![json!({ "type": "text", "text": text, "text_elements": [] })];
        let image_urls: Vec<String> = images.iter().map(|image| format!("data:{};base64,{}", image.media_type, image.data)).collect();
        input.extend(image_urls.iter().map(|url| json!({ "type": "image", "url": url })));
        self.last_input = Some(Value::Array(input));
        let index = self.push(Item::User { text: text.to_owned(), images: images.len(), image_urls, template: None, rewind_from: None, at: None });
        self.provisional_users.push_back(index);
    }

    fn push_user(&mut self, input: &Value, at: Option<u64>) {
        if let Some(index) = self.provisional_users.pop_front() {
            if let Some(turn) = &self.turn { self.checkpoints.insert(index, turn.clone()); }
            let boundary = self.checkpoints.iter().filter(|(_, turn)| Some(*turn) == self.turn.as_ref()).map(|(at, _)| *at).min();
            let mut item = user(input, at);
            if let Item::User { rewind_from, .. } = &mut item {
                *rewind_from = boundary.filter(|at| *at < index);
            }
            let _ = self.events.send(Event::Item(index, item));
            return;
        }
        self.checkpoint();
        let boundary = self.checkpoints.iter().filter(|(_, turn)| Some(*turn) == self.turn.as_ref()).map(|(index, _)| *index).min();
        let mut item = user(input, at);
        if let Item::User { rewind_from, .. } = &mut item {
            *rewind_from = boundary.filter(|index| *index < self.len);
        }
        self.push(item);
    }

    fn edited(&mut self, item: &Value) {
        if let Some(id) = item["id"].as_str() {
            self.edits.insert(id.to_owned(), item["changes"].clone());
        }
    }

    fn ask(&mut self, message: &Value, grant: Option<Value>) -> String {
        let id = key(&message["id"]);
        let child = message["params"]["threadId"].as_str().filter(|thread| self.subagents.contains_key(*thread)).map(str::to_owned);
        if let Some(child) = &child {
            self.child_status(child, Status::Waiting);
        }
        self.asked.insert(id.clone(), (message["id"].clone(), grant, child));
        id
    }

    fn raise(&self, kind: super::RequestKind) {
        let subagent = self.asked.get(kind.id()).and_then(|(_, _, child)| child.clone());
        let _ = self.events.send(Event::Request(super::Request { kind, subagent }));
    }

    fn resolved(&mut self, id: &str) -> Option<(Value, Option<Value>)> {
        let (rpc, grant, child) = self.asked.remove(id)?;
        if let Some(child) = child
            && !self.asked.values().any(|(_, _, pending)| pending.as_ref() == Some(&child))
        {
            self.child_status(&child, Status::Working);
        }
        Some((rpc, grant))
    }

    fn child_status(&mut self, thread: &str, status: Status) {
        if let Some((subagent, _)) = self.subagents.get_mut(thread)
            && subagent.status != Status::Done && subagent.status != status
        {
            subagent.status = status;
            let _ = self.events.send(Event::Item(subagent.index, subagent.item()));
        }
    }

    async fn live(&mut self, message: &Value) {
        let params = &message["params"];
        if message["method"] == "thread/settings/updated" && params["threadId"] == self.thread
            && let Some(directory) = params["threadSettings"]["cwd"].as_str()
        {
            if let Some(at) = message["emittedAtMs"].as_u64() {
                if self.settings_at.is_some_and(|last| at < last) { return; }
                self.settings_at = Some(at);
            }
            if let Some(cwd) = super::moved(&self.events, &self.thread, Some(directory.into())).await {
                self.cwd = cwd;
            }
        } else {
            self.read(message);
        }
    }

    fn read(&mut self, message: &Value) {
        if let Some(list) = response(message).and_then(|id| self.lists.remove(&id)) {
            match list {
                List::Models => {
                    self.ready = true;
                    self.models = message["result"]["data"].as_array().cloned().unwrap_or_default();
                    if self.settings.pending.contains(&Setting::Model) {
                        self.fit();
                        self.report_settings();
                    }
                }
                List::Skills => self.skills = enabled(&message["result"]),
                List::Thread(child) => {
                    if let Some((subagent, _)) = self.subagents.get_mut(&child) {
                        identify(subagent, &message["result"]["thread"]);
                        let _ = self.events.send(Event::Item(subagent.index, subagent.item()));
                    }
                    return;
                }
            }
            return self.declare();
        }
        if self.starting.is_some() && response(message) == self.starting {
            self.starting = None;
            let applying = std::mem::take(&mut self.applying);
            match message["result"]["turn"]["id"].as_str() {
                Some(turn) => {
                    self.turn = Some(turn.to_owned());
                    if !applying.is_empty() {
                        for (setting, value) in &applying {
                            if self.settings.get(*setting) == value {
                                self.settings.pending.retain(|pending| pending != setting);
                            }
                        }
                        let _ = self.events.send(Event::TurnSettings { applied: applying, selected: self.settings.clone() });
                    }
                }
                None => {
                    eprintln!("codex turn/start failed: {}", message["error"]);
                    self.provisional_users.pop_front();
                    self.report(Status::Done);
                }
            }
            return;
        }
        if let Some(input) = response(message).and_then(|id| self.steering.remove(&id)) {
            if message.get("error").is_some() {
                eprintln!("codex turn/steer failed: {}", message["error"]);
                self.unsteered = Some(input);
            }
            return;
        }
        if self.compacting.is_some() && response(message) == self.compacting {
            self.compacting = None;
            if let Some(error) = message.get("error") {
                eprintln!("codex thread/compact/start failed: {error}");
                self.report(Status::Done);
            }
            return;
        }
        let params = &message["params"];
        if let Some(thread) = params["threadId"].as_str()
            && thread != self.thread
        {
            if self.subagents.contains_key(thread) {
                if message["method"] == "item/started" && params["item"]["type"] == "fileChange" {
                    self.edited(&params["item"]);
                }
                if message["method"] == "item/completed" && let Some(id) = params["item"]["id"].as_str() {
                    self.edits.remove(id);
                }
            }
            if let Some((subagent, transcript)) = self.subagents.get_mut(thread)
            {
                transcript.read(message);
                if message["method"] == "turn/completed"
                    && let Some(duration) = params["turn"]["durationMs"].as_u64()
                {
                    subagent.duration = Some(subagent.duration.unwrap_or_default() + duration);
                }
                if subagent.update() {
                    let _ = self.events.send(Event::Item(subagent.index, subagent.item()));
                }
            }
            let request = message.get("id").is_some() && message.get("method").is_some();
            let resolved = message["method"] == "serverRequest/resolved";
            if !self.subagents.contains_key(thread) || (!request && !resolved) {
                return;
            }
        }
        let item = &params["item"];
        if message["method"] == "item/started"
            && let Some(id) = item["id"].as_str()
            && let Some(label) = item_activity(item)
        {
            self.activity.start(id, label, &self.events);
        }
        if message["method"] == "item/completed" && let Some(id) = item["id"].as_str() {
            self.activity.finish(id, &self.events);
        }
        match message["method"].as_str() {
            Some("item/autoApprovalReview/started") => self.review_started(params),
            Some("item/autoApprovalReview/completed") => self.review_completed(params),
            Some("thread/name/updated") => {
                if let Some(name) = params["threadName"].as_str() {
                    let _ = self.events.send(Event::Title(name.to_owned()));
                }
            }
            Some("thread/tokenUsage/updated") => {
                let usage = &params["tokenUsage"];
                let (used, window) = (usage["last"]["totalTokens"].as_u64(), usage["modelContextWindow"].as_u64());
                // Logged-in Codex reportedly keeps its cache indefinitely; claim certainty for an hour only.
                let at = message["emittedAtMs"].as_u64().unwrap_or_else(super::now);
                let cache = Some(Cache { expires: at + HOUR, then: Lapse::ProbablyWarm, settles: None });
                let context = used.zip(window).map(|(used, window)| Context { used, window, cache });
                let (input, output) = (usage["total"]["inputTokens"].as_u64(), usage["total"]["outputTokens"].as_u64());
                let tokens = input.zip(output).map(|(input, output)| Tokens { input, output });
                let _ = self.events.send(Event::Meters(context, tokens));
            }
            Some("item/started") if item["type"] == "fileChange" => self.edited(item),
            Some("item/commandExecution/requestApproval") => {
                let id = self.ask(message, None);
                if cfg!(windows) {
                    let command = params["command"].as_str().unwrap_or_default();
                    self.raise(super::RequestKind::Command {
                        id, command: command.to_owned(), words: super::agent_words(command), suggestion: Vec::new(),
                        session_prefixes: false, allow_rules: Some(false), powershell: true,
                    });
                    return;
                }
                let actions = params["commandActions"].as_array().into_iter().flatten();
                let actions: Vec<&str> = actions.filter_map(|action| action["command"].as_str()).collect();
                let words = match actions.as_slice() {
                    [] => words(params["command"].as_str().unwrap_or_default()),
                    actions => actions.iter().flat_map(|action| words(action)).collect(),
                };
                let proposed = params["proposedExecpolicyAmendment"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect::<Vec<_>>();
                let suggestion = words.iter().map(|part| if !proposed.is_empty() && part.starts_with(&proposed) { proposed.clone() } else { part.clone() }).collect();
                let command = params["command"].as_str().map(strip_shell).unwrap_or_else(|| actions.join("\n"));
                self.raise(super::RequestKind::Command { id, command, words, suggestion, session_prefixes: false, allow_rules: None, powershell: false });
            }
            Some("item/tool/requestUserInput") => {
                let id = self.ask(message, None);
                let mut raw = params["questions"].clone();
                for question in raw.as_array_mut().into_iter().flatten() {
                    if question["options"].is_null() { question["options"] = json!([]); }
                }
                let questions: Vec<Question> = serde_json::from_value(raw).unwrap_or_default();
                self.questions.insert(id.clone(), questions.clone());
                self.raise(super::RequestKind::Question { id, questions });
            }
            Some("item/fileChange/requestApproval") => {
                let id = self.ask(message, None);
                let kind = match self.edits.get(params["itemId"].as_str().unwrap_or_default()) {
                    Some(changes) => edit(id, changes),
                    None => {
                        let detail = params["reason"].as_str().unwrap_or_default().to_owned();
                        super::RequestKind::Other { id, title: "Codex wants to edit files".into(), detail }
                    }
                };
                self.raise(kind);
            }
            Some("item/permissions/requestApproval") => {
                let permissions = &params["permissions"];
                let id = self.ask(message, Some(permissions.clone()));
                let reason = params["reason"].as_str().unwrap_or_default();
                let detail = format!("{reason}\n{}", serde_json::to_string_pretty(permissions).unwrap_or_default());
                let title = "Codex wants more permissions".into();
                self.raise(super::RequestKind::Other { id, title, detail: detail.trim().to_owned() });
            }
            Some("serverRequest/resolved") => {
                let id = key(&params["requestId"]);
                if self.resolved(&id).is_some() {
                    let _ = self.events.send(Event::Resolved(id));
                }
            }
            Some("turn/plan/updated") => {
                let steps = params["plan"].as_array().into_iter().flatten();
                let todos = steps.map(|step| {
                    let status = match step["status"].as_str() {
                        Some("inProgress") => TodoStatus::Active,
                        Some("completed") => TodoStatus::Done,
                        _ => TodoStatus::Pending,
                    };
                    Todo { text: step["step"].as_str().unwrap_or_default().to_owned(), status }
                });
                let _ = self.events.send(Event::Todos(todos.collect()));
            }
            Some("turn/started") => {
                self.turn = params["turn"]["id"].as_str().map(str::to_owned);
                self.plan = None;
                if self.status != Status::Working { self.report(Status::Working); }
            }
            Some("turn/completed") => {
                self.turn = None;
                // A message cut off by an interrupt or a steer never gets its item/completed.
                for (_, (index, text, phase)) in self.streaming.drain() {
                    let _ = self.events.send(Event::Item(index, Item::Text { text, streaming: false, phase, at: None }));
                }
                if params["turn"]["status"] == "failed" {
                    self.push(notice(&params["turn"]["error"]));
                }
                if params["turn"]["status"] == "interrupted" {
                    self.provisional_users.clear();
                    self.push(Item::interrupted());
                }
                self.report(Status::Done);
                if params["turn"]["status"] == "completed" { self.propose(); }
            }
            Some("item/started") if item["type"] == "userMessage" => {
                self.last_input = Some(item["content"].clone());
                self.push_user(item, params["startedAtMs"].as_u64());
            }
            Some("item/started") if item["type"] == "agentMessage" => {
                let (Some(id), Some(text)) = (item["id"].as_str(), item["text"].as_str()) else { return };
                self.stream(id, text, phase(item));
            }
            Some("item/agentMessage/delta") => {
                let Some(id) = params["itemId"].as_str() else { return };
                let delta = params["delta"].as_str().unwrap_or_default();
                match self.streaming.get_mut(id) {
                    Some((index, text, phase)) => {
                        text.push_str(delta);
                        let item = Item::Text { text: text.clone(), streaming: true, phase: *phase, at: None };
                        let _ = self.events.send(Event::Item(*index, item));
                    }
                    // A resume rejoins a streaming message without its item/started or its text so far.
                    None => self.stream(id, delta, Phase::Final),
                }
            }
            Some("item/reasoning/summaryTextDelta") => {
                let Some(id) = params["itemId"].as_str() else { return };
                if !self.thinking.contains_key(id) {
                    let index = self.push(Item::Thinking { elided: false, seconds: 0, text: None });
                    self.thinking.insert(id.to_owned(), (index, BTreeMap::new()));
                }
                let (index, parts) = self.thinking.get_mut(id).unwrap();
                parts.entry(params["summaryIndex"].as_u64().unwrap_or_default()).or_default()
                    .push_str(params["delta"].as_str().unwrap_or_default());
                let text = parts.values().cloned().collect::<Vec<_>>().join("\n\n");
                let _ = self.events.send(Event::Item(*index, Item::Thinking { elided: false, seconds: 0, text: Some(text) }));
            }
            Some("item/started") if item["type"] == "commandExecution" => {
                self.command(item);
            }
            Some("item/started") if item["type"] == "mcpToolCall" => self.presented(item),
            Some("item/commandExecution/outputDelta") => {
                if let Some((index, item, _)) = params["itemId"].as_str().and_then(|id| self.commands.get_mut(id)) {
                    if let Item::Command { output, .. } | Item::Shell { output, .. } = item {
                        output.push_str(params["delta"].as_str().unwrap_or_default());
                    }
                    let _ = self.events.send(Event::Item(*index, item.clone()));
                }
            }
            Some("item/completed") => {
                let completed = params["completedAtMs"].as_u64();
                let at = completed.unwrap_or_default();
                let since = std::mem::replace(&mut self.previous, at);
                self.completed(item, if since == 0 { 0 } else { at.saturating_sub(since) }, completed);
            }
            Some("account/rateLimits/updated") => {
                let _ = self.events.send(Event::Usage(readings(&params["rateLimits"])));
            }
            _ => {}
        }
    }

    fn completed(&mut self, item: &Value, elapsed: u64, at: Option<u64>) {
        if item["type"] == "fileChange" {
            self.edits.remove(item["id"].as_str().unwrap_or_default());
        }
        let text = |key: &str| item[key].as_str().unwrap_or_default().to_owned();
        match item["type"].as_str() {
            Some("agentMessage") => {
                if self.settings.chosen.mode.as_deref() == Some("plan")
                    && (text("text").contains("<proposed_plan>") || (item["phase"] == "final_answer" && text("text").starts_with("Plan:")))
                {
                    let plan = text("text").replace("<proposed_plan>", "").replace("</proposed_plan>", "").trim().to_owned();
                    self.plan = Some((format!("plan:{}", text("id")), plan));
                }
                let index = match item["id"].as_str().and_then(|id| self.streaming.remove(id)) {
                    Some((index, ..)) => {
                        let _ = self.events.send(Event::Item(index, agent(item, at)));
                        index
                    }
                    None => self.push(agent(item, at)),
                };
                self.said = (phase(item) == Phase::Commentary).then(|| (index, text("text"), at));
            }
            Some("plan") => {
                if self.settings.chosen.mode.as_deref() == Some("plan") {
                    self.plan = Some((format!("plan:{}", text("id")), text("text")));
                }
            }
            Some("reasoning") => {
                let parts = |key: &str| {
                    let parts: Vec<&str> = item[key].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                    Some(parts.join("\n\n")).filter(|text| !text.is_empty())
                };
                let streamed = self.thinking.remove(&text("id"));
                let text = parts("summary").or_else(|| parts("content")).or_else(|| streamed.as_ref().map(|(_, parts)| parts.values().cloned().collect::<Vec<_>>().join("\n\n")));
                let item = Item::Thinking { elided: false, seconds: seconds(elapsed), text };
                if let Some((index, _)) = streamed {
                    let _ = self.events.send(Event::Item(index, item));
                } else {
                    self.push(item);
                }
            }
            Some("commandExecution") => self.command(item),
            Some("fileChange") if item["status"] == "completed" => {
                for change in item["changes"].as_array().into_iter().flatten() {
                    let (kind, diff) = (&change["kind"], change["diff"].as_str().unwrap_or_default());
                    let path = kind["move_path"].as_str().or(change["path"].as_str()).unwrap_or_default();
                    // An added or deleted file's diff is its whole content.
                    let diff = match kind["type"].as_str() {
                        Some("add") => unified("", diff),
                        Some("delete") => unified(diff, ""),
                        _ => diff.to_owned(),
                    };
                    self.push(Item::edit(relative(&self.cwd, path), diff, kind["type"] == "add"));
                }
            }
            Some("webSearch") => {
                let action = &item["action"];
                let detail = |key: &str| action[key].as_str().map_or_else(|| text("query"), str::to_owned);
                match action["type"].as_str() {
                    Some("open_page") => self.call(ToolKind::Fetch, "webSearch", detail("url")),
                    Some("find_in_page") => self.call(ToolKind::Search, "webSearch", detail("pattern")),
                    _ => self.call(ToolKind::Web, "webSearch", text("query")),
                }
            }
            Some("mcpToolCall") => {
                self.presented(item);
                if item["server"] == html::SERVER && item["tool"] == super::questions::TOOL { return; }
                if item["server"] == html::SERVER && item["tool"] == super::delegation::TOOL {
                    if let Some(delegated) = super::delegation::item(&item["result"], self.data_dir.as_deref()) {
                        if let Item::Subagent { id, .. } = &delegated
                            && !self.delegated.contains_key(id)
                        {
                            self.delegated(delegated);
                        }
                    }
                    return;
                }
                if item["server"] == html::SERVER
                    && item["status"] == "completed" && item["result"]["isError"] != true
                    && let Some(snippet) = match item["tool"].as_str() {
                        Some(html::TOOL) => html::item(&item["arguments"]),
                        Some(tool) => html::shown(tool, &item["result"]),
                        None => None,
                    }
                {
                    self.push(snippet);
                    return;
                }
                let name = format!("{}.{}", text("server"), text("tool"));
                self.call(ToolKind::Mcp, &name, item["arguments"].to_string());
            }
            Some("dynamicToolCall") => self.call(ToolKind::Other, &text("tool"), item["arguments"].to_string()),
            Some("imageView") => self.call(ToolKind::Read, "imageView", text("path")),
            Some("contextCompaction") => {
                self.push(Item::compacted());
            }
            Some("collabAgentToolCall") => {
                let prompt = item["prompt"].as_str().filter(|_| item["tool"] == "spawnAgent");
                for thread in item["receiverThreadIds"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                    if let Some(prompt) = prompt {
                        self.spawn(thread, prompt.lines().next().unwrap_or_default());
                    }
                    if let Some((subagent, _)) = self.subagents.get_mut(thread) {
                        if let Some(prompt) = prompt {
                            subagent.prompt.get_or_insert_with(|| prompt.to_owned());
                        }
                        let status = item["agentsStates"][thread]["status"].as_str().unwrap_or_default();
                        if status == "waiting" {
                            subagent.status = Status::Waiting;
                        } else if let Some(outcome) = outcome(status) {
                            subagent.finish(Some(outcome));
                        }
                        let _ = self.events.send(Event::Item(subagent.index, subagent.item()));
                    }
                }
            }
            Some("subAgentActivity") => {
                let Some(thread) = item["agentThreadId"].as_str() else { return };
                match item["kind"].as_str() {
                    Some("started") => {
                        let path = text("agentPath");
                        let task = path.rsplit('/').next().unwrap_or_default();
                        self.spawn(thread, task);
                        if let Some((subagent, _)) = self.subagents.get_mut(thread) {
                            if !task.is_empty() {
                                subagent.task = task.to_owned();
                            }
                            if let Some(model) = item["model"].as_str() {
                                subagent.model = Some(model.to_owned());
                            }
                            let _ = self.events.send(Event::Item(subagent.index, subagent.item()));
                        }
                    }
                    Some(kind @ ("completed" | "interrupted")) => {
                        if let Some((subagent, _)) = self.subagents.get_mut(thread) {
                            subagent.update();
                            subagent.finish(outcome(kind));
                            let _ = self.events.send(Event::Item(subagent.index, subagent.item()));
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn command(&mut self, value: &Value) {
        let id = value["id"].as_str().unwrap_or_default();
        let mut item = command(value);
        let mut turn = self.turn.clone();
        let index = match self.commands.remove(id) {
            Some((index, previous, started)) => {
                turn = started;
                if let (Item::Command { status: CommandStatus::Running, started_at, .. } | Item::Shell { status: CommandStatus::Running, started_at, .. }, Item::Command { started_at: previous, .. } | Item::Shell { started_at: previous, .. }) = (&mut item, &previous) {
                    *started_at = *previous;
                }
                if (value["aggregatedOutput"].is_null() || value["exitCode"] == -1)
                    && let (Item::Command { output, .. } | Item::Shell { output, .. }, Item::Command { output: previous, .. } | Item::Shell { output: previous, .. }) = (&mut item, previous)
                {
                    *output = previous;
                }
                let _ = self.events.send(Event::Item(index, item.clone()));
                index
            }
            None => self.push(item.clone()),
        };
        if matches!(item, Item::Command { status: CommandStatus::Running, .. } | Item::Shell { status: CommandStatus::Running, .. }) {
            self.commands.insert(id.to_owned(), (index, item, turn));
        }
    }

    fn review_started(&mut self, params: &Value) {
        if let Some(id) = params["reviewId"].as_str() {
            self.activity.start(&format!("review:{id}"), "Reviewing approval…".to_owned(), &self.events);
        }
    }

    fn review_completed(&mut self, params: &Value) {
        if let Some(id) = params["reviewId"].as_str() {
            self.activity.finish(&format!("review:{id}"), &self.events);
        }
        let review = &params["review"];
        let status = review["status"].as_str().filter(|status| !status.is_empty()).unwrap_or("failed");
        let detail = review_action(&self.cwd, &params["action"]);
        let rationale = review["rationale"].as_str().map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned);
        self.push_call(ToolCall { kind: ToolKind::Approval, name: status.to_owned(), detail, status: None, rationale });
    }

    fn spawn(&mut self, thread: &str, task: &str) {
        if self.subagents.contains_key(thread) {
            return;
        }
        let (mut subagent, events) = Subagent::new(thread, task.to_owned(), super::now());
        subagent.index = self.push(subagent.item());
        self.subagents.insert(thread.to_owned(), (subagent, Transcript::new(thread, &self.cwd, events)));
        self.unread.push(thread.to_owned());
    }

    fn call(&mut self, kind: ToolKind, name: &str, detail: String) {
        self.push_call(ToolCall::new(kind, name, detail));
    }

    fn push_call(&mut self, call: ToolCall) {
        match &mut self.tools {
            Some((index, calls)) => {
                calls.push(call);
                let _ = self.events.send(Event::Item(*index, Item::Tools { calls: calls.clone() }));
            }
            None => {
                let index = self.push(Item::Tools { calls: vec![call.clone()] });
                self.tools = Some((index, vec![call]));
            }
        }
    }
}

fn item_activity(item: &Value) -> Option<String> {
    match item["type"].as_str() {
        Some("reasoning") => Some("Thinking…".to_owned()),
        Some("agentMessage") => Some("Writing response…".to_owned()),
        Some("commandExecution") => {
            let (Item::Command { command, .. } | Item::Shell { command, .. }) = command(item) else { unreachable!() };
            Some(format!("Running {command}"))
        }
        Some("webSearch") => Some("Searching the web…".to_owned()),
        Some("mcpToolCall") if item["server"] == html::SERVER && item["tool"] == super::questions::TOOL => None,
        Some("mcpToolCall") => Some(format!("Using {}.{}", item["server"].as_str().unwrap_or_default(), item["tool"].as_str().unwrap_or_default())),
        Some("dynamicToolCall") => Some(format!("Using {}", item["tool"].as_str().unwrap_or_default())),
        Some("fileChange") => Some("Editing files…".to_owned()),
        Some("imageView") => Some("Viewing image…".to_owned()),
        Some("collabAgentToolCall") => Some(match item["tool"].as_str() {
            Some("wait") => "Waiting for agents…".to_owned(),
            Some("spawnAgent") => "Starting an agent…".to_owned(),
            _ => "Coordinating agents…".to_owned(),
        }),
        Some("contextCompaction") => Some("Compacting conversation…".to_owned()),
        _ => None,
    }
}

fn posix_script(line: &str) -> Option<String> {
    if cfg!(windows) && !line.starts_with("/bin/") && !line.starts_with("/usr/bin/") { return None; }
    match shlex::split(line).as_deref() {
        Some([shell, flag, script]) if matches!(Path::new(shell).file_name().and_then(|name| name.to_str()), Some("bash" | "sh" | "zsh" | "dash" | "ksh" | "fish")) && (flag == "-lc" || flag == "-c") => Some(script.clone()),
        _ => None,
    }
}

fn strip_shell(line: &str) -> String {
    posix_script(line).unwrap_or_else(|| line.to_owned())
}

fn review_action(cwd: &Path, action: &Value) -> String {
    match action["type"].as_str() {
        Some("command") => strip_shell(action["command"].as_str().unwrap_or_default()),
        Some("execve") => {
            let args = action["argv"].as_array().into_iter().flatten().skip(1).filter_map(Value::as_str);
            let argv: Vec<&str> = std::iter::once(action["program"].as_str().unwrap_or_default()).chain(args).collect();
            if cfg!(windows) { serde_json::to_string(&argv).unwrap_or_default() } else { shlex::try_join(argv.iter().copied()).unwrap_or_else(|_| argv.join(" ")) }
        }
        Some("writeStdin") => match action["stdin"].as_str().map(str::trim).filter(|stdin| !stdin.is_empty()) {
            Some(stdin) => format!("stdin: {stdin}"),
            None => "Write to stdin".to_owned(),
        },
        Some("applyPatch") => {
            let files: Vec<String> = action["files"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|path| relative(cwd, path)).collect();
            if files.is_empty() { "Apply patch".to_owned() } else { files.join(", ") }
        }
        Some("networkAccess") => {
            if let Some(target) = action["target"].as_str().filter(|target| !target.is_empty()) {
                target.to_owned()
            } else {
                let protocol = action["protocol"].as_str().unwrap_or("https");
                let host = action["host"].as_str().unwrap_or_default();
                match action["port"].as_u64() {
                    Some(port) => format!("{protocol}://{host}:{port}"),
                    None => format!("{protocol}://{host}"),
                }
            }
        }
        Some("mcpToolCall") => format!("{}.{}", action["server"].as_str().unwrap_or_default(), action["toolName"].as_str().unwrap_or_default()),
        Some("requestPermissions") => action["reason"].as_str().map(str::trim).filter(|reason| !reason.is_empty())
            .map(str::to_owned).unwrap_or_else(|| action["permissions"].to_string()),
        _ => action["command"].as_str().map(strip_shell).unwrap_or_else(|| action.to_string()),
    }
}

fn command(item: &Value) -> Item {
    let raw = item["command"].as_str().unwrap_or_default();
    let script = posix_script(raw);
    let powershell = cfg!(windows) && script.is_none();
    let command = script.unwrap_or_else(|| raw.to_owned());
    let status = match item["status"].as_str() {
        Some("inProgress") => CommandStatus::Running,
        Some("completed") => CommandStatus::Ok,
        _ => CommandStatus::Failed,
    };
    let output = item["aggregatedOutput"].as_str().unwrap_or_default().to_owned();
    match item["source"].as_str() {
        Some("userShell") => Item::Shell { elided: false, command, status, output, pending: false, started_at: (status == CommandStatus::Running).then(super::now) },
        _ => Item::Command { elided: false, command, status, output, started_at: (status == CommandStatus::Running).then(super::now), powershell },
    }
}

fn outcome(status: &str) -> Option<Outcome> {
    match status {
        "completed" => Some(Outcome::Completed),
        "errored" => Some(Outcome::Failed),
        "shutdown" | "interrupted" | "notFound" => Some(Outcome::Stopped),
        _ => None,
    }
}

fn notice(error: &Value) -> Item {
    let message = error["message"].as_str().unwrap_or_default();
    let api: Option<Value> = serde_json::from_str(message).ok();
    let text = api.as_ref().and_then(|api| api["error"]["message"].as_str()).unwrap_or(message).to_owned();
    let limit = ["usageLimitExceeded", "rateLimitExceeded", "sessionBudgetExceeded"];
    let notice = if limit.iter().any(|limit| error["codexErrorInfo"] == *limit) { Notice::Limit } else { Notice::Error };
    Item::Notice { notice, text }
}

fn user(item: &Value, at: Option<u64>) -> Item {
    let content = item["content"].as_array().into_iter().flatten();
    let images = content.clone().filter(|input| input["type"] == "image" || input["type"] == "localImage").count();
    let image_urls = content.clone().filter(|input| input["type"] == "image").filter_map(|input| input["url"].as_str().map(str::to_owned)).collect();
    let text: Vec<&str> = content.filter_map(|input| input["text"].as_str()).collect();
    Item::User { text: text.join("\n"), images, image_urls, template: None, rewind_from: None, at }
}

fn agent(item: &Value, at: Option<u64>) -> Item {
    Item::Text { text: item["text"].as_str().unwrap_or_default().to_owned(), streaming: false, phase: phase(item), at }
}

fn phase(item: &Value) -> Phase {
    if item["phase"] == "commentary" { Phase::Commentary } else { Phase::Final }
}

fn key(id: &Value) -> String {
    id.as_str().map_or_else(|| id.to_string(), str::to_owned)
}

fn edit(id: String, changes: &Value) -> super::RequestKind {
    let changes = changes.as_array().map(Vec::as_slice).unwrap_or_default();
    let paths: Vec<&str> = changes.iter().filter_map(|change| change["path"].as_str()).collect();
    let path = paths.join(", ");
    let targets = changes.iter().flat_map(|change| {
        std::iter::once(change["path"].as_str().unwrap_or_default()).chain(change["kind"]["move_path"].as_str())
    }).map(str::to_owned).collect();
    let diff: String = changes
        .iter()
        .map(|change| {
            let text = change["diff"].as_str().unwrap_or_default();
            match change["kind"]["type"].as_str() {
                Some("add") => diff("", text),
                Some("delete") => diff(text, ""),
                _ => text.to_owned(),
            }
        })
        .collect();
    super::RequestKind::Edit { id, path, diff, targets }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_automatic_approval_review_is_activity_not_a_subagent() {
        let (events, mut received) = mpsc::unbounded_channel();
        let mut transcript = Transcript::new("thread", Path::new("/project"), events);
        let params = json!({ "threadId": "thread", "reviewId": "review", "startedAtMs": 1000, "review": { "status": "inProgress" },
            "action": { "type": "command", "command": "/bin/bash -lc 'touch /elsewhere'" } });
        transcript.read(&json!({ "method": "item/autoApprovalReview/started", "params": params }));
        let started: Vec<Event> = std::iter::from_fn(|| received.try_recv().ok()).collect();
        assert!(started.iter().any(|event| matches!(event, Event::Activity(Some(text)) if text == "Reviewing approval…")));
        assert!(!started.iter().any(|event| matches!(event, Event::Item(_, _))));
        assert!(transcript.subagents.is_empty());

        let params = json!({ "threadId": "thread", "reviewId": "review", "startedAtMs": 1000, "completedAtMs": 3500,
            "review": { "status": "denied", "rationale": "Too risky." }, "action": { "type": "command", "command": "/bin/bash -lc 'touch /elsewhere'" } });
        transcript.read(&json!({ "method": "item/autoApprovalReview/completed", "params": params }));
        let completed: Vec<Event> = std::iter::from_fn(|| received.try_recv().ok()).collect();
        assert!(completed.iter().any(|event| matches!(event, Event::Activity(None))));
        let Some(Item::Tools { calls }) = completed.into_iter().filter_map(|event| match event {
            Event::Item(0, item) => Some(item),
            _ => None,
        }).last() else { panic!() };
        assert_eq!(calls, [ToolCall { kind: ToolKind::Approval, name: "denied".to_owned(), detail: "touch /elsewhere".to_owned(), status: None, rationale: Some("Too risky.".to_owned()) }]);
        assert!(transcript.subagents.is_empty());

        let cwd = Path::new("/project");
        assert_eq!(review_action(cwd, &json!({ "type": "execve", "program": "/usr/bin/git", "argv": ["git", "commit", "-m", "a b"] })), if cfg!(windows) { r#"["/usr/bin/git","commit","-m","a b"]"# } else { "/usr/bin/git commit -m 'a b'" });
        assert_eq!(review_action(cwd, &json!({ "type": "writeStdin", "stdin": "y\n" })), "stdin: y");
        assert_eq!(review_action(cwd, &json!({ "type": "applyPatch", "files": ["/project/src/lib.rs", "/etc/hosts"] })), "src/lib.rs, /etc/hosts");
        assert_eq!(review_action(cwd, &json!({ "type": "networkAccess", "target": "https://example.com" })), "https://example.com");
        assert_eq!(review_action(cwd, &json!({ "type": "mcpToolCall", "server": "github", "toolName": "create_issue" })), "github.create_issue");
        assert_eq!(review_action(cwd, &json!({ "type": "requestPermissions", "reason": "Need network access", "permissions": {} })), "Need network access");
    }

    #[test]
    fn subagents_publish_reasoning_and_output_before_completion() {
        let (events, mut received) = mpsc::unbounded_channel();
        let mut transcript = Transcript::new("thread", Path::new("/project"), events);
        transcript.spawn("child", "Review");
        for (method, params) in [
            ("item/started", json!({ "item": { "id": "thinking", "type": "reasoning", "summary": [], "content": [] } })),
            ("item/reasoning/summaryTextDelta", json!({ "itemId": "thinking", "summaryIndex": 0, "delta": "Checking the implementation." })),
            ("item/started", json!({ "item": { "id": "output", "type": "agentMessage", "text": "", "phase": "final_answer" } })),
            ("item/agentMessage/delta", json!({ "itemId": "output", "delta": "The first finding" })),
        ] {
            let mut params = params;
            params["threadId"] = json!("child");
            transcript.read(&json!({ "method": method, "params": params }));
        }
        let items = std::iter::from_fn(|| received.try_recv().ok()).filter_map(|event| match event {
            Event::Item(_, Item::Subagent { status: Status::Working, items, .. }) => Some(items),
            _ => None,
        }).last().unwrap();
        assert!(items.iter().any(|item| matches!(item, Item::Thinking { text, .. } if text.as_deref() == Some("Checking the implementation."))), "{items:?}");
        assert!(items.iter().any(|item| matches!(item, Item::Text { text, streaming: true, .. } if text == "The first finding")), "{items:?}");
    }

    #[test]
    fn reset_credits_keep_the_authoritative_count_and_choose_the_first_expiry() {
        let snapshot = usage_snapshot(&json!({ "rateLimitResetCredits": {
            "availableCount": 8,
            "credits": [
                { "id": "later", "status": "available", "resetType": "codexRateLimits", "expiresAt": 500 },
                { "id": "used", "status": "redeemed", "resetType": "codexRateLimits", "expiresAt": 100 },
                { "id": "other", "status": "available", "resetType": "unknown", "expiresAt": 50 },
                { "id": "next", "status": "available", "resetType": "codexRateLimits", "expiresAt": 300 },
                { "id": "forever", "status": "available", "resetType": "codexRateLimits", "expiresAt": null }
            ]
        }}));
        assert_eq!(snapshot.codex_resets, Some(ResetCredits { available_count: 8, expires_at: Some(300_000), credit_id: Some("next".to_owned()) }));
        for credits in [Value::Null, json!([])] {
            let snapshot = usage_snapshot(&json!({ "rateLimitResetCredits": { "availableCount": 3, "credits": credits } }));
            assert_eq!(snapshot.codex_resets, Some(ResetCredits { available_count: 3, expires_at: None, credit_id: None }));
        }
        assert!(usage_snapshot(&json!({})).codex_resets.is_none());
    }

    #[test]
    fn shell_reconciliation_preserves_foreground_commands_and_updates_subagents() {
        let (events, mut received) = mpsc::unbounded_channel();
        let mut transcript = Transcript::new("thread", Path::new("/project"), events);
        transcript.turn = Some("previous".to_owned());
        transcript.command(&json!({ "id": "old", "command": "pnpm dev", "status": "inProgress", "aggregatedOutput": "Ready\n" }));
        transcript.turn = Some("current".to_owned());
        transcript.command(&json!({ "id": "foreground", "command": "cargo test", "status": "inProgress" }));
        transcript.spawn("child", "Build");
        let (_, child) = transcript.subagents.get_mut("child").unwrap();
        child.command(&json!({ "id": "nested", "command": "pnpm watch", "status": "inProgress" }));
        let mut threads = Vec::new();
        transcript.shell_threads(&mut threads);
        assert_eq!(threads.len(), 2);
        for (thread, candidates) in threads {
            transcript.reconcile_shells(&thread, &candidates, &HashSet::new());
        }
        assert_eq!(transcript.commands.len(), 1);
        assert!(transcript.commands.contains_key("foreground"));
        assert!(transcript.subagents["child"].1.commands.is_empty());
        let mut items = BTreeMap::new();
        while let Ok(event) = received.try_recv() {
            if let Event::Item(index, item) = event { items.insert(index, item); }
        }
        assert!(matches!(&items[&0], Item::Command { status: CommandStatus::Failed, output, .. } if output == "Ready\n"));
        assert!(matches!(&items[&1], Item::Command { status: CommandStatus::Running, .. }));
        assert!(matches!(&items[&2], Item::Subagent { items, .. } if matches!(items[0], Item::Command { status: CommandStatus::Failed, .. })));
    }

    #[test]
    fn running_shells_stream_and_complete_in_place_after_resume() {
        let (events, mut received) = mpsc::unbounded_channel();
        let mut transcript = Transcript::new("thread", Path::new("/project"), events);
        let item = json!({ "type": "commandExecution", "id": "shell", "command": "pnpm dev", "status": "inProgress" });
        transcript.resumed(&[json!({ "id": "turn", "status": "completed", "items": [item] })]);
        transcript.read(&json!({ "method": "item/commandExecution/outputDelta", "params": {
            "threadId": "thread", "itemId": "shell", "delta": "Server ready\n",
        } }));
        let mut items = BTreeMap::new();
        while let Ok(event) = received.try_recv() {
            if let Event::Item(index, item) = event { items.insert(index, item); }
        }
        assert!(matches!(items.get(&0), Some(Item::Command { status: CommandStatus::Running, output, .. }) if output == "Server ready\n"));
        let started_at = match items[&0] { Item::Command { started_at, .. } => started_at, _ => unreachable!() };
        assert!(started_at.is_some_and(|start| start > 0));
        let mut finished = item;
        finished["status"] = json!("completed");
        transcript.completed(&finished, 0, None);
        while let Ok(event) = received.try_recv() {
            if let Event::Item(index, item) = event { items.insert(index, item); }
        }
        assert_eq!(items.len(), 1);
        assert!(matches!(items.get(&0), Some(Item::Command { status: CommandStatus::Ok, output, started_at: start, .. }) if output == "Server ready\n" && start.is_none()));
        assert!(transcript.commands.is_empty());
    }

    #[test]
    fn user_shell_commands_are_shell_items_that_keep_their_output_when_stopped() {
        let (events, mut received) = mpsc::unbounded_channel();
        let mut transcript = Transcript::new("thread", Path::new("/project"), events);
        let item = json!({ "type": "commandExecution", "id": "user", "source": "userShell", "command": "/bin/bash -lc 'cargo test'", "status": "inProgress" });
        transcript.read(&json!({ "method": "item/started", "params": { "threadId": "thread", "item": item } }));
        transcript.read(&json!({ "method": "item/commandExecution/outputDelta", "params": { "threadId": "thread", "itemId": "user", "delta": "running 3 tests\n" } }));
        let mut stopped = item;
        stopped["status"] = json!("failed");
        stopped["exitCode"] = json!(-1);
        stopped["aggregatedOutput"] = json!("command aborted by user");
        transcript.completed(&stopped, 0, None);
        let mut items = BTreeMap::new();
        while let Ok(event) = received.try_recv() {
            if let Event::Item(index, item) = event { items.insert(index, item); }
        }
        assert_eq!(items.len(), 1);
        assert!(matches!(&items[&0], Item::Shell { command, status: CommandStatus::Failed, output, pending: false, .. } if command == "cargo test" && output == "running 3 tests\n"));
    }

    #[test]
    fn html_renders_live_and_from_resumed_threads() {
        let (events, mut received) = mpsc::unbounded_channel();
        let mut transcript = Transcript::new("thread", Path::new("/project"), events);
        let arguments = json!({ "title": "Flow", "html": "<b>Start → Finish</b>" });
        let expected = Item::Html { elided: false, title: "Flow".to_owned(), html: "<b>Start → Finish</b>".to_owned() };
        let item = json!({ "type": "mcpToolCall", "id": "snippet", "server": html::SERVER,
            "tool": html::TOOL, "arguments": arguments, "status": "completed", "result": { "content": [] } });
        transcript.completed(&item, 0, None);
        assert!(matches!(received.try_recv().unwrap(), Event::Item(0, snippet) if snippet == expected));
        transcript.resumed(&[json!({ "id": "turn", "status": "completed", "items": [item] })]);
        assert!(matches!(received.try_recv().unwrap(), Event::Truncate(0)));
        assert!(matches!(received.try_recv().unwrap(), Event::Item(0, snippet) if snippet == expected));
        let mut failed = item.clone();
        failed["status"] = json!("failed");
        transcript.completed(&failed, 0, None);
        assert!(matches!(received.try_recv().unwrap(), Event::Item(1, Item::Tools { .. })));
    }

    #[test]
    fn media_renders_live_and_from_resumed_threads_without_the_source_file() {
        let asset = json!({ "title": "Screen recording", "asset": "f382e7e5-ff76-42cc-b150-cb8b59c8aefa.webm" });
        let expected = Item::Media { title: "Screen recording".to_owned(), asset: "f382e7e5-ff76-42cc-b150-cb8b59c8aefa.webm".to_owned() };
        for result in [json!({ "structuredContent": asset }), json!({ "content": [{ "type": "text", "text": asset.to_string() }] })] {
            let (events, mut received) = mpsc::unbounded_channel();
            let mut transcript = Transcript::new("thread", Path::new("/project"), events);
            let item = json!({ "type": "mcpToolCall", "id": "media", "server": html::SERVER,
                "tool": crate::media::TOOL, "arguments": { "path": "/removed/recording.webm", "title": "Screen recording" },
                "status": "completed", "result": result });
            transcript.completed(&item, 0, None);
            assert!(matches!(received.try_recv().unwrap(), Event::Item(0, media) if media == expected));
            transcript.resumed(&[json!({ "id": "turn", "status": "completed", "items": [item] })]);
            assert!(matches!(received.try_recv().unwrap(), Event::Truncate(0)));
            assert!(matches!(received.try_recv().unwrap(), Event::Item(0, media) if media == expected));
            let mut failed = item.clone();
            failed["result"]["isError"] = json!(true);
            transcript.completed(&failed, 0, None);
            assert!(matches!(received.try_recv().unwrap(), Event::Item(1, Item::Tools { .. })));
        }
    }

    #[test]
    fn approve_for_me_starts_with_automatic_review_inside_the_workspace() {
        let settings = AgentSettings { mode: Some("approve-for-me".to_owned()), ..AgentSettings::default() };
        let mut params = json!({});
        apply_settings(&mut params, &settings);
        assert_eq!(params["approvalPolicy"], "on-request");
        assert_eq!(params["sandbox"], "workspace-write");
        assert_eq!(params["approvalsReviewer"], "auto_review");
    }

    #[test]
    fn current_mode_distinguishes_automatic_and_manual_review() {
        for (reviewer, expected) in [(Some("auto_review"), "approve-for-me"), (Some("user"), "default"), (None, "default")] {
            let response = json!({
                "approvalPolicy": "on-request",
                "sandbox": { "type": "workspaceWrite" },
                "approvalsReviewer": reviewer,
            });
            assert_eq!(current(&response).chosen.mode.as_deref(), Some(expected));
        }
    }

    #[test]
    fn speeds_come_from_the_model_with_standard_first() {
        assert_eq!(speeds(&json!({ "serviceTiers": [] })), []);
        let tiers = json!({ "serviceTiers": [{ "id": "priority", "name": "Fast", "description": "2x speed" }, { "id": "ultrafast", "name": "Ultrafast", "description": "8x speed" }] });
        assert_eq!(speeds(&tiers), [
            Choice { value: "default".to_owned(), label: "standard".to_owned(), detail: None },
            Choice { value: "priority".to_owned(), label: "fast".to_owned(), detail: Some("2x speed".to_owned()) },
            Choice { value: "ultrafast".to_owned(), label: "ultrafast".to_owned(), detail: Some("8x speed".to_owned()) },
        ]);
    }

    #[test]
    fn the_speed_codex_reports_replaces_the_one_asked_for() {
        for (reported, expected) in [(json!("priority"), Some("priority")), (json!("default"), None), (Value::Null, None)] {
            assert_eq!(current(&json!({ "serviceTier": reported })).chosen.speed.as_deref(), expected);
        }
    }

    #[test]
    fn a_missing_directory_is_not_a_writable_root() {
        let root = tempfile::tempdir().unwrap();
        let existing = root.path().display().to_string();
        let env = BTreeMap::from([("STAMPEDE_SCRATCH".to_owned(), existing.clone()), ("CARGO_TARGET_DIR".to_owned(), root.path().join("target").display().to_string())]);
        assert_eq!(writable_roots(root.path(), &env), [existing, crate::chats::folders(root.path()).display().to_string()]);
    }

    #[test]
    fn a_model_without_the_chosen_speed_returns_to_standard_on_the_next_turn() {
        let (events, _received) = mpsc::unbounded_channel();
        let mut transcript = Transcript::new("thread", Path::new("/project"), events);
        let tiers = json!([{ "id": "priority", "name": "Fast", "description": "2x speed" }]);
        transcript.models = vec![json!({ "model": "tiered", "serviceTiers": tiers }), json!({ "model": "plain" })];
        transcript.settings.chosen.model = Some("tiered".to_owned());
        transcript.choose(Setting::Speed, "priority".to_owned());
        transcript.settings.pending.clear();

        transcript.choose(Setting::Model, "plain".to_owned());
        let mut turn = json!({});
        transcript.overrides(&mut turn);
        assert_eq!(turn["serviceTier"], "default");
    }

    #[test]
    fn mode_changes_update_the_reviewer_and_plan_preserves_it() {
        let (events, _received) = mpsc::unbounded_channel();
        let mut transcript = Transcript::new("thread", Path::new("/project"), events);
        transcript.storage_roots = vec!["/storage/scratch".to_owned(), "/project/target".to_owned()];
        for (mode, approval, sandbox, reviewer) in [
            ("approve-for-me", "on-request", "workspaceWrite", "auto_review"),
            ("default", "on-request", "workspaceWrite", "user"),
            ("approve-for-me", "on-request", "workspaceWrite", "auto_review"),
            ("read-only", "on-request", "readOnly", "user"),
            ("approve-for-me", "on-request", "workspaceWrite", "auto_review"),
            ("full-access", "never", "dangerFullAccess", "user"),
        ] {
            transcript.choose(Setting::Mode, mode.to_owned());
            let mut turn = json!({});
            transcript.overrides(&mut turn);
            assert_eq!(turn["approvalPolicy"], approval);
            assert_eq!(turn["sandboxPolicy"]["type"], sandbox);
            if sandbox == "workspaceWrite" {
                assert_eq!(turn["sandboxPolicy"]["writableRoots"], json!(["/storage/scratch", "/project/target"]));
            } else {
                assert!(turn["sandboxPolicy"].get("writableRoots").is_none());
            }
            assert_eq!(turn["approvalsReviewer"], reviewer);
        }
        transcript.choose(Setting::Mode, "plan".to_owned());
        let mut turn = json!({});
        transcript.overrides(&mut turn);
        assert_eq!(turn["collaborationMode"]["mode"], "plan");
        assert!(turn.get("approvalsReviewer").is_none());
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn new_chat_opens_without_waiting_for_codex_startup() {
        use crate::chats::startup_tests;
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        let script = root.path().join("codex");
        std::fs::write(&script, "#!/bin/sh\nexec sleep 10\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let inherited = std::env::var("PATH").unwrap_or_default();
        let path = std::env::join_paths(std::iter::once(root.path().to_owned()).chain(std::env::split_paths(&inherited))).unwrap().into_string().unwrap();
        let env = BTreeMap::from([("PATH".to_owned(), path)]);

        let chat = startup_tests::chat(root.path(), Agent::Codex);
        startup_tests::interrupt_startup(start(root.path(), &chat, &env)).await;
    }

    #[test]
    fn resumed_and_rejoined_turns_restore_activity_for_in_progress_commands() {
        let (events, mut received) = mpsc::unbounded_channel();
        let mut transcript = Transcript::new("thread", Path::new("/project"), events);
        let turns = vec![json!({
            "id": "turn-1", "status": "inProgress",
            "items": [
                { "type": "userMessage", "id": "u1", "content": [{ "type": "text", "text": "Wait for CI" }] },
                { "type": "commandExecution", "id": "cmd-1", "command": "/bin/bash -lc 'sleep 60'", "status": "inProgress" },
                { "type": "collabAgentToolCall", "id": "spawn-1", "tool": "spawnAgent", "prompt": "Watch", "receiverThreadIds": ["child"], "agentsStates": { "child": { "status": "running" } } },
            ],
        })];
        assert_eq!(transcript.resumed(&turns), Status::Working);
        let last_activity = std::iter::from_fn(|| received.try_recv().ok()).filter_map(|event| match event {
            Event::Activity(activity) => Some(activity),
            _ => None,
        }).last();
        assert_eq!(last_activity, Some(Some("Running sleep 60".to_owned())));

        let child_turns = vec![json!({
            "id": "cturn-1", "status": "inProgress",
            "items": [{ "type": "commandExecution", "id": "ccmd-1", "command": "/bin/bash -lc 'cargo test'", "status": "inProgress" }],
        })];
        transcript.rejoined("child", &json!({ "agentRole": "worker" }), &child_turns);
        assert_eq!(transcript.subagents["child"].0.activity.as_deref(), Some("Running cargo test"));
    }
}
