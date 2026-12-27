use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use copilot_sdk::{
    Attachment, AutoTier, CapiSessionOptions, Client, ClientMode, CreateSessionOptions, MessageOptions, PermissionRequestData, PermissionRequestKind, RequestId,
    ResumeSessionOptions, SessionEvent, SessionId, SessionListFilter, SessionToolOptions, SetModelOptions, SystemMessageConfig, ToolSet,
    handler::{PermissionHandler, PermissionResult, UserInputHandler, UserInputResponse},
    session::Session as CopilotSession,
    rpc::{AutoTierMetadata, CurrentModel, EventsCursorStatus, EventsReadDirection, ModelListRequest, SessionModelList, SessionsDeleteRequest, SessionsForkRequest, SessionsReadPersistedEventsRequest},
    session_events::{AiCreditsStatus, ProviderMonthlyUsageScope, ProviderMonthlyUsageState, ProviderQuotaState, ProviderQuotaUnit, SessionQuotaObservationData, UsageGetMetricsResult},
};
use serde_json::{Value, json};
use tokio::{
    process::Command,
    sync::{mpsc::{self, UnboundedReceiver, UnboundedSender}, oneshot},
    time::timeout,
};
use uuid::Uuid;

use crate::processes::AgentChild as Child;

use super::{
    AgentCommand, Answer, Builtin, CLOSING, Capabilities, Chat, Choice, ChoiceDescription, CommandStatus,
    Cache, Context, Driver, Event, Image, Item, Lapse, Notice, Outcome, Phase, Question, Request, RequestKind, NativeSession,
    Setting, Settings, Status, Subagent, Tokens, ToolCall, ToolKind, SideOutcome, side_run, html, relative, unified, agent_words, HOUR,
};
use crate::{config::{Agent, AgentSettings}, usage::{Consumption, Reading, Unit, Window}};

const RPC_TIMEOUT: Duration = Duration::from_secs(15);

pub struct Copilot {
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
    Shell(String),
    Checkpoint(usize, oneshot::Sender<Option<String>>),
}

enum EarlyAction {
    Send(String, Vec<Image>, usize),
    Action(Action),
}

impl EarlyAction {
    fn turn(&self) -> bool {
        matches!(self, Self::Send(..))
    }

    fn connects(&self) -> bool {
        matches!(self, Self::Send(..) | Self::Action(Action::Shell(_)))
    }
}

struct Metadata {
    models: io::Result<SessionModelList>,
    current: Option<CurrentModel>,
    quota: Option<Vec<Reading>>,
    cost: Option<Reading>,
}

impl Driver for Copilot {
    fn send(&self, text: &str, images: &[Image]) { let _ = self.requests.send(Action::Send(text.to_owned(), images.to_vec())); }
    fn retry(&self) { let _ = self.requests.send(Action::Retry); }
    fn interrupt(&self) { let _ = self.requests.send(Action::Interrupt); }
    fn answer(&self, id: &str, answer: Answer) { let _ = self.requests.send(Action::Answer(id.to_owned(), answer)); }
    fn run(&self, builtin: Builtin) { let _ = self.requests.send(Action::Run(builtin)); }
    fn delegated(&self, item: Item) { let _ = self.requests.send(Action::Delegated(item)); }
    fn close(&self) { let _ = self.requests.send(Action::Close); }
    fn shell(&self, command: &str, _setting: Option<Vec<String>>) { let _ = self.requests.send(Action::Shell(command.to_owned())); }
    fn checkpoint(&self, index: usize, reply: oneshot::Sender<Option<String>>) { let _ = self.requests.send(Action::Checkpoint(index, reply)); }
}

struct Connection {
    client: Client,
    child: Child,
}

impl Connection {
    async fn open(cwd: &Path, env: &BTreeMap<String, String>) -> io::Result<Self> {
        let executable = env.get("COPILOT_CLI_PATH").cloned().or_else(|| std::env::var("COPILOT_CLI_PATH").ok()).unwrap_or_else(|| "copilot".to_owned());
        let mut command = Command::new(crate::programs::resolve(&executable, env.get("PATH").map(String::as_str)));
        command.args(["--server", "--stdio"])
            .current_dir(cwd).envs(env)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = crate::processes::spawn_agent_async(&mut command)
            .map_err(|error| io::Error::new(error.kind(), format!("Cannot start GitHub Copilot CLI: {error}. Install Copilot CLI and run `copilot login`.")))?;
        let result = async {
            let client = Client::from_streams(ClientMode::CodingAgent, child.stdout.take().unwrap(), child.stdin.take().unwrap(), cwd.to_owned()).map_err(io::Error::other)?;
            rpc(client.verify_protocol_version()).await?;
            if !rpc(client.get_auth_status()).await?.is_authenticated {
                return Err(io::Error::other("GitHub Copilot is not signed in. Run `copilot login` on the Stampede host, then try again."));
            }
            Ok(client)
        }.await;
        match result {
            Ok(client) => Ok(Self { client, child }),
            Err(error) => { let _ = child.kill().await; Err(error) }
        }
    }

    async fn close(&mut self) {
        let _ = timeout(Duration::from_secs(5), self.client.stop()).await;
        let _ = self.child.kill().await;
    }
}

pub(crate) async fn auth_status(env: &BTreeMap<String, String>) -> io::Result<copilot_sdk::GetAuthStatusResponse> {
    let cwd = crate::home();
    let executable = env.get("COPILOT_CLI_PATH").cloned().or_else(|| std::env::var("COPILOT_CLI_PATH").ok()).unwrap_or_else(|| "copilot".to_owned());
    let mut command = Command::new(crate::programs::resolve(&executable, env.get("PATH").map(String::as_str)));
    command.args(["--server", "--stdio"])
        .current_dir(&cwd).envs(env)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = crate::processes::spawn_agent_async(&mut command)?;
    let result = async {
        let client = Client::from_streams(ClientMode::CodingAgent, child.stdout.take().unwrap(), child.stdin.take().unwrap(), cwd).map_err(io::Error::other)?;
        rpc(client.verify_protocol_version()).await?;
        let status = rpc(client.get_auth_status()).await?;
        let _ = timeout(Duration::from_secs(2), client.stop()).await;
        Ok(status)
    }.await;
    let _ = child.kill().await;
    result
}

pub(crate) async fn logout(env: &BTreeMap<String, String>) -> io::Result<()> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let cwd = crate::home();
    let executable = env.get("COPILOT_CLI_PATH").cloned().or_else(|| std::env::var("COPILOT_CLI_PATH").ok()).unwrap_or_else(|| "copilot".to_owned());
    let mut command = Command::new(crate::programs::resolve(&executable, env.get("PATH").map(String::as_str)));
    command.args(["--acp", "--stdio"])
        .current_dir(&cwd).envs(env)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = crate::processes::spawn_agent_async(&mut command)?;
    let result = async {
        let mut stdin = child.stdin.take().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        async fn send_line(stdin: &mut tokio::process::ChildStdin, payload: Value) -> io::Result<()> {
            let mut line = serde_json::to_vec(&payload)?;
            line.push(b'\n');
            stdin.write_all(&line).await?;
            stdin.flush().await
        }
        send_line(&mut stdin, json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": { "protocolVersion": 1, "clientCapabilities": {}, "clientInfo": { "name": "Stampede", "version": env!("CARGO_PKG_VERSION") } }
        })).await?;
        let _ = timeout(Duration::from_secs(8), lines.next_line()).await.map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "GitHub Copilot took too long to initialize."))??;
        send_line(&mut stdin, json!({ "jsonrpc": "2.0", "id": 2, "method": "logout", "params": {} })).await?;
        while let Some(line) = timeout(Duration::from_secs(8), lines.next_line()).await.map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "GitHub Copilot took too long to sign out."))?? {
            let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
            if message["id"] == 2 {
                if let Some(error) = message.get("error") {
                    return Err(io::Error::other(error["message"].as_str().unwrap_or("GitHub Copilot sign-out failed.").to_owned()));
                }
                return Ok(());
            }
        }
        Err(io::Error::other("GitHub Copilot exited before sign-out completed."))
    }.await;
    let _ = child.kill().await;
    result
}

async fn rpc<T>(future: impl std::future::Future<Output = Result<T, copilot_sdk::Error>>) -> io::Result<T> {
    timeout(RPC_TIMEOUT, future).await.map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "GitHub Copilot took too long to respond"))?.map_err(io::Error::other)
}

pub async fn options(cwd: &Path, env: &BTreeMap<String, String>, settings: &AgentSettings) -> io::Result<(Vec<Value>, AgentSettings)> {
    let mut connection = Connection::open(cwd, env).await?;
    let result = async {
        let mut config = CreateSessionOptions::default().with_permissions(|group| group.deny_all_permissions()).with_working_directory(cwd);
        match fusion_preference(&connection.client, settings).await {
            Ok(Some(tier)) => {
                config = config.with_model("auto").with_github(|group| group.with_capi(CapiSessionOptions::new().with_auto_tier(AutoTier::Custom(tier))));
            }
            Ok(None) => {
                if let Some(model) = &settings.model { config = config.with_model(model); }
                if let Some(effort) = &settings.effort { config = config.with_inference(|group| group.with_reasoning_effort(effort)); }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {},
            Err(error) => return Err(error),
        }
        let session = rpc(connection.client.create_session(config)).await?;
        let result = async {
            let catalog = models(&session).await?;
            let current = rpc(session.rpc().model().get_current()).await?;
            let (model, effort, _) = selection(&current, catalog.auto.as_ref());
            let chosen = AgentSettings {
                model: model.or_else(|| settings.model.clone()),
                effort: effort.or_else(|| settings.effort.clone()),
                mode: settings.mode.clone(),
                ..AgentSettings::default()
            };
            Ok((model_choices(catalog), chosen))
        }.await;
        let _ = rpc(session.disconnect()).await;
        let _ = rpc(connection.client.delete_session(session.id())).await;
        result
    }.await;
    connection.close().await;
    result
}

async fn models(session: &CopilotSession) -> io::Result<SessionModelList> {
    rpc(session.rpc().model().list_with_params(ModelListRequest { skip_cache: Some(true) })).await
}

pub(crate) const FUSION: &str = "fusion";

fn fusion_tiers(auto: Option<&AutoTierMetadata>) -> impl Iterator<Item = (&str, &str)> {
    auto.into_iter().flat_map(|auto| &auto.tiers).filter_map(|tier| {
        (tier.status.enabled && tier.status.picker_visible != Some(false)).then_some((tier.fusion_tier.as_deref()?, tier.id.as_str()))
    })
}

fn fusion_id(auto: Option<&AutoTierMetadata>, effort: Option<&str>) -> io::Result<String> {
    let mut tiers = fusion_tiers(auto);
    let id = match effort {
        Some(effort) => tiers.find(|(name, _)| *name == effort),
        None => fusion_tiers(auto).find(|(_, id)| auto.is_some_and(|auto| auto.default_tier == *id))
            .or_else(|| fusion_tiers(auto).find(|(name, _)| *name == "standard"))
            .or_else(|| tiers.next()),
    };
    id.map(|(_, id)| id.to_owned()).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Requested Copilot Fusion tier is unavailable"))
}

async fn fusion_preference(client: &Client, settings: &AgentSettings) -> io::Result<Option<String>> {
    if settings.model.as_deref() != Some(FUSION) { return Ok(None); }
    let catalog = rpc(client.rpc().models().list()).await?;
    fusion_id(catalog.auto.as_ref(), settings.effort.as_deref()).map(Some)
}

pub(crate) async fn fusion_cli_tier(cwd: &Path, env: &BTreeMap<String, String>, settings: &AgentSettings) -> io::Result<String> {
    let mut connection = Connection::open(cwd, env).await?;
    let result = fusion_preference(&connection.client, settings).await;
    connection.close().await;
    result?.ok_or_else(|| io::Error::other("Choose Copilot Fusion first"))
}

fn model_choices(mut catalog: SessionModelList) -> Vec<Value> {
    let mut efforts = Vec::new();
    for (name, _) in fusion_tiers(catalog.auto.as_ref()) {
        if !efforts.contains(&name) { efforts.push(name); }
    }
    if !efforts.is_empty() {
        catalog.list.push(json!({ "id": FUSION, "name": "Copilot Fusion", "supportedReasoningEfforts": efforts }));
    }
    catalog.list
}

fn selection(current: &CurrentModel, auto: Option<&AutoTierMetadata>) -> (Option<String>, Option<String>, bool) {
    if current.model_id.as_deref() == Some("auto") {
        let pending = current.pending_auto_tier.as_ref().or(current.activating_auto_tier.as_ref());
        let tier = pending.or(current.auto_tier.as_ref())
            .and_then(|id| auto?.tiers.iter().find(|tier| tier.id == id.as_str()))
            .and_then(|tier| tier.fusion_tier.clone());
        if let Some(tier) = tier.or_else(|| if pending.is_none() { current.fusion_tier.clone() } else { None }) {
            return (Some(FUSION.to_owned()), Some(tier), pending.is_some());
        }
    }
    (current.model_id.clone(), current.reasoning_effort.clone(), false)
}

pub fn model_choice(model: &Value) -> Option<Choice> {
    let value = model["id"].as_str()?;
    let label = model["name"].as_str().unwrap_or(value);
    Some(Choice { value: value.to_owned(), label: label.to_owned(), detail: None })
}

pub fn efforts(model: &Value) -> Vec<&str> {
    model["capabilities"]["supports"]["reasoning_effort"].as_array()
        .or_else(|| model["supportedReasoningEfforts"].as_array())
        .into_iter().flatten().filter_map(Value::as_str).collect()
}

pub async fn usage(env: &BTreeMap<String, String>) -> io::Result<Vec<Reading>> {
    let mut connection = Connection::open(&crate::home(), env).await?;
    let result = async {
        let session = rpc(connection.client.create_session(CreateSessionOptions::default().with_permissions(|group| group.deny_all_permissions()).with_working_directory(crate::home()))).await?;
        // Dates the reading by its request, since a turn may observe newer consumption while Copilot answers.
        let asked = super::now();
        let result = rpc(session.rpc().quota().refresh()).await.map(|quota| readings(quota.provider_quotas.as_deref().unwrap_or_default(), asked));
        let _ = rpc(session.disconnect()).await;
        let _ = rpc(connection.client.delete_session(session.id())).await;
        let mut readings = result?;
        match recorded_costs(&connection.client).await {
            Ok(costs) => readings.extend(costs),
            Err(error) => eprintln!("cannot read Copilot recorded usage: {error}"),
        }
        Ok(readings)
    }.await;
    connection.close().await;
    result
}

fn readings(providers: &[ProviderQuotaState], read_at: u64) -> Vec<Reading> {
    let mut reading = Reading::new(Agent::Copilot, Window::Monthly, 0.0, None);
    (reading.used, reading.read_at) = (None, read_at);
    if let Some(monthly) = providers.iter().filter(|quota| quota.provider.id == "copilot").find_map(|quota| quota.monthly_usage.as_ref())
        && monthly.scope == ProviderMonthlyUsageScope::User {
        reading.starts_at = monthly.cycle_start.as_deref().and_then(super::epoch_ms);
        reading.resets_at = monthly.reset_on.as_deref().and_then(super::epoch_ms);
        reading.read_at = monthly.queried_at.as_deref().and_then(super::epoch_ms).unwrap_or(read_at);
        if monthly.state == ProviderMonthlyUsageState::Available
            && let Some(amount) = monthly.consumed_quantity.filter(|amount| amount.is_finite() && *amount >= 0.0)
            && let Some(unit) = match monthly.unit {
                ProviderQuotaUnit::AiCredits => Some(Unit::Credits),
                ProviderQuotaUnit::Requests => Some(Unit::Requests),
                ProviderQuotaUnit::Tokens => Some(Unit::Tokens),
                _ => None,
            } {
            reading.consumption = Some(Consumption { amount, unit });
        }
    }
    vec![reading]
}

async fn report_cost(session: &CopilotSession, chat_id: &str, events: &UnboundedSender<Event>) {
    let Ok(metrics) = rpc(session.rpc().usage().get_metrics()).await else { return };
    let reading = session_cost(session.id(), Some(chat_id), &metrics);
    let _ = events.send(Event::Usage(vec![reading]));
}

fn session_cost(session_id: &SessionId, chat_id: Option<&str>, metrics: &UsageGetMetricsResult) -> Reading {
    let mut reading = Reading::new(Agent::Copilot, Window::Session, 0.0, None);
    reading.used = None;
    reading.chat_id = chat_id.map(str::to_owned);
    reading.session_id = Some(session_id.to_string());
    reading.partial = metrics.ai_credits_status != Some(AiCreditsStatus::Complete);
    if !matches!(metrics.ai_credits_status, Some(AiCreditsStatus::Unavailable | AiCreditsStatus::Unknown))
        && let Some(amount) = metrics.total_nano_aiu.filter(|amount| amount.is_finite() && *amount >= 0.0)
        && (amount > 0.0 || metrics.ai_credits_status.is_some()) {
        reading.consumption = Some(Consumption { amount: amount / 1e9, unit: Unit::Credits });
    }
    if reading.consumption.is_none() && metrics.total_user_requests >= 0 {
        reading.consumption = Some(Consumption { amount: metrics.total_user_requests as f64, unit: Unit::Requests });
        reading.partial = false;
    }
    reading
}

async fn recorded_costs(client: &Client) -> io::Result<Vec<Reading>> {
    let mut readings = Vec::new();
    for session in rpc(client.list_sessions(None)).await?.into_iter().filter(|session| !session.is_remote) {
        let mut cursor = None;
        loop {
            let page = match rpc(client.rpc().sessions().read_persisted_events(SessionsReadPersistedEventsRequest {
                session_id: session.session_id.clone(), direction: Some(EventsReadDirection::Backward), max: Some(100), cursor,
            })).await {
                Ok(page) => page,
                Err(error) => { eprintln!("cannot read Copilot session usage: {error}"); break; }
            };
            let snapshot = page.events.iter().rev()
                .filter(|event| matches!(event.event_type.as_str(), "session.usage_checkpoint" | "session.shutdown"))
                .find_map(|event| serde_json::from_value::<UsageGetMetricsResult>(event.data["accountingSnapshot"].clone()).ok());
            if let Some(metrics) = snapshot {
                readings.push(session_cost(&session.session_id, None, &metrics));
                break;
            }
            if !page.has_more { break; }
            cursor = Some(page.cursor);
        }
    }
    Ok(readings)
}

pub(super) struct Catalogue(Connection);

impl Catalogue {
    pub(super) async fn open(cwd: &Path, env: &BTreeMap<String, String>) -> io::Result<Self> {
        Ok(Self(Connection::open(cwd, env).await?))
    }

    pub(super) async fn list(&self, directories: &HashSet<String>) -> io::Result<Vec<NativeSession>> {
        let mut sessions = Vec::new();
        let mut missing = HashSet::new();
        let fallback = match rpc(self.0.client.rpc().sessions().list()).await {
            Ok(listed) => {
                for session in listed.sessions {
                    if session["isRemote"] == true { continue; }
                    let Some(title) = session["summary"].as_str().filter(|title| !title.is_empty()) else { continue };
                    let id = session["sessionId"].as_str().ok_or_else(|| io::Error::other("Session without id"))?;
                    let updated = session["modifiedTime"].as_str().and_then(super::epoch_ms).ok_or_else(|| io::Error::other("Session without modified time"))?;
                    if let Some(cwd) = session["context"]["cwd"].as_str().filter(|cwd| !cwd.is_empty()) {
                        sessions.push(NativeSession::new(cwd, id, title, updated));
                    } else {
                        missing.insert(id.to_owned());
                    }
                }
                false
            }
            Err(error) if error.get_ref().and_then(|error| error.downcast_ref::<copilot_sdk::Error>())
                .is_some_and(|error| matches!(error.kind(), copilot_sdk::ErrorKind::Rpc { code: -32601 })) => true,
            Err(error) => return Err(error),
        };
        if fallback || !missing.is_empty() {
            for directory in directories {
                let filter = SessionListFilter { working_directory: Some(directory.clone()), ..Default::default() };
                for session in rpc(self.0.client.list_sessions(Some(filter))).await? {
                    if session.is_remote || !fallback && !missing.remove(session.session_id.as_str()) { continue; }
                    let Some(title) = session.summary.as_deref().filter(|title| !title.is_empty()) else { continue };
                    let updated = super::epoch_ms(&session.modified_time).ok_or_else(|| io::Error::other("Session without modified time"))?;
                    sessions.push(NativeSession::new(directory, session.session_id.as_str(), title, updated));
                }
            }
        }
        Ok(sessions)
    }

    pub(super) async fn snapshot(&self, session: &str, cwd: &Path, data: &Path) -> io::Result<Vec<Item>> {
        let (events, received) = mpsc::unbounded_channel();
        drop(received);
        let mut transcript = Transcript::new(cwd, events, Settings::default());
        transcript.data_dir = Some(data.to_owned());
        let mut cursor = None;
        loop {
            let page = rpc(self.0.client.rpc().sessions().read_persisted_events(SessionsReadPersistedEventsRequest {
                session_id: SessionId::new(session), direction: Some(EventsReadDirection::Forward), max: None, cursor,
            })).await?;
            if !matches!(page.cursor_status, EventsCursorStatus::Ok) { return Err(io::Error::other("Copilot Session history changed")); }
            for event in page.events { transcript.read(&event, true); }
            if !page.has_more { break; }
            cursor = Some(page.cursor);
        }
        transcript.stop_commands();
        transcript.finish();
        for item in &mut transcript.items {
            super::transform_item(data, cwd, item);
            item.trim_snapshot();
        }
        Ok(transcript.items)
    }

    pub(super) async fn close(mut self) { self.0.close().await; }
}

struct Interaction {
    request: RequestKind,
    managed: bool,
    response: oneshot::Sender<Answer>,
}

struct Handlers(UnboundedSender<Interaction>);

impl Handlers {
    async fn ask(&self, request: RequestKind, managed: bool) -> Answer {
        let (response, receiver) = oneshot::channel();
        let _ = self.0.send(Interaction { request, managed, response });
        receiver.await.unwrap_or(Answer::Deny { instead: None })
    }
}

#[async_trait]
impl PermissionHandler for Handlers {
    async fn handle(&self, _session: SessionId, id: RequestId, data: PermissionRequestData) -> PermissionResult {
        let id = id.to_string();
        let value = data.extra.get("permissionRequest").unwrap_or(&data.extra);
        let request = match data.kind {
            Some(PermissionRequestKind::Shell) => {
                let command = value["fullCommandText"].as_str().unwrap_or("Shell command");
                RequestKind::Command {
                    id, command: command.to_owned(), words: agent_words(command), suggestion: Vec::new(), session_prefixes: false, allow_rules: Some(false), powershell: cfg!(windows),
                }
            }
            Some(PermissionRequestKind::Write) => RequestKind::edit(
                id, value["fileName"].as_str().unwrap_or_default().to_owned(), value["diff"].as_str().unwrap_or_default().to_owned(),
            ),
            _ => RequestKind::Other {
                id, title: "Copilot requests permission".to_owned(),
                detail: value["intention"].as_str().map(str::to_owned).unwrap_or_else(|| value.to_string()),
            },
        };
        match self.ask(request, data.managed_settings_enabled || data.managed_approval_required == Some(true)).await {
            Answer::Allow => PermissionResult::approve_once(),
            Answer::Deny { instead } => PermissionResult::reject(instead),
            _ => PermissionResult::reject(None),
        }
    }
}

#[async_trait]
impl UserInputHandler for Handlers {
    async fn handle(&self, _session: SessionId, _request: Option<RequestId>, question: String, choices: Option<Vec<String>>, _freeform: Option<bool>) -> Option<UserInputResponse> {
        let choices = choices.unwrap_or_default();
        let request = RequestKind::Question { id: Uuid::new_v4().to_string(), questions: vec![Question {
            id: String::new(), header: String::new(), question,
            options: choices.iter().map(|label| ChoiceDescription { id: String::new(), label: label.clone(), description: String::new(), recommended: false, image: None, preview: None }).collect(),
            multi_select: false, answer_type: None, image: None,
        }] };
        let answer = match self.ask(request, false).await {
            Answer::Answers(answers) => answers.into_iter().flatten().collect::<Vec<_>>().join(", "),
            Answer::Deny { instead: Some(text) } => text,
            _ => return None,
        };
        Some(UserInputResponse { was_freeform: !choices.contains(&answer), answer })
    }
}

async fn open_session(client: &Client, data_dir: &Path, chat: &Chat, readable: Vec<PathBuf>, handlers: Arc<Handlers>) -> io::Result<CopilotSession> {
    let mut server = html::config(data_dir, &chat.id);
    server["type"] = json!("stdio");
    server["timeout"] = json!(86400000);
    let servers = serde_json::from_value(json!({ html::SERVER: server }))?;
    let stampede = SystemMessageConfig::new().with_content(html::instructions(data_dir, Some(chat)));
    let allowed = match &chat.errand {
        None => None,
        Some(errand) if errand.alone => Some(Vec::new()),
        Some(_) => Some(ToolSet::new().add_mcp(&format!("{}-{}", html::SERVER, super::errand::TOOL)).map_err(io::Error::other)?.to_vec()),
    };
    let tools = |group: SessionToolOptions| match &allowed {
        Some(allowed) => group.with_available_tools(allowed),
        None => group.with_excluded_tools(["ask_user"]),
    };
    let fusion = fusion_preference(client, &chat.settings.chosen).await?;
    if let Some(id) = &chat.agent_session {
        let mut config = ResumeSessionOptions::new(SessionId::new(id))
            .with_working_directory(&chat.cwd).with_filesystem(|group| group.with_additional_directories(readable)).with_events(|group| group.with_streaming(true)).with_mcp(|group| group.with_servers(servers))
            .with_system_message(stampede).with_tools(tools)
            .with_permissions(|group| group.with_on_request(handlers.clone())).with_interaction(|group| group.with_on_user_input_request(handlers));
        if let Some(tier) = fusion {
            config = config.with_model("auto").with_github(|group| group.with_capi(CapiSessionOptions::new().with_auto_tier(AutoTier::Custom(tier))));
        } else {
            if let Some(model) = &chat.settings.chosen.model { config = config.with_model(model); }
            if let Some(effort) = &chat.settings.chosen.effort { config = config.with_inference(|group| group.with_reasoning_effort(effort)); }
        }
        rpc(client.resume_session(config)).await
    } else {
        let mut config = CreateSessionOptions::default()
            .with_working_directory(&chat.cwd).with_filesystem(|group| group.with_additional_directories(readable)).with_events(|group| group.with_streaming(true)).with_mcp(|group| group.with_servers(servers))
            .with_system_message(stampede).with_tools(tools)
            .with_permissions(|group| group.with_on_request(handlers.clone())).with_interaction(|group| group.with_on_user_input_request(handlers));
        if let Some(tier) = fusion {
            config = config.with_model("auto").with_github(|group| group.with_capi(CapiSessionOptions::new().with_auto_tier(AutoTier::Custom(tier))));
        } else {
            if let Some(model) = &chat.settings.chosen.model { config = config.with_model(model); }
            if let Some(effort) = &chat.settings.chosen.effort { config = config.with_inference(|group| group.with_reasoning_effort(effort)); }
        }
        rpc(client.create_session(config)).await
    }
}

/// Copies `session`'s history, or only what precedes `event`, into a new session.
pub async fn fork(cwd: &Path, env: &BTreeMap<String, String>, session: &str, event: Option<&str>) -> io::Result<String> {
    let mut connection = Connection::open(cwd, env).await?;
    let request = SessionsForkRequest { session_id: SessionId::new(session), to_event_id: event.map(str::to_owned), name: None };
    let forked = rpc(connection.client.rpc().sessions().fork(request)).await;
    connection.close().await;
    Ok(forked?.session_id.to_string())
}

pub(super) async fn delete(cwd: &Path, env: &BTreeMap<String, String>, id: &str) -> io::Result<()> {
    let mut connection = Connection::open(cwd, env).await?;
    let request = SessionsDeleteRequest { session_id: SessionId::new(id), session_path: None };
    let result = rpc(connection.client.call("sessions.delete", Some(serde_json::to_value(request)?))).await;
    connection.close().await;
    match result {
        Err(error) if error.get_ref().and_then(|error| error.downcast_ref::<copilot_sdk::Error>())
            .is_some_and(|error| matches!(error.kind(), copilot_sdk::ErrorKind::Session(copilot_sdk::SessionErrorKind::NotFound(_)))) => Ok(()),
        result => result.map(drop),
    }
}

pub(super) async fn side_question(data_dir: &Path, chat: &Chat, env: &BTreeMap<String, String>, prompt: &str, cancel: &mut oneshot::Receiver<()>) -> io::Result<SideOutcome> {
    let mut connection = Connection::open(&chat.cwd, env).await?;
    let (interactions, pending) = mpsc::unbounded_channel();
    drop(pending);
    let result = async {
        let session = open_session(&connection.client, data_dir, chat, super::readable(data_dir, env), Arc::new(Handlers(interactions))).await?;
        let mut events = session.subscribe();
        let answer = async {
            rpc(session.send(MessageOptions::new(prompt))).await?;
            let mut text = String::new();
            let mut stopped = None;
            let deadline = tokio::time::sleep(Duration::from_millis(HOUR));
            tokio::pin!(deadline);
            loop {
                tokio::select! {
                    _ = &mut *cancel, if stopped.is_none() => {
                        stopped = Some(SideOutcome::Cancelled);
                        let _ = rpc(session.abort()).await;
                        deadline.as_mut().reset(tokio::time::Instant::now() + CLOSING);
                    },
                    _ = &mut deadline => return Ok(stopped.unwrap_or_else(|| SideOutcome::Failed("Copilot took too long to answer.".to_owned()))),
                    event = events.recv() => {
                        let event = event.map_err(io::Error::other)?;
                        match event.event_type.as_str() {
                            "session.idle" => return Ok(stopped.unwrap_or_else(|| side_run::answered(text))),
                            "session.error" => return Ok(stopped.unwrap_or_else(|| SideOutcome::Failed(event.data["message"].as_str().unwrap_or("Copilot did not finish answering.").to_owned()))),
                            _ if stopped.is_some() => {},
                            "assistant.message_delta" => text.push_str(event.data["deltaContent"].as_str().unwrap_or_default()),
                            "assistant.message" => text = event.data["content"].as_str().unwrap_or_default().to_owned(),
                            _ => {}
                        }
                        let tool = matches!(event.event_type.as_str(), "tool.execution_start" | "permission.requested" | "user_input.requested")
                            || event.event_type == "assistant.message" && event.data["toolRequests"].as_array().is_some_and(|tools| !tools.is_empty());
                        if stopped.is_none() && tool {
                            stopped = Some(side_run::tool_stopped(std::mem::take(&mut text)));
                            let _ = rpc(session.abort()).await;
                            deadline.as_mut().reset(tokio::time::Instant::now() + CLOSING);
                        }
                    }
                }
            }
        }.await;
        let _ = rpc(session.disconnect()).await;
        answer
    }.await;
    connection.close().await;
    result
}

async fn fetch_metadata(session: Arc<CopilotSession>, chat_id: String) -> Metadata {
    let (models, current, quota, metrics) = tokio::join!(
        models(&session),
        async { rpc(session.rpc().model().get_current()).await },
        async { rpc(session.rpc().quota().get()).await },
        async { rpc(session.rpc().usage().get_metrics()).await },
    );
    let quota = quota.ok().map(|quota| readings(quota.provider_quotas.as_deref().unwrap_or_default(), super::now()));
    let cost = metrics.ok().map(|metrics| session_cost(session.id(), Some(&chat_id), &metrics));
    Metadata { models, current: current.ok(), quota, cost }
}

async fn establish(
    data_dir: PathBuf,
    chat: Chat,
    env: BTreeMap<String, String>,
) -> io::Result<(Connection, CopilotSession, UnboundedReceiver<Interaction>)> {
    let connection = Connection::open(&chat.cwd, &env).await?;
    let (interactions, pending) = mpsc::unbounded_channel();
    let handlers = Arc::new(Handlers(interactions));
    let session = open_session(&connection.client, &data_dir, &chat, super::readable(&data_dir, &env), handlers).await?;
    Ok((connection, session, pending))
}

pub async fn start(data_dir: &Path, chat: &Chat, env: &BTreeMap<String, String>) -> io::Result<(Copilot, UnboundedReceiver<Event>)> {
    let (events, received) = mpsc::unbounded_channel();
    let mut transcript = Transcript::new(&chat.cwd, events, chat.settings.clone());
    transcript.data_dir = Some(data_dir.to_owned());
    transcript.init_capabilities();
    let (requests, actions) = mpsc::unbounded_channel();
    // Runs give up a Claim when its Chat can't start, so they wait for Copilot.
    if chat.agent_session.is_some() || chat.duty.is_some() {
        let (connection, session, pending) = establish(data_dir.to_owned(), chat.clone(), env.clone()).await?;
        let session = Arc::new(session);
        let subscribed = session.subscribe();
        let history = async { if chat.agent_session.is_some() { rpc(session.get_events()).await } else { Ok(Vec::new()) } };
        let (history, metadata) = tokio::join!(history, fetch_metadata(Arc::clone(&session), chat.id.clone()));
        let history = history?;
        let _ = transcript.events.send(Event::Session(session.id().to_string()));
        let listed = transcript.apply_metadata(metadata);
        for event in history { transcript.read(&event, true); }
        if let Err(error) = listed { transcript.error(error.to_string()); }
        transcript.stop_commands();
        if chat.status != Status::Done {
            transcript.push(Item::interrupted());
            let _ = transcript.events.send(Event::Recoverable);
        }
        transcript.finish();
        transcript.report_settings();
        tokio::spawn(drive(connection, session, subscribed, transcript, pending, actions, chat.id.clone(), None, Vec::new()));
    } else {
        // A restored Chat that was still starting lost its early prompts.
        if chat.status != Status::Done { transcript.status(Status::Done); }
        tokio::spawn(boot(data_dir.to_owned(), chat.clone(), env.clone(), transcript, actions));
    }
    Ok((Copilot { requests }, received))
}

/// Connects a fresh Copilot Chat off the creation path, holding the actions that arrive meanwhile.
async fn boot(
    data_dir: PathBuf,
    mut chat: Chat,
    env: BTreeMap<String, String>,
    mut transcript: Transcript,
    mut actions: UnboundedReceiver<Action>,
) {
    let mut queued = Vec::new();
    loop {
        transcript.capabilities.ready = false;
        transcript.report_settings();
        chat.settings = transcript.settings.clone();
        let opening = establish(data_dir.clone(), chat.clone(), env.clone());
        tokio::pin!(opening);
        let opened = loop {
            tokio::select! {
                result = &mut opening => break result,
                action = actions.recv() => if !early(&mut transcript, &mut queued, action) { return },
            }
        };
        let had_send = queued.iter().any(EarlyAction::turn);
        match opened {
            Ok((connection, session, interactions)) => {
                let session = Arc::new(session);
                let subscribed = session.subscribe();
                let _ = transcript.events.send(Event::Session(session.id().to_string()));
                let (meta_tx, meta_rx) = oneshot::channel();
                let meta_session = Arc::clone(&session);
                let meta_chat_id = chat.id.clone();
                tokio::spawn(async move { let _ = meta_tx.send(fetch_metadata(meta_session, meta_chat_id).await); });
                if had_send { let _ = transcript.events.send(Event::Activity(None)); }
                drive(connection, session, subscribed, transcript, interactions, actions, chat.id, Some(meta_rx), queued).await;
                return;
            }
            Err(error) => {
                transcript.error(error.to_string());
                queued.retain(|item| !item.turn());
                if had_send { transcript.finish(); }
                transcript.capabilities.ready = true;
                transcript.report_settings();
                // Stay open so the user can see the startup error, fix sign-in/install, and send or run a command again.
                let connecting = |queued: &[EarlyAction]| queued.iter().filter(|item| item.connects()).count();
                let held = connecting(&queued);
                while connecting(&queued) == held {
                    if !early(&mut transcript, &mut queued, actions.recv().await) { return }
                }
            }
        }
    }
}

/// Handles an action that arrives before Copilot is ready, giving false on Close.
fn early(transcript: &mut Transcript, queued: &mut Vec<EarlyAction>, action: Option<Action>) -> bool {
    match action {
        Some(Action::Close) | None => return false,
        Some(Action::Send(text, images)) => queue_send(transcript, queued, text, images),
        Some(Action::Retry) => if let Some((text, images)) = transcript.last_input.clone() {
            queue_send(transcript, queued, text, images);
        },
        Some(Action::Interrupt) => if queued.iter().any(EarlyAction::turn) {
            queued.retain(|item| !item.connects());
            transcript.push(Item::interrupted());
            transcript.finish();
        },
        Some(Action::Run(Builtin::Mode(mode))) if Agent::Copilot.modes().contains(&mode.as_str()) => {
            transcript.settings.chosen.mode = Some(mode);
            transcript.report_settings();
        }
        // A session opening now takes these once it's ready, and a later one opens with them.
        Some(Action::Run(Builtin::Model(model))) => {
            (transcript.settings.chosen.model, transcript.settings.chosen.effort) = (Some(model.clone()), None);
            transcript.report_settings();
            queued.push(EarlyAction::Action(Action::Run(Builtin::Model(model))));
        }
        Some(Action::Run(Builtin::Effort(effort))) => {
            transcript.settings.chosen.effort = Some(effort.clone());
            transcript.report_settings();
            queued.push(EarlyAction::Action(Action::Run(Builtin::Effort(effort))));
        }
        Some(Action::Delegated(item)) => transcript.delegated(item),
        Some(Action::Checkpoint(_, reply)) => { let _ = reply.send(None); }
        Some(action) => queued.push(EarlyAction::Action(action)),
    }
    true
}

fn queue_send(transcript: &mut Transcript, queued: &mut Vec<EarlyAction>, text: String, images: Vec<Image>) {
    let index = transcript.push_provisional_user(&text, &images);
    transcript.status(Status::Working);
    let _ = transcript.events.send(Event::Activity(Some("Starting…".to_owned())));
    queued.push(EarlyAction::Send(text, images, index));
}

async fn ready_metadata(pending: &mut Option<oneshot::Receiver<Metadata>>) -> Option<Metadata> {
    match pending {
        Some(receiver) => receiver.await.ok(),
        None => std::future::pending().await,
    }
}

async fn drive(
    mut connection: Connection,
    session: Arc<CopilotSession>,
    mut subscribed: copilot_sdk::subscription::EventSubscription,
    mut transcript: Transcript,
    mut interactions: UnboundedReceiver<Interaction>,
    mut actions: UnboundedReceiver<Action>,
    chat_id: String,
    mut metadata: Option<oneshot::Receiver<Metadata>>,
    queued: Vec<EarlyAction>,
) {
    let mut pending = HashMap::<String, oneshot::Sender<Answer>>::new();
    let mut shells = HashSet::<String>::new();
    let (shelled, mut finished) = mpsc::unbounded_channel::<(String, Result<Value, String>)>();
    for item in queued {
        let result = match item {
            EarlyAction::Send(text, images, index) => send(&session, &mut transcript, &text, &images).await.map(|message| { transcript.provisional_users.insert(message, index); }),
            EarlyAction::Action(Action::Shell(command)) => {
                let request = Uuid::new_v4().to_string();
                shells.insert(request.clone());
                let (client, shelled) = (connection.client.clone(), shelled.clone());
                let params = json!({ "sessionId": session.id().to_string(), "command": command, "requestId": request });
                tokio::spawn(async move {
                    let result = client.call("session.shell.executeUserRequested", Some(params)).await.map_err(|error| error.to_string());
                    let _ = shelled.send((request, result));
                });
                Ok(())
            }
            EarlyAction::Action(Action::Run(builtin)) => {
                let result = run(&session, &mut transcript, builtin).await;
                if result.is_ok() { transcript.saw_cost = true; report_cost(&session, &chat_id, &transcript.events).await; }
                result
            }
            EarlyAction::Action(_) => Ok(()),
        };
        if let Err(error) = result { transcript.error(error.to_string()); }
    }
    loop {
        let result: io::Result<()> = tokio::select! {
            loaded = ready_metadata(&mut metadata) => {
                metadata = None;
                loaded.map_or(Ok(()), |loaded| transcript.apply_metadata(loaded))
            },
            action = actions.recv() => match action {
                Some(Action::Send(text, images)) => send(&session, &mut transcript, &text, &images).await.map(drop),
                Some(Action::Shell(command)) => {
                    let request = Uuid::new_v4().to_string();
                    shells.insert(request.clone());
                    let (client, shelled) = (connection.client.clone(), shelled.clone());
                    let params = json!({ "sessionId": session.id().to_string(), "command": command, "requestId": request });
                    tokio::spawn(async move {
                        let result = client.call("session.shell.executeUserRequested", Some(params)).await.map_err(|error| error.to_string());
                        let _ = shelled.send((request, result));
                    });
                    Ok(())
                }
                Some(Action::Retry) => {
                    if let Some((text, images)) = transcript.last_input.clone() { send(&session, &mut transcript, &text, &images).await.map(drop) } else { Ok(()) }
                }
                Some(Action::Interrupt) => {
                    for request in &shells {
                        let _ = connection.client.call("session.shell.cancelUserRequested", Some(json!({ "sessionId": session.id().to_string(), "requestId": request }))).await;
                    }
                    resolve(&mut pending, &transcript.events);
                    rpc(session.abort()).await.map(|_| {
                        transcript.stop_commands();
                        transcript.push(Item::interrupted());
                        transcript.finish();
                    })
                }
                Some(Action::Answer(id, answer)) => {
                    if let Some(response) = pending.remove(&id) {
                        let _ = response.send(answer);
                        let _ = transcript.events.send(Event::Resolved(id));
                        transcript.status(if pending.is_empty() { Status::Working } else { Status::Waiting });
                    }
                    Ok(())
                }
                Some(Action::Run(builtin)) => {
                    let result = run(&session, &mut transcript, builtin).await;
                    if result.is_ok() { transcript.saw_cost = true; report_cost(&session, &chat_id, &transcript.events).await; }
                    result
                }
                Some(Action::Delegated(item)) => { transcript.delegated(item); Ok(()) }
                Some(Action::Checkpoint(index, reply)) => { let _ = reply.send(transcript.user_events.get(&index).cloned()); Ok(()) }
                Some(Action::Close) | None => {
                    pending.clear();
                    let _ = timeout(CLOSING, async {
                        if transcript.status != Status::Done { let _ = session.abort().await; }
                        let _ = session.disconnect().await;
                    }).await;
                    let _ = connection.child.kill().await;
                    break;
                }
            },
            Some((request, result)) = finished.recv() => {
                shells.remove(&request);
                result.map(|_| ()).map_err(io::Error::other)
            },
            interaction = interactions.recv() => {
                let Some(interaction) = interaction else { break };
                if transcript.settings.chosen.mode.as_deref() == Some("full-access") && !interaction.managed && !matches!(interaction.request, RequestKind::Question { .. }) {
                    let _ = interaction.response.send(Answer::Allow);
                } else {
                    pending.insert(interaction.request.id().to_owned(), interaction.response);
                    let _ = transcript.events.send(Event::Request(Request { kind: interaction.request, subagent: None }));
                    transcript.status(Status::Waiting);
                }
                Ok(())
            },
            event = subscribed.recv() => match event {
                Ok(event) => {
                    if event.event_type == "session.context_changed" && event.agent_id.is_none()
                        && event.data["parentToolCallId"].is_null() && !transcript.seen.contains(&event.id)
                        && let Some(directory) = event.data["cwd"].as_str()
                        && let Some(cwd) = super::moved(&transcript.events, session.id(), Some(directory.into())).await
                    {
                        transcript.cwd = cwd;
                    }
                    transcript.read(&event, false);
                    if matches!(event.event_type.as_str(), "session.model_change" | "session.auto_tier_switch_failed") {
                        if let Err(error) = refresh_selection(&session, &mut transcript).await { transcript.error(error.to_string()); }
                        if event.event_type == "session.auto_tier_switch_failed" { transcript.error("Copilot could not activate the requested routing tier".to_owned()); }
                    }
                    if matches!(event.event_type.as_str(), "assistant.usage" | "session.idle") {
                        transcript.saw_cost = true;
                        report_cost(&session, &chat_id, &transcript.events).await;
                    }
                    if transcript.status == Status::Done { resolve(&mut pending, &transcript.events); }
                    Ok(())
                }
                Err(error) => { transcript.error(error.to_string()); break; }
            },
        };
        if let Err(error) = result { transcript.error(error.to_string()); }
    }
    transcript.stop_commands();
    transcript.finish();
    connection.close().await;
}

fn resolve(pending: &mut HashMap<String, oneshot::Sender<Answer>>, events: &UnboundedSender<Event>) {
    for (id, _) in pending.drain() { let _ = events.send(Event::Resolved(id)); }
}

/// Sends a message, giving the id its `user.message` will carry.
async fn send(session: &CopilotSession, transcript: &mut Transcript, text: &str, images: &[Image]) -> io::Result<String> {
    let attachments = images.iter().map(|image| Attachment::Blob { data: image.data.clone(), mime_type: image.media_type.clone(), display_name: None }).collect();
    transcript.last_input = Some((text.to_owned(), images.to_vec()));
    transcript.status(Status::Working);
    match rpc(session.send(MessageOptions::new(text).with_attachments(attachments))).await {
        Ok(message) => Ok(message),
        Err(error) => { transcript.finish(); Err(error) }
    }
}

async fn run(session: &CopilotSession, transcript: &mut Transcript, builtin: Builtin) -> io::Result<()> {
    match builtin {
        Builtin::Model(model) if model == FUSION => {
            return switch_fusion(session, transcript, None).await;
        }
        Builtin::Effort(effort) if transcript.settings.chosen.model.as_deref() == Some(FUSION) => {
            return switch_fusion(session, transcript, Some(&effort)).await;
        }
        Builtin::Model(model) => {
            let options = (model == "auto" && transcript.settings.chosen.model.as_deref() == Some(FUSION)).then(|| SetModelOptions::default().with_reset_auto_tier());
            rpc(session.set_model(&model, options)).await?;
            transcript.settings.pending.clear();
            (transcript.model_overridden, transcript.effort_overridden) = (true, true);
            transcript.settings.chosen.model = Some(model);
            transcript.settings.chosen.effort = rpc(session.rpc().model().get_current()).await?.reasoning_effort;
        }
        Builtin::Effort(effort) => {
            let model = transcript.settings.chosen.model.as_deref().ok_or_else(|| io::Error::other("Choose a model before setting its effort"))?;
            rpc(session.set_model(model, Some(SetModelOptions::default().with_reasoning_effort(&effort)))).await?;
            transcript.effort_overridden = true;
            transcript.settings.chosen.effort = Some(effort);
        }
        Builtin::Mode(mode) if Agent::Copilot.modes().contains(&mode.as_str()) => transcript.settings.chosen.mode = Some(mode),
        Builtin::Compact => { rpc(session.rpc().history().compact()).await?; }
        Builtin::Rewind(mut rewind) if transcript.status == Status::Done => {
            let index = rewind.index;
            let event_id = transcript.user_events.get(&index).ok_or_else(|| io::Error::other("Choose a user message to rewind to"))?.clone();
            transcript.status(Status::Working);
            if !rewind.restore_files().await { transcript.status(Status::Done); return Ok(()); }
            let history = async {
                rpc(session.rpc().history().truncate(copilot_sdk::rpc::HistoryTruncateRequest { event_id })).await?;
                rpc(session.get_events()).await
            }.await.inspect_err(|_| transcript.status(Status::Done))?;
            let _ = transcript.events.send(Event::QuestionsTruncated(index));
            transcript.reset();
            for event in history { transcript.read(&event, true); }
            transcript.finish();
            transcript.push(rewind.completed());
        }
        _ => return Err(io::Error::other("GitHub Copilot does not support this command")),
    }
    transcript.report_settings();
    Ok(())
}

async fn switch_fusion(session: &CopilotSession, transcript: &mut Transcript, effort: Option<&str>) -> io::Result<()> {
    if transcript.auto.is_none() { transcript.auto = models(session).await?.auto; }
    let tier = fusion_id(transcript.auto.as_ref(), effort)?;
    rpc(session.set_model("auto", Some(SetModelOptions::default().with_auto_tier(AutoTier::Custom(tier))))).await?;
    refresh_selection(session, transcript).await
}

async fn refresh_selection(session: &CopilotSession, transcript: &mut Transcript) -> io::Result<()> {
    if transcript.auto.is_none() && !transcript.capabilities.ready { transcript.auto = models(session).await?.auto; }
    let current = rpc(session.rpc().model().get_current()).await?;
    transcript.adopt_selection(&current);
    Ok(())
}

struct Transcript {
    data_dir: Option<PathBuf>,
    cwd: PathBuf,
    events: UnboundedSender<Event>,
    items: Vec<Item>,
    seen: HashSet<String>,
    messages: HashMap<String, usize>,
    user_events: HashMap<usize, String>,
    /// The Items of messages shown before Copilot was ready, by message id.
    provisional_users: HashMap<String, usize>,
    last_input: Option<(String, Vec<Image>)>,
    tools: HashMap<String, (usize, Value)>,
    ended: HashSet<String>,
    thinking: Option<(usize, Instant)>,
    settings: Settings,
    model_overridden: bool,
    effort_overridden: bool,
    saw_quota: bool,
    saw_cost: bool,
    capabilities: Capabilities,
    efforts: HashMap<String, Vec<String>>,
    auto: Option<AutoTierMetadata>,
    status: Status,
    tokens: Tokens,
    cache: Option<Cache>,
    subagents: HashMap<String, (Subagent, Transcript)>,
}

impl Transcript {
    fn new(cwd: &Path, events: UnboundedSender<Event>, settings: Settings) -> Self {
        Self { data_dir: None, cwd: cwd.to_owned(), events, items: Vec::new(), seen: HashSet::new(), messages: HashMap::new(), user_events: HashMap::new(), provisional_users: HashMap::new(), last_input: None, tools: HashMap::new(), ended: HashSet::new(), thinking: None, settings, model_overridden: false, effort_overridden: false, saw_quota: false, saw_cost: false, capabilities: Capabilities::default(), efforts: HashMap::new(), auto: None, status: Status::Done, tokens: Tokens { input: 0, output: 0 }, cache: None, subagents: HashMap::new() }
    }

    fn init_capabilities(&mut self) {
        self.capabilities.forks = true;
        self.capabilities.rewinds = true;
        self.capabilities.compacts = true;
        self.capabilities.modes = Agent::Copilot.modes().iter().map(|mode| Choice::mode(mode)).collect();
    }

    /// Adopts what Copilot reports of a session, failing when it couldn't list its models.
    fn apply_metadata(&mut self, metadata: Metadata) -> io::Result<()> {
        self.capabilities.ready = true;
        let listed = metadata.models.map(|catalog| {
            self.auto = catalog.auto.clone();
            let models = model_choices(catalog);
            self.capabilities.models = models.iter().filter_map(model_choice).collect();
            self.efforts = models.iter().filter_map(|model| {
                let id = model["id"].as_str()?.to_owned();
                let efforts = efforts(model).into_iter().map(str::to_owned).collect();
                Some((id, efforts))
            }).collect();
        });
        if let Some(current) = metadata.current {
            let (model, effort, pending) = selection(&current, self.auto.as_ref());
            if !self.model_overridden { self.settings.chosen.model = model.or(self.settings.chosen.model.take()); }
            if !self.effort_overridden {
                self.settings.chosen.effort = effort.or(self.settings.chosen.effort.take());
                self.settings.pending = if pending { vec![Setting::Effort] } else { Vec::new() };
            }
        }
        if !self.saw_quota && let Some(quota) = metadata.quota { let _ = self.events.send(Event::Usage(quota)); }
        if !self.saw_cost && let Some(cost) = metadata.cost { let _ = self.events.send(Event::Usage(vec![cost])); }
        self.report_settings();
        listed.map_err(|error| io::Error::other(format!("Cannot list models: {error}")))
    }

    fn push_provisional_user(&mut self, text: &str, images: &[Image]) -> usize {
        self.finish_thinking();
        self.last_input = Some((text.to_owned(), images.to_vec()));
        let image_urls = images.iter().map(|image| format!("data:{};base64,{}", image.media_type, image.data)).collect();
        self.push(Item::User { text: text.to_owned(), images: images.len(), image_urls, template: None, rewind_from: None, at: None })
    }

    fn push(&mut self, item: Item) -> usize {
        let index = self.items.len();
        self.items.push(item.clone());
        let _ = self.events.send(Event::Item(index, item));
        index
    }

    fn changed(&self, index: usize) { let _ = self.events.send(Event::Item(index, self.items[index].clone())); }

    fn delegated(&mut self, item: Item) {
        let Item::Subagent { id, .. } = &item else {
            self.push(item);
            return;
        };
        let index = self.items.iter().position(|item| matches!(item, Item::Subagent { id: existing, .. } if existing == id))
            .or_else(|| self.tools.iter().find_map(|(call, (index, start))| {
                (!self.ended.contains(call) && start["mcpServerName"] == html::SERVER && start["mcpToolName"] == super::delegation::TOOL
                    && super::delegation::started(&start["arguments"], &item, &self.items)
                    && !matches!(self.items[*index], Item::Subagent { .. })).then_some(*index)
            }));
        if let Some(index) = index { self.items[index] = item; self.changed(index); }
        else { self.push(item); }
    }
    fn status(&mut self, status: Status) { self.status = status; let _ = self.events.send(Event::Status(status)); }
    fn error(&mut self, text: String) { self.push(Item::Notice { notice: Notice::Error, text }); }
    fn adopt_selection(&mut self, current: &CurrentModel) {
        let (model, effort, pending) = selection(current, self.auto.as_ref());
        (self.model_overridden, self.effort_overridden) = (true, true);
        (self.settings.chosen.model, self.settings.chosen.effort) = (model, effort);
        self.settings.pending = if pending { vec![Setting::Effort] } else { Vec::new() };
        self.report_settings();
    }

    fn report_settings(&self) {
        let _ = self.events.send(Event::Settings(self.settings.clone()));
        let mut capabilities = self.capabilities.clone();
        capabilities.efforts = self.settings.chosen.model.as_ref().and_then(|model| self.efforts.get(model)).cloned().unwrap_or_default();
        let _ = self.events.send(Event::Capabilities(capabilities));
    }

    fn reset(&mut self) {
        self.items.clear(); self.messages.clear(); self.user_events.clear(); self.provisional_users.clear(); self.tools.clear(); self.ended.clear(); self.thinking = None;
        self.seen.clear(); self.last_input = None; self.subagents.clear();
        self.tokens = Tokens { input: 0, output: 0 };
        let _ = self.events.send(Event::Truncate(0));
        let _ = self.events.send(Event::Reset);
    }

    fn finish_thinking(&mut self) {
        if let Some((index, started)) = self.thinking.take() {
            if let Item::Thinking { seconds, .. } = &mut self.items[index] { *seconds = started.elapsed().as_secs(); }
            self.changed(index);
        }
    }

    fn finish(&mut self) {
        self.finish_thinking();
        for index in 0..self.items.len() {
            if let Item::Text { streaming, .. } = &mut self.items[index] && *streaming { *streaming = false; self.changed(index); }
        }
        if let Some(index) = self.items.iter().rposition(|item| matches!(item, Item::Text { .. })) {
            if let Item::Text { phase, .. } = &mut self.items[index] { *phase = Phase::Final; }
            self.changed(index);
        }
        let _ = self.events.send(Event::Activity(None));
        self.status(Status::Done);
    }

    fn stop_commands(&mut self) {
        for index in 0..self.items.len() {
            if self.items[index].stop_command() {
                self.changed(index);
            }
        }
        for (subagent, transcript) in self.subagents.values_mut() {
            transcript.stop_commands();
            if subagent.update() {
                self.items[subagent.index] = subagent.item();
                let _ = self.events.send(Event::Item(subagent.index, subagent.item()));
            }
        }
    }

    fn read(&mut self, event: &SessionEvent, history: bool) {
        if !self.seen.insert(event.id.clone()) { return; }
        if self.route(event, history) { return; }
        let data = &event.data;
        if event.event_type == "user.message" && data["source"].as_str().is_some_and(|source| source.starts_with("agent-")) { return; }
        match event.event_type.as_str() {
            "subagent.started" => {
                if !self.subagent_started(event) { self.adopt(event, None, &Value::Null); }
            }
            "subagent.completed" | "subagent.failed" => { self.subagent_ended(event); }
            "user.message" => {
                self.finish_thinking();
                let text = data["content"].as_str().unwrap_or_default().to_owned();
                let images: Vec<Image> = data["attachments"].as_array().into_iter().flatten().filter_map(|attachment| Some(Image {
                    media_type: attachment["mimeType"].as_str()?.to_owned(), data: attachment["data"].as_str()?.to_owned(),
                })).collect();
                self.last_input = Some((text.clone(), images.clone()));
                let image_urls = images.iter().map(|image| format!("data:{};base64,{}", image.media_type, image.data)).collect();
                let item = Item::User { text, images: images.len(), image_urls, template: None, rewind_from: None, at: super::epoch_ms(&event.timestamp) };
                let index = if let Some(index) = data["messageId"].as_str().and_then(|id| self.provisional_users.remove(id)) {
                    if self.items[index] != item {
                        self.items[index] = item;
                        self.changed(index);
                    }
                    index
                } else {
                    self.push(item)
                };
                self.user_events.insert(index, event.id.clone());
            }
            "assistant.message_delta" | "assistant.message" => {
                self.finish_thinking();
                let id = data["messageId"].as_str().unwrap_or(&event.id).to_owned();
                let complete = event.event_type == "assistant.message";
                let text = data[if complete { "content" } else { "deltaContent" }].as_str().unwrap_or_default();
                if text.is_empty() { return; }
                let index = if let Some(index) = self.messages.get(&id) { *index } else {
                    let index = self.push(Item::Text { text: String::new(), streaming: !history, phase: Phase::Commentary, at: None });
                    self.messages.insert(id, index); index
                };
                if let Item::Text { text: content, streaming, at, .. } = &mut self.items[index] {
                    if complete { *content = text.to_owned(); *at = super::epoch_ms(&event.timestamp); } else { content.push_str(text); }
                    *streaming = !complete && !history;
                }
                self.changed(index);
            }
            "assistant.reasoning_delta" | "assistant.reasoning" => {
                let complete = event.event_type == "assistant.reasoning";
                let index = if let Some((index, _)) = self.thinking { index } else {
                    let index = self.push(Item::Thinking { elided: false, seconds: 0, text: Some(String::new()) });
                    self.thinking = Some((index, Instant::now())); index
                };
                if let Item::Thinking { text: Some(text), .. } = &mut self.items[index] {
                    let content = data[if complete { "content" } else { "deltaContent" }].as_str().unwrap_or_default();
                    if complete { *text = content.to_owned(); } else { text.push_str(content); }
                }
                self.changed(index);
            }
            "tool.execution_start" => self.tool_start(data, super::epoch_ms(&event.timestamp).unwrap_or_else(super::now)),
            "tool.user_requested" => {
                let (Some(id), Some(command)) = (data["toolCallId"].as_str(), data["arguments"]["command"].as_str()) else { return };
                if self.tools.contains_key(id) { return; }
                let index = self.push(Item::Shell { elided: false, command: command.to_owned(), status: CommandStatus::Running, output: String::new(), pending: false, started_at: Some(super::epoch_ms(&event.timestamp).unwrap_or_else(super::now)) });
                self.tools.insert(id.to_owned(), (index, data.clone()));
            }
            "tool.execution_complete" => self.tool_complete(data),
            "tool.execution_partial_result" | "tool.shell_output" => {
                if let Some((index, _)) = data["toolCallId"].as_str().and_then(|id| self.tools.get(id)) {
                    let index = *index;
                    let partial = event.event_type == "tool.execution_partial_result";
                    let text = data["partialOutput"].as_str().or(data["text"].as_str()).unwrap_or_default();
                    match &mut self.items[index] {
                        Item::Command { output, .. } if partial => *output = text.to_owned(),
                        Item::Command { output, .. } | Item::Shell { output, .. } if !partial => output.push_str(text),
                        _ => return,
                    }
                    self.changed(index);
                }
            }
            "session.idle" => self.finish(),
            "session.error" => {
                self.error(data["message"].as_str().unwrap_or("GitHub Copilot failed").to_owned());
                if !event.is_transient_error() { self.finish(); }
            }
            "assistant.usage" => {
                self.tokens.input += data["inputTokens"].as_u64().unwrap_or(0);
                self.tokens.output += data["outputTokens"].as_u64().unwrap_or(0);
                if data["parentToolCallId"].is_null() && let Some(expires) = data["cacheExpiresAt"].as_str().and_then(super::epoch_ms) {
                    self.cache = Some(if data["model"].as_str().is_some_and(|model| model.starts_with("claude")) {
                        Cache { expires, then: Lapse::Cold, settles: None }
                    } else {
                        // OpenAI may keep a cache past its minimum lifetime, but never past a day.
                        Cache { expires, then: Lapse::ProbablyCold, settles: Some(expires + 24 * HOUR) }
                    });
                }
                let _ = self.events.send(Event::Meters(None, Some(self.tokens)));
            }
            "session.quota_observation" if !history => {
                if let Some(data) = event.typed_data::<SessionQuotaObservationData>()
                    && data.observation.provider.id == "copilot" && data.observation.monthly_usage.is_some() {
                    self.saw_quota = true;
                    let _ = self.events.send(Event::Usage(readings(&[data.observation], super::now())));
                }
            }
            "session.usage_info" => {
                if let (Some(used), Some(window)) = (data["currentTokens"].as_u64(), data["tokenLimit"].as_u64()) {
                    let _ = self.events.send(Event::Meters(Some(Context { used, window, cache: self.cache }), None));
                }
            }
            "session.compaction_complete" if data["success"] == true => {
                self.push(Item::compacted());
                if !history && let (Some(used), Some(window)) = (data["postCompactionTokens"].as_u64(), data["tokenLimit"].as_u64()) {
                    let _ = self.events.send(Event::Meters(Some(Context { used, window, cache: self.cache }), None));
                }
            }
            "session.title_changed" => {
                if let Some(title) = data["title"].as_str() { let _ = self.events.send(Event::Title(title.to_owned())); }
            }

            "session.commands_changed" => {
                self.capabilities.commands = data["commands"].as_array().into_iter().flatten().filter_map(|command| Some(AgentCommand {
                    name: command["name"].as_str()?.to_owned(), description: command["description"].as_str().unwrap_or_default().to_owned(), hint: String::new(),
                })).collect();
                self.report_settings();
            }
            _ => {}
        }
    }

    /// Tool output names no parent, only its tool call.
    fn route(&mut self, event: &SessionEvent, history: bool) -> bool {
        if !matches!(event.event_type.as_str(), "assistant.message_delta" | "assistant.message" | "assistant.reasoning_delta" | "assistant.reasoning"
            | "tool.execution_start" | "tool.user_requested" | "tool.execution_complete" | "tool.execution_partial_result" | "tool.shell_output") { return false; }
        let (parent, tool) = (event.data["parentToolCallId"].as_str(), event.data["toolCallId"].as_str());
        self.in_subagents(|id, transcript| {
            if parent == Some(id) || (parent.is_none() && tool.is_some_and(|tool| transcript.tools.contains_key(tool))) {
                transcript.read(event, history);
                return true;
            }
            transcript.route(event, history)
        })
    }

    fn in_subagents(&mut self, mut act: impl FnMut(&str, &mut Transcript) -> bool) -> bool {
        for (id, (subagent, transcript)) in &mut self.subagents {
            if !act(id, transcript) { continue; }
            if subagent.update() {
                self.items[subagent.index] = subagent.item();
                let _ = self.events.send(Event::Item(subagent.index, subagent.item()));
            }
            return true;
        }
        false
    }

    fn subagent_started(&mut self, event: &SessionEvent) -> bool {
        let Some(id) = event.data["toolCallId"].as_str() else { return false };
        let Some((index, start)) = self.tools.get(id).cloned() else {
            return self.in_subagents(|_, transcript| transcript.subagent_started(event));
        };
        self.adopt(event, Some(index), &start["arguments"]);
        true
    }

    fn adopt(&mut self, event: &SessionEvent, row: Option<usize>, arguments: &Value) {
        let data = &event.data;
        let Some(id) = data["toolCallId"].as_str() else { return };
        let task = arguments["description"].as_str().or(data["agentDisplayName"].as_str()).unwrap_or("Subagent").to_owned();
        let (mut subagent, events) = Subagent::new(id, task, super::epoch_ms(&event.timestamp).unwrap_or_else(super::now));
        subagent.name = data["agentName"].as_str().filter(|name| *name != "general-purpose").map(str::to_owned);
        subagent.prompt = arguments["prompt"].as_str().map(str::to_owned);
        subagent.model = data["model"].as_str().map(str::to_owned);
        subagent.index = match row {
            Some(index) => {
                self.items[index] = subagent.item();
                self.changed(index);
                index
            }
            None => self.push(subagent.item()),
        };
        let mut transcript = Transcript::new(&self.cwd, events, Settings::default());
        transcript.data_dir = self.data_dir.clone();
        self.subagents.insert(id.to_owned(), (subagent, transcript));
    }

    fn subagent_ended(&mut self, event: &SessionEvent) -> bool {
        let data = &event.data;
        let Some(id) = data["toolCallId"].as_str() else { return false };
        let Some((subagent, transcript)) = self.subagents.get_mut(id) else {
            return self.in_subagents(|_, transcript| transcript.subagent_ended(event));
        };
        transcript.finish();
        subagent.update();
        let failed = event.event_type == "subagent.failed";
        subagent.finish(Some(if failed { Outcome::Failed } else if data["cancelled"] == true { Outcome::Stopped } else { Outcome::Completed }));
        if failed { subagent.report = data["error"].as_str().map(str::to_owned); }
        subagent.duration = data["durationMs"].as_u64().or(subagent.duration);
        subagent.tools = data["totalToolCalls"].as_u64().map(|tools| tools as usize).or(subagent.tools);
        subagent.tokens = data["totalTokens"].as_u64().or(subagent.tokens);
        subagent.model = data["model"].as_str().map(str::to_owned).or(subagent.model.take());
        let (index, item) = (subagent.index, subagent.item());
        self.items[index] = item;
        self.changed(index);
        true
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

    fn tool_start(&mut self, data: &Value, started_at: u64) {
        self.finish_thinking();
        let Some(id) = data["toolCallId"].as_str() else { return };
        if self.tools.contains_key(id) { return; }
        if data["mcpServerName"].as_str().zip(data["mcpToolName"].as_str()).is_some_and(|(server, tool)| super::presents(server, tool)) {
            self.presented();
        }
        if data["mcpServerName"] == html::SERVER && data["mcpToolName"] == super::questions::TOOL { return; }
        let name = data["toolName"].as_str().unwrap_or("tool");
        let args = &data["arguments"];
        let item = if let Some(command) = args["command"].as_str().filter(|_| matches!(name, "bash" | "powershell" | "shell" | "local_shell")) {
            Item::Command { elided: false, command: command.to_owned(), status: CommandStatus::Running, output: String::new(), started_at: Some(started_at), powershell: cfg!(windows) }
        } else if data["mcpServerName"] == html::SERVER && let Some(method) = data["mcpToolName"].as_str() {
            let call = || {
                let mut call = ToolCall::new(ToolKind::Mcp, format!("{}.{method}", html::SERVER), args.to_string());
                call.status = Some(CommandStatus::Running);
                Item::Tools { calls: vec![call] }
            };
            if method == html::TOOL { html::item(args).unwrap_or_else(call) } else { call() }
        } else {
            tool(name, args, match name { "view" | "read_file" => ToolKind::Read, "grep" | "glob" => ToolKind::Search, "web_fetch" => ToolKind::Fetch, "web_search" => ToolKind::Web, _ if data["mcpServerName"].is_string() => ToolKind::Mcp, _ => ToolKind::Other })
        };
        let index = self.push(item);
        self.tools.insert(id.to_owned(), (index, data.clone()));
    }

    fn tool_complete(&mut self, data: &Value) {
        let Some(id) = data["toolCallId"].as_str() else { return };
        let Some((index, start)) = self.tools.get(id).cloned() else { return };
        if start["mcpServerName"] == html::SERVER && start["mcpToolName"] == super::delegation::TOOL {
            self.ended.insert(id.to_owned());
            if !matches!(self.items[index], Item::Subagent { .. })
                && let Some(item) = super::delegation::item(&data["result"], self.data_dir.as_deref())
            { self.items[index] = item; self.changed(index); }
        } else if let Item::Shell { status, output, started_at, .. } = &mut self.items[index] {
            *started_at = None;
            *status = if data["success"] == true { CommandStatus::Ok } else { CommandStatus::Failed };
            if output.is_empty() && let Some(content) = data["result"]["content"].as_str().or(data["error"]["message"].as_str()) { *output = content.to_owned(); }
            self.changed(index);
        } else if let Item::Command { status, output, started_at, .. } = &mut self.items[index] {
            *started_at = None;
            *status = if data["success"] == true { CommandStatus::Ok } else { CommandStatus::Failed };
            if let Some(content) = data["result"]["content"].as_str().or(data["error"]["message"].as_str()) { *output = content.to_owned(); }
            self.changed(index);
        } else if data["success"] == true && start["mcpServerName"] == html::SERVER
            && let Some(item) = html::shown(start["mcpToolName"].as_str().unwrap_or_default(), &data["result"])
        {
            self.items[index] = item;
            self.changed(index);
        } else if data["success"] == true && matches!(start["toolName"].as_str(), Some("edit" | "create")) {
            let args = &start["arguments"];
            if let Some(path) = args["path"].as_str() {
                let (old, new) = if start["toolName"] == "create" { ("", args["file_text"].as_str().unwrap_or_default()) } else {
                    (args["old_str"].as_str().unwrap_or_default(), args["new_str"].as_str().unwrap_or_default())
                };
                self.items[index] = Item::edit(relative(&self.cwd, path), unified(old, new), start["toolName"] == "create");
                self.changed(index);
            }
        }
        if let Item::Tools { calls } = &mut self.items[index]
            && let [call] = calls.as_mut_slice() && call.status == Some(CommandStatus::Running)
        {
            call.status = Some(if data["success"] == true { CommandStatus::Ok } else { CommandStatus::Failed });
            self.changed(index);
        }
    }
}

fn tool(name: &str, args: &Value, kind: ToolKind) -> Item {
    let detail = args["path"].as_str().or(args["pattern"].as_str()).or(args["url"].as_str()).map(str::to_owned).unwrap_or_else(|| args.to_string());
    Item::Tools { calls: vec![ToolCall::new(kind, name, detail)] }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subagents_keep_their_work_nested_live_and_from_history() {
        for history in [false, true] {
            let (events, mut received) = mpsc::unbounded_channel();
            let mut transcript = Transcript::new(Path::new("/project"), events, Settings::default());
            let task = "task";
            let entries = [
                ("tool.execution_start", json!({ "toolCallId": task, "toolName": "task", "arguments": { "description": "Find it", "prompt": "Run echo", "agent_type": "general-purpose" } })),
                ("subagent.started", json!({ "toolCallId": task, "agentName": "general-purpose", "agentDisplayName": "finder", "agentDescription": "", "model": "claude-sonnet-5.5" })),
                ("user.message", json!({ "content": "Run echo", "source": "agent-1" })),
                ("assistant.message", json!({ "messageId": "commentary", "content": "Looking", "parentToolCallId": task })),
                ("tool.execution_start", json!({ "toolCallId": "bash", "parentToolCallId": task, "toolName": "bash", "arguments": { "command": "echo inner" } })),
                ("tool.execution_partial_result", json!({ "toolCallId": "bash", "partialOutput": "inn" })),
                ("tool.execution_complete", json!({ "toolCallId": "bash", "parentToolCallId": task, "success": true, "result": { "content": "inner" } })),
                ("assistant.message", json!({ "messageId": "answer", "content": "done", "parentToolCallId": task })),
                ("subagent.completed", json!({ "toolCallId": task, "agentName": "general-purpose", "agentDisplayName": "finder", "model": "claude-sonnet-5.5", "totalToolCalls": 1, "totalTokens": 46466, "durationMs": 2097 })),
                ("tool.execution_complete", json!({ "toolCallId": task, "success": true, "result": { "content": "done" } })),
                ("assistant.message", json!({ "messageId": "main", "content": "main done." })),
            ];
            for (id, (kind, data)) in entries.into_iter().enumerate() {
                let event = json!({ "id": id.to_string(), "timestamp": "2026-11-05T14:00:00.000Z", "parentId": null, "type": kind, "data": data });
                transcript.read(&serde_json::from_value::<SessionEvent>(event).unwrap(), history);
            }
            let [Item::Subagent { id, task, name, prompt, report, status, outcome, model, totals, items, .. }, Item::Text { text, .. }] = transcript.items.as_slice() else { panic!("{:?}", transcript.items) };
            assert_eq!((id.as_str(), task.as_str(), name, text.as_str()), ("task", "Find it", &None, "main done."));
            assert_eq!((prompt.as_deref(), report.as_deref()), (Some("Run echo"), Some("done")));
            assert_eq!((*status, *outcome, model.as_deref()), (Status::Done, Some(Outcome::Completed), Some("claude-sonnet-5.5")));
            let totals = totals.as_ref().unwrap();
            assert_eq!((totals.duration_ms, totals.tools, totals.tokens), (2097, 1, Some(46466)));
            assert!(matches!(items.as_slice(), [Item::Text { text, .. }, Item::Command { command, status: CommandStatus::Ok, output, .. }]
                if text == "Looking" && command == "echo inner" && output == "inner"), "{items:?}");
            let last = std::iter::from_fn(|| received.try_recv().ok()).filter_map(|event| match event {
                Event::Item(0, item) => Some(item),
                _ => None,
            }).last();
            assert!(matches!(last, Some(Item::Subagent { status: Status::Done, .. })));
        }
    }

    #[test]
    fn a_failed_subagent_reports_its_error() {
        let mut transcript = Transcript::new(Path::new("/project"), mpsc::unbounded_channel().0, Settings::default());
        for (id, (kind, data)) in [
            ("subagent.started", json!({ "toolCallId": "task", "agentName": "explore", "agentDisplayName": "Explore", "agentDescription": "" })),
            ("subagent.failed", json!({ "toolCallId": "task", "agentName": "explore", "agentDisplayName": "Explore", "error": "Out of budget" })),
        ].into_iter().enumerate() {
            let event = json!({ "id": id.to_string(), "timestamp": "2026-11-05T14:00:00.000Z", "parentId": null, "type": kind, "data": data });
            transcript.read(&serde_json::from_value::<SessionEvent>(event).unwrap(), false);
        }
        let [Item::Subagent { task, name, report, outcome, .. }] = transcript.items.as_slice() else { panic!("{:?}", transcript.items) };
        assert_eq!((task.as_str(), name.as_deref(), report.as_deref(), *outcome), ("Explore", Some("explore"), Some("Out of budget"), Some(Outcome::Failed)));
    }

    #[test]
    fn question_tool_calls_leave_no_row() {
        let mut transcript = Transcript::new(Path::new("/project"), mpsc::unbounded_channel().0, Settings::default());
        transcript.tool_start(&json!({ "toolCallId": "ask", "toolName": "ask_questions", "mcpServerName": html::SERVER,
            "mcpToolName": super::super::questions::TOOL, "arguments": {} }), 42);
        transcript.tool_complete(&json!({ "toolCallId": "ask", "success": true, "result": { "content": "{}" } }));
        assert!(transcript.items.is_empty());
    }

    #[test]
    fn the_cache_lapses_at_copilots_expiry_for_certain_only_on_claude() {
        let cache = |model: &str| {
            let mut transcript = Transcript::new(Path::new("/project"), mpsc::unbounded_channel().0, Settings::default());
            let data = json!({ "model": model, "cacheExpiresAt": "2026-01-01T00:00:00.000Z" });
            let event = json!({ "id": "1", "timestamp": "", "parentId": null, "type": "assistant.usage", "data": data });
            transcript.read(&serde_json::from_value::<SessionEvent>(event).unwrap(), true);
            transcript.cache.unwrap()
        };
        let expires = 1767225600000;
        assert_eq!(cache("claude-sonnet-4.6"), Cache { expires, then: Lapse::Cold, settles: None });
        assert_eq!(cache("gpt-5.6"), Cache { expires, then: Lapse::ProbablyCold, settles: Some(expires + 24 * HOUR) });
    }

    #[test]
    fn compact_delegation_results_restore_reports_without_duplicate_live_items() {
        let directory = tempfile::tempdir().unwrap();
        let id = "0123456789abcdef";
        let report = json!({ "id": id, "rig": "Reviewer", "task": "Review this task", "model": "model", "started_at": 42,
            "outcome": "failed", "report": "Full report".repeat(1000), "totals": { "durationMs": 1000, "tools": 3, "tokens": 100 } });
        std::fs::create_dir(directory.path().join("delegations")).unwrap();
        std::fs::write(directory.path().join(format!("delegations/{id}.json")), report.to_string()).unwrap();
        let start = json!({ "toolCallId": "delegate", "toolName": "delegate_to_rig", "mcpServerName": html::SERVER,
            "mcpToolName": super::super::delegation::TOOL, "arguments": { "rig": "Reviewer", "task": "Review this task" } });
        let complete = json!({ "toolCallId": "delegate", "success": false, "result": { "content": json!({
            "id": id, "rig": "Reviewer", "outcome": "failed", "report": "Excerpt", "truncated": true,
        }).to_string() } });
        let full = super::super::delegation::item(&json!({ "structuredContent": report }), None).unwrap();
        let again = json!({ "id": "1123456789abcdef", "conversation": id, "rig": "Reviewer", "task": "Check again", "model": "model", "started_at": 43,
            "outcome": "completed", "report": "Checked", "totals": { "durationMs": 1000, "tools": 0 } });
        let continued = super::super::delegation::item(&json!({ "structuredContent": again }), None).unwrap();
        for live in [false, true] {
            let (events, _) = mpsc::unbounded_channel();
            let mut transcript = Transcript::new(Path::new("/project"), events, Settings::default());
            transcript.data_dir = Some(directory.path().to_owned());
            transcript.tool_start(&start, 42);
            if live {
                transcript.delegated(full.clone());
                transcript.delegated(full.clone());
            }
            transcript.tool_complete(&complete);
            assert_eq!(transcript.items, vec![full.clone()]);
            transcript.tool_start(&json!({ "toolCallId": "continue", "toolName": "delegate_to_rig", "mcpServerName": html::SERVER,
                "mcpToolName": super::super::delegation::TOOL, "arguments": { "subagent": id, "task": "Check again" } }), 43);
            transcript.delegated(continued.clone());
            assert_eq!(transcript.items, vec![full.clone(), continued.clone()]);
        }
    }

    #[test]
    fn lost_commands_keep_output_and_completed_results() {
        let (events, _) = mpsc::unbounded_channel();
        let mut transcript = Transcript::new(Path::new("/project"), events, Settings::default());
        for (index, (kind, data)) in [
            ("tool.execution_start", json!({ "toolCallId": "agent", "toolName": "bash", "arguments": { "command": "pnpm dev" } })),
            ("tool.execution_partial_result", json!({ "toolCallId": "agent", "partialOutput": "Ready" })),
            ("tool.execution_start", json!({ "toolCallId": "done", "toolName": "bash", "arguments": { "command": "true" } })),
            ("tool.execution_complete", json!({ "toolCallId": "done", "success": true })),
            ("tool.user_requested", json!({ "toolCallId": "user", "arguments": { "command": "make" } })),
            ("tool.shell_output", json!({ "toolCallId": "user", "text": "cc main.c\n" })),
            ("tool.execution_start", json!({ "toolCallId": "search", "toolName": "search_project", "mcpServerName": html::SERVER, "mcpToolName": "search_project", "arguments": {} })),
        ].into_iter().enumerate() {
            let event = serde_json::from_value::<SessionEvent>(json!({ "id": index.to_string(), "timestamp": "", "parentId": null, "type": kind, "data": data })).unwrap();
            transcript.read(&event, true);
        }
        assert!(matches!(&transcript.items[3], Item::Tools { calls }
            if calls[0].name == "stampede_chat.search_project" && calls[0].status == Some(CommandStatus::Running)));
        transcript.stop_commands();
        assert!(matches!(&transcript.items[0], Item::Command { status: CommandStatus::Failed, output, .. } if output == "Ready"));
        assert!(matches!(&transcript.items[1], Item::Command { status: CommandStatus::Ok, .. }));
        assert!(matches!(&transcript.items[2], Item::Shell { status: CommandStatus::Failed, output, .. } if output == "cc main.c\n"));
        assert!(matches!(&transcript.items[3], Item::Tools { calls } if calls[0].status == Some(CommandStatus::Failed)));
    }

    #[test]
    fn user_shell_commands_stream_only_shell_output_and_keep_it_when_cancelled() {
        let (events, mut received) = mpsc::unbounded_channel();
        let mut transcript = Transcript::new(Path::new("/project"), events, Settings::default());
        let event = |id: &str, kind: &str, data: Value| serde_json::from_value::<SessionEvent>(json!({ "id": id, "timestamp": "2026-11-05T14:00:00Z", "parentId": null, "type": kind, "data": data })).unwrap();
        transcript.read(&event("1", "tool.user_requested", json!({ "toolCallId": "call", "toolName": "local_shell", "arguments": { "command": "make" } })), false);
        assert!(matches!(&transcript.items[0], Item::Shell { started_at: Some(1_793_887_200_000), .. }));
        transcript.read(&event("2", "tool.shell_output", json!({ "toolCallId": "call", "stream": "stdout", "text": "cc main.c\n" })), false);
        transcript.read(&event("3", "tool.execution_partial_result", json!({ "toolCallId": "call", "partialOutput": "cc main.c\n" })), false);
        transcript.read(&event("4", "tool.execution_complete", json!({ "toolCallId": "call", "isUserRequested": true, "success": false, "error": { "message": "cc main.c\ncc main.c\nShell command canceled." } })), false);
        let mut items = BTreeMap::new();
        while let Ok(event) = received.try_recv() {
            if let Event::Item(index, item) = event { items.insert(index, item); }
        }
        assert_eq!(items.len(), 1);
        assert!(matches!(&items[&0], Item::Shell { command, status: CommandStatus::Failed, output, started_at, .. } if command == "make" && output == "cc main.c\n" && started_at.is_none()));
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn new_chat_opens_without_waiting_for_copilot_startup() {
        use crate::chats::startup_tests;
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        let script = root.path().join("slow-copilot");
        std::fs::write(&script, "#!/bin/sh\nexec sleep 10\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let env = BTreeMap::from([("COPILOT_CLI_PATH".to_owned(), script.display().to_string())]);
        let chat = startup_tests::chat(root.path(), Agent::Copilot);
        startup_tests::interrupt_startup(start(root.path(), &chat, &env)).await;
    }
}
