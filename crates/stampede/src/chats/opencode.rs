pub(crate) mod mcp;
mod pool;
mod requests;
mod transcript;

pub(crate) use pool::resume;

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
    time::{Instant, sleep, sleep_until, timeout, timeout_at},
};
use uuid::Uuid;

use super::{Answer, Builtin, CLOSING, Chat, Choice, Context, Driver, Event, Image, Item, Notice, Outcome, Request, RequestKind, Status, Tokens, SideOutcome, side_run, html, questions};
use crate::{config::{Agent, AgentSettings}, usage::{Group, Reading, Window}};
use transcript::Transcript;

pub const PATH_VARIABLE: &str = "OPENCODE_CLI_PATH";
#[cfg(not(windows))]
pub const INSTALL: &str = "curl -fsSL https://opencode.ai/v2/install | bash";
#[cfg(not(windows))]
pub const INSTALL_COMMAND: &str = INSTALL;
#[cfg(windows)]
pub const INSTALL: &str = "npm install -g @opencode/cli, or unzip the standalone release from github.com/anomalyco/opencode/releases";
#[cfg(windows)]
pub const INSTALL_COMMAND: &str = "npm install -g @opencode/cli";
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
            let (mut label, detail) = if ambiguous { (format!("{name} ({provider_name})"), None) } else { ((*name).to_owned(), Some(provider_name)) };
            if provider == "opencode" && !name.ends_with(" Free")
                && let Some(cost) = model["cost"].as_array()
                && !cost.is_empty() && cost.iter().all(|tier| tier["input"].as_f64() == Some(0.0) && tier["output"].as_f64() == Some(0.0))
            {
                label.push_str(" · Free");
            }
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
    side_run: bool,
    errand: Option<super::errand::Errand>,
}

impl Tools {
    fn new(data_dir: &Path, chat: &Chat) -> Self {
        let mut instructions = html::instructions(data_dir, Some(chat));
        if let Some(duty) = chat.duty {
            instructions.push_str(&format!("\n\nYour `epic` tool's actions: {}", crate::cli::description(duty)));
        }
        Self { chat: chat.id.clone(), denied: html::denied(chat), instructions, side_run: false, errand: chat.errand.clone() }
    }
}

fn no_tools() -> Value {
    json!([{ "action": "*", "resource": "*", "effect": "deny" }])
}

/// The Session's own permission rules for a mode, which OpenCode applies after its agent's, the last match winning. A
/// denied tool is one OpenCode hides from the model.
fn permissions(mode: &str, data_dir: &Path, env: &BTreeMap<String, String>, tools: &Tools) -> Value {
    if let Some(errand) = &tools.errand {
        if errand.alone { return no_tools(); }
        return json!([
            { "action": "*", "resource": "*", "effect": "deny" },
            { "action": format!("{}_{}", html::SERVER, super::errand::TOOL), "resource": "*", "effect": "allow" },
        ]);
    }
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
    rules.extend(tools.denied.iter().map(|tool| {
        let action = if *tool == crate::stampede_browser::TOOL {
            format!("{}_{}*", html::SERVER, crate::stampede_browser::PREFIX)
        } else {
            format!("{}_{tool}", html::SERVER)
        };
        deny(action)
    }));
    if tools.side_run {
        rules.extend(["edit", "bash"].map(|action| json!({ "action": action, "resource": "*", "effect": "ask" })));
    }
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
    Answer(String, Answer),
    Run(Builtin),
    Delegated(Item),
    Shell(String),
    Checkpoint(usize, oneshot::Sender<Option<String>>),
    Close,
}

enum Pending {
    /// A prompt with the index of its user Item.
    Prompt(usize, String, Vec<Image>),
    Action(Action),
}

impl Pending {
    fn prompt(&self) -> bool {
        matches!(self, Self::Prompt(..))
    }

    /// Whether it needs OpenCode: a prompt, or a `!` command.
    fn connects(&self) -> bool {
        matches!(self, Self::Prompt(..) | Self::Action(Action::Shell(_)))
    }
}

impl Driver for Opencode {
    fn send(&self, text: &str, images: &[Image]) { let _ = self.requests.send(Action::Send(text.to_owned(), images.to_vec())); }
    fn retry(&self) { let _ = self.requests.send(Action::Retry); }
    fn interrupt(&self) { let _ = self.requests.send(Action::Interrupt); }
    fn answer(&self, request_id: &str, answer: Answer) { let _ = self.requests.send(Action::Answer(request_id.to_owned(), answer)); }
    fn run(&self, builtin: Builtin) { let _ = self.requests.send(Action::Run(builtin)); }
    fn close(&self) { let _ = self.requests.send(Action::Close); }
    fn delegated(&self, item: Item) { let _ = self.requests.send(Action::Delegated(item)); }
    fn shell(&self, command: &str, _setting: Option<Vec<String>>) { let _ = self.requests.send(Action::Shell(command.to_owned())); }
    fn checkpoint(&self, index: usize, reply: oneshot::Sender<Option<String>>) { let _ = self.requests.send(Action::Checkpoint(index, reply)); }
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

async fn create_session(daemon: &pool::Daemon, cwd: &Path, agent: &str, model: Option<&Value>, permissions: &Value) -> io::Result<Value> {
    let mut body = json!({ "location": { "directory": cwd }, "agent": agent, "permissions": permissions });
    if let Some(model) = model { body["model"] = model.clone(); }
    Ok(daemon.call(Method::POST, "/api/session", &[], Some(body)).await?["data"].take())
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
            io::ErrorKind::NotFound => io::Error::other(super::Unresumable::Missing),
            _ => error,
        })?["data"].take(),
        None => create_session(&daemon, &cwd, primary(mode), model.as_ref(), &permissions).await?,
    };
    let id = info["id"].as_str().ok_or_else(|| io::Error::other("OpenCode opened no Session"))?.to_owned();
    let subscription = daemon.subscribe(&id, Some(&tools.chat));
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

/// Copies `session`, or only its messages before `before`, into a new Session, which takes its Chat's own tools and instructions as it opens.
pub async fn fork(data_dir: &Path, env: &BTreeMap<String, String>, session: &str, before: Option<&str>) -> io::Result<String> {
    let lease = pool::acquire(data_dir, env).await?;
    let body = before.map_or_else(|| json!({}), |before| json!({ "before": before }));
    let forked = lease.daemon.call(Method::POST, &format!("/api/session/{session}/fork"), &[], Some(body)).await?;
    forked["data"]["id"].as_str().map(str::to_owned).ok_or_else(|| io::Error::other("OpenCode forked no Session"))
}

pub(super) async fn delete(data_dir: &Path, env: &BTreeMap<String, String>, id: &str) -> io::Result<()> {
    let lease = pool::acquire(data_dir, env).await?;
    delete_session(&lease.daemon, id).await
}

async fn delete_session(daemon: &pool::Daemon, id: &str) -> io::Result<()> {
    match daemon.call(Method::DELETE, &format!("/api/session/{id}"), &[], None).await {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

pub(super) async fn side_question(data_dir: &Path, chat: &Chat, env: &BTreeMap<String, String>, prompt: &str, cancel: &mut oneshot::Receiver<()>) -> io::Result<SideOutcome> {
    let mut tools = Tools::new(data_dir, chat);
    tools.side_run = true;
    let id = chat.agent_session.as_deref().ok_or_else(|| io::Error::other("No Side question Session"))?;
    let mut opened = establish(data_dir.to_owned(), chat.cwd.clone(), env.clone(), chat.settings.chosen.clone(), Some(id.to_owned()), tools).await?;
    let daemon = &opened.connection.lease.daemon;
    mcp::register(daemon, &chat.cwd, chat.errand.as_ref()).await?;
    answer(daemon, id, &mut opened.connection.subscription, prompt, cancel, Duration::from_millis(super::HOUR)).await
}

fn prompt_body(id: &str, text: &str, images: &[Image]) -> Value {
    let files: Vec<Value> = images.iter().map(|image| json!({ "uri": format!("data:{};base64,{}", image.media_type, image.data) })).collect();
    json!({ "id": id, "text": text, "files": files, "delivery": "steer" })
}

async fn answer(daemon: &pool::Daemon, id: &str, subscription: &mut pool::Subscription, prompt: &str, cancel: &mut oneshot::Receiver<()>, wait: Duration) -> io::Result<SideOutcome> {
    if !matches!(cancel.try_recv(), Err(oneshot::error::TryRecvError::Empty)) { return Ok(SideOutcome::Cancelled); }
    let path = |rest: &str| format!("/api/session/{id}{rest}");
    daemon.call(Method::POST, &path("/prompt"), &[], Some(prompt_body(&message_id(), prompt, &[]))).await?;
    let mut text = String::new();
    let mut text_start = 0;
    let mut stopped = None;
    let deadline = sleep(wait);
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut *cancel, if stopped.is_none() => {
                stopped = Some(SideOutcome::Cancelled);
                let _ = daemon.call(Method::POST, &path("/interrupt"), &[], None).await;
                deadline.as_mut().reset(Instant::now() + CLOSING);
            },
            _ = &mut deadline => {
                let _ = daemon.call(Method::POST, &path("/interrupt"), &[], None).await;
                return Ok(stopped.unwrap_or_else(|| SideOutcome::Failed("OpenCode took too long to answer.".to_owned())));
            },
            event = subscription.events.recv() => {
                let event = event.ok_or_else(|| io::Error::other("OpenCode stopped before answering"))?;
                let data = &event["data"];
                let kind = event["type"].as_str().unwrap_or_default();
                let session = data["sessionID"].as_str().or(data["form"]["sessionID"].as_str()).unwrap_or(id);
                match kind {
                    "permission.asked" => if let Some(request) = data["id"].as_str() {
                        let reply = daemon.call(Method::POST, &format!("/api/session/{session}/permission/{request}/reply"), &[], Some(json!({ "decision": "reject" }))).await;
                        if let Err(error) = reply && error.kind() != io::ErrorKind::NotFound { return Err(error); }
                    },
                    "form.created" => if let Some(form) = data["form"]["id"].as_str() {
                        let reply = daemon.call(Method::DELETE, &format!("/api/session/{session}/form/{form}"), &[], None).await;
                        if let Err(error) = reply && error.kind() != io::ErrorKind::NotFound { return Err(error); }
                    },
                    "session.execution.succeeded" | "session.idle" if session == id => return Ok(stopped.unwrap_or_else(|| side_run::answered(text))),
                    "session.execution.interrupted" if session == id => return Ok(stopped.unwrap_or(SideOutcome::Cancelled)),
                    "session.execution.failed" if session == id => return Ok(stopped.unwrap_or_else(|| SideOutcome::Failed(data["error"]["message"].as_str().unwrap_or("OpenCode did not finish answering.").to_owned()))),
                    "session.text.started" if session == id && stopped.is_none() => {
                        if !text.is_empty() { text.push_str("\n\n"); }
                        text_start = text.len();
                    },
                    "session.text.delta" if session == id && stopped.is_none() => text.push_str(data["delta"].as_str().unwrap_or_default()),
                    "session.text.ended" if session == id && stopped.is_none() => if let Some(complete) = data["text"].as_str() {
                        text.truncate(text_start);
                        text.push_str(complete);
                    },
                    _ => {}
                }
                if stopped.is_none() && matches!(kind, "session.tool.input.started" | "session.tool.called" | "permission.asked" | "form.created") {
                    stopped = Some(side_run::tool_stopped(std::mem::take(&mut text)));
                    let _ = daemon.call(Method::POST, &path("/interrupt"), &[], None).await;
                    deadline.as_mut().reset(Instant::now() + CLOSING);
                }
            },
        }
    }
}

/// A Session's messages, oldest first.
async fn messages(daemon: &pool::Daemon, session: &str) -> io::Result<Vec<Value>> {
    let mut messages = Vec::new();
    let mut cursors = HashSet::new();
    let limit = PAGE.to_string();
    let mut query = vec![("order".to_owned(), "asc".to_owned())];
    loop {
        let pairs: Vec<(&str, &str)> = query.iter().map(|(key, value)| (key.as_str(), value.as_str())).chain([("limit", limit.as_str())]).collect();
        let mut page = daemon.call(Method::GET, &format!("/api/session/{session}/message"), &pairs, None).await?;
        let listed = page["data"].as_array_mut().map(std::mem::take).unwrap_or_default();
        let full = listed.len() >= PAGE;
        messages.extend(listed);
        match page["cursor"]["next"].as_str() {
            Some(cursor) if full && cursors.insert(cursor.to_owned()) => query = vec![("cursor".to_owned(), cursor.to_owned())],
            _ => break,
        }
    }
    Ok(messages)
}

/// The Sessions in a Rig's history, read from its pool's daemon, which also has those OpenCode's TUI made.
pub(super) struct Catalogue(pool::Lease);

impl Catalogue {
    pub(super) async fn open(data_dir: &Path, env: &BTreeMap<String, String>) -> io::Result<Self> {
        Ok(Self(pool::acquire(data_dir, env).await?))
    }

    pub(super) async fn by_id(&self, session: &str) -> io::Result<Option<super::NativeSession>> {
        let result = match self.0.daemon.call(Method::GET, &format!("/api/session/{session}"), &[], None).await {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            other => other?,
        };
        let info = &result["data"];
        if info["id"] != session || !info["location"]["workspaceID"].is_null() { return Ok(None); }
        let Some(directory) = info["location"]["directory"].as_str() else { return Ok(None) };
        Ok(Some(super::NativeSession::new(directory, session, info["title"].as_str().unwrap_or_default(), info["time"]["updated"].as_u64().unwrap_or_default())))
    }

    pub(super) async fn latest_move(&self, session: &str, after: Option<u64>) -> io::Result<(Option<u64>, Option<(u64, PathBuf)>)> {
        let events = self.0.daemon.log(session, after).await?;
        let latest = events.iter().filter(|event| event["type"] == "session.moved" && event["data"]["sessionID"] == session
            && event["durable"]["aggregateID"] == session).filter_map(|event| {
            let seq = event["durable"]["seq"].as_u64()?;
            let location = &event["data"]["location"];
            if after.is_some_and(|last| seq <= last) || !location["workspaceID"].is_null() { return None; }
            Some((seq, event["created"].as_u64()?, PathBuf::from(location["directory"].as_str()?)))
        }).max_by_key(|(seq, ..)| *seq);
        let sequence = events.iter().filter(|event| event["durable"]["aggregateID"] == session)
            .filter_map(|event| event["durable"]["seq"].as_u64()).chain(after).max();
        Ok((sequence, latest.map(|(_, created, cwd)| (created, cwd))))
    }

    /// The titled Sessions in each of `directories`, forks included, without the Sessions Subagents ran in.
    pub(super) async fn list(&self, directories: &HashSet<String>) -> io::Result<Vec<super::NativeSession>> {
        let mut sessions = Vec::new();
        let limit = PAGE.to_string();
        for directory in directories {
            let mut query = vec![("directory".to_owned(), directory.clone())];
            let mut cursors = HashSet::new();
            loop {
                let pairs: Vec<(&str, &str)> = query.iter().map(|(key, value)| (key.as_str(), value.as_str())).chain([("limit", limit.as_str())]).collect();
                let page = self.0.daemon.call(Method::GET, "/api/session", &pairs, None).await?;
                let listed = page["data"].as_array().ok_or_else(|| io::Error::other("OpenCode listed no Sessions"))?;
                for info in listed {
                    // A fork names the Session it came from as its parent too.
                    if !info["parentID"].is_null() && info["fork"].is_null() { continue; }
                    let Some(title) = info["title"].as_str().filter(|title| !title.trim().is_empty()) else { continue };
                    let (Some(id), Some(updated)) = (info["id"].as_str(), info["time"]["updated"].as_u64()) else {
                        return Err(io::Error::other("Incomplete OpenCode Session metadata"));
                    };
                    sessions.push(super::NativeSession::new(info["location"]["directory"].as_str().unwrap_or(directory), id, title, updated));
                }
                // OpenCode names a next page even after the last.
                match page["cursor"]["next"].as_str() {
                    Some(cursor) if !listed.is_empty() && cursors.insert(cursor.to_owned()) => query = vec![("cursor".to_owned(), cursor.to_owned())],
                    _ => break,
                }
            }
        }
        Ok(sessions)
    }

    /// The Session as a Dormant Chat shows it, read without resuming it.
    pub(super) async fn snapshot(&self, session: &str, cwd: &Path, data: &Path) -> io::Result<Vec<Item>> {
        let messages = messages(&self.0.daemon, session).await?;
        let (events, received) = mpsc::unbounded_channel();
        drop(received);
        let mut transcript = Transcript::new(cwd, data, events, super::Settings::default());
        transcript.history(&messages, session);
        discover(&self.0.daemon, &mut transcript, session, &HashSet::new(), &mut |_, _| {}).await;
        transcript.stop_commands();
        transcript.finish();
        for item in &mut transcript.items {
            super::transform_item(data, cwd, item);
            item.trim_snapshot();
        }
        Ok(transcript.items)
    }
}

/// Shows the Subagent Sessions under `root` that `transcript` doesn't yet, with their messages, telling `adopted` each
/// and the Session that started it. A finished one no remaining call started was rewound away.
async fn discover(daemon: &pool::Daemon, transcript: &mut Transcript, root: &str, active: &HashSet<String>, adopted: &mut impl FnMut(&str, &str)) {
    let mut parents = vec![root.to_owned()];
    while let Some(parent) = parents.pop() {
        let query = [("parentID", parent.as_str()), ("limit", "200")];
        let Ok(listed) = daemon.call(Method::GET, "/api/session", &query, None).await else { continue };
        for info in listed["data"].as_array().into_iter().flatten() {
            let Some(child) = info["id"].as_str() else { continue };
            // A fork names the Session it came from as its parent too.
            if info["parentID"] != parent.as_str() || !info["fork"].is_null() { continue; }
            let Some(holder) = (if parent == root { Some(&mut *transcript) } else { transcript.find(&parent) }) else { continue };
            if !active.contains(child) && !holder.started(child) && holder.find(child).is_none() { continue; }
            if holder.adopt(child, info) {
                adopted(child, &parent);
                let messages = messages(daemon, child).await.unwrap_or_default();
                if let Some(shown) = transcript.find(child) {
                    shown.history(&messages, child);
                    if active.contains(child) { shown.status(Status::Working); } else { shown.finish(); }
                }
                transcript.refresh();
                if !active.contains(child) {
                    let outcome = match info["outcome"].as_str() {
                        Some("failed") => Some(Outcome::Failed),
                        Some("interrupted") => Some(Outcome::Stopped),
                        Some(_) => Some(Outcome::Completed),
                        None => None,
                    };
                    let holder = if parent == root { Some(&mut *transcript) } else { transcript.find(&parent) };
                    if let Some(holder) = holder { holder.ended(child, info["time"]["updated"].as_u64(), outcome); }
                }
            }
            parents.push(child.to_owned());
        }
    }
    transcript.refresh();
}

/// How long OpenCode may take to generate text.
const GENERATING: Duration = Duration::from_secs(300);
/// How long a `!` command may run.
const SHELL: Duration = Duration::from_secs(24 * 60 * 60);

pub async fn ask(data_dir: &Path, cwd: &Path, env: &BTreeMap<String, String>, chosen: &AgentSettings, prompt: &str) -> io::Result<String> {
    let lease = pool::acquire(data_dir, env).await?;
    let catalog = Catalog::load(&lease.daemon, cwd, CATALOG).await?;
    let model = catalog.reference(chosen);
    let agent = primary(chosen.mode.as_deref().unwrap_or("default"));
    // Keep cleanup alive when the caller drops the request during a turn.
    let (_cancel, cancelled) = oneshot::channel();
    tokio::spawn(ask_once(lease, agent, model, prompt.to_owned(), cancelled)).await.map_err(io::Error::other)?
}

async fn ask_once(lease: pool::Lease, agent: &str, model: Option<Value>, prompt: String, mut cancelled: oneshot::Receiver<()>) -> io::Result<String> {
    let daemon = &lease.daemon;
    let scratch = tempfile::tempdir()?;
    let info = create_session(daemon, scratch.path(), agent, model.as_ref(), &no_tools()).await?;
    let id = info["id"].as_str().ok_or_else(|| io::Error::other("OpenCode opened no Session"))?;
    let mut subscription = daemon.subscribe(id, None);
    let result = answer(daemon, id, &mut subscription, &prompt, &mut cancelled, GENERATING).await;
    delete_session(daemon, id).await?;
    match result? {
        SideOutcome::Answered { text, .. } => Ok(text.trim().to_owned()),
        SideOutcome::Failed(error) => Err(io::Error::other(error)),
        SideOutcome::ToolStopped(_) => Err(io::Error::other("OpenCode tried to use a tool.")),
        _ => Err(io::Error::other("OpenCode didn’t finish answering.")),
    }
}

/// The OpenCode Go allowance and Console budgets of the workspace a Rig is signed in to, read from its pool's daemon only
/// while that runs, since reading every few minutes would otherwise keep it from ever idling; none while it doesn't.
pub async fn usage(env: &BTreeMap<String, String>) -> io::Result<Option<Vec<Reading>>> {
    let Some(daemon) = pool::running(env) else { return Ok(None) };
    let limits = daemon.call(Method::GET, "/api/experimental/usage/limits", &[], None).await?;
    Ok(Some(readings(&limits["data"])))
}

/// Connected integrations from an already-running OpenCode daemon, without waking an idle one.
pub(crate) async fn integrations_if_running(env: &BTreeMap<String, String>) -> io::Result<Option<Vec<Value>>> {
    let Some(daemon) = pool::running(env) else { return Ok(None) };
    let response = daemon.call(Method::GET, "/api/integration", &[], None).await?;
    Ok(Some(response["data"].as_array().cloned().unwrap_or_default()))
}

pub(crate) async fn activate_credential(data_dir: &Path, env: &BTreeMap<String, String>, credential_id: &str) -> io::Result<()> {
    let lease = pool::acquire(data_dir, env).await?;
    let path = format!("/api/credential/{credential_id}/activate");
    lease.daemon.call(Method::POST, &path, &[], None).await.map(|_| ())
}

pub(crate) async fn delete_credential(data_dir: &Path, env: &BTreeMap<String, String>, credential_id: &str) -> io::Result<()> {
    let lease = pool::acquire(data_dir, env).await?;
    let path = format!("/api/credential/{credential_id}");
    lease.daemon.call(Method::DELETE, &path, &[], None).await.map(|_| ())
}

pub(crate) async fn start_oauth(data_dir: &Path, env: &BTreeMap<String, String>, integration_id: &str, method_id: &str) -> io::Result<Value> {
    let lease = pool::acquire(data_dir, env).await?;
    lease.daemon.connected(CATALOG).await;
    let mut changed = lease.daemon.catalog();
    let deadline = Instant::now() + CATALOG;
    loop {
        changed.borrow_and_update();
        let integrations = lease.daemon.call(Method::GET, "/api/integration", &[], None).await?;
        if integrations["data"].as_array().is_some_and(|items| items.iter().any(|item| item["id"] == integration_id))
            || !matches!(timeout_at(deadline, changed.changed()).await, Ok(Ok(())))
        {
            break;
        }
    }
    let path = format!("/api/integration/{integration_id}/connect/oauth");
    let response = lease.daemon.call(Method::POST, &path, &[], Some(json!({ "methodID": method_id }))).await?;
    Ok(response["data"].clone())
}

pub(crate) async fn oauth_status(data_dir: &Path, env: &BTreeMap<String, String>, integration_id: &str, attempt_id: &str) -> io::Result<Value> {
    let lease = pool::acquire(data_dir, env).await?;
    let path = format!("/api/integration/{integration_id}/connect/oauth/{attempt_id}");
    let response = lease.daemon.call(Method::GET, &path, &[], None).await?;
    Ok(response["data"].clone())
}

pub(crate) async fn complete_oauth(data_dir: &Path, env: &BTreeMap<String, String>, integration_id: &str, attempt_id: &str, code: Option<&str>) -> io::Result<()> {
    let lease = pool::acquire(data_dir, env).await?;
    let path = format!("/api/integration/{integration_id}/connect/oauth/{attempt_id}/complete");
    lease.daemon.call(Method::POST, &path, &[], Some(json!({ "code": code }))).await.map(|_| ())
}

pub(crate) async fn cancel_oauth(data_dir: &Path, env: &BTreeMap<String, String>, integration_id: &str, attempt_id: &str) -> io::Result<()> {
    let lease = pool::acquire(data_dir, env).await?;
    let path = format!("/api/integration/{integration_id}/connect/oauth/{attempt_id}");
    lease.daemon.call(Method::DELETE, &path, &[], None).await.map(|_| ())
}

fn readings(limits: &Value) -> Vec<Reading> {
    let reading = |window: Window, spent: Option<f64>, limit: f64, resets_at: &Value| {
        Some(Reading::new(Agent::Opencode, window, spent? / limit, resets_at.as_f64().map(|at| at as u64)))
    };
    let go = [("rolling", Window::FiveHour), ("weekly", Window::Weekly), ("monthly", Window::Monthly)].into_iter()
        .filter_map(|(meter, window)| reading(window, limits["go"][meter]["percent"].as_f64(), 100.0, &limits["go"][meter]["resetsAt"]));
    let workspace = limits["workspace"]["name"].as_str();
    let budgets = limits["budgets"].as_array().into_iter().flatten().flat_map(|budget| {
        let audience = if budget["scope"] == "each" { "Only you".to_owned() }
            else if budget["shared"] == true { format!("Everyone in {}", workspace.unwrap_or("the workspace")) }
            else { "You and others".to_owned() };
        let limit = budget["limit"].as_f64().filter(|limit| *limit > 0.0);
        // A budget per model caps each model's spending on its own.
        let spending: Vec<(String, Option<f64>)> = if budget["per"] == "model" {
            budget["models"].as_array().into_iter().flatten().filter_map(|model| Some((model["name"].as_str()?.to_owned(), Some(model["spent"].as_f64().unwrap_or_default())))).collect()
        } else {
            vec![(coverage(budget), budget["spent"].as_f64())]
        };
        spending.into_iter().filter_map(move |(covered, spent)| {
            let mut reading = reading(Window::Monthly, spent, limit?, &budget["resetsAt"])?;
            let name = format!("{audience} · {covered}");
            reading.group = Some(Group { short: covered, name });
            Some(reading)
        })
    });
    go.chain(budgets).collect()
}

/// The models a Console budget covers, as OpenCode's TUI names them.
fn coverage(budget: &Value) -> String {
    if budget["coverage"] == "all" { return "All models".to_owned(); }
    let vendors: Vec<&str> = budget["vendors"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let vendors = (!vendors.is_empty()).then(|| vendors.join(", "));
    let price = budget["inputPriceAtLeast"].as_f64().map(|price| format!("${price} per 1M"));
    match (vendors, price) {
        (Some(vendors), Some(price)) => format!("{vendors} models over {price}"),
        (Some(vendors), None) => format!("All {vendors} models"),
        (None, Some(price)) => format!("Models over {price}"),
        (None, None) => {
            let names: Vec<&str> = budget["models"].as_array().into_iter().flatten().filter_map(|model| model["name"].as_str()).collect();
            if names.len() > 3 { format!("{} +{} more", names[..3].join(", "), names.len() - 3) } else { names.join(", ") }
        }
    }
}

/// Opens the Chat's conversation: a Run's or a past one before returning, and a fresh one in the background.
pub async fn start(data_dir: &Path, chat: &Chat, env: &BTreeMap<String, String>) -> io::Result<(Opencode, UnboundedReceiver<Event>)> {
    let (events, received) = mpsc::unbounded_channel();
    let (requests, actions) = mpsc::unbounded_channel();
    let mut transcript = Transcript::new(&chat.cwd, data_dir, events, chat.settings.clone());
    transcript.capabilities.modes = Agent::Opencode.modes().iter().map(|mode| Choice::mode(mode)).collect();
    transcript.capabilities.compacts = true;
    (transcript.capabilities.forks, transcript.capabilities.rewinds) = (true, true);
    let mut live = Live {
        data_dir: data_dir.to_owned(), env: env.clone(), tools: Tools::new(data_dir, chat), session: chat.agent_session.clone(), connection: None, catalog: Catalog::default(),
        working: false, inbox: HashSet::new(), interrupting: false, asked: HashMap::new(), parents: HashMap::new(), owed: HashSet::new(), overdue: None,
        seen: HashMap::new(), filled: None, totals: None, compacting: false, shells: mpsc::unbounded_channel(), transcript,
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
        Err(error) if chat.agent_session.is_none() || chat.dormant => return Err(error),
        Err(error) => live.transcript.error(if super::unresumable(&error).is_some() { "OpenCode no longer has this Session.".to_owned() } else { error.to_string() }),
    }
    let unfinished = chat.status != Status::Done;
    live.transcript.capabilities.ready = true;
    // A daemon an earlier Stampede started carries on with the turns and Subagents it was running.
    if !live.reconnect().await {
        live.transcript.stop_commands();
        if unfinished && !live.reattached() {
            live.transcript.interrupted();
            let _ = live.transcript.events.send(Event::Recoverable);
        }
        live.transcript.finish();
    }
    live.transcript.report_settings();
    tokio::spawn(live.drive(actions, Vec::new()));
    Ok((Opencode { requests }, received))
}

/// A request OpenCode waits on the user for, with the Session that made it.
enum Asked {
    Permission(String),
    Form(String, Value),
}

impl Asked {
    fn session(&self) -> &str {
        match self {
            Self::Permission(session) | Self::Form(session, _) => session,
        }
    }
}

/// How long a Session a finished Subagent should wake may take to start before Stampede checks it's still due to.
const WAKE: Duration = Duration::from_secs(3);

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
    /// The permission prompts and forms awaiting the user, by request id.
    asked: HashMap<String, Asked>,
    /// The Session that started each Subagent Session.
    parents: HashMap<String, String>,
    /// The Sessions that finished Subagents have yet to wake with their results.
    owed: HashSet<String>,
    /// When to stop waiting for those wakes.
    overdue: Option<Instant>,
    /// The number of the last durable event applied for each Session, or none yet for one whose whole log is new.
    seen: HashMap<String, Option<u64>>,
    /// How much of its context window the Session fills.
    filled: Option<u64>,
    /// The Session's token counts so far.
    totals: Option<Tokens>,
    compacting: bool,
    /// Why `!` commands running apart from the Chat's events failed.
    shells: (UnboundedSender<io::Error>, UnboundedReceiver<io::Error>),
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

/// A Session's token counts so far, from OpenCode's.
fn totals(tokens: &Value) -> Option<Tokens> {
    let count = |value: &Value| value.as_u64().unwrap_or_default();
    tokens.is_object().then(|| Tokens {
        input: count(&tokens["input"]) + count(&tokens["cache"]["read"]) + count(&tokens["cache"]["write"]),
        output: count(&tokens["output"]) + count(&tokens["reasoning"]),
    })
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
                    queued.retain(|item| !item.connects());
                    if prompting { self.transcript.finish(); }
                    self.transcript.capabilities.ready = true;
                    self.transcript.report_settings();
                    // Stay open so the user can read why, fix it, and send again.
                    while !queued.iter().any(Pending::connects) {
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
                queued.retain(|item| !item.connects());
                self.transcript.push(Item::interrupted());
                self.transcript.finish();
            },
            Some(Action::Delegated(item)) => self.transcript.delegated(item),
            Some(Action::Checkpoint(index, reply)) => { let _ = reply.send(self.transcript.checkpoints.get(&index).cloned()); }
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
        let index = self.record(&text, &images);
        let _ = self.transcript.events.send(Event::Activity(Some("Starting…".to_owned())));
        queued.push(Pending::Prompt(index, text, images));
    }

    async fn drive(mut self, mut actions: UnboundedReceiver<Action>, queued: Vec<Pending>) {
        for item in queued {
            let result = match item {
                Pending::Prompt(index, text, images) => self.prompt(index, text, images).await,
                Pending::Action(action) => self.act(action).await,
            };
            if let Err(error) = result { self.fail(error.to_string()); }
        }
        loop {
            let overdue = self.overdue;
            tokio::select! {
                action = actions.recv() => match action {
                    Some(Action::Close) | None => break,
                    Some(action) => if let Err(error) = self.act(action).await { self.fail(error.to_string()) },
                },
                incoming = incoming(&mut self.connection) => match incoming {
                    Incoming::Event(event) if event["type"] == "server.connected" => self.resync().await,
                    Incoming::Event(event) => self.handle(&event).await,
                    Incoming::Catalog => self.refresh().await,
                    Incoming::Lost => {
                        self.connection = None;
                        (self.working, self.inbox) = (false, HashSet::new());
                        self.abandon();
                        self.fail("OpenCode stopped unexpectedly.".to_owned());
                    }
                },
                () = sleep_until(overdue.unwrap_or_else(Instant::now)), if overdue.is_some() => self.overdue().await,
                Some(error) = self.shells.1.recv() => self.fail(error.to_string()),
            }
        }
        if self.transcript.status != Status::Done && let Some(connection) = &self.connection {
            for session in self.transcript.running().into_iter().chain(self.session.clone()) {
                let _ = timeout(CLOSING, connection.lease.daemon.call(Method::POST, &format!("/api/session/{session}/interrupt"), &[], None)).await;
            }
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

    /// Calls OpenCode about `session`, the Chat's own or one of its Subagents'.
    async fn on(&self, session: &str, method: Method, rest: &str, body: Option<Value>) -> io::Result<Value> {
        let connection = self.connection.as_ref().ok_or_else(|| io::Error::other("OpenCode isn't connected"))?;
        connection.lease.daemon.call(method, &format!("/api/session/{session}{rest}"), &[], body).await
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
            // A Session just created has nothing to show, so a reconnection replays all it logged.
            self.seen.insert(id.to_owned(), None);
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
        self.transcript.settings.pending.clear();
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

    async fn messages(&self, session: &str) -> io::Result<Vec<Value>> {
        let connection = self.connection.as_ref().ok_or_else(|| io::Error::other("OpenCode isn't connected"))?;
        messages(&connection.lease.daemon, session).await
    }

    /// Loads the Session's messages, title and token counts, and its Subagents'.
    async fn history(&mut self) -> io::Result<()> {
        let session = self.session.clone().unwrap_or_default();
        let messages = self.messages(&session).await?;
        self.transcript.history(&messages, &session);
        self.compacting = messages.last().is_some_and(|message| message["type"] == "compaction" && message["status"] == "running");
        self.filled = transcript::filled(&messages);
        let info = self.call(Method::GET, "", None).await?;
        self.totals = totals(&info["data"]["tokens"]);
        self.meters();
        let active = self.active().await.unwrap_or_default();
        self.discover(&active).await;
        Ok(())
    }

    fn meters(&self) {
        let window = self.catalog.find(self.transcript.settings.chosen.model.as_deref()).map(|model| model.context).filter(|window| *window > 0);
        let context = self.filled.zip(window).map(|(used, window)| Context { used, window, cache: None });
        if context.is_some() || self.totals.is_some() { let _ = self.transcript.events.send(Event::Meters(context, self.totals)); }
    }

    /// The Sessions OpenCode is running now.
    async fn active(&self) -> io::Result<HashSet<String>> {
        let connection = self.connection.as_ref().ok_or_else(|| io::Error::other("OpenCode isn't connected"))?;
        let active = connection.lease.daemon.call(Method::GET, "/api/session/active", &[], None).await?;
        Ok(active["data"].as_object().map(|sessions| sessions.keys().cloned().collect()).unwrap_or_default())
    }

    /// The Chat's Session and every Subagent Session under it.
    fn family(&self) -> Vec<String> {
        self.session.iter().chain(self.parents.keys()).cloned().collect()
    }

    /// The transcript that shows `session`: the Chat's own, or a Subagent's.
    fn holder(&mut self, session: &str) -> Option<&mut Transcript> {
        if self.session.as_deref() == Some(session) { Some(&mut self.transcript) } else { self.transcript.find(session) }
    }

    /// Tracks a Subagent Session `parent` started, giving false if it's tracked already or `parent` isn't.
    fn adopt(&mut self, child: &str, parent: &str, info: &Value) -> bool {
        if !self.holder(parent).is_some_and(|holder| holder.adopt(child, info)) { return false; }
        self.parents.insert(child.to_owned(), parent.to_owned());
        if let Some(connection) = &self.connection { connection.lease.daemon.adopt(child, parent); }
        true
    }

    /// Finds the Subagent Sessions under the Chat's, with their messages, that it doesn't track yet.
    async fn discover(&mut self, active: &HashSet<String>) {
        let (Some(connection), Some(session)) = (&self.connection, self.session.clone()) else { return };
        let daemon = Arc::clone(&connection.lease.daemon);
        let parents = &mut self.parents;
        discover(&daemon, &mut self.transcript, &session, active, &mut |child, parent| {
            parents.insert(child.to_owned(), parent.to_owned());
            daemon.adopt(child, parent);
        }).await;
    }

    /// Matches whether each Session is running to what OpenCode reports.
    fn reconcile(&mut self, active: &HashSet<String>) {
        self.working = self.session.as_ref().is_some_and(|session| active.contains(session));
        for child in self.parents.keys().cloned().collect::<Vec<_>>() {
            let Some(transcript) = self.transcript.find(&child) else { continue };
            if active.contains(&child) {
                if transcript.status == Status::Done { transcript.status(Status::Working); }
            } else if transcript.status != Status::Done {
                transcript.stop_commands();
                transcript.finish();
            }
        }
        self.transcript.refresh();
    }

    /// Shows the permission prompts and forms still awaiting the user, and resolves those that no longer are.
    async fn pending(&mut self) {
        let mut current = HashSet::new();
        let mut answered = HashSet::new();
        for session in self.family() {
            let (Ok(permissions), Ok(forms)) = (self.on(&session, Method::GET, "/permission", None).await, self.on(&session, Method::GET, "/form", None).await) else { continue };
            answered.insert(session);
            for request in permissions["data"].as_array().into_iter().flatten() {
                current.extend(request["id"].as_str().map(str::to_owned));
                self.permission(request);
            }
            for form in forms["data"].as_array().into_iter().flatten() {
                current.extend(form["id"].as_str().map(str::to_owned));
                self.form(form);
            }
        }
        let gone: Vec<String> = self.asked.iter().filter(|(id, asked)| answered.contains(asked.session()) && !current.contains(*id)).map(|(id, _)| id.clone()).collect();
        for id in gone { self.resolved(&id); }
    }

    fn reattached(&self) -> bool {
        self.connection.as_ref().is_some_and(|connection| connection.lease.daemon.reattached)
    }

    /// Picks a restored Chat's turn back up from the daemon still running it, giving false if none is running.
    async fn reconnect(&mut self) -> bool {
        if !self.reattached() { return false; }
        self.register();
        let Ok(active) = self.active().await else { return false };
        self.reconcile(&active);
        self.pending().await;
        let busy = self.busy();
        if busy { self.transcript.status(Status::Working); }
        busy
    }

    /// Repairs what the Chat missed while the daemon's event stream was down.
    async fn resync(&mut self) {
        // OpenCode's log doesn't replay renames.
        if let Ok(info) = self.call(Method::GET, "", None).await && let Some(title) = info["data"]["title"].as_str().filter(|title| !title.is_empty()) {
            let _ = self.transcript.events.send(Event::Title(title.to_owned()));
        }
        let sessions: Vec<String> = self.family().into_iter().filter(|session| self.seen.contains_key(session)).collect();
        self.replay(&sessions).await;
        if let Ok(active) = self.active().await {
            self.discover(&active).await;
            self.reconcile(&active);
        }
        // Replays again: a turn that ended after the first replay logged its last events before OpenCode reported it stopped.
        self.replay(&sessions).await;
        self.pending().await;
        self.settle(false);
    }

    /// Applies what each of `sessions` logged after the last of its events the Chat saw.
    async fn replay(&mut self, sessions: &[String]) {
        for session in sessions {
            let Some(&after) = self.seen.get(session) else { continue };
            let Some(connection) = &self.connection else { return };
            let Ok(events) = connection.lease.daemon.log(session, after).await else { continue };
            for event in events { self.handle(&event).await; }
        }
    }

    /// Gives the Project's Location Stampede's MCP server in the background, since Stampede may not serve yet.
    fn register(&self) {
        let Some(connection) = &self.connection else { return };
        let (daemon, cwd) = (Arc::clone(&connection.lease.daemon), self.transcript.cwd.clone());
        let errand = self.tools.errand.clone();
        tokio::spawn(async move {
            if let Err(error) = mcp::register(&daemon, &cwd, errand.as_ref()).await { eprintln!("cannot give OpenCode Stampede's tools: {error}"); }
        });
    }

    async fn act(&mut self, action: Action) -> io::Result<()> {
        match action {
            Action::Send(text, images) => {
                let index = self.record(&text, &images);
                self.connect().await?;
                self.prompt(index, text, images).await
            }
            Action::Retry => match self.transcript.last_input.clone() {
                Some((text, images)) => {
                    let index = self.record(&text, &images);
                    self.connect().await?;
                    self.prompt(index, text, images).await
                }
                None => Ok(()),
            },
            Action::Interrupt => self.interrupt().await,
            Action::Answer(id, answer) => self.reply(id, answer).await,
            Action::Run(builtin) => self.run(builtin).await,
            Action::Delegated(item) => { self.transcript.delegated(item); Ok(()) }
            Action::Shell(command) => {
                self.connect().await?;
                let daemon = self.connection.as_ref().map(|connection| Arc::clone(&connection.lease.daemon)).ok_or_else(|| io::Error::other("OpenCode isn't connected"))?;
                let (path, failed) = (self.path("/shell"), self.shells.0.clone());
                // OpenCode answers only once the command exits.
                tokio::spawn(async move {
                    if let Err(error) = daemon.call_within(SHELL, Method::POST, &path, &[], Some(json!({ "command": command }))).await { let _ = failed.send(error); }
                });
                Ok(())
            }
            Action::Checkpoint(index, reply) => { let _ = reply.send(self.transcript.checkpoints.get(&index).cloned()); Ok(()) }
            Action::Close => Ok(()),
        }
    }

    /// Shows a prompt as the Chat's next user Item, giving the Item's index.
    fn record(&mut self, text: &str, images: &[Image]) -> usize {
        if std::mem::take(&mut self.interrupting) {
            self.transcript.close();
            self.transcript.push(Item::interrupted());
        }
        let index = self.transcript.user(text, images);
        self.transcript.last_input = Some((text.to_owned(), images.to_vec()));
        if self.transcript.status != Status::Working { self.transcript.status(Status::Working); }
        index
    }

    /// Enqueues the prompt of the user Item at `index`, steering a turn already running; OpenCode's acceptance doesn't mean
    /// the turn is done.
    async fn prompt(&mut self, index: usize, text: String, images: Vec<Image>) -> io::Result<()> {
        if let Some(connection) = &self.connection && let Err(error) = mcp::register(&connection.lease.daemon, &self.transcript.cwd, self.tools.errand.as_ref()).await {
            eprintln!("cannot give OpenCode Stampede's tools: {error}");
        }
        let id = message_id();
        let body = prompt_body(&id, &text, &images);
        self.inbox.insert(id.clone());
        let mut sent = self.call(Method::POST, "/prompt", Some(body.clone())).await;
        if sent.is_err() {
            sleep(Duration::from_millis(250)).await;
            sent = self.call(Method::POST, "/prompt", Some(body)).await;
        }
        match sent {
            Ok(enqueued) => {
                let id = match enqueued["data"]["id"].as_str().filter(|enqueued| *enqueued != id) {
                    Some(enqueued) => {
                        self.inbox.remove(&id);
                        self.inbox.insert(enqueued.to_owned());
                        enqueued.to_owned()
                    }
                    None => id,
                };
                self.transcript.checkpoints.insert(index, id);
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
        self.owed.clear();
        for child in self.transcript.running() { let _ = self.on(&child, Method::POST, "/interrupt", None).await; }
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

    /// Answers a permission prompt or form for the Session that asked.
    async fn reply(&mut self, id: String, answer: Answer) -> io::Result<()> {
        let Some(asked) = self.asked.remove(&id) else { return Ok(()) };
        let session = asked.session().to_owned();
        self.unwait(&session);
        let replied = match (asked, answer) {
            (Asked::Permission(_), answer) => {
                let mut body = json!({ "decision": if answer == Answer::Allow { "once" } else { "reject" } });
                if let Answer::Deny { instead: Some(message) } = answer { body["message"] = json!(message); }
                self.on(&session, Method::POST, &format!("/permission/{id}/reply"), Some(body)).await
            }
            (Asked::Form(_, form), Answer::Answers(answers)) => {
                let reply = json!({ "answer": requests::answer(&form, &answers) });
                self.on(&session, Method::POST, &format!("/form/{id}/reply"), Some(reply)).await
            }
            (Asked::Form(..), _) => self.on(&session, Method::DELETE, &format!("/form/{id}"), None).await,
        };
        // Asks again what OpenCode still awaits, as when it refused an answer, but not what's gone.
        if replied.is_err() { self.pending().await; }
        replied.map(drop)
    }

    fn permission(&mut self, request: &Value) {
        let Some(session) = request["sessionID"].as_str() else { return };
        if request["id"].as_str().is_none_or(|id| self.asked.contains_key(id)) { return; }
        if let Some(kind) = requests::permission(request, &self.transcript.cwd) { self.ask(kind, Asked::Permission(session.to_owned())); }
    }

    fn form(&mut self, form: &Value) {
        let Some(session) = form["sessionID"].as_str() else { return };
        if form["id"].as_str().is_none_or(|id| self.asked.contains_key(id)) { return; }
        if let Some(kind) = requests::form(form) { self.ask(kind, Asked::Form(session.to_owned(), form.clone())); }
    }

    fn ask(&mut self, kind: RequestKind, asked: Asked) {
        let session = asked.session().to_owned();
        let subagent = (self.session.as_deref() != Some(session.as_str())).then_some(session);
        if let Some(child) = &subagent && let Some(transcript) = self.transcript.find(child) {
            transcript.status(Status::Waiting);
            self.transcript.refresh();
        }
        self.asked.insert(kind.id().to_owned(), asked);
        let _ = self.transcript.events.send(Event::Request(Request { kind, subagent }));
    }

    fn resolved(&mut self, id: &str) {
        let Some(asked) = self.asked.remove(id) else { return };
        let _ = self.transcript.events.send(Event::Resolved(id.to_owned()));
        self.unwait(asked.session());
    }

    /// Resolves what a Session that ended asked, which OpenCode drops without a reply.
    fn forget(&mut self, session: &str) {
        let ended: Vec<String> = self.asked.iter().filter(|(_, asked)| asked.session() == session).map(|(id, _)| id.clone()).collect();
        for id in ended { self.resolved(&id); }
    }

    /// Shows a Subagent working again once nothing it asked awaits the user.
    fn unwait(&mut self, session: &str) {
        if self.asked.values().any(|other| other.session() == session) { return; }
        if let Some(transcript) = self.transcript.find(session) && transcript.status == Status::Waiting {
            transcript.status(Status::Working);
            self.transcript.refresh();
        }
    }

    /// Whether the Chat's Session, or any Subagent under it, is still running or waiting on the user.
    fn busy(&self) -> bool {
        self.working || !self.inbox.is_empty() || !self.asked.is_empty() || self.transcript.busy()
    }

    fn fail(&mut self, text: String) {
        self.transcript.error(text);
        if !self.busy() && self.transcript.status != Status::Done { self.end_turn(false); }
    }

    /// Stops tracking what the daemon was running, once it's gone.
    fn abandon(&mut self) {
        for child in self.transcript.running() {
            if let Some(transcript) = self.transcript.find(&child) {
                transcript.stop_commands();
                transcript.finish();
            }
        }
        self.transcript.refresh();
        for id in self.asked.keys().cloned().collect::<Vec<_>>() { self.resolved(&id); }
        self.owed.clear();
    }

    fn end_turn(&mut self, interrupted: bool) {
        let interrupted = std::mem::take(&mut self.interrupting) || interrupted;
        self.owed.clear();
        self.overdue = None;
        for (id, _) in self.asked.drain() { let _ = self.transcript.events.send(Event::Resolved(id)); }
        self.transcript.stop_commands();
        // Chats holds queued prompts only for a turn that's already noted as interrupted when it ends.
        if interrupted { self.transcript.interrupted(); }
        self.transcript.finish();
    }

    /// Ends the turn once OpenCode has stopped the Session and every Subagent under it, and holds none of its prompts.
    fn settle(&mut self, interrupted: bool) {
        if self.transcript.status == Status::Done || self.busy() { return; }
        if !self.owed.is_empty() {
            self.overdue.get_or_insert_with(|| Instant::now() + WAKE);
            return;
        }
        self.end_turn(interrupted);
    }

    /// Settles the turn if no Session a Subagent was due to wake has started running.
    async fn overdue(&mut self) {
        self.overdue = None;
        if self.owed.is_empty() { return; }
        let family = self.family();
        match self.active().await {
            Ok(active) if family.iter().any(|session| active.contains(session)) => self.overdue = Some(Instant::now() + WAKE),
            _ => {
                self.owed.clear();
                self.settle(false);
            }
        }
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
        match builtin {
            Builtin::Compact => return self.compact().await,
            Builtin::Rewind(request) => return self.rewind(request).await,
            _ => {}
        }
        let previous = self.transcript.settings.chosen.mode.clone().unwrap_or_else(|| "default".to_owned());
        self.choose(&builtin)?;
        self.transcript.report_settings();
        if self.connection.is_none() { return Ok(()); }
        match builtin {
            Builtin::Mode(mode) => if let Err(error) = self.apply_mode(&mode).await {
                let _ = self.apply_mode(&previous).await;
                self.transcript.settings.chosen.mode = Some(previous);
                self.transcript.report_settings();
                return Err(error);
            },
            _ => if let Some(model) = self.catalog.reference(&self.transcript.settings.chosen) {
                self.call(Method::POST, "/model", Some(json!({ "model": model }))).await?;
            },
        }
        Ok(())
    }

    /// Gives the Session a mode's permission rules and then its primary agent, since the Session's rules override the agent's.
    async fn apply_mode(&self, mode: &str) -> io::Result<()> {
        self.call(Method::PATCH, "", Some(json!({ "permissions": permissions(mode, &self.data_dir, &self.env, &self.tools) }))).await?;
        self.call(Method::POST, "/agent", Some(json!({ "agent": primary(mode) }))).await.map(drop)
    }

    /// Asks OpenCode to compact the Session, which it runs as a turn of its own.
    async fn compact(&mut self) -> io::Result<()> {
        self.connect().await?;
        if self.transcript.status != Status::Working { self.transcript.status(Status::Working); }
        let enqueued = self.call(Method::POST, "/compact", Some(json!({}))).await?;
        if let Some(id) = enqueued["data"]["id"].as_str() { self.inbox.insert(id.to_owned()); }
        Ok(())
    }

    /// Removes the user message at `index` and everything after it, restoring the file edits OpenCode checkpointed since.
    async fn rewind(&mut self, mut request: super::Rewind) -> io::Result<()> {
        let index = request.index;
        let message = self.transcript.checkpoints.get(&index).cloned()
            .ok_or_else(|| io::Error::other("This message has no rewind checkpoint. Choose another user message."))?;
        self.connect().await?;
        self.transcript.status(Status::Working);
        if !request.restore_files().await { self.transcript.status(Status::Done); return Ok(()); }
        let reverted = async {
            self.call(Method::POST, "/revert/stage", Some(json!({ "messageID": message, "files": false }))).await?;
            self.call(Method::POST, "/revert/commit", None).await
        }.await;
        if reverted.is_ok() {
            self.transcript.truncate(index);
            let _ = self.transcript.events.send(Event::QuestionsTruncated(index));
            self.transcript.push(request.completed());
        }
        self.transcript.status(Status::Done);
        reverted.map(drop)
    }

    /// How much of its context window the Session fills right after compacting, by the messages that remain.
    async fn compacted(&self) -> Option<u64> {
        let context = self.call(Method::GET, "/context", None).await.ok()?;
        transcript::filled(context["data"].as_array()?)
    }

    async fn handle(&mut self, event: &Value) {
        let data = &event["data"];
        let Some(session) = data["sessionID"].as_str().or(data["form"]["sessionID"].as_str()).map(str::to_owned) else { return };
        // Live events and those replayed from the log share their numbers, so neither applies twice.
        if let Some(seq) = event["durable"]["seq"].as_u64() {
            if self.seen.get(&session).copied().flatten().is_some_and(|seen| seq <= seen) { return; }
            self.seen.insert(session.clone(), Some(seq));
        }
        match event["type"].as_str().unwrap_or_default() {
            "permission.asked" => self.permission(data),
            "permission.replied" => if let Some(id) = data["requestID"].as_str() { self.resolved(id) },
            "form.created" => self.form(&data["form"]),
            "form.replied" | "form.cancelled" => if let Some(id) = data["id"].as_str() { self.resolved(id) },
            _ if self.session.as_deref() == Some(session.as_str()) => self.main(event).await,
            _ => self.child(&session, event).await,
        }
    }

    /// Applies an event of the Chat's own Session.
    async fn main(&mut self, event: &Value) {
        let data = &event["data"];
        let session = self.session.clone().unwrap_or_default();
        match event["type"].as_str().unwrap_or_default() {
            "session.moved" if data["sessionID"] == session => {
                let location = &data["location"];
                let directory = location["directory"].as_str().filter(|_| location["workspaceID"].is_null()).map(PathBuf::from);
                if let Some(cwd) = super::moved(&self.transcript.events, &session, directory).await {
                    self.transcript.cwd = cwd;
                    self.register();
                }
            }
            "session.execution.started" => {
                self.working = true;
                self.owed.remove(&session);
                if self.transcript.status == Status::Done { self.transcript.status(Status::Working); }
            }
            "session.execution.succeeded" | "session.idle" => {
                self.working = false;
                self.forget(&session);
                self.settle(false);
            }
            "session.execution.failed" => {
                self.working = false;
                self.forget(&session);
                // A failed step or compaction has shown the error that ends its execution.
                if let Some(message) = data["error"]["message"].as_str()
                    && !matches!(self.transcript.items.last(), Some(Item::Notice { notice: Notice::Error, text }) if text == message)
                {
                    self.transcript.error(message.to_owned());
                }
                self.settle(false);
            }
            // OpenCode supersedes an execution to start the next at once.
            "session.execution.interrupted" if data["reason"] != "superseded" => {
                self.working = false;
                self.inbox.clear();
                self.forget(&session);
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
            "session.usage.updated" => {
                self.totals = totals(&data["tokens"]);
                self.meters();
            }
            "session.step.ended" => {
                self.filled = Some(transcript::used(&data["tokens"]));
                self.meters();
            }
            "session.compaction.started" => {
                self.compacting = true;
                let _ = self.transcript.events.send(Event::Activity(Some("Compacting conversation…".to_owned())));
            }
            "session.compaction.ended" => {
                if std::mem::take(&mut self.compacting) { self.transcript.push(Item::compacted()); }
                let _ = self.transcript.events.send(Event::Activity(None));
                // What remains of the conversation is its summary, until the next step reports the context it sends.
                self.filled = match data["tokens"]["output"].as_u64().filter(|tokens| *tokens > 0) {
                    Some(summary) => Some(summary),
                    None => self.compacted().await.or(self.filled),
                };
                self.meters();
            }
            "session.compaction.failed" => {
                self.compacting = false;
                let _ = self.transcript.events.send(Event::Activity(None));
                if let Some(message) = data["error"]["message"].as_str() { self.transcript.error(message.to_owned()); }
            }
            _ => self.transcript.event(event),
        }
    }

    /// Applies an event of a Subagent Session under the Chat's.
    async fn child(&mut self, session: &str, event: &Value) {
        let data = &event["data"];
        let kind = event["type"].as_str().unwrap_or_default();
        if kind == "session.created" { return self.created(data).await; }
        if kind == "session.execution.started" { self.owed.remove(session); }
        if matches!(kind, "session.execution.succeeded" | "session.idle" | "session.execution.failed") || kind == "session.execution.interrupted" && data["reason"] != "superseded" {
            self.forget(session);
        }
        let Some(parent) = self.parents.get(session).cloned() else { return };
        let parent_running = if self.session.as_deref() == Some(parent.as_str()) { self.working } else { self.transcript.find(&parent).is_some_and(|parent| parent.status != Status::Done) };
        let Some(transcript) = self.transcript.find(session) else { return };
        let outcome = match kind {
            "session.execution.started" => {
                if transcript.status == Status::Done { transcript.status(Status::Working); }
                None
            }
            "session.execution.succeeded" | "session.idle" => Some(Outcome::Completed),
            "session.execution.failed" => {
                if let Some(message) = data["error"]["message"].as_str() { transcript.error(message.to_owned()); }
                Some(Outcome::Failed)
            }
            "session.execution.interrupted" if data["reason"] != "superseded" => {
                transcript.stop_commands();
                Some(Outcome::Stopped)
            }
            "session.usage.updated" => {
                let _ = transcript.events.send(Event::Meters(None, totals(&data["tokens"])));
                None
            }
            _ => {
                transcript.event(event);
                None
            }
        };
        if let Some(outcome) = outcome && transcript.status != Status::Done {
            transcript.finish();
            self.transcript.refresh();
            if let Some(holder) = self.holder(&parent) { holder.ended(session, event["created"].as_u64(), Some(outcome)); }
            // OpenCode wakes the Session that started a Subagent with its result.
            if !parent_running && self.transcript.status != Status::Done { self.owed.insert(parent); }
        }
        self.transcript.refresh();
        self.settle(false);
    }

    /// Tracks a Session OpenCode started under one the Chat tracks, if it's a Subagent rather than a fork.
    async fn created(&mut self, data: &Value) {
        let (Some(child), Some(parent)) = (data["sessionID"].as_str(), data["parentID"].as_str()) else { return };
        if self.session.as_deref() != Some(parent) && !self.parents.contains_key(parent) { return; }
        let info = self.on(child, Method::GET, "", None).await.map_or_else(|_| data.clone(), |mut info| info["data"].take());
        if !info["fork"].is_null() {
            if let Some(connection) = &self.connection { connection.lease.daemon.forget(child); }
            return;
        }
        if self.adopt(child, parent, &info) {
            self.seen.entry(child.to_owned()).or_insert(None);
            if let Some(transcript) = self.transcript.find(child) { transcript.status(Status::Working); }
        }
        self.transcript.refresh();
    }
}
