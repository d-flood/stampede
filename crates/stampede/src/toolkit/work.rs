use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Mutex,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{Json, extract::State, http::StatusCode};
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::{
    process::Command,
    sync::{MutexGuard, RwLock, mpsc, watch},
    time::{Instant, sleep_until, timeout},
};

use super::{
    Account, AuthPrompt, Entry, Integration,
    auth::{self, CommandFailure, Mode},
    name, program,
};
use crate::{
    AppState, chats,
    config::{self, Agent, Config, Edition, Rig},
    files::Failure,
    origin, programs,
    release::State as Stage,
    usage,
};

const WORK_AGENTS: [Agent; 3] = [Agent::Codex, Agent::ClaudeCode, Agent::Antigravity];
const PROBE: Duration = Duration::from_secs(8);
const SETUP: Duration = Duration::from_secs(300);
type Env = BTreeMap<String, String>;

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Details {
    version: Option<String>,
    update: Option<String>,
    required: bool,
    configured: bool,
    phase: Option<&'static str>,
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error_detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    auth: Option<AuthPrompt>,
    /// The latest line of output of a running install or update.
    #[serde(skip_serializing_if = "Option::is_none")]
    progress: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    started_at: Option<u64>,
    unchecked: bool,
    #[serde(skip)]
    checked: Option<Instant>,
}

struct Job {
    cancel: watch::Sender<bool>,
    code: Option<mpsc::UnboundedSender<String>>,
}

#[derive(Default)]
pub struct Setup {
    entries: watch::Sender<Vec<Entry>>,
    /// Shared by the Agents being set up, and held alone to inspect them all or to replace Stampede.
    operation: RwLock<()>,
    /// Held to install or update an Agent, but not while someone signs in.
    installer: tokio::sync::Mutex<()>,
    stampede: watch::Sender<Option<(String, Stage)>>,
    jobs: Mutex<HashMap<Agent, Job>>,
}

impl Setup {
    /// The Release that Stampede is to be updated to, until that Update records progress of its own.
    pub fn requested(&self) -> watch::Receiver<Option<(String, Stage)>> {
        self.stampede.subscribe()
    }

    fn request(&self, version: &str) -> bool {
        self.stampede.send_if_modified(|requested| {
            let free = requested.is_none();
            if free { *requested = Some((version.to_owned(), Stage::Queued)); }
            free
        })
    }

    /// Commits to replacing Stampede with `version`, unless an Agent is queued. Holding `entries` keeps `queue` out until
    /// it can see the commitment.
    fn replace(&self, version: &str) -> bool {
        let entries = self.entries.borrow();
        let idle = idle(&entries);
        if idle { self.stampede.send_replace(Some((version.to_owned(), Stage::Starting))); }
        idle
    }

    fn accept_code(&self, agent: Agent, code: Option<mpsc::UnboundedSender<String>>) {
        if let Some(job) = self.jobs.lock().unwrap().get_mut(&agent) { job.code = code; }
    }

    fn submit_code(&self, agent: Agent, code: String) -> bool {
        let jobs = self.jobs.lock().unwrap();
        jobs.get(&agent).and_then(|job| job.code.as_ref()).is_some_and(|tx| tx.send(code).is_ok())
    }
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuthMode {
    #[default]
    Auto,
    Browser,
    Code,
}

impl From<AuthMode> for Mode {
    fn from(mode: AuthMode) -> Self {
        match mode {
            AuthMode::Auto => Mode::Auto,
            AuthMode::Browser => Mode::Browser,
            AuthMode::Code => Mode::Code,
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Request {
    Check,
    Connect {
        agent: Agent,
        #[serde(default)]
        remote: bool,
        #[serde(default)]
        mode: AuthMode,
    },
    SignIn {
        agent: Agent,
        #[serde(default)]
        remote: bool,
        #[serde(default)]
        mode: AuthMode,
        #[serde(default)]
        integration_id: Option<String>,
        #[serde(default)]
        method_id: Option<String>,
    },
    SwitchAccount {
        agent: Agent,
        #[serde(default)]
        remote: bool,
        #[serde(default)]
        mode: AuthMode,
        #[serde(default)]
        credential_id: Option<String>,
    },
    SignOut {
        agent: Agent,
        #[serde(default)]
        credential_id: Option<String>,
    },
    SubmitCode {
        agent: Agent,
        code: String,
    },
    Cancel {
        agent: Agent,
    },
    Update {
        agents: Vec<Agent>,
        stampede: Option<String>,
    },
}

fn supported(edition: Edition) -> &'static [Agent] {
    match edition {
        Edition::Work => &WORK_AGENTS,
        Edition::Stampede => &Agent::ALL,
    }
}

fn command(program: &Path, env: &Env) -> Command {
    let mut command = Command::new(program);
    command.envs(env).current_dir(crate::home()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    command
}

fn executable(agent: Agent, env: &Env) -> PathBuf {
    programs::resolve(&program(agent, env), env.get("PATH").map(String::as_str))
}

async fn version(program: &Path, env: &Env) -> Option<Version> {
    let output = timeout(PROBE, command(program, env).arg("--version").stdout(Stdio::piped()).output()).await.ok()?.ok()?;
    if !output.status.success() { return None; }
    String::from_utf8_lossy(&output.stdout).split_whitespace().find_map(|part| Version::parse(part.trim_start_matches('v').trim_end_matches('.')).ok())
}

async fn probe_auth(
    agent: Agent,
    program: &Path,
    env: &Env,
    deep: bool,
    prior: Option<&Entry>,
) -> (Option<bool>, Option<Account>, Vec<Integration>) {
    match agent {
        Agent::ClaudeCode => {
            let Ok(Ok(output)) = timeout(PROBE, command(program, env).args(["auth", "status"]).stdout(Stdio::piped()).stderr(Stdio::piped()).output()).await else {
                return (None, None, Vec::new());
            };
            let Some(code) = output.status.code() else { return (None, None, Vec::new()); };
            let (signed, account) = auth::parse_claude_status(&String::from_utf8_lossy(&output.stdout), code);
            (signed, account, Vec::new())
        }
        Agent::Antigravity => {
            let Ok(Ok(output)) = timeout(PROBE, command(program, env).args(["login", "--status"]).stdout(Stdio::piped()).stderr(Stdio::piped()).output()).await else {
                return (None, None, Vec::new());
            };
            let Some(code) = output.status.code() else { return (None, None, Vec::new()); };
            let (signed, account) = auth::parse_agy_status(&String::from_utf8_lossy(&output.stdout), code);
            (signed, account, Vec::new())
        }
        Agent::Codex => {
            let Ok(Ok(output)) = timeout(PROBE, command(program, env).args(["login", "status"]).stdout(Stdio::piped()).stderr(Stdio::piped()).output()).await else {
                return (None, None, Vec::new());
            };
            let Some(code) = output.status.code() else { return (None, None, Vec::new()); };
            // Codex reports its status on stderr.
            let (signed, mut account) = auth::parse_codex_status(&String::from_utf8_lossy(&output.stderr), code);
            if signed == Some(true) {
                // The account may have changed since `prior`, so a deep probe that fails leaves it unnamed.
                let cached = prior.and_then(|entry| entry.account.clone()).filter(|acc| !deep && acc.identity.is_some());
                if cached.is_some() {
                    account = cached;
                } else if let Ok(Ok(value)) = timeout(Duration::from_secs(5), chats::codex::account(env)).await
                    && let Some(parsed) = auth::parse_codex_account(&value, env)
                {
                    account = Some(parsed);
                }
            }
            (signed, account, Vec::new())
        }
        Agent::Copilot => {
            if !deep && let Some(prior) = prior.filter(|entry| entry.installed && entry.signed_in.is_some()) {
                return (prior.signed_in, prior.account.clone(), Vec::new());
            }
            match timeout(Duration::from_secs(6), chats::copilot::auth_status(env)).await {
                Ok(Ok(status)) => {
                    let (signed, account) = auth::parse_copilot_status(&status);
                    (Some(signed), account, Vec::new())
                }
                _ => (None, None, Vec::new()),
            }
        }
        Agent::Opencode => {
            if let Ok(Ok(Some(items))) = timeout(Duration::from_secs(4), chats::opencode::integrations_if_running(env)).await {
                return auth::parse_opencode_integrations(&items);
            }
            if !deep && let Some(prior) = prior.filter(|entry| entry.installed && entry.signed_in.is_some()) {
                return (prior.signed_in, prior.account.clone(), prior.integrations.clone());
            }
            let Ok(Ok(output)) = timeout(PROBE, command(program, env).args(["auth", "list", "--format", "json"]).stdout(Stdio::piped()).stderr(Stdio::piped()).output()).await else {
                return (None, None, Vec::new());
            };
            if !output.status.success() {
                return (None, None, Vec::new());
            }
            let Ok(Value::Array(items)) = serde_json::from_slice::<Value>(&output.stdout) else {
                return (None, None, Vec::new());
            };
            auth::parse_opencode_integrations(&items)
        }
    }
}

fn channel(agent: Agent, env: &Env) -> String {
    if let Ok(root) = std::env::var("STAMPEDE_AGENT_RELEASES_URL") { return format!("{root}{}", agent.name()); }
    match agent {
        Agent::ClaudeCode => {
            let stable = chats::claude::config_dir(env).and_then(|dir| chats::claude::setting(&dir, |path| {
                let settings: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
                Some(settings["autoUpdatesChannel"].as_str()? == "stable")
            }));
            let channel = if stable == Some(true) { "stable" } else { "latest" };
            format!("https://downloads.claude.ai/claude-code-releases/{channel}")
        }
        Agent::Codex => "https://releases.openai.com/codex/channels/latest".into(),
        Agent::Antigravity => {
            let os = if cfg!(target_os = "macos") { "darwin" } else { std::env::consts::OS };
            let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "amd64" };
            let suffix = if cfg!(target_env = "musl") { "_musl" } else { "" };
            format!("https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests/{os}_{arch}{suffix}.json")
        }
        Agent::Copilot => "https://api.github.com/repos/github/copilot-cli/releases/latest".into(),
        Agent::Opencode => "https://opencode.ai/update/api/latest/cli/npm".into(),
    }
}

async fn latest(agent: Agent, env: &Env) -> Option<Version> {
    let client = reqwest::Client::builder().https_only(true).timeout(PROBE).user_agent("Stampede").build().ok()?;
    let text = client.get(channel(agent, env)).send().await.ok()?.error_for_status().ok()?.text().await.ok()?;
    if agent == Agent::ClaudeCode { return Version::parse(text.trim()).ok(); }
    let info: Value = serde_json::from_str(&text).ok()?;
    let tag = match agent {
        Agent::Codex => info["tag_name"].as_str()?.strip_prefix("rust-v")?,
        Agent::Copilot => info["tag_name"].as_str()?.strip_prefix('v')?,
        _ => info["version"].as_str()?,
    };
    Version::parse(tag).ok()
}

fn marker(data: &Path, agent: Agent) -> PathBuf {
    data.join("toolkit").join(agent.name())
}

async fn inspect(agent: Agent, config: &Config, data: &Path, previous: &[Entry], force: bool, deep: bool) -> Entry {
    let env = config.rig_for(agent).env;
    let work = config.edition == Edition::Work;
    let prior = previous.iter().find(|entry| entry.agent == agent);
    let mut details = prior.and_then(|entry| entry.work.clone()).unwrap_or_default();
    details.configured = config.rigs.iter().any(|rig| rig.agent == agent);
    let installed = super::installed(agent, &env);
    let mut signed = None;
    let mut account = None;
    let mut integrations = Vec::new();
    if installed {
        let program = executable(agent, &env);
        let current = version(&program, &env).await;
        let old = agent == Agent::Antigravity && current.as_ref().is_some_and(|v| v < &Version::new(1, 5, 28));
        let changed = details.version != current.as_ref().map(ToString::to_string);
        details.version = current.as_ref().map(ToString::to_string);
        let check = force || config.update_check && (changed || details.checked.is_none_or(|last| last.elapsed() >= origin::EVERY));
        let ((status, acc, ints), newest) = tokio::join!(
            async { if old { (None, None, Vec::new()) } else { probe_auth(agent, &program, &env, deep, prior).await } },
            async { if check && current.is_some() { latest(agent, &env).await } else { None } }
        );
        signed = status;
        account = acc;
        integrations = ints;
        if prior.is_some_and(|entry| !entry.installed || signed == Some(true) && entry.signed_in != signed) {
            details.error = None;
            details.error_detail = None;
        }
        if check {
            details.checked = Some(Instant::now());
            details.unchecked = newest.is_none();
            if newest.is_some() || changed {
                details.update = newest.filter(|v| Some(v) > current.as_ref()).map(|v| v.to_string());
            }
        }
        if let Some(target) = details.update.as_deref().and_then(|v| Version::parse(v).ok())
            && current.as_ref().is_some_and(|v| v >= &target)
        {
            details.update = None;
        }
        if old && details.update.is_none() { details.update = Some("1.5.28".into()); }
        // Require the first update, then offer later ones without blocking a Chat.
        let connected = marker(data, agent);
        details.required = work && (old || details.update.is_some() && !connected.exists());
        if work && !details.unchecked && details.checked.is_some() && signed == Some(true) && details.update.is_none() && !connected.exists() {
            let _ = fs::create_dir_all(data.join("toolkit")).and_then(|_| fs::write(connected, []));
        }
    } else {
        details = Details { configured: details.configured, error: details.error, error_detail: details.error_detail, ..Details::default() };
    }
    Entry {
        agent,
        name: name(agent),
        installed,
        signed_in: signed,
        featured: work || super::featured(agent),
        account,
        integrations,
        work: Some(details),
    }
}

/// Broadcasts under the lock that `change` runs under, so Devices hear of concurrent changes in order.
fn publish(state: &AppState, change: impl FnOnce(&mut Vec<Entry>)) {
    state.work.entries.send_modify(|entries| {
        change(entries);
        let _ = state.toolkit.send(entries.clone());
    });
}

fn phase(entries: &[Entry], agent: Agent) -> Option<&'static str> {
    entries.iter().find(|entry| entry.agent == agent)?.work.as_ref()?.phase
}

fn idle(entries: &[Entry]) -> bool {
    entries.iter().all(|entry| phase(entries, entry.agent).is_none())
}

/// Queues those of `agents` not already queued, each with what cancels it, unless Stampede's restart is about to lose them.
fn queue(state: &AppState, mut agents: Vec<Agent>) -> Option<Vec<(Agent, watch::Receiver<bool>)>> {
    let mut queued = None;
    state.work.entries.send_if_modified(|entries| {
        if matches!(&*state.work.stampede.borrow(), Some((_, Stage::Starting))) { return false; }
        agents.retain(|&agent| phase(entries, agent).is_none());
        let mut jobs = state.work.jobs.lock().unwrap();
        queued = Some(agents.iter().map(|&agent| {
            let (cancel, cancelled) = watch::channel(false);
            jobs.insert(agent, Job { cancel, code: None });
            (agent, cancelled)
        }).collect());
        mark(entries, &agents, "queued");
        let _ = state.toolkit.send(entries.clone());
        true
    });
    queued
}

fn cancel(state: &AppState, agent: Agent) {
    if let Some(job) = state.work.jobs.lock().unwrap().get(&agent) { job.cancel.send_replace(true); }
    // A cancelled job never starts, so nothing else would clear it from the queue.
    publish(state, |entries| {
        if phase(entries, agent) == Some("queued") {
            entries.iter_mut().find(|entry| entry.agent == agent).unwrap().work.as_mut().unwrap().phase = None;
        }
    });
}

async fn refresh(state: &AppState, force: bool, deep: bool) -> Vec<Entry> {
    let config = state.config.borrow().clone();
    let previous = state.work.entries.borrow().clone();
    let mut entries = futures_util::future::join_all(
        supported(config.edition).iter().map(|&agent| inspect(agent, &config, state.chats.data_dir(), &previous, force, deep)),
    ).await;
    publish(state, |current| {
        // An Agent may have been queued or authenticating while the others were inspected.
        for entry in &mut entries {
            if let Some(live) = current.iter().find(|existing| existing.agent == entry.agent)
                && let (Some(dst), Some(src)) = (entry.work.as_mut(), live.work.as_ref())
            {
                dst.phase = src.phase;
                dst.auth = src.auth.clone();
            }
        }
        *current = entries;
    });
    state.work.entries.borrow().clone()
}

pub async fn report(state: &AppState, force: bool) -> Vec<Entry> {
    report_with(state, force, true).await
}

async fn report_with(state: &AppState, force: bool, deep: bool) -> Vec<Entry> {
    let Ok(_guard) = state.work.operation.try_write() else {
        let entries = state.work.entries.borrow().clone();
        if !entries.is_empty() { return entries; }
        let _guard = state.work.operation.write().await;
        return state.work.entries.borrow().clone();
    };
    refresh(state, force, deep).await
}

pub fn schedule(state: &AppState) {
    let state = state.clone();
    let mut devices = state.devices.subscribe();
    tokio::spawn(async move {
        let mut due = Instant::now() + origin::EVERY;
        loop {
            let connected = *devices.borrow_and_update() > 0;
            tokio::select! {
                result = devices.changed() => if result.is_err() { return; },
                () = sleep_until(due), if connected => {
                    let config = state.config.borrow().clone();
                    if config.update_check { report_with(&state, true, false).await; }
                    due = Instant::now() + origin::EVERY;
                }
            }
        }
    });
}

async fn install(state: &AppState, agent: Agent, env: &Env, cancel: &mut watch::Receiver<bool>) -> Result<(), CommandFailure> {
    #[cfg(unix)]
    let mut cmd = {
        let script = super::install_command(agent);
        let mut cmd = command(Path::new("/bin/bash"), env);
        cmd.args(["-o", "pipefail", "-c", script]);
        cmd
    };
    #[cfg(windows)]
    let mut cmd = {
        let script = super::install_command(agent);
        let mut cmd = command(Path::new("powershell.exe"), env);
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", script]);
        cmd
    };
    let fallback = "Installation didn’t finish. Try again or open in a Terminal.";
    auth::run_captured(cmd.env("CODEX_NON_INTERACTIVE", "1"), SETUP, fallback, cancel, |line| set_progress(state, agent, line)).await
}

fn mark(entries: &mut [Entry], agents: &[Agent], phase: &'static str) {
    for entry in entries.iter_mut().filter(|entry| agents.contains(&entry.agent)) {
        let details = entry.work.as_mut().unwrap();
        details.phase = Some(phase);
        details.error = None;
        details.error_detail = None;
        details.auth = None;
        details.progress = None;
        details.started_at = matches!(phase, "installing" | "updating").then(now);
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis() as u64)
}

fn set_progress(state: &AppState, agent: Agent, line: String) {
    publish(state, |entries| {
        if let Some(details) = entries.iter_mut().find(|entry| entry.agent == agent).and_then(|entry| entry.work.as_mut()) {
            details.progress = Some(line);
        }
    });
}

fn set_auth_prompt(state: &AppState, agent: Agent, prompt: Option<AuthPrompt>) {
    publish(state, |entries| {
        if let Some(entry) = entries.iter_mut().find(|entry| entry.agent == agent)
            && let Some(details) = entry.work.as_mut()
        {
            details.auth = prompt;
        }
    });
}

/// Inspects `agent` again and publishes what it finds, in `phase` and with `failure`.
async fn settle(state: &AppState, agent: Agent, phase: Option<&'static str>, failure: Option<CommandFailure>) -> Entry {
    let config = state.config.borrow().clone();
    let previous = state.work.entries.borrow().clone();
    let mut checked = inspect(agent, &config, state.chats.data_dir(), &previous, false, true).await;
    let details = checked.work.as_mut().unwrap();
    details.phase = phase;
    details.auth = None;
    details.progress = None;
    details.started_at = None;
    if let Some(failure) = failure {
        eprintln!("toolkit {} failed: {}", agent.name(), failure.summary);
        details.error = Some(failure.summary);
        details.error_detail = failure.detail;
    } else {
        details.error = None;
        details.error_detail = None;
    }
    publish(state, |entries| {
        if let Some(entry) = entries.iter_mut().find(|entry| entry.agent == agent) {
            *entry = checked.clone();
        }
    });
    checked
}

async fn ensure_starter_rig(state: &AppState, agent: Agent) -> Result<(), CommandFailure> {
    if state.config.borrow().rigs.iter().any(|rig| rig.agent == agent) {
        return Ok(());
    }
    let file = state.config_path.clone();
    tokio::task::spawn_blocking(move || config::write_rig(&file, None, Rig::starter(agent))).await
        .ok().and_then(Result::ok)
        .ok_or_else(|| CommandFailure {
            summary: "Signed in. Create a Rig in Settings to start a Chat.".to_owned(),
            detail: None,
        })?;
    let mut config = state.config.clone();
    timeout(PROBE, config.wait_for(|config| config.rigs.iter().any(|rig| rig.agent == agent))).await
        .ok().and_then(Result::ok)
        .ok_or_else(|| CommandFailure {
            summary: "Signed in. Reopen Stampede to load your new Rig.".to_owned(),
            detail: None,
        })?;
    Ok(())
}

async fn run_sign_in(
    state: &AppState,
    agent: Agent,
    env: &Env,
    remote: bool,
    mode: Mode,
    integration_id: Option<&str>,
    method_id: Option<&str>,
    cancel: &watch::Receiver<bool>,
) -> Result<(), CommandFailure> {
    let path = executable(agent, env);
    let use_code = auth::use_code_flow(remote, mode);
    let (code_tx, code_rx) = mpsc::unbounded_channel();
    let needs_code_input = matches!(agent, Agent::Antigravity | Agent::ClaudeCode | Agent::Opencode);
    state.work.accept_code(agent, needs_code_input.then_some(code_tx));
    let cancel = cancel.clone();

    let prompt_state = state.clone();
    let on_prompt = move |prompt: AuthPrompt| set_auth_prompt(&prompt_state, agent, Some(prompt));

    let outcome = match agent {
        Agent::Codex => {
            timeout(SETUP, chats::codex::login_session(env, use_code, cancel, on_prompt)).await
                .map_err(|_| CommandFailure {
                    summary: "Codex sign-in timed out. Try again or open in a Terminal.".to_owned(),
                    detail: None,
                })?
                .map_err(|error| CommandFailure {
                    summary: error.to_string(),
                    detail: None,
                })
        }
        Agent::Antigravity | Agent::ClaudeCode | Agent::Copilot => {
            let force_code = if agent == Agent::Antigravity { remote || mode == Mode::Code } else { use_code };
            auth::cli_login(agent, &path, env, force_code, code_rx, cancel, on_prompt).await
        }
        Agent::Opencode => {
            let (Some(integration_id), Some(method_id)) = (integration_id, method_id) else {
                state.work.accept_code(agent, None);
                return Err(CommandFailure {
                    summary: "Open OpenCode in a Terminal to connect a provider.".to_owned(),
                    detail: None,
                });
            };
            auth::opencode_oauth_login(state.chats.data_dir(), env, integration_id, method_id, code_rx, cancel, on_prompt).await
        }
    };

    state.work.accept_code(agent, None);
    set_auth_prompt(state, agent, None);
    outcome?;

    let (signed, _, _) = probe_auth(agent, &path, env, true, None).await;
    if signed != Some(true) {
        return Err(CommandFailure {
            summary: format!("{} still doesn’t report signed in. Try again or open in a Terminal.", name(agent)),
            detail: None,
        });
    }
    state.usage.clear(agent);
    usage::refresh_agent(&state.usage, &state.config, agent);
    ensure_starter_rig(state, agent).await?;
    Ok(())
}

async fn prepare(
    state: &AppState,
    agent: Agent,
    connect: bool,
    remote: bool,
    mode: Mode,
    cancel: &mut watch::Receiver<bool>,
    installing: MutexGuard<'_, ()>,
) -> Result<(), CommandFailure> {
    let progress = |phase| publish(state, |entries| mark(entries, &[agent], phase));
    progress("checking");
    let Entry { installed, work, .. } = settle(state, agent, Some("checking"), None).await;
    let target = work.and_then(|details| details.update);
    if *cancel.borrow() || !connect && target.is_none() { return Ok(()); }
    let env = state.config.borrow().rig_for(agent).env;
    if !installed {
        if !connect {
            return Err(CommandFailure { summary: "This Agent is no longer installed.".to_owned(), detail: None });
        }
        progress("installing");
        let result = install(state, agent, &env, cancel).await;
        if !super::installed(agent, &env) {
            return Err(match result {
                Ok(()) => CommandFailure {
                    summary: "The installer finished, but Stampede couldn’t find the Agent. Check where it was installed or open in a Terminal.".to_owned(),
                    detail: None,
                },
                Err(failure) => failure,
            });
        }
    } else if let Some(target) = target {
        progress("updating");
        let path = executable(agent, &env);
        let location = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if location.components().any(|part| {
            let name = part.as_os_str().to_string_lossy();
            name.ends_with(".app") || name.eq_ignore_ascii_case("WindowsApps")
        }) {
            return Err(CommandFailure {
                summary: "Update this Agent in its desktop app, then check again.".to_owned(),
                detail: None,
            });
        }
        let target = Version::parse(&target).map_err(|_| CommandFailure {
            summary: "Check for updates again.".to_owned(),
            detail: None,
        })?;
        let mut cmd = command(&path, &env);
        cmd.env("CODEX_NON_INTERACTIVE", "1").arg("update");
        // Ending an update midway could break an Agent that works, so nothing cancels it.
        let (_running, mut unstoppable) = watch::channel(false);
        let fallback = "The update didn’t finish. Try again or check how this Agent was installed.";
        auth::run_captured(&mut cmd, SETUP, fallback, &mut unstoppable, |line| set_progress(state, agent, line)).await?;
        if version(&executable(agent, &env), &env).await.is_none_or(|installed| installed < target) {
            return Err(CommandFailure {
                summary: "The update didn’t finish. Try again or check how this Agent was installed.".to_owned(),
                detail: None,
            });
        }
    }
    drop(installing);
    if !connect || *cancel.borrow() { return Ok(()); }
    let path = executable(agent, &env);
    let (signed, _, _) = probe_auth(agent, &path, &env, false, None).await;
    if signed != Some(true) && agent != Agent::Opencode {
        progress("signingIn");
        run_sign_in(state, agent, &env, remote, mode, None, None, cancel).await?;
    } else {
        ensure_starter_rig(state, agent).await?;
    }
    Ok(())
}

async fn sign_out(state: &AppState, agent: Agent, credential_id: Option<&str>) -> Result<(), CommandFailure> {
    let progress = |phase| publish(state, |entries| mark(entries, &[agent], phase));
    progress("signingOut");
    let env = state.config.borrow().rig_for(agent).env;
    let path = executable(agent, &env);
    auth::logout(agent, &path, &env, state.chats.data_dir(), credential_id).await?;
    state.usage.clear(agent);
    Ok(())
}

async fn switch_account(
    state: &AppState,
    agent: Agent,
    remote: bool,
    mode: Mode,
    credential_id: Option<&str>,
    cancel: &watch::Receiver<bool>,
) -> Result<(), CommandFailure> {
    let progress = |phase| publish(state, |entries| mark(entries, &[agent], phase));
    let env = state.config.borrow().rig_for(agent).env;
    if agent == Agent::Opencode && let Some(credential_id) = credential_id {
        progress("checking");
        chats::opencode::activate_credential(state.chats.data_dir(), &env, credential_id).await.map_err(|error| CommandFailure {
            summary: format!("Couldn’t switch OpenCode account: {error}"),
            detail: None,
        })?;
        state.usage.clear(agent);
        usage::refresh_agent(&state.usage, &state.config, agent);
        return Ok(());
    }
    progress("signingOut");
    let path = executable(agent, &env);
    // Ignore logout error if already signed out, then proceed directly to fresh sign-in.
    let (signed, _, _) = probe_auth(agent, &path, &env, false, None).await;
    if signed == Some(true) {
        auth::logout(agent, &path, &env, state.chats.data_dir(), credential_id).await?;
        state.usage.clear(agent);
    }
    progress("signingIn");
    run_sign_in(state, agent, &env, remote, mode, None, None, cancel).await
}

/// Updates Stampede as a Device asked, once no Agent is being updated, since the restart would cut that short.
pub fn update_stampede(state: &AppState, version: String, ends_terminals: bool, interrupts: Vec<String>) {
    if !state.work.request(&version) { return; }
    let state = state.clone();
    tokio::spawn(async move { finish(&state, version, ends_terminals, &interrupts, false).await });
}

async fn finish(state: &AppState, version: String, ends_terminals: bool, interrupts: &[String], patient: bool) {
    let mut entries = state.work.entries.subscribe();
    let mut busy = state.chats.busy();
    let enter = |stage| { state.work.stampede.send_replace(Some((version.clone(), stage))); };
    let _guard = loop {
        enter(Stage::Queued);
        let _ = entries.wait_for(|entries| idle(entries)).await;
        if patient && *busy.borrow() {
            enter(Stage::Waiting);
            let _ = busy.wait_for(|active| !*active).await;
        }
        let guard = state.work.operation.write().await;
        if patient && *busy.borrow() { continue; }
        if !state.origin.borrow().offers(&version, ends_terminals, interrupts) {
            state.work.stampede.send_replace(None);
            return;
        }
        if state.work.replace(&version) { break guard; }
    };
    crate::device::apply_update(&version, ends_terminals).await;
    state.work.stampede.send_replace(None);
}

enum Task {
    Prepare { connect: bool, remote: bool, mode: Mode, stampede: Option<String> },
    SignIn { remote: bool, mode: Mode, integration_id: Option<String>, method_id: Option<String> },
    SwitchAccount { remote: bool, mode: Mode, credential_id: Option<String> },
    SignOut { credential_id: Option<String> },
}

/// Runs one Agent's part of `task`; false when it failed.
async fn perform(state: &AppState, agent: Agent, task: &Task, mut cancel: watch::Receiver<bool>) -> bool {
    let installing = match task {
        Task::Prepare { .. } => tokio::select! {
            guard = state.work.installer.lock() => Some(guard),
            () = auth::cancelled(&mut cancel) => None,
        },
        _ => None,
    };
    if *cancel.borrow() { return true; }
    let outcome = match task {
        Task::Prepare { connect, remote, mode, .. } => {
            let Some(installing) = installing else { return true };
            prepare(state, agent, *connect, *remote, *mode, &mut cancel, installing).await
        }
        Task::SignIn { remote, mode, integration_id, method_id } => {
            let env = state.config.borrow().rig_for(agent).env;
            publish(state, |entries| mark(entries, &[agent], "signingIn"));
            run_sign_in(state, agent, &env, *remote, *mode, integration_id.as_deref(), method_id.as_deref(), &cancel).await
        }
        Task::SwitchAccount { remote, mode, credential_id } => {
            switch_account(state, agent, *remote, *mode, credential_id.as_deref(), &cancel).await
        }
        Task::SignOut { credential_id } => sign_out(state, agent, credential_id.as_deref()).await,
    };
    let failure = outcome.err().filter(|_| !*cancel.borrow());
    let succeeded = failure.is_none();
    settle(state, agent, None, failure).await;
    succeeded
}

pub async fn run(State(state): State<AppState>, Json(request): Json<Request>) -> Result<Json<Vec<Entry>>, Failure> {
    let edition = state.config.borrow().edition;
    let (agents, task) = match request {
        Request::Check => return Ok(Json(report(&state, true).await)),
        Request::SubmitCode { agent, code } => {
            if code.trim().is_empty() {
                return Err((StatusCode::BAD_REQUEST, "Enter the authorization code.".into()));
            }
            if !state.work.submit_code(agent, code) {
                return Err((StatusCode::CONFLICT, "No sign-in is waiting for a code.".into()));
            }
            return Ok(Json(state.work.entries.borrow().clone()));
        }
        Request::Cancel { agent } => {
            cancel(&state, agent);
            return Ok(Json(state.work.entries.borrow().clone()));
        }
        Request::Connect { agent, remote, mode } => (vec![agent], Task::Prepare { connect: true, remote, mode: mode.into(), stampede: None }),
        Request::SignIn { agent, remote, mode, integration_id, method_id } => (vec![agent], Task::SignIn { remote, mode: mode.into(), integration_id, method_id }),
        Request::SwitchAccount { agent, remote, mode, credential_id } => (vec![agent], Task::SwitchAccount { remote, mode: mode.into(), credential_id }),
        Request::SignOut { agent, credential_id } => (vec![agent], Task::SignOut { credential_id }),
        Request::Update { agents, stampede } => (agents, Task::Prepare { connect: false, remote: false, mode: Mode::Auto, stampede }),
    };
    if agents.is_empty() || agents.iter().any(|agent| !supported(edition).contains(agent)) {
        return Err((StatusCode::BAD_REQUEST, "Choose a supported Agent.".into()));
    }
    if state.work.entries.borrow().is_empty() { report(&state, false).await; }
    let updating = matches!(task, Task::Prepare { connect: false, .. });
    let replacing = !updating && phase(&state.work.entries.borrow(), agents[0]) == Some("signingIn");
    if replacing {
        cancel(&state, agents[0]);
        let _ = state.work.entries.subscribe().wait_for(|entries| phase(entries, agents[0]).is_none()).await;
    }
    let Some(jobs) = queue(&state, agents) else {
        return Err((StatusCode::CONFLICT, "Stampede is updating. Try again once it restarts.".into()));
    };
    if jobs.is_empty() {
        if replacing { return Err((StatusCode::CONFLICT, "This Agent is already being set up.".into())); }
        return Ok(Json(state.work.entries.borrow().clone()));
    }
    let stampede = match &task {
        Task::Prepare { stampede: Some(version), .. }
            if state.origin.borrow().applicable(version, false, &[]) && state.work.request(version) => Some(version.clone()),
        _ => None,
    };
    let entries = state.work.entries.borrow().clone();
    tokio::spawn(async move {
        let mut failed = false;
        {
            let _guard = state.work.operation.read().await;
            for (agent, cancel) in jobs { failed |= !perform(&state, agent, &task, cancel).await; }
        }
        match stampede {
            Some(_) if failed => { state.work.stampede.send_replace(None); }
            Some(version) => finish(&state, version, false, &[], true).await,
            None => {}
        }
    });
    Ok(Json(entries))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_name_the_opencode_account_a_device_chose() {
        let request = serde_json::from_str(r#"{"action":"signOut","agent":"opencode","credentialId":"cred-1"}"#).unwrap();
        assert!(matches!(request, Request::SignOut { credential_id: Some(id), .. } if id == "cred-1"));
    }
}
