use std::{collections::BTreeMap, io, path::Path, process::Stdio, time::Duration};

use axum::{Json, extract::{Query, State}, http::StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{io::AsyncWriteExt, process::Command};

use crate::{AppState, chats::{Choice, antigravity, claude, codex, copilot, opencode}, config::{self, Agent, AgentSettings, Rig}, files::Failure};

#[derive(Deserialize)]
pub struct Selection {
    agent: Agent,
    rig: Option<String>,
}

pub async fn options(State(state): State<AppState>, Query(selection): Query<Selection>) -> Result<Json<Value>, Failure> {
    let (env, settings) = {
        let config = state.config.borrow();
        match selection.rig.as_ref().and_then(|name| config.rigs.iter().find(|rig| rig.name == *name && rig.agent == selection.agent)) {
            Some(rig) => (rig.env.clone(), rig.settings()),
            None => (config.rig_for(selection.agent).env, AgentSettings::default()),
        }
    };
    let (models, settings) = offered(state.chats.data_dir(), selection.agent, &env, &settings).await
        .map_err(|error| (if error.kind() == io::ErrorKind::TimedOut { StatusCode::GATEWAY_TIMEOUT } else { StatusCode::BAD_GATEWAY }, error.to_string()))?;
    let available = state.config.borrow().available_modes(selection.agent);
    let modes: Vec<Choice> = selection.agent.modes().iter().filter(|mode| available.contains(mode)).map(|mode| Choice::mode(mode)).collect();
    Ok(Json(json!({ "models": models, "modes": modes, "settings": settings })))
}

/// A model an Agent offers, with what can be chosen for it.
#[derive(Serialize)]
pub struct ModelOption {
    #[serde(flatten)]
    pub choice: Choice,
    pub efforts: Vec<String>,
    speeds: Vec<Choice>,
    ultracode: bool,
}

/// The models an Agent offers under `env`, and what `settings` resolve to there.
pub async fn offered(data_dir: &Path, agent: Agent, env: &BTreeMap<String, String>, settings: &AgentSettings) -> io::Result<(Vec<ModelOption>, AgentSettings)> {
    let cwd = crate::home();
    let (listed, settings) = tokio::time::timeout(Duration::from_secs(15), async {
        match agent {
            Agent::ClaudeCode => claude::options(&cwd, env, settings).await,
            Agent::Codex => codex::options(&cwd, env, settings).await,
            Agent::Copilot => copilot::options(&cwd, env, settings).await,
            Agent::Antigravity => antigravity::options(&cwd, env, settings).await,
            Agent::Opencode => opencode::options(data_dir, &cwd, env, settings).await,
        }
    }).await.map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "Provider took too long to list models. Try again."))??;
    let models = listed.iter().filter_map(|model| {
        let (choice, efforts, speeds) = match agent {
            Agent::ClaudeCode => (
                claude::model_choice(&listed, model)?,
                model["supportedEffortLevels"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>(),
                claude::speeds(model),
            ),
            Agent::Codex => (
                codex::model_choice(model)?,
                codex::efforts(model).collect(),
                codex::speeds(model),
            ),
            Agent::Copilot => (
                copilot::model_choice(model)?,
                copilot::efforts(model),
                Vec::new(),
            ),
            Agent::Antigravity => (
                antigravity::model_choice(model)?,
                model["efforts"].as_array().into_iter().flatten().filter_map(Value::as_str).collect(),
                Vec::new(),
            ),
            Agent::Opencode => (opencode::model_choice(model)?, opencode::efforts(model), opencode::speeds(model)),
        };
        let ultracode = agent == Agent::ClaudeCode && efforts.contains(&"xhigh");
        Some(ModelOption { choice, efforts: efforts.into_iter().map(str::to_owned).collect(), speeds, ultracode })
    }).collect();
    Ok((models, settings))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Save {
    original: Option<String>,
    name: String,
    agent: Agent,
    model: Option<String>,
    effort: Option<String>,
    speed: Option<String>,
    ultracode: Option<String>,
    mode: String,
    #[serde(default)]
    disabled_tools: Vec<String>,
}

pub async fn save(State(state): State<AppState>, Json(mut save): Json<Save>) -> Result<Json<Vec<Rig>>, Failure> {
    let mut configured = state.config.clone();
    save.name = save.name.trim().to_owned();
    let original = save.original.clone();
    let name = save.name.clone();
    let rigs = tokio::task::spawn_blocking(move || {
        let rig = Rig { name: save.name, agent: save.agent, env: Default::default(), shortcut: None, model: save.model, effort: save.effort, speed: save.speed, ultracode: save.ultracode, mode: Some(save.mode), disabled_tools: save.disabled_tools };
        config::write_rig(&state.config_path, save.original.as_deref(), rig)
    }).await.map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
    tokio::time::timeout(Duration::from_secs(2), configured.wait_for(|config| config.rigs == rigs))
        .await.map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Rig saved, but configuration did not reload".to_owned()))?
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    if let Some(original) = original.filter(|original| *original != name) {
        state.chats.rename_rig(&original, &name)
            .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
        state.assistants.rename_rig(original.clone(), name.clone()).await
            .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
        state.automations.rename_rig(original.clone(), name.clone()).await?;
        state.epics.rename_rig(&original, &name)
            .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error))?;
    }
    Ok(Json(rigs))
}

pub async fn reorder(State(state): State<AppState>, Json(order): Json<Vec<String>>) -> Result<Json<Vec<Rig>>, Failure> {
    let mut configured = state.config.clone();
    let rigs = tokio::task::spawn_blocking(move || config::reorder_rigs(&state.config_path, &order))
        .await.map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
    tokio::time::timeout(Duration::from_secs(2), configured.wait_for(|config| config.rigs == rigs))
        .await.map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Rig order saved, but configuration did not reload".to_owned()))?
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok(Json(rigs))
}

pub async fn delete(State(state): State<AppState>, Json(name): Json<String>) -> Result<Json<Vec<Rig>>, Failure> {
    let mut configured = state.config.clone();
    let rigs = tokio::task::spawn_blocking(move || config::delete_rig(&state.config_path, &name))
        .await.map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
    tokio::time::timeout(Duration::from_secs(2), configured.wait_for(|config| config.rigs == rigs))
        .await.map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Rig deleted, but configuration did not reload".to_owned()))?
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok(Json(rigs))
}

/// Asks a Rig one question with no tools, MCP servers, settings or instruction files, so it reads only the prompt.
/// Codex offers no way to skip its AGENTS.md files.
pub async fn ask(data_dir: &Path, cwd: &Path, rig: &Rig, prompt: &str) -> io::Result<String> {
    let answer = ask_agent(data_dir, cwd, rig.agent, &rig.env, &rig.settings(), prompt).await
        .map_err(|error| io::Error::other(format!("{} failed: {error}", rig.name)))?;
    if answer.is_empty() {
        return Err(io::Error::other(format!("{} ended without an answer.", rig.name)));
    }
    Ok(answer)
}

pub(crate) async fn ask_agent(data_dir: &Path, cwd: &Path, agent: Agent, env: &BTreeMap<String, String>, settings: &AgentSettings, prompt: &str) -> io::Result<String> {
    match agent {
        Agent::ClaudeCode => claude::ask(cwd, env, settings.model.as_deref(), settings.effort.as_deref(), prompt).await,
        Agent::Codex => {
            let mut command = Command::new(crate::programs::resolve("codex", env.get("PATH").map(String::as_str)));
            command.args(["exec", "--ephemeral", "--skip-git-repo-check", "--ignore-user-config", "--ignore-rules", "--sandbox", "read-only",
                "--disable", "shell_tool", "--disable", "apps", "--disable", "browser_use", "--disable", "computer_use", "--disable", "image_generation",
                "--config", "web_search=\"disabled\""]);
            command.args(settings.model.iter().flat_map(|model| ["--model", model]));
            command.args(settings.effort.iter().flat_map(|effort| ["--config".to_owned(), format!("model_reasoning_effort=\"{effort}\"")]));
            command.arg("-");
            once(command, env, cwd, prompt).await
        }
        Agent::Copilot => {
            let mut command = Command::new(crate::programs::resolve("copilot", env.get("PATH").map(String::as_str)));
            command.args(["--silent", "--no-custom-instructions", "--available-tools=none", "--disable-builtin-mcps", "--no-ask-user"]);
            if settings.model.as_deref() == Some(copilot::FUSION) {
                let tier = copilot::fusion_cli_tier(cwd, env, settings).await?;
                command.args(["--model", "auto", "--auto-tier", &tier]);
            } else {
                command.args(settings.model.iter().flat_map(|model| ["--model", model]));
                command.args(settings.effort.iter().flat_map(|effort| ["--reasoning-effort", effort]));
            }
            once(command, env, cwd, prompt).await
        }
        Agent::Antigravity => antigravity::ask(env, settings.model.as_deref(), settings.effort.as_deref(), prompt).await,
        Agent::Opencode => opencode::ask(data_dir, cwd, env, settings, prompt).await,
    }
}

/// Runs a command that reads one prompt on stdin and prints only its answer.
async fn once(mut command: Command, env: &BTreeMap<String, String>, cwd: &Path, prompt: &str) -> io::Result<String> {
    let mut child = command.envs(env).current_dir(cwd)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .kill_on_drop(true).spawn()?;
    let mut stdin = child.stdin.take().unwrap();
    let write = async move {
        let _ = stdin.write_all(prompt.as_bytes()).await;
    };
    let ((), output) = tokio::join!(write, child.wait_with_output());
    let output = output?;
    let answer = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if output.status.success() {
        return Ok(answer);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(io::Error::other([stderr.trim(), answer.as_str()].into_iter().find(|text| !text.is_empty()).unwrap_or("no output").to_owned()))
}
