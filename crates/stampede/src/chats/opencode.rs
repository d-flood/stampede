pub(crate) mod mcp;
mod pool;
mod transcript;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};

use reqwest::Method;
use serde_json::{Value, json};
use tokio::{
    process::Command,
    sync::{mpsc::{self, UnboundedReceiver, UnboundedSender}, oneshot, watch},
    time::{Instant, sleep, timeout, timeout_at},
};
use uuid::Uuid;

use super::{Answer, Builtin, CLOSING, Chat, Choice, Context, Driver, Event, Image, Item, Status, Tokens, html, questions};
use crate::config::{Agent, AgentSettings};
use transcript::Transcript;

pub const PATH_VARIABLE: &str = "OPENCODE_CLI_PATH";
#[cfg(not(windows))]
pub const INSTALL: &str = "curl -fsSL https://opencode.ai/v2/install | bash";
#[cfg(windows)]
pub const INSTALL: &str = "npm install -g @opencode/cli, or unzip the standalone release from github.com/anomalyco/opencode/releases";
const STANDARD: &str = "standard";
/// OpenCode lists no models until its provider plugins load, a moment after it starts.
const CATALOG: Duration = Duration::from_secs(8);
const PAGE: usize = 200;

fn program(env: &BTreeMap<String, String>) -> PathBuf {
    let name = env.get(PATH_VARIABLE).cloned().or_else(|| std::env::var(PATH_VARIABLE).ok()).unwrap_or_else(|| "opencode".to_owned());
    crate::programs::resolve(&name, env.get("PATH").map(String::as_str))
}

fn spawn_error(error: io::Error) -> io::Error {
    match error.kind() {
        io::ErrorKind::NotFound => io::Error::new(error.kind(), format!("OpenCode isn't installed. Install it with: {INSTALL}")),
        _ => io::Error::new(error.kind(), format!("Cannot start OpenCode: {error}")),
    }
}

/// `text` without the terminal styling OpenCode adds when `FORCE_COLOR` is set.
fn plain(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        if character == '\x1b' {
            characters.by_ref().find(char::is_ascii_alphabetic);
        } else {
            plain.push(character);
        }
    }
    plain
}

fn version(output: &str) -> Option<semver::Version> {
    plain(output).split_whitespace().find_map(|word| semver::Version::parse(word.trim_start_matches('v')).ok())
}

fn too_old(version: &str) -> String {
    format!("Stampede needs OpenCode 2 or later, but this is OpenCode {version}. Upgrade with: {INSTALL}")
}

/// Refuses an OpenCode older than 2, whose API Stampede can't speak.
fn supported(reported: &str) -> io::Result<()> {
    match version(reported) {
        Some(version) if version.major >= 2 => Ok(()),
        Some(version) => Err(io::Error::other(too_old(&version.to_string()))),
        None => Err(io::Error::other(too_old(plain(reported).trim()))),
    }
}

async fn check_version(program: &Path, env: &BTreeMap<String, String>) -> io::Result<()> {
    let run = Command::new(program).arg("--version").envs(env).stdin(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true).output();
    let output = timeout(Duration::from_secs(15), run).await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "`opencode --version` took too long"))?
        .map_err(spawn_error)?;
    supported(&String::from_utf8_lossy(&output.stdout))
}

/// Why the Toolkit can't use the OpenCode at `program`, if it's older than 2.
pub fn outdated(program: &Path) -> Option<String> {
    let output = std::process::Command::new(program).arg("--version").stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    let version = version(&String::from_utf8_lossy(&output.stdout))?;
    (version.major < 2).then(|| too_old(&version.to_string()))
}

#[derive(Clone)]
struct Model {
    value: String,
    provider: String,
    label: String,
    detail: Option<String>,
    efforts: Vec<String>,
    /// Each faster variant OpenCode lists as a model of its own, by speed and model id.
    speeds: Vec<(String, String)>,
    context: u64,
}

impl Model {
    fn speed_choices(&self) -> Vec<Choice> {
        if self.speeds.is_empty() { return Vec::new(); }
        std::iter::once(Choice::speed(STANDARD, STANDARD, None)).chain(self.speeds.iter().map(|(speed, _)| Choice::speed(speed, speed, None))).collect()
    }
}

/// The model a faster one is a variant of, and its speed.
fn speed(model: &Value) -> Option<(&str, &str)> {
    Some((model["experimental"]["speed"]["base"].as_str()?, model["experimental"]["speed"]["id"].as_str()?))
}

#[derive(Clone, Default)]
struct Catalog {
    models: Vec<Model>,
}

impl Catalog {
    /// The models OpenCode offers in `cwd`, waiting briefly for a daemon that has just started to list them.
    async fn load(daemon: &pool::Daemon, cwd: &Path, wait: Duration) -> io::Result<Self> {
        daemon.connected(wait).await;
        let mut changed = daemon.catalog();
        let deadline = Instant::now() + wait;
        let directory = cwd.to_string_lossy();
        let location = [("location[directory]", directory.as_ref())];
        loop {
            changed.borrow_and_update();
            let (models, providers) = tokio::try_join!(
                daemon.call(Method::GET, "/api/model", &location, None),
                daemon.call(Method::GET, "/api/provider", &location, None),
            )?;
            let catalog = Self::parse(&models["data"], &providers["data"]);
            if !catalog.models.is_empty() || !matches!(timeout_at(deadline, changed.changed()).await, Ok(Ok(()))) {
                return Ok(catalog);
            }
        }
    }

    fn parse(models: &Value, providers: &Value) -> Self {
        let providers: HashMap<&str, &str> = providers.as_array().into_iter().flatten()
            .filter_map(|provider| Some((provider["id"].as_str()?, provider["name"].as_str()?))).collect();
        let listed: Vec<&Value> = models.as_array().into_iter().flatten().filter(|model| model["enabled"] != false).collect();
        let provider = |model: &Value| model["providerID"].as_str().unwrap_or_default().to_owned();
        let bases: Vec<&Value> = listed.iter().copied().filter(|model| {
            speed(model).is_none_or(|(base, _)| !listed.iter().any(|other| other["id"] == base && other["providerID"] == model["providerID"]))
        }).collect();
        let names: Vec<&str> = bases.iter().map(|model| model["name"].as_str().or(model["id"].as_str()).unwrap_or_default()).collect();
        let models = bases.iter().zip(&names).filter_map(|(model, name)| {
            let id = model["id"].as_str()?.to_owned();
            let provider = provider(model);
            let provider_name = providers.get(provider.as_str()).copied().unwrap_or(provider.as_str()).to_owned();
            let ambiguous = names.iter().filter(|other| *other == name).count() > 1;
            let (label, detail) = if ambiguous { (format!("{name} ({provider_name})"), None) } else { ((*name).to_owned(), Some(provider_name)) };
            let speeds = listed.iter().filter(|other| other["providerID"] == model["providerID"])
                .filter_map(|other| speed(other).filter(|(base, _)| *base == id).and_then(|(_, speed)| Some((speed.to_owned(), other["id"].as_str()?.to_owned()))))
                .collect();
            Some(Model {
                value: format!("{provider}/{id}"), provider, label, detail,
                efforts: model["variants"].as_array().into_iter().flatten().filter_map(|variant| variant["id"].as_str().map(str::to_owned)).collect(),
                speeds, context: model["limit"]["context"].as_u64().unwrap_or_default(),
            })
        }).collect();
        Self { models }
    }

    fn find(&self, value: Option<&str>) -> Option<&Model> {
        self.models.iter().find(|model| Some(model.value.as_str()) == value)
    }

    fn choices(&self) -> Vec<Choice> {
        self.models.iter().map(|model| Choice { value: model.value.clone(), label: model.label.clone(), detail: model.detail.clone() }).collect()
    }

    /// OpenCode's reference to the Chat's model at its effort and speed.
    fn reference(&self, chosen: &AgentSettings) -> Option<Value> {
        let value = chosen.model.as_deref()?;
        let (provider, id) = value.split_once('/')?;
        let model = self.find(Some(value));
        let speed = chosen.speed.as_deref().filter(|speed| *speed != STANDARD);
        let id = model.and_then(|model| model.speeds.iter().find(|(listed, _)| Some(listed.as_str()) == speed)).map_or(id, |(_, id)| id.as_str());
        let mut reference = json!({ "providerID": provider, "id": id });
        if let Some(effort) = chosen.effort.as_deref().filter(|effort| model.is_none_or(|model| model.efforts.iter().any(|listed| listed == effort))) {
            reference["variant"] = json!(effort);
        }
        Some(reference)
    }

    /// The model, effort and speed an OpenCode model reference means.
    fn chosen(&self, reference: &Value) -> Option<(String, Option<String>, Option<String>)> {
        let (provider, id) = (reference["providerID"].as_str()?, reference["id"].as_str()?);
        let variant = reference["variant"].as_str().map(str::to_owned);
        let faster = self.models.iter().find_map(|model| {
            (model.provider == provider).then(|| model.speeds.iter().find(|(_, listed)| listed == id).map(|(speed, _)| (model, speed)))?
        });
        Some(match faster {
            Some((model, speed)) => (model.value.clone(), variant, Some(speed.clone())),
            None => (format!("{provider}/{id}"), variant, None),
        })
    }
}

/// Lists a Rig's models from its pool's daemon, starting it if need be.
pub async fn options(data_dir: &Path, cwd: &Path, env: &BTreeMap<String, String>, settings: &AgentSettings) -> io::Result<(Vec<Value>, AgentSettings)> {
    let lease = pool::acquire(data_dir, env).await?;
    let catalog = Catalog::load(&lease.daemon, cwd, CATALOG).await?;
    let mut chosen = settings.clone();
    if chosen.model.is_none() && let Some((model, effort, speed)) = default_model(&lease.daemon, cwd, &catalog).await {
        (chosen.model, chosen.effort, chosen.speed) = (Some(model), chosen.effort.or(effort), chosen.speed.or(speed));
    }
    let models = catalog.models.iter().map(|model| json!({
        "value": model.value, "label": model.label, "detail": model.detail, "efforts": model.efforts,
        "speeds": model.speeds.iter().map(|(speed, _)| speed).collect::<Vec<_>>(),
    })).collect();
    Ok((models, chosen))
}

async fn default_model(daemon: &pool::Daemon, cwd: &Path, catalog: &Catalog) -> Option<(String, Option<String>, Option<String>)> {
    let directory = cwd.to_string_lossy();
    let listed = daemon.call(Method::GET, "/api/model/default", &[("location[directory]", directory.as_ref())], None).await.ok()?;
    catalog.chosen(&listed["data"])
}

pub fn model_choice(model: &Value) -> Option<Choice> {
    Some(Choice { value: model["value"].as_str()?.to_owned(), label: model["label"].as_str()?.to_owned(), detail: model["detail"].as_str().map(str::to_owned) })
}

pub fn efforts(model: &Value) -> Vec<&str> {
    model["efforts"].as_array().into_iter().flatten().filter_map(Value::as_str).collect()
}

pub fn speeds(model: &Value) -> Vec<Choice> {
    let speeds: Vec<&str> = model["speeds"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if speeds.is_empty() { return Vec::new(); }
    std::iter::once(STANDARD).chain(speeds).map(|speed| Choice::speed(speed, speed, None)).collect()
}

/// OpenCode's primary agent for a mode: its read-only `plan`, or its default `build`.
fn primary(mode: &str) -> &'static str {
    if mode == "plan" { "plan" } else { "build" }
}

/// What a Chat may use of Stampede's tools, which its Session's permissions and instructions carry.
#[derive(Clone)]
struct Tools {
    chat: String,
    denied: Vec<&'static str>,
    instructions: String,
}

impl Tools {
    fn new(data_dir: &Path, chat: &Chat) -> Self {
        let mut instructions = html::instructions(data_dir, Some(&chat.id), &chat.disabled_tools);
        if let Some(duty) = chat.duty {
            instructions.push_str(&format!("\n\nYour `epic` tool's actions: {}", crate::cli::description(duty)));
        }
        Self { chat: chat.id.clone(), denied: html::denied(chat), instructions }
    }
}

/// The Session's own permission rules for a mode, which OpenCode applies after its agent's, the last match winning. A
/// denied tool is one OpenCode hides from the model.
fn permissions(mode: &str, data_dir: &Path, env: &BTreeMap<String, String>, tools: &Tools) -> Value {
    let mut rules: Vec<Value> = if mode == "full-access" {
        vec![json!({ "action": "*", "resource": "*", "effect": "allow" })]
    } else {
        super::readable(data_dir, env).into_iter().flat_map(|directory| {
            let resource = directory.join("*").display().to_string();
            ["external_directory", "read"].map(|action| json!({ "action": action, "resource": resource, "effect": "allow" }))
        }).collect()
    };
    let deny = |action: String| json!({ "action": action, "resource": "*", "effect": "deny" });
    if !tools.denied.contains(&questions::TOOL) { rules.push(deny("question".to_owned())); }
    rules.extend(tools.denied.iter().map(|tool| deny(format!("{}_{tool}", html::SERVER))));
    Value::Array(rules)
}

/// A caller-chosen message id in OpenCode's ascending form, so that resending a prompt can't enqueue it twice.
fn message_id() -> String {
    static LAST: Mutex<(u64, u64)> = Mutex::new((0, 0));
    let now = super::now();
    let mut last = LAST.lock().unwrap();
    *last = if last.0 == now { (now, last.1 + 1) } else { (now, 0) };
    let ascending = now.wrapping_mul(0x1000).wrapping_add(last.1) & 0xffff_ffff_ffff;
    const DIGITS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut random = Uuid::new_v4().as_u128();
    let suffix: String = (0..14).map(|_| { let digit = DIGITS[(random % 62) as usize] as char; random /= 62; digit }).collect();
    format!("msg_{ascending:012x}{suffix}")
}

pub struct Opencode {
    requests: UnboundedSender<Action>,
}

enum Action {
    Send(String, Vec<Image>),
    Retry,
    Interrupt,
    Run(Builtin),
    Delegated(Item),
    Shell,
    Close,
}

enum Pending {
    Prompt(String, Vec<Image>),
    Action(Action),
}

impl Pending {
    fn prompt(&self) -> bool {
        matches!(self, Self::Prompt(..))
    }
}

impl Driver for Opencode {
    fn send(&self, text: &str, images: &[Image]) { let _ = self.requests.send(Action::Send(text.to_owned(), images.to_vec())); }
    fn retry(&self) { let _ = self.requests.send(Action::Retry); }
    fn interrupt(&self) { let _ = self.requests.send(Action::Interrupt); }
    fn answer(&self, _request_id: &str, _answer: Answer) {}
    fn run(&self, builtin: Builtin) { let _ = self.requests.send(Action::Run(builtin)); }
    fn close(&self) { let _ = self.requests.send(Action::Close); }
    fn delegated(&self, item: Item) { let _ = self.requests.send(Action::Delegated(item)); }
    fn shell(&self, _command: &str, _setting: Option<Vec<String>>) { let _ = self.requests.send(Action::Shell); }
    fn checkpoint(&self, _index: usize, reply: oneshot::Sender<Option<String>>) { let _ = reply.send(None); }
}

struct Connection {
    lease: pool::Lease,
    subscription: pool::Subscription,
    catalog: watch::Receiver<u64>,
}

struct Established {
    connection: Connection,
    catalog: Catalog,
    session: Value,
    default: Option<(String, Option<String>, Option<String>)>,
}

/// Opens the Chat's Session on its pool's daemon, creating it if `session` is none, with the Chat's model, mode, tools and storage.
async fn establish(data_dir: PathBuf, cwd: PathBuf, env: BTreeMap<String, String>, chosen: AgentSettings, session: Option<String>, tools: Tools) -> io::Result<Established> {
    let lease = pool::acquire(&data_dir, &env).await?;
    let daemon = Arc::clone(&lease.daemon);
    let changes = daemon.catalog();
    let catalog = Catalog::load(&daemon, &cwd, CATALOG).await?;
    let mode = chosen.mode.as_deref().unwrap_or("default");
    let permissions = permissions(mode, &data_dir, &env, &tools);
    let model = catalog.reference(&chosen);
    let info = match &session {
        Some(id) => daemon.call(Method::GET, &format!("/api/session/{id}"), &[], None).await.map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => io::Error::new(error.kind(), "OpenCode no longer has this Session."),
            _ => error,
        })?["data"].take(),
        None => {
            let mut body = json!({ "location": { "directory": cwd }, "agent": primary(mode), "permissions": permissions });
            if let Some(model) = &model { body["model"] = model.clone(); }
            daemon.call(Method::POST, "/api/session", &[], Some(body)).await?["data"].take()
        }
    };
    let id = info["id"].as_str().ok_or_else(|| io::Error::other("OpenCode opened no Session"))?.to_owned();
    let subscription = daemon.subscribe(&id, &tools.chat);
    let path = |rest: &str| format!("/api/session/{id}{rest}");
    daemon.call(Method::PUT, &path("/environment"), &[], Some(json!({ "variables": pool::per_session(&env) }))).await?;
    let instructions = format!("/api/experimental/session/{id}/instructions/entries/stampede");
    daemon.call(Method::PUT, &instructions, &[], Some(json!({ "value": tools.instructions }))).await?;
    if session.is_some() {
        daemon.call(Method::POST, &path("/agent"), &[], Some(json!({ "agent": primary(mode) }))).await?;
        daemon.call(Method::PATCH, &path(""), &[], Some(json!({ "permissions": permissions }))).await?;
        if let Some(model) = model { daemon.call(Method::POST, &path("/model"), &[], Some(json!({ "model": model }))).await?; }
    }
    let default = if chosen.model.is_none() && info["model"].is_null() { default_model(&daemon, &cwd, &catalog).await } else { None };
    Ok(Established { connection: Connection { lease, subscription, catalog: changes }, catalog, session: info, default })
}

/// Opens the Chat's conversation: a Run's or a past one before returning, and a fresh one in the background.
pub async fn start(data_dir: &Path, chat: &Chat, env: &BTreeMap<String, String>) -> io::Result<(Opencode, UnboundedReceiver<Event>)> {
    let (events, received) = mpsc::unbounded_channel();
    let (requests, actions) = mpsc::unbounded_channel();
    let mut transcript = Transcript::new(&chat.cwd, data_dir, events, chat.settings.clone());
    transcript.capabilities.modes = Agent::Opencode.modes().iter().map(|mode| Choice::mode(mode)).collect();
    let mut live = Live {
        data_dir: data_dir.to_owned(), env: env.clone(), tools: Tools::new(data_dir, chat), session: chat.agent_session.clone(), connection: None, catalog: Catalog::default(),
        working: false, inbox: HashSet::new(), interrupting: false, transcript,
    };
    if chat.agent_session.is_none() && chat.duty.is_none() {
        // A restored Chat that was still starting lost its early prompts.
        if chat.status != Status::Done { live.transcript.status(Status::Done); }
        live.transcript.report_settings();
        tokio::spawn(live.boot(actions));
        return Ok((Opencode { requests }, received));
    }
    match establish(data_dir.to_owned(), chat.cwd.clone(), env.clone(), chat.settings.chosen.clone(), chat.agent_session.clone(), live.tools.clone()).await {
        Ok(established) => {
            live.attach(established);
            if chat.agent_session.is_some() && let Err(error) = live.history().await { live.transcript.error(error.to_string()); }
        }
        Err(error) if chat.agent_session.is_none() => return Err(error),
        Err(error) => live.transcript.error(error.to_string()),
    }
    let unfinished = chat.status != Status::Done;
    // The detached daemon may still be running the turn this restart lost track of.
    if unfinished && let Some(connection) = &live.connection {
        let _ = connection.lease.daemon.call(Method::POST, &format!("/api/session/{}/interrupt", live.session.as_deref().unwrap_or_default()), &[], None).await;
    }
    live.transcript.capabilities.ready = true;
    live.transcript.stop_commands();
    live.transcript.finish();
    if unfinished {
        live.transcript.push(Item::interrupted());
        let _ = live.transcript.events.send(Event::Recoverable);
    }
    live.transcript.report_settings();
    tokio::spawn(live.drive(actions, Vec::new()));
    Ok((Opencode { requests }, received))
}

struct Live {
    data_dir: PathBuf,
    env: BTreeMap<String, String>,
    tools: Tools,
    session: Option<String>,
    connection: Option<Connection>,
    catalog: Catalog,
    /// OpenCode is running a turn in the Session.
    working: bool,
    /// The prompts sent that OpenCode has yet to deliver to the Session, which keep its turn going.
    inbox: HashSet<String>,
    interrupting: bool,
    transcript: Transcript,
}

enum Incoming {
    Event(Arc<Value>),
    Catalog,
    Lost,
}

async fn incoming(connection: &mut Option<Connection>) -> Incoming {
    let Some(connection) = connection else { return std::future::pending().await };
    tokio::select! {
        event = connection.subscription.events.recv() => event.map_or(Incoming::Lost, Incoming::Event),
        Ok(()) = connection.catalog.changed() => Incoming::Catalog,
    }
}

impl Live {
    /// Connects a fresh Chat off the creation path, holding the actions that arrive meanwhile.
    async fn boot(mut self, mut actions: UnboundedReceiver<Action>) {
        let mut queued = Vec::new();
        loop {
            let connecting = establish(
                self.data_dir.clone(), self.transcript.cwd.clone(), self.env.clone(), self.transcript.settings.chosen.clone(), self.session.clone(), self.tools.clone(),
            );
            tokio::pin!(connecting);
            let established = loop {
                tokio::select! {
                    result = &mut connecting => break result,
                    action = actions.recv() => if !self.early(action, &mut queued) { return },
                }
            };
            let prompting = queued.iter().any(Pending::prompt);
            match established {
                Ok(established) => {
                    self.attach(established);
                    if prompting { let _ = self.transcript.events.send(Event::Activity(None)); }
                    return self.drive(actions, queued).await;
                }
                Err(error) => {
                    self.transcript.error(error.to_string());
                    queued.retain(|item| !item.prompt());
                    if prompting { self.transcript.finish(); }
                    self.transcript.capabilities.ready = true;
                    self.transcript.report_settings();
                    // Stay open so the user can read why, fix it, and send again.
                    while !queued.iter().any(Pending::prompt) {
                        if !self.early(actions.recv().await, &mut queued) { return }
                    }
                }
            }
        }
    }

    /// Handles an action that arrives before OpenCode is ready, giving false on Close.
    fn early(&mut self, action: Option<Action>, queued: &mut Vec<Pending>) -> bool {
        match action {
            Some(Action::Close) | None => return false,
            Some(Action::Send(text, images)) => self.queue(queued, text, images),
            Some(Action::Retry) => if let Some((text, images)) = self.transcript.last_input.clone() { self.queue(queued, text, images) },
            Some(Action::Interrupt) => if queued.iter().any(Pending::prompt) {
                queued.retain(|item| !item.prompt());
                self.transcript.push(Item::interrupted());
                self.transcript.finish();
            },
            Some(Action::Delegated(item)) => self.transcript.delegated(item),
            // The Session opening now takes these once it's ready, and a later one opens with them.
            Some(Action::Run(builtin)) => {
                if self.choose(&builtin).is_ok() { self.transcript.report_settings(); }
                queued.push(Pending::Action(Action::Run(builtin)));
            }
            Some(action) => queued.push(Pending::Action(action)),
        }
        true
    }

    fn queue(&mut self, queued: &mut Vec<Pending>, text: String, images: Vec<Image>) {
        self.record(&text, &images);
        let _ = self.transcript.events.send(Event::Activity(Some("Starting…".to_owned())));
        queued.push(Pending::Prompt(text, images));
    }

    async fn drive(mut self, mut actions: UnboundedReceiver<Action>, queued: Vec<Pending>) {
        for item in queued {
            let result = match item {
                Pending::Prompt(text, images) => self.prompt(text, images).await,
                Pending::Action(action) => self.act(action).await,
            };
            if let Err(error) = result { self.fail(error.to_string()); }
        }
        loop {
            tokio::select! {
                action = actions.recv() => match action {
                    Some(Action::Close) | None => break,
                    Some(action) => if let Err(error) = self.act(action).await { self.fail(error.to_string()) },
                },
                incoming = incoming(&mut self.connection) => match incoming {
                    Incoming::Event(event) => self.handle(&event).await,
                    Incoming::Catalog => self.refresh().await,
                    Incoming::Lost => {
                        self.connection = None;
                        (self.working, self.inbox) = (false, HashSet::new());
                        self.transcript.stop_commands();
                        self.fail("OpenCode stopped unexpectedly.".to_owned());
                    }
                },
            }
        }
        if self.transcript.status != Status::Done && let Some(connection) = &self.connection {
            let _ = timeout(CLOSING, connection.lease.daemon.call(Method::POST, &self.path("/interrupt"), &[], None)).await;
        }
        self.transcript.stop_commands();
        self.transcript.finish();
    }

    fn path(&self, rest: &str) -> String {
        format!("/api/session/{}{rest}", self.session.as_deref().unwrap_or_default())
    }

    async fn call(&self, method: Method, rest: &str, body: Option<Value>) -> io::Result<Value> {
        let connection = self.connection.as_ref().ok_or_else(|| io::Error::other("OpenCode isn't connected"))?;
        connection.lease.daemon.call(method, &self.path(rest), &[], body).await
    }

    async fn connect(&mut self) -> io::Result<()> {
        if self.connection.is_some() { return Ok(()); }
        let established = establish(
            self.data_dir.clone(), self.transcript.cwd.clone(), self.env.clone(), self.transcript.settings.chosen.clone(), self.session.clone(), self.tools.clone(),
        ).await?;
        self.attach(established);
        Ok(())
    }

    fn attach(&mut self, established: Established) {
        let Established { connection, catalog, session, default } = established;
        if let Some(id) = session["id"].as_str() && self.session.as_deref() != Some(id) {
            self.session = Some(id.to_owned());
            let _ = self.transcript.events.send(Event::Session(id.to_owned()));
        }
        self.connection = Some(connection);
        self.catalog = catalog;
        let chosen = &mut self.transcript.settings.chosen;
        if chosen.model.is_none() && let Some((model, effort, speed)) = self.catalog.chosen(&session["model"]).or(default) {
            (chosen.model, chosen.effort, chosen.speed) = (Some(model), chosen.effort.take().or(effort), chosen.speed.take().or(speed));
        }
        if chosen.mode.is_none() { chosen.mode = Some("default".to_owned()); }
        if let Some(title) = session["title"].as_str().filter(|title| !title.is_empty()) { let _ = self.transcript.events.send(Event::Title(title.to_owned())); }
        self.adopt_catalog();
        self.transcript.report_settings();
    }

    fn adopt_catalog(&mut self) {
        let model = self.catalog.find(self.transcript.settings.chosen.model.as_deref()).cloned();
        let capabilities = &mut self.transcript.capabilities;
        capabilities.ready = true;
        capabilities.models = self.catalog.choices();
        capabilities.efforts = model.as_ref().map(|model| model.efforts.clone()).unwrap_or_default();
        capabilities.speeds = model.as_ref().map(Model::speed_choices).unwrap_or_default();
    }

    async fn refresh(&mut self) {
        let Some(connection) = &self.connection else { return };
        if let Ok(catalog) = Catalog::load(&connection.lease.daemon, &self.transcript.cwd, Duration::ZERO).await && !catalog.models.is_empty() {
            self.catalog = catalog;
            self.adopt_catalog();
            self.transcript.report_settings();
        }
    }

    /// Loads the Session's messages, title and token counts.
    async fn history(&mut self) -> io::Result<()> {
        let mut messages = Vec::new();
        let mut cursors = HashSet::new();
        let limit = PAGE.to_string();
        let mut query = vec![("order".to_owned(), "asc".to_owned())];
        loop {
            let connection = self.connection.as_ref().ok_or_else(|| io::Error::other("OpenCode isn't connected"))?;
            let pairs: Vec<(&str, &str)> = query.iter().map(|(key, value)| (key.as_str(), value.as_str())).chain([("limit", limit.as_str())]).collect();
            let mut page = connection.lease.daemon.call(Method::GET, &self.path("/message"), &pairs, None).await?;
            let listed = page["data"].as_array_mut().map(std::mem::take).unwrap_or_default();
            let full = listed.len() >= PAGE;
            messages.extend(listed);
            match page["cursor"]["next"].as_str() {
                Some(cursor) if full && cursors.insert(cursor.to_owned()) => query = vec![("cursor".to_owned(), cursor.to_owned())],
                _ => break,
            }
        }
        self.transcript.history(&messages, self.session.as_deref().unwrap_or_default());
        if let Some(tokens) = messages.iter().rev().find(|message| message["type"] == "assistant" && message["tokens"].is_object()).map(|message| message["tokens"].clone()) {
            self.context(&tokens);
        }
        let info = self.call(Method::GET, "", None).await?;
        self.usage(&info["data"]["tokens"]);
        Ok(())
    }

    fn context(&self, tokens: &Value) {
        let Some(window) = self.catalog.find(self.transcript.settings.chosen.model.as_deref()).map(|model| model.context).filter(|window| *window > 0) else { return };
        let count = |value: &Value| value.as_u64().unwrap_or_default();
        let used = count(&tokens["input"]) + count(&tokens["output"]) + count(&tokens["cache"]["read"]) + count(&tokens["cache"]["write"]);
        let _ = self.transcript.events.send(Event::Meters(Some(Context { used, window, cache: None }), None));
    }

    fn usage(&self, tokens: &Value) {
        if !tokens.is_object() { return; }
        let count = |value: &Value| value.as_u64().unwrap_or_default();
        let tokens = Tokens {
            input: count(&tokens["input"]) + count(&tokens["cache"]["read"]) + count(&tokens["cache"]["write"]),
            output: count(&tokens["output"]) + count(&tokens["reasoning"]),
        };
        let _ = self.transcript.events.send(Event::Meters(None, Some(tokens)));
    }

    async fn act(&mut self, action: Action) -> io::Result<()> {
        match action {
            Action::Send(text, images) => {
                self.record(&text, &images);
                self.connect().await?;
                self.prompt(text, images).await
            }
            Action::Retry => match self.transcript.last_input.clone() {
                Some((text, images)) => {
                    self.record(&text, &images);
                    self.connect().await?;
                    self.prompt(text, images).await
                }
                None => Ok(()),
            },
            Action::Interrupt => self.interrupt().await,
            Action::Run(builtin) => self.run(builtin).await,
            Action::Delegated(item) => { self.transcript.delegated(item); Ok(()) }
            Action::Shell => Err(io::Error::other("OpenCode Chats can't run `!` commands yet.")),
            Action::Close => Ok(()),
        }
    }

    fn record(&mut self, text: &str, images: &[Image]) {
        self.transcript.close();
        if std::mem::take(&mut self.interrupting) { self.transcript.push(Item::interrupted()); }
        self.transcript.user(text, images);
        self.transcript.last_input = Some((text.to_owned(), images.to_vec()));
        if self.transcript.status != Status::Working { self.transcript.status(Status::Working); }
    }

    /// Enqueues a prompt, steering a turn already running; OpenCode's acceptance doesn't mean the turn is done.
    async fn prompt(&mut self, text: String, images: Vec<Image>) -> io::Result<()> {
        if let Some(connection) = &self.connection && let Err(error) = mcp::register(&connection.lease.daemon, &self.transcript.cwd).await {
            eprintln!("cannot give OpenCode Stampede's tools: {error}");
        }
        let id = message_id();
        let files: Vec<Value> = images.iter().map(|image| json!({ "uri": format!("data:{};base64,{}", image.media_type, image.data) })).collect();
        let body = json!({ "id": id, "text": text, "files": files, "delivery": "steer" });
        self.inbox.insert(id.clone());
        let mut sent = self.call(Method::POST, "/prompt", Some(body.clone())).await;
        if sent.is_err() {
            sleep(Duration::from_millis(250)).await;
            sent = self.call(Method::POST, "/prompt", Some(body)).await;
        }
        match sent {
            Ok(enqueued) => {
                if let Some(enqueued) = enqueued["data"]["id"].as_str().filter(|enqueued| *enqueued != id) {
                    self.inbox.remove(&id);
                    self.inbox.insert(enqueued.to_owned());
                }
                Ok(())
            }
            Err(error) => {
                self.inbox.remove(&id);
                Err(error)
            }
        }
    }

    async fn interrupt(&mut self) -> io::Result<()> {
        if self.transcript.status == Status::Done { return Ok(()); }
        self.inbox.clear();
        let interrupted = match self.connection {
            Some(_) => self.call(Method::POST, "/interrupt", None).await?["interrupted"] == true,
            None => false,
        };
        if interrupted && self.working {
            self.interrupting = true;
        } else {
            self.working = false;
            self.end_turn(true);
        }
        Ok(())
    }

    fn fail(&mut self, text: String) {
        self.transcript.error(text);
        if !self.working && self.inbox.is_empty() && self.transcript.status != Status::Done { self.end_turn(false); }
    }

    fn end_turn(&mut self, interrupted: bool) {
        self.interrupting = false;
        self.transcript.stop_commands();
        self.transcript.finish();
        if interrupted { self.transcript.push(Item::interrupted()); }
    }

    /// Ends the turn once OpenCode has stopped and holds none of its prompts.
    fn settle(&mut self, interrupted: bool) {
        if self.working || !self.inbox.is_empty() || self.transcript.status == Status::Done { return; }
        self.end_turn(interrupted);
    }

    /// Updates the Chat's settings for `builtin`, before OpenCode applies them.
    fn choose(&mut self, builtin: &Builtin) -> io::Result<()> {
        let chosen = &mut self.transcript.settings.chosen;
        match builtin {
            Builtin::Model(model) => {
                let listed = self.catalog.find(Some(model));
                if chosen.effort.as_ref().is_some_and(|effort| listed.is_some_and(|listed| !listed.efforts.contains(effort))) { chosen.effort = None; }
                if listed.is_some_and(|listed| listed.speeds.is_empty()) { chosen.speed = None; }
                chosen.model = Some(model.clone());
            }
            Builtin::Effort(effort) => chosen.effort = Some(effort.clone()),
            Builtin::Speed(speed) => chosen.speed = Some(speed.clone()),
            Builtin::Mode(mode) if Agent::Opencode.modes().contains(&mode.as_str()) => chosen.mode = Some(mode.clone()),
            _ => return Err(io::Error::other("OpenCode Chats don't support this command yet.")),
        }
        self.adopt_catalog();
        Ok(())
    }

    async fn run(&mut self, builtin: Builtin) -> io::Result<()> {
        self.choose(&builtin)?;
        self.transcript.report_settings();
        if self.connection.is_none() { return Ok(()); }
        match builtin {
            Builtin::Mode(mode) => {
                self.call(Method::POST, "/agent", Some(json!({ "agent": primary(&mode) }))).await?;
                self.call(Method::PATCH, "", Some(json!({ "permissions": permissions(&mode, &self.data_dir, &self.env, &self.tools) }))).await?;
            }
            _ => if let Some(model) = self.catalog.reference(&self.transcript.settings.chosen) {
                self.call(Method::POST, "/model", Some(json!({ "model": model }))).await?;
            },
        }
        Ok(())
    }

    async fn handle(&mut self, event: &Value) {
        let data = &event["data"];
        match event["type"].as_str().unwrap_or_default() {
            "session.execution.started" => {
                self.working = true;
                if self.transcript.status == Status::Done { self.transcript.status(Status::Working); }
            }
            "session.execution.succeeded" | "session.idle" => {
                self.working = false;
                self.settle(false);
            }
            "session.execution.failed" => {
                self.working = false;
                if let Some(message) = data["error"]["message"].as_str() { self.transcript.error(message.to_owned()); }
                self.settle(false);
            }
            // OpenCode supersedes an execution to start the next at once.
            "session.execution.interrupted" if data["reason"] != "superseded" => {
                self.working = false;
                self.inbox.clear();
                self.settle(true);
            }
            // A delivered prompt starts or steers an execution, which ends the turn when it does.
            "session.inbox.delivered" => if let Some(id) = data["inboxID"].as_str() { self.inbox.remove(id); },
            "session.inbox.cancelled" => {
                if let Some(id) = data["inboxID"].as_str() { self.inbox.remove(id); }
                self.settle(false);
            }
            "session.renamed" => if let Some(title) = data["title"].as_str().filter(|title| !title.is_empty()) {
                let _ = self.transcript.events.send(Event::Title(title.to_owned()));
            },
            "session.usage.updated" => self.usage(&data["tokens"]),
            "session.step.ended" => self.context(&data["tokens"]),
            "permission.asked" => {
                let id = data["id"].as_str().unwrap_or_default();
                let _ = self.call(Method::POST, &format!("/permission/{id}/reply"), Some(json!({ "decision": "reject" }))).await;
                let action = data["action"].as_str().unwrap_or("act");
                self.transcript.error(format!("OpenCode asked permission to {action}; Stampede declined because it can't show OpenCode's permission prompts yet."));
            }
            "form.created" => {
                let id = data["form"]["id"].as_str().unwrap_or_default();
                let _ = self.call(Method::DELETE, &format!("/form/{id}"), None).await;
                self.transcript.error("OpenCode asked a question Stampede can't show yet, so Stampede dismissed it.".to_owned());
            }
            _ => self.transcript.event(event),
        }
    }
}
