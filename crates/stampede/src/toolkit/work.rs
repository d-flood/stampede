use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use axum::{Json, extract::State, http::StatusCode};
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::{process::Command, sync::watch, time::{Instant, sleep_until, timeout}};

use super::{Entry, name, program};
use crate::{AppState, chats, config::{self, Agent, Config, Edition, Rig}, files::Failure, origin, programs, release::State as Stage};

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
    unchecked: bool,
    #[serde(skip)]
    checked: Option<Instant>,
}

#[derive(Default)]
pub struct Setup {
    entries: watch::Sender<Vec<Entry>>,
    operation: tokio::sync::Mutex<()>,
    stampede: watch::Sender<Option<(String, Stage)>>,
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
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
pub enum Request {
    Check,
    Connect { agent: Agent },
    Update { agents: Vec<Agent>, stampede: Option<String> },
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

async fn signed_in(agent: Agent, program: &Path, env: &Env) -> Option<bool> {
    let args = match agent {
        Agent::ClaudeCode => ["auth", "status"],
        Agent::Codex => ["login", "status"],
        Agent::Antigravity => ["login", "--status"],
        _ => return None,
    };
    match timeout(PROBE, command(program, env).args(args).status()).await.ok()?.ok()?.code()? {
        0 => Some(true),
        1 => Some(false),
        _ => None,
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

async fn inspect(agent: Agent, config: &Config, data: &Path, previous: &[Entry], force: bool) -> Entry {
    let env = config.rig_for(agent).env;
    let work = config.edition == Edition::Work;
    let prior = previous.iter().find(|entry| entry.agent == agent);
    let mut details = prior.and_then(|entry| entry.work.clone()).unwrap_or_default();
    details.configured = config.rigs.iter().any(|rig| rig.agent == agent);
    let installed = super::installed(agent, &env);
    let mut signed = None;
    if installed {
        let program = executable(agent, &env);
        let current = version(&program, &env).await;
        let old = agent == Agent::Antigravity && current.as_ref().is_some_and(|v| v < &Version::new(1, 5, 28));
        let changed = details.version != current.as_ref().map(ToString::to_string);
        details.version = current.as_ref().map(ToString::to_string);
        let check = force || config.update_check && (changed || details.checked.is_none_or(|last| last.elapsed() >= origin::EVERY));
        let (status, newest) = tokio::join!(
            async { if old { None } else { signed_in(agent, &program, &env).await } },
            async { if check && current.is_some() { latest(agent, &env).await } else { None } }
        );
        signed = status;
        if prior.is_some_and(|entry| !entry.installed || signed == Some(true) && entry.signed_in != signed) {
            details.error = None;
        }
        if check {
            details.checked = Some(Instant::now());
            details.unchecked = newest.is_none();
            if newest.is_some() || changed {
                details.update = newest.filter(|v| Some(v) > current.as_ref()).map(|v| v.to_string());
            }
        }
        if let Some(target) = details.update.as_deref().and_then(|v| Version::parse(v).ok())
            && current.as_ref().is_some_and(|v| v >= &target) {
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
        details = Details { configured: details.configured, error: details.error, ..Details::default() };
    }
    Entry { agent, name: name(agent), installed, signed_in: signed, featured: work || super::featured(agent), work: Some(details) }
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

/// Queues those of `agents` not already queued, unless Stampede's restart is about to lose them.
fn queue(state: &AppState, agents: &mut Vec<Agent>) -> bool {
    state.work.entries.send_if_modified(|entries| {
        if matches!(&*state.work.stampede.borrow(), Some((_, Stage::Starting))) { return false; }
        agents.retain(|&agent| phase(entries, agent).is_none());
        mark(entries, agents, "queued");
        let _ = state.toolkit.send(entries.clone());
        true
    })
}

async fn refresh(state: &AppState, force: bool) -> Vec<Entry> {
    let config = state.config.borrow().clone();
    let previous = state.work.entries.borrow().clone();
    let mut entries = futures_util::future::join_all(supported(config.edition).iter().map(|&agent| inspect(agent, &config, state.chats.data_dir(), &previous, force))).await;
    publish(state, |current| {
        // An Agent may have been queued while the others were inspected.
        for entry in &mut entries {
            entry.work.as_mut().unwrap().phase = phase(current, entry.agent);
        }
        *current = entries;
    });
    state.work.entries.borrow().clone()
}

pub async fn report(state: &AppState, force: bool) -> Vec<Entry> {
    let Ok(_guard) = state.work.operation.try_lock() else {
        let entries = state.work.entries.borrow().clone();
        if !entries.is_empty() { return entries; }
        let _guard = state.work.operation.lock().await;
        return state.work.entries.borrow().clone();
    };
    refresh(state, force).await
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
                    if config.update_check { report(&state, true).await; }
                    due = Instant::now() + origin::EVERY;
                }
            }
        }
    });
}

async fn execute(cmd: &mut Command) -> bool {
    matches!(timeout(SETUP, cmd.status()).await, Ok(Ok(status)) if status.success())
}

async fn install(agent: Agent, env: &Env) -> bool {
    #[cfg(unix)]
    let mut cmd = {
        let script = match agent {
            Agent::Codex => "curl -fsSL https://chatgpt.com/codex/install.sh | sh",
            _ => super::install_command(agent),
        };
        let mut cmd = command(Path::new("/bin/bash"), env);
        cmd.args(["-o", "pipefail", "-c", script]);
        cmd
    };
    #[cfg(windows)]
    let mut cmd = {
        let script = match agent {
            Agent::Codex => "irm https://chatgpt.com/codex/install.ps1 | iex",
            _ => super::install_command(agent),
        };
        let mut cmd = command(Path::new("powershell.exe"), env);
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", script]);
        cmd
    };
    execute(cmd.env("CODEX_NON_INTERACTIVE", "1")).await
}

fn mark(entries: &mut [Entry], agents: &[Agent], phase: &'static str) {
    for entry in entries.iter_mut().filter(|entry| agents.contains(&entry.agent)) {
        let details = entry.work.as_mut().unwrap();
        details.phase = Some(phase);
        details.error = None;
    }
}

/// Inspects `agent` again and publishes what it finds, in `phase` and with `error`.
async fn settle(state: &AppState, agent: Agent, phase: Option<&'static str>, error: Option<&str>) -> Entry {
    let config = state.config.borrow().clone();
    let previous = state.work.entries.borrow().clone();
    let mut checked = inspect(agent, &config, state.chats.data_dir(), &previous, false).await;
    let details = checked.work.as_mut().unwrap();
    details.phase = phase;
    details.error = error.map(str::to_owned);
    publish(state, |entries| if let Some(entry) = entries.iter_mut().find(|entry| entry.agent == agent) {
        *entry = checked.clone();
    });
    checked
}

async fn prepare(state: &AppState, agent: Agent, connect: bool) -> Result<(), &'static str> {
    let progress = |phase| publish(state, |entries| mark(entries, &[agent], phase));
    progress("checking");
    let Entry { installed, work, .. } = settle(state, agent, Some("checking"), None).await;
    let target = work.and_then(|details| details.update);
    if !connect && target.is_none() { return Ok(()); }
    let env = state.config.borrow().rig_for(agent).env;
    if !installed {
        if !connect { return Err("This Agent is no longer installed."); }
        progress("installing");
        let finished = install(agent, &env).await;
        if !super::installed(agent, &env) {
            return Err(if finished {
                "The installer finished, but Stampede couldn’t find the Agent. Check where it was installed and try again."
            } else {
                "Installation didn’t finish. Try again or install the Agent directly."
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
            return Err("Update this Agent in its desktop app, then check again.");
        }
        let target = Version::parse(&target).map_err(|_| "Check for updates again.")?;
        if !execute(command(&path, &env).env("CODEX_NON_INTERACTIVE", "1").arg("update")).await
            || version(&executable(agent, &env), &env).await.is_none_or(|installed| installed < target) {
            return Err("The update didn’t finish. Try again or check how this Agent was installed.");
        }
    }
    if !connect { return Ok(()); }
    let path = executable(agent, &env);
    if signed_in(agent, &path, &env).await != Some(true) {
        progress("signingIn");
        if agent == Agent::Codex {
            let _ = timeout(SETUP, chats::codex::login(&env)).await;
        } else {
            let args = if agent == Agent::Antigravity { &["login"][..] } else { super::sign_in_arguments(agent) };
            execute(command(&path, &env).args(args)).await;
        }
        if signed_in(agent, &path, &env).await != Some(true) {
            return Err("Sign-in didn’t finish. Try again on the computer running Stampede Work.");
        }
    }
    if !state.config.borrow().rigs.iter().any(|rig| rig.agent == agent) {
        let file = state.config_path.clone();
        tokio::task::spawn_blocking(move || config::write_rig(&file, None, Rig::starter(agent))).await
            .ok().and_then(Result::ok).ok_or("Signed in. Create a Rig in Settings to start a Chat.")?;
        let mut config = state.config.clone();
        timeout(PROBE, config.wait_for(|config| config.rigs.iter().any(|rig| rig.agent == agent))).await
            .ok().and_then(Result::ok).ok_or("Signed in. Reopen Stampede Work to load your new Rig.")?;
    }
    Ok(())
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
        let guard = state.work.operation.lock().await;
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

pub async fn run(State(state): State<AppState>, Json(request): Json<Request>) -> Result<Json<Vec<Entry>>, Failure> {
    let edition = state.config.borrow().edition;
    let (mut agents, connect, stampede) = match request {
        Request::Check => return Ok(Json(report(&state, true).await)),
        Request::Connect { agent } if edition == Edition::Work => (vec![agent], true, None),
        Request::Connect { .. } => return Err((StatusCode::FORBIDDEN, "Setup is available in Stampede Work.".into())),
        Request::Update { agents, stampede } => (agents, false, stampede),
    };
    if agents.is_empty() || agents.iter().any(|agent| !supported(edition).contains(agent)) {
        return Err((StatusCode::BAD_REQUEST, "Choose a supported Agent.".into()));
    }
    if state.work.entries.borrow().is_empty() { report(&state, false).await; }
    // Nothing from here to the spawn may await: a request dropped in between would leave its Agents queued for good.
    if !queue(&state, &mut agents) {
        return Err((StatusCode::CONFLICT, "Stampede is updating. Try again once it restarts.".into()));
    }
    let stampede = stampede.filter(|version| state.origin.borrow().applicable(version, false, &[]) && state.work.request(version));
    let entries = state.work.entries.borrow().clone();
    tokio::spawn(async move {
        let mut failed = false;
        {
            let _guard = state.work.operation.lock().await;
            for agent in agents {
                let error = prepare(&state, agent, connect).await.err();
                failed |= error.is_some();
                settle(&state, agent, None, error).await;
            }
        }
        match stampede {
            Some(_) if failed => { state.work.stampede.send_replace(None); }
            Some(version) => finish(&state, version, false, &[], true).await,
            None => {}
        }
    });
    Ok(Json(entries))
}
