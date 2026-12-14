pub(crate) mod work;

use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    io,
    path::Path,
    process::{Command, Stdio},
    sync::Arc,
};

use serde::Serialize;

use crate::{
    AppState,
    config::{Agent, Config},
    holder::Owner,
    projects::Project,
    terminals::{Terminal, Terminals},
};

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub agent: Agent,
    pub name: &'static str,
    pub installed: bool,
    pub signed_in: Option<bool>,
    pub featured: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work: Option<work::Details>,
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum Step {
    Install,
    SignIn,
}

#[derive(clap::Args)]
pub struct SetupStepArgs {
    #[arg(long, value_enum)]
    agent: Agent,
    #[arg(long, value_enum)]
    step: Step,
    #[arg(last = true, required = true)]
    command: Vec<String>,
}

pub fn name(agent: Agent) -> &'static str {
    match agent {
        Agent::ClaudeCode => "Claude Code",
        Agent::Codex => "Codex",
        Agent::Copilot => "GitHub Copilot",
        Agent::Antigravity => "Google Antigravity",
        Agent::Opencode => "OpenCode",
    }
}

fn variable(env: &BTreeMap<String, String>, name: &str) -> Option<String> {
    env.get(name).cloned().or_else(|| env::var(name).ok())
}

pub fn program(agent: Agent, env: &BTreeMap<String, String>) -> String {
    let (variable_name, default) = match agent {
        Agent::ClaudeCode => return "claude".to_owned(),
        Agent::Codex => return "codex".to_owned(),
        Agent::Copilot => ("COPILOT_CLI_PATH", "copilot"),
        Agent::Antigravity => ("AGY_CLI_PATH", "agy"),
        Agent::Opencode => (crate::chats::opencode::PATH_VARIABLE, "opencode"),
    };
    variable(env, variable_name).unwrap_or_else(|| default.to_owned())
}

pub fn featured(agent: Agent) -> bool {
    matches!(agent, Agent::ClaudeCode | Agent::Codex)
}

pub fn install_command(agent: Agent) -> &'static str {
    #[cfg(unix)]
    match agent {
        Agent::ClaudeCode => "curl -fsSL https://claude.ai/install.sh | bash",
        Agent::Codex => "npm install --global --prefix ~/.local @openai/codex",
        Agent::Copilot => "curl -fsSL https://gh.io/copilot-install | bash",
        Agent::Antigravity => "curl -fsSL https://antigravity.google/cli/install.sh | bash",
        Agent::Opencode => crate::chats::opencode::INSTALL_COMMAND,
    }
    #[cfg(windows)]
    match agent {
        Agent::ClaudeCode => "irm https://claude.ai/install.ps1 | iex",
        Agent::Codex => "npm install -g @openai/codex",
        Agent::Copilot => "winget install GitHub.Copilot",
        Agent::Antigravity => "irm https://antigravity.google/cli/install.ps1 | iex",
        Agent::Opencode => crate::chats::opencode::INSTALL_COMMAND,
    }
}

/// The Agent's own sign-in; an empty list runs its interactive interface, where it signs in.
pub fn sign_in_arguments(agent: Agent) -> &'static [&'static str] {
    match agent {
        Agent::ClaudeCode => &["auth", "login"],
        Agent::Codex | Agent::Copilot => &["login"],
        Agent::Antigravity => &[],
        Agent::Opencode => &["auth", "login"],
    }
}

pub fn installed(agent: Agent, env: &BTreeMap<String, String>) -> bool {
    let path = env.get("PATH").map(String::as_str);
    let program = crate::programs::resolve(&program(agent, env), path);
    crate::install::available_in(&program.to_string_lossy(), path)
}

/// Asks the Agent itself, reading only its exit status, never its credentials.
pub fn signed_in(agent: Agent, program: &Path, env: &BTreeMap<String, String>) -> Option<bool> {
    let arguments: &[&str] = match agent {
        Agent::ClaudeCode => &["auth", "status"],
        Agent::Codex => &["login", "status"],
        Agent::Copilot | Agent::Antigravity | Agent::Opencode => return None,
    };
    Some(Command::new(program).args(arguments).envs(env).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .status().is_ok_and(|status| status.success()))
}

pub fn check(agent: Agent, env: &BTreeMap<String, String>) -> Entry {
    let installed = installed(agent, env);
    let resolved = crate::programs::resolve(&program(agent, env), env.get("PATH").map(String::as_str));
    Entry {
        agent,
        name: name(agent),
        installed,
        signed_in: if installed { signed_in(agent, &resolved, env) } else { None },
        work: None,
        featured: featured(agent),
    }
}

pub fn report(config: &Config) -> Vec<Entry> {
    Agent::ALL.map(|agent| check(agent, &config.rig_for(agent).env)).into()
}

pub async fn current(config: Arc<Config>) -> Vec<Entry> {
    tokio::task::spawn_blocking(move || report(&config)).await.unwrap_or_default()
}

pub async fn refresh(state: &AppState) -> Vec<Entry> {
    if state.cloud.is_none() { return work::report(state, false).await; }
    let config = state.config.borrow().clone();
    let entries = current(config).await;
    let _ = state.toolkit.send(entries.clone());
    entries
}

pub async fn open(terminals: &Arc<Terminals>, project: &Project, agent: Agent, step: Step, config: &Config) -> io::Result<Terminal> {
    let env = config.rig_for(agent).env;
    let (label, vendor): (String, Vec<OsString>) = match step {
        Step::Install => {
            let shell = crate::terminals::shell_command(None, install_command(agent), true)?;
            let shell = shell.as_std();
            (format!("Install {}", name(agent)), std::iter::once(shell.get_program()).chain(shell.get_args()).map(OsString::from).collect())
        }
        Step::SignIn => {
            let program = crate::programs::resolve(&program(agent, &env), env.get("PATH").map(String::as_str));
            (format!("Sign in to {}", name(agent)), std::iter::once(program.into_os_string()).chain(sign_in_arguments(agent).iter().map(OsString::from)).collect())
        }
    };
    let step = match step { Step::Install => "install", Step::SignIn => "sign-in" };
    let command = [crate::processes::executable()?.into_os_string(), "setup-step".into(), "--agent".into(), agent.name().into(), "--step".into(), step.into(), "--".into()]
        .into_iter().chain(vendor).collect();
    terminals.run(Owner::Project(project.id.clone()), Path::new(&project.path), label, command, &env, config.scrollback).await
}

/// Runs a vendor's command in a setup Terminal and exits, closing the Terminal, only once the step is done.
pub fn setup_step(args: SetupStepArgs) -> io::Result<()> {
    let name = name(args.agent);
    let unfinished = if matches!((args.step, args.agent), (Step::Install, Agent::Codex)) && !crate::install::available_in("npm", None) {
        format!("{name} installs with npm, which comes with Node.js. Install Node.js from https://nodejs.org, then click Install again.")
    } else {
        let status = Command::new(&args.command[0]).args(&args.command[1..]).status();
        if let Err(error) = &status {
            println!("Cannot start {}: {error}", args.command[0]);
        }
        match args.step {
            Step::Install if status.as_ref().is_ok_and(|status| status.success()) && installed(args.agent, &BTreeMap::new()) => return Ok(()),
            Step::Install => format!("{name} did not install. The messages above say why."),
            // Ask the program that signed in: a Windows Terminal's PATH comes from the registry, not from Stampede.
            Step::SignIn => match status.is_ok().then(|| signed_in(args.agent, Path::new(&args.command[0]), &BTreeMap::new())).flatten() {
                Some(true) => return Ok(()),
                Some(false) => format!("{name} is not signed in yet. You can try Sign in again."),
                None => format!("Stampede cannot check whether {name} is signed in."),
            },
        }
    };
    println!("\r\n{unfinished} Press Enter to close this Tab.");
    io::stdin().read_line(&mut String::new())?;
    Ok(())
}
