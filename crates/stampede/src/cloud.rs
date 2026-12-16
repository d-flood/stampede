use std::{io::ErrorKind, net::{Ipv4Addr, TcpListener}, path::Path, process::{Output, Stdio}, time::Duration};

use axum::{Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{io::{self, AsyncWriteExt}, net::TcpStream, process::{Child, Command}, time::{Instant, sleep, timeout}};

use crate::{cloud_setup::quote, config, files};

pub(crate) const HOLDS_ONE_WORKTREE: &str = "A Cloud Host holds one worktree and nothing else.";
pub(crate) const SETTINGS_FROM_HOME: &str = "Settings come from the Home Host.";

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    Sprite,
}

const SSH_OPTIONS: [&str; 6] = ["-o", "BatchMode=yes", "-o", "ConnectTimeout=15", "-o", "ControlPath=none"];
/// Passed to git with `-c` by commands that use a `Sprite::git_remote`.
pub const GIT_SSH: &str = "core.sshCommand=ssh -o BatchMode=yes -o ConnectTimeout=15 -o ControlPath=none";

#[derive(Debug, Deserialize)]
pub struct Listed {
    pub name: String,
    #[serde(rename = "created_at")]
    pub created: String,
    status: String,
}

#[derive(Deserialize)]
struct Listing {
    sprites: Vec<Listed>,
    next_continuation_token: Option<String>,
}

pub(crate) fn available_on_host() -> Result<(), String> {
    if cfg!(windows) { Err("Cloud Hosts are not available on this Host".to_owned()) } else { Ok(()) }
}

fn command(program: &str) -> Command {
    let mut command = Command::new(program);
    command.args(SSH_OPTIONS).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    command
}

fn cannot_run(error: io::Error) -> String {
    if error.kind() == ErrorKind::NotFound { "ssh is not installed".to_owned() } else { error.to_string() }
}

fn message(output: &Output) -> String {
    let bytes = if output.stderr.is_empty() { &output.stdout } else { &output.stderr };
    String::from_utf8_lossy(bytes).trim_end().to_owned()
}

pub(crate) fn checked(output: Output) -> Result<Output, String> {
    if output.status.success() { Ok(output) } else { Err(message(&output)) }
}

/// Why a control-plane command failed: the code Fly gave, if it answered, and a message.
struct Failure {
    code: Option<String>,
    message: String,
}

impl Failure {
    fn read(output: &Output) -> Self {
        let last = String::from_utf8_lossy(&output.stdout).lines().last().and_then(|line| serde_json::from_str::<Value>(line).ok()).unwrap_or_default();
        let nested = &last["error"];
        let text = |value: &Value| value.as_str().map(str::to_owned);
        Self {
            code: text(&nested["code"]).or_else(|| text(&last["code"])),
            message: text(&nested["message"]).or_else(|| text(nested)).unwrap_or_else(|| message(output)),
        }
    }
}

/// A Fly.io organization, whose Sprites are reached over SSH with a key the user approved for it.
#[derive(Clone)]
pub struct Organization(String);

impl Organization {
    pub fn new(slug: &str) -> Self { Self(slug.to_owned()) }

    pub fn sprite(&self, name: &str) -> Sprite {
        Sprite(format!("{name}--default--{}@sprites.dev", self.0))
    }

    async fn control(&self, line: &str) -> Result<String, Failure> {
        let failed = |message| Failure { code: None, message };
        available_on_host().map_err(failed)?;
        let output = command("ssh").args(["-T", &format!("{}@sprites.dev", self.0), line]).output().await.map_err(|error| failed(cannot_run(error)))?;
        if output.status.success() { Ok(String::from_utf8_lossy(&output.stdout).into_owned()) } else { Err(Failure::read(&output)) }
    }

    pub async fn list(&self) -> Result<Vec<Listed>, String> {
        let mut sprites = Vec::new();
        let mut line = "sprite list".to_owned();
        loop {
            let page = self.control(&line).await.map_err(|failure| failure.message)?;
            let page: Listing = serde_json::from_str(&page).map_err(|error| format!("Cannot read the list of Sprites: {error}"))?;
            sprites.extend(page.sprites.into_iter().filter(|sprite| sprite.status != "deleting"));
            let Some(token) = page.next_continuation_token else { return Ok(sprites) };
            line = format!("sprite list {}", quote(&token));
        }
    }

    pub async fn gone(&self, name: &str) -> bool {
        self.control(&format!("sprite get {name}")).await.is_err_and(|failure| failure.code.as_deref() == Some("not_found"))
    }

    pub async fn create(&self, name: &str) -> Result<(), String> {
        // Fly can't suspend a Sprite with more memory, and bills up to this only for what is used.
        self.control(&format!("sprite create {name} --max-ram-gb 16")).await.map(drop).map_err(|failure| failure.message)
    }

    pub async fn destroy(&self, name: &str) -> Result<(), String> {
        self.control(&format!("sprite delete {name}")).await.map(drop).map_err(|failure| failure.message)
    }
}

/// One Sprite, by its SSH address.
pub struct Sprite(String);

impl Sprite {
    pub async fn exec(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<Output, String> {
        available_on_host()?;
        let line = args.iter().map(|arg| quote(arg)).collect::<Vec<_>>().join(" ");
        let mut child = command("ssh").args(["-T", &self.0, &line]).stdin(Stdio::piped()).spawn().map_err(cannot_run)?;
        let mut pipe = child.stdin.take().unwrap();
        let write = async move {
            if let Some(input) = stdin {
                let _ = pipe.write_all(input).await;
            }
        };
        let (_, output) = tokio::join!(write, child.wait_with_output());
        output.map_err(|error| error.to_string())
    }

    /// Runs a command that must succeed, giving its trimmed output.
    pub async fn run(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<String, String> {
        let output = checked(self.exec(args, stdin).await?)?;
        Ok(String::from_utf8_lossy(&output.stdout).trim_end().to_owned())
    }

    pub async fn push(&self, local: &Path, remote: &str) -> Result<(), String> {
        available_on_host()?;
        checked(command("scp").arg("-q").arg(local).arg(format!("{}:{remote}", self.0)).output().await.map_err(cannot_run)?).map(drop)
    }

    pub async fn forward(&self, remote_port: u16) -> Result<Forward, String> {
        available_on_host()?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|error| error.to_string())?;
        let port = listener.local_addr().map_err(|error| error.to_string())?.port();
        drop(listener);
        let mut child = command("ssh").args(["-N", "-o", "ExitOnForwardFailure=yes", "-L", &format!("127.0.0.1:{port}:127.0.0.1:{remote_port}"), &self.0])
            .spawn().map_err(cannot_run)?;
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if child.try_wait().map_err(|error| error.to_string())?.is_some() {
                let output = child.wait_with_output().await.map_err(|error| error.to_string())?;
                return Err(message(&output));
            }
            if TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.is_ok() {
                let mut stdout = child.stdout.take().unwrap();
                let mut stderr = child.stderr.take().unwrap();
                tokio::spawn(async move {
                    let (mut out, mut err) = (io::sink(), io::sink());
                    let _ = tokio::join!(io::copy(&mut stdout, &mut out), io::copy(&mut stderr, &mut err));
                });
                return Ok(Forward { port, _child: child });
            }
            if Instant::now() >= deadline {
                return Err("ssh did not listen".to_owned());
            }
            sleep(Duration::from_millis(25)).await;
        }
    }

    /// The git remote for the repository at `path` there.
    pub fn git_remote(&self, path: &str) -> String {
        // Sprites check out whatever is pushed to a path that doesn't end in .git.
        format!("{}:{path}/.git", self.0)
    }
}

pub struct Forward {
    pub port: u16,
    _child: Child,
}

impl Forward {
    pub fn running(&mut self) -> bool {
        matches!(self._child.try_wait(), Ok(None))
    }
}

pub(crate) async fn status(State(state): State<crate::AppState>) -> Json<Value> {
    if let Err(reason) = available_on_host() { return Json(json!({ "access": "unavailable", "reason": reason })); }
    let organization = state.config.borrow().fly_organization.clone();
    let mut status = match &organization {
        None => json!({ "access": "unset" }),
        Some(slug) => match Organization::new(slug).list().await {
            Ok(_) => json!({ "access": "ready", "organization": slug }),
            Err(reason) => json!({ "access": "refused", "organization": slug, "reason": reason }),
        },
    };
    status["claudeToken"] = json!(crate::cloud_logins::Logins::read(&state.logins.data).is_ok_and(|logins| logins.claude.is_some()));
    Json(status)
}

pub(crate) async fn set_organization(State(mut state): State<crate::AppState>, Json(organization): Json<Option<String>>) -> Result<Json<Value>, files::Failure> {
    let internal = |error: String| (StatusCode::INTERNAL_SERVER_ERROR, error);
    let organization = organization.map(|slug| slug.trim().to_owned()).filter(|slug| !slug.is_empty());
    if state.config.borrow().fly_organization != organization {
        if state.cloud_hosts.any() {
            return Err((StatusCode::CONFLICT, "Delete this Host's Cloud Host worktrees before changing the organization.".to_owned()));
        }
        let (path, slug) = (state.config_path.clone(), organization.clone());
        tokio::task::spawn_blocking(move || config::write_fly_organization(&path, slug.as_deref())).await
            .map_err(|error| internal(error.to_string()))?.map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
        timeout(Duration::from_secs(5), state.config.wait_for(|config| config.fly_organization == organization)).await
            .map_err(|_| internal("The organization did not load.".to_owned()))?.map_err(|error| internal(error.to_string()))?;
    }
    Ok(status(State(state)).await)
}
