use std::{
    collections::{BTreeMap, VecDeque},
    env,
    path::Path,
    process::Stdio,
    time::Duration,
};

use serde_json::Value;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    sync::{mpsc, watch},
    time::{Instant, sleep, timeout},
};

use super::{Account, AuthPrompt, Integration, IntegrationAccount};
use crate::{chats, config::Agent, processes};

type Env = BTreeMap<String, String>;

const MAX_DETAIL_BYTES: usize = 16 * 1024;
const MAX_DETAIL_LINES: usize = 80;
const AUTH_TIMEOUT: Duration = Duration::from_secs(300);
const LOGOUT_TIMEOUT: Duration = Duration::from_secs(15);
const REPORT_INTERVAL: Duration = Duration::from_millis(300);
const END_GRACE: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Auto,
    Browser,
    Code,
}

#[derive(Clone, Debug)]
pub(crate) struct CommandFailure {
    pub summary: String,
    pub detail: Option<String>,
}

/// Bounded, ANSI-stripped tail of combined command output for error diagnostics.
#[derive(Default)]
pub(crate) struct OutputBuffer {
    lines: VecDeque<String>,
    bytes: usize,
    partial: String,
}

impl OutputBuffer {
    pub fn push_chunk(&mut self, chunk: &str) -> Vec<String> {
        let mut completed = Vec::new();
        for ch in chunk.chars() {
            match ch {
                '\n' => {
                    let line = clean_line(&std::mem::take(&mut self.partial));
                    if !line.is_empty() {
                        self.push_line(line.clone());
                        completed.push(line);
                    }
                }
                '\r' => {
                    let line = clean_line(&std::mem::take(&mut self.partial));
                    if !line.is_empty() {
                        self.push_line(line.clone());
                        completed.push(line);
                    }
                }
                _ => self.partial.push(ch),
            }
        }
        completed
    }

    pub fn partial_clean(&self) -> String {
        clean_line(&self.partial)
    }

    pub fn finish(&mut self) {
        let tail = clean_line(&std::mem::take(&mut self.partial));
        if !tail.is_empty() {
            self.push_line(tail);
        }
    }

    fn push_line(&mut self, line: String) {
        self.bytes += line.len() + 1;
        self.lines.push_back(line);
        while self.lines.len() > MAX_DETAIL_LINES || self.bytes > MAX_DETAIL_BYTES {
            let Some(removed) = self.lines.pop_front() else { break };
            self.bytes = self.bytes.saturating_sub(removed.len() + 1);
        }
    }

    pub fn detail(&self) -> Option<String> {
        if self.lines.is_empty() {
            return None;
        }
        let joined = self.lines.iter().cloned().collect::<Vec<_>>().join("\n");
        (!joined.trim().is_empty()).then_some(joined)
    }

    pub fn summarize(&self, fallback: &str) -> String {
        for line in self.lines.iter().rev() {
            if let Some(reason) = extract_error_line(line) {
                return truncate(&reason, 220);
            }
        }
        if let Some(last) = self.lines.iter().rev().find(|line| !is_noise_line(line)) {
            return truncate(&strip_glog_prefix(last), 220);
        }
        fallback.to_owned()
    }
}

pub(crate) fn clean_line(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\x07' {
                            break;
                        }
                        if next == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        if ch == '\t' || !ch.is_control() {
            out.push(ch);
        }
    }
    out.trim().to_owned()
}

fn strip_glog_prefix(line: &str) -> String {
    // Matches Go glog lines like `E1226 09:36:17.113027       1 unified_oauth.go:278] message`
    if matches!(line.as_bytes().first(), Some(b'I' | b'W' | b'E' | b'F'))
        && line.len() > 20
        && line.as_bytes()[1..5].iter().all(u8::is_ascii_digit)
        && let Some((_, rest)) = line.split_once("] ")
    {
        return rest.trim().to_owned();
    }
    line.trim().to_owned()
}

fn extract_error_line(line: &str) -> Option<String> {
    let stripped = strip_glog_prefix(line);
    let lower = stripped.to_ascii_lowercase();
    for prefix in ["error:", "fatal:", "security halt:", "write error:", "extraction error:", "[error]"] {
        if lower.starts_with(prefix) {
            let rest = stripped[prefix.len()..].trim();
            return Some(if rest.is_empty() { stripped } else { rest.to_owned() });
        }
    }
    None
}

fn is_noise_line(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.is_empty()
        || trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("Open this URL")
        || trimmed.starts_with("If the browser")
        || trimmed.starts_with("Paste the authorization")
        || trimmed.starts_with("Waiting for")
}

fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Whether this Host appears to have a local graphical desktop that can open a browser window.
pub(crate) fn host_has_display() -> bool {
    if env::var_os("SSH_CONNECTION").is_some() || env::var_os("SSH_CLIENT").is_some() || env::var_os("SSH_TTY").is_some() {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        env::var_os("DISPLAY").is_some() || env::var_os("WAYLAND_DISPLAY").is_some()
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}

pub(crate) fn use_code_flow(remote: bool, mode: Mode) -> bool {
    match mode {
        Mode::Code => true,
        Mode::Browser => false,
        Mode::Auto => remote || !host_has_display(),
    }
}

/// Resolves once `cancel` is set, including when it already was.
pub(crate) async fn cancelled(cancel: &mut watch::Receiver<bool>) {
    if cancel.wait_for(|cancelled| *cancelled).await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// Runs a non-interactive command, reporting its latest line of output as it goes and keeping a bounded tail for diagnostics.
pub(crate) async fn run_captured(
    command: &mut Command,
    limit: Duration,
    fallback: &str,
    cancel: &mut watch::Receiver<bool>,
    mut on_line: impl FnMut(String),
) -> Result<(), CommandFailure> {
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let mut child = processes::spawn_grouped_async(command, processes::Group::WithoutTerminal).map_err(|error| CommandFailure {
        summary: format!("Could not start command: {error}"),
        detail: None,
    })?;
    let pid = child.id();
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    if let Some(out) = child.stdout.take() {
        tokio::spawn(pump_stream(out, tx.clone()));
    }
    if let Some(err) = child.stderr.take() {
        tokio::spawn(pump_stream(err, tx.clone()));
    }
    drop(tx);

    let mut buffer = OutputBuffer::default();
    let mut latest = None;
    let mut open = true;
    let mut report = tokio::time::interval(REPORT_INTERVAL);
    let deadline = Instant::now() + limit;
    let status = loop {
        tokio::select! {
            chunk = rx.recv(), if open => match chunk {
                Some(chunk) => latest = buffer.push_chunk(&chunk).into_iter().rfind(|line| line.contains(char::is_alphanumeric)).or(latest),
                None => open = false,
            },
            _ = report.tick() => if let Some(line) = latest.take() { on_line(truncate(&line, 220)); },
            status = child.wait() => break status,
            () = cancelled(cancel) => {
                processes::end_group(&mut child, pid, END_GRACE).await;
                return Err(CommandFailure { summary: "Cancelled.".to_owned(), detail: None });
            }
            () = tokio::time::sleep_until(deadline) => {
                processes::end_group(&mut child, pid, END_GRACE).await;
                buffer.finish();
                return Err(CommandFailure {
                    summary: "Timed out before finishing. Try again or open in a Terminal.".to_owned(),
                    detail: buffer.detail(),
                });
            }
        }
    };
    // A process the command left behind can hold its output open.
    let _ = timeout(Duration::from_secs(1), async {
        while let Some(chunk) = rx.recv().await { buffer.push_chunk(&chunk); }
    }).await;
    buffer.finish();
    match status {
        Ok(exit) if exit.success() => Ok(()),
        Ok(exit) => {
            let summary = buffer.summarize(fallback);
            let detail = buffer.detail().or_else(|| exit.code().map(|code| format!("Exited with status {code}")));
            Err(CommandFailure { summary, detail })
        }
        Err(error) => Err(CommandFailure {
            summary: format!("Command failed: {error}"),
            detail: buffer.detail(),
        }),
    }
}

async fn run_logout(command: &mut Command, fallback: &str) -> Result<(), CommandFailure> {
    let (_running, mut cancel) = watch::channel(false);
    run_captured(command, LOGOUT_TIMEOUT, fallback, &mut cancel, |_| {}).await
}

async fn pump_stream<R: tokio::io::AsyncRead + Unpin>(mut reader: R, tx: mpsc::UnboundedSender<String>) {
    let mut buf = [0u8; 4096];
    while let Ok(read) = reader.read(&mut buf).await {
        if read == 0 {
            break;
        }
        let text = String::from_utf8_lossy(&buf[..read]).into_owned();
        if tx.send(text).is_err() {
            break;
        }
    }
}

pub(crate) fn extract_url(text: &str) -> Option<String> {
    let start = text.find("https://")?;
    let rest = &text[start..];
    let end = rest.find(|ch: char| ch.is_whitespace() || matches!(ch, '"' | '\'' | '<' | '>' | ')')).unwrap_or(rest.len());
    let url = rest[..end].trim_end_matches(['.', ',', ';']);
    url.starts_with("https://").then(|| url.to_owned())
}

pub(crate) fn extract_device_code(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let start = ["enter code ", "enter code: "].into_iter().find_map(|prefix| lower.find(prefix).map(|i| i + prefix.len()))?;
    let after = &text[start..];
    let token = after.split_whitespace().next()?.trim_matches(|ch: char| !ch.is_ascii_alphanumeric() && ch != '-');
    (!token.is_empty()).then(|| token.to_owned())
}

/// Interactive terminal-free login for CLI-driven agents (`agy`, `claude`, `copilot`).
pub(crate) async fn cli_login(
    agent: Agent,
    program: &Path,
    env: &Env,
    use_code: bool,
    mut code_rx: mpsc::UnboundedReceiver<String>,
    mut cancel: watch::Receiver<bool>,
    mut on_prompt: impl FnMut(AuthPrompt),
) -> Result<(), CommandFailure> {
    let mut command = Command::new(program);
    command.envs(env).current_dir(crate::home()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);

    match agent {
        Agent::Antigravity => {
            command.arg("login");
            if use_code {
                command.arg("--no-browser");
            }
        }
        Agent::ClaudeCode => {
            command.args(["auth", "login"]);
            if use_code {
                // Prevent opening a browser on the Host when authenticating from a remote Device.
                #[cfg(unix)]
                command.env("BROWSER", "/usr/bin/true");
            }
        }
        Agent::Copilot => {
            command.arg("login");
            if use_code {
                command.arg("--device-code");
            } else {
                command.arg("--web-flow");
            }
        }
        _ => {
            return Err(CommandFailure {
                summary: format!("{} does not use CLI sign-in here.", super::name(agent)),
                detail: None,
            });
        }
    }

    let mut child = command.spawn().map_err(|error| CommandFailure {
        summary: format!("Couldn’t start {}: {error}", super::name(agent)),
        detail: None,
    })?;
    let mut stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    if let Some(out) = stdout {
        tokio::spawn(pump_stream(out, tx.clone()));
    }
    if let Some(err) = stderr {
        tokio::spawn(pump_stream(err, tx.clone()));
    }
    drop(tx);

    let mut buffer = OutputBuffer::default();
    let mut seen_url: Option<String> = None;
    let mut seen_code: Option<String> = None;
    let mut manual_code = use_code && matches!(agent, Agent::Antigravity | Agent::ClaudeCode);
    let mut last_prompt: Option<AuthPrompt> = None;
    fn emit_prompt(last: &mut Option<AuthPrompt>, on_prompt: &mut impl FnMut(AuthPrompt), prompt: AuthPrompt) {
        if last.as_ref() != Some(&prompt) {
            *last = Some(prompt.clone());
            on_prompt(prompt);
        }
    }

    let deadline = Instant::now() + AUTH_TIMEOUT;
    let mut stdout_open = true;

    let exit = loop {
        if *cancel.borrow() {
            let _ = child.kill().await;
            return Err(CommandFailure {
                summary: "Sign-in was cancelled.".to_owned(),
                detail: None,
            });
        }
        tokio::select! {
            _ = cancel.changed() => {
                if *cancel.borrow() {
                    let _ = child.kill().await;
                    return Err(CommandFailure {
                        summary: "Sign-in was cancelled.".to_owned(),
                        detail: None,
                    });
                }
            }
            Some(code) = code_rx.recv() => {
                if let Some(writer) = stdin.as_mut() {
                    if let Some(AuthPrompt::PasteCode { url, prompt, .. }) = last_prompt.clone() {
                        emit_prompt(&mut last_prompt, &mut on_prompt, AuthPrompt::PasteCode { url, prompt, notice: None, submitting: true });
                    }
                    let mut line = code.trim().as_bytes().to_vec();
                    line.push(b'\n');
                    let _ = writer.write_all(&line).await;
                    let _ = writer.flush().await;
                }
            }
            chunk = rx.recv(), if stdout_open => match chunk {
                Some(chunk) => {
                    let lines = buffer.push_chunk(&chunk);
                    let partial = buffer.partial_clean();
                    for text in lines.into_iter().chain((!partial.is_empty()).then_some(partial)) {
                        if let Some(url) = extract_url(&text) {
                            if url.contains("antigravity.google%2Foauth-callback") || url.contains("antigravity.google/oauth-callback") {
                                manual_code = true;
                            }
                            seen_url = Some(url);
                        }
                        if agent == Agent::Copilot && let Some(code) = extract_device_code(&text) {
                            seen_code = Some(code);
                        }
                        let lower = text.to_ascii_lowercase();
                        if agent == Agent::Antigravity && (lower.contains("paste the authorization code") || lower.contains("switching to manual code entry")) {
                            manual_code = true;
                        }
                        if agent == Agent::ClaudeCode
                            && (lower.contains("doesn't look like the full code") || lower.contains("invalid code"))
                            && let Some(url) = seen_url.clone()
                        {
                            emit_prompt(&mut last_prompt, &mut on_prompt, AuthPrompt::PasteCode {
                                url,
                                prompt: "Paste the sign-in code (including #) from Claude".to_owned(),
                                notice: Some(text.clone()),
                                submitting: false,
                            });
                            continue;
                        }
                        match agent {
                            Agent::Antigravity => {
                                if let Some(url) = seen_url.clone() {
                                    if manual_code {
                                        emit_prompt(&mut last_prompt, &mut on_prompt, AuthPrompt::PasteCode {
                                            url,
                                            prompt: "Paste the authorization code (or callback URL) from Google".to_owned(),
                                            notice: None,
                                            submitting: false,
                                        });
                                    } else {
                                        emit_prompt(&mut last_prompt, &mut on_prompt, AuthPrompt::Browser { url: Some(url), opened_on_host: true, can_use_code: true });
                                    }
                                }
                            }
                            Agent::ClaudeCode => {
                                if let Some(url) = seen_url.clone() {
                                    if manual_code {
                                        emit_prompt(&mut last_prompt, &mut on_prompt, AuthPrompt::PasteCode {
                                            url,
                                            prompt: "Paste the sign-in code (including #) from Claude".to_owned(),
                                            notice: None,
                                            submitting: false,
                                        });
                                    } else {
                                        emit_prompt(&mut last_prompt, &mut on_prompt, AuthPrompt::Browser { url: Some(url), opened_on_host: true, can_use_code: true });
                                    }
                                }
                            }
                            Agent::Copilot => {
                                if let (Some(url), Some(code)) = (seen_url.clone(), seen_code.clone()) {
                                    emit_prompt(&mut last_prompt, &mut on_prompt, AuthPrompt::DeviceCode { url, code });
                                } else if !use_code && let Some(url) = seen_url.clone() {
                                    emit_prompt(&mut last_prompt, &mut on_prompt, AuthPrompt::Browser { url: Some(url), opened_on_host: true, can_use_code: true });
                                }
                            }
                            _ => {}
                        }
                    }
                }
                None => {
                    stdout_open = false;
                }
            },
            status = child.wait() => break status,
            () = tokio::time::sleep_until(deadline) => {
                let _ = child.kill().await;
                buffer.finish();
                return Err(CommandFailure {
                    summary: "Sign-in timed out. Try again or open in a Terminal.".to_owned(),
                    detail: buffer.detail(),
                });
            }
        }
    };

    drop(stdin);
    // Drain any buffered stdout/stderr chunks emitted right before the process exited.
    let drain_deadline = Instant::now() + Duration::from_secs(1);
    while stdout_open {
        let remaining = drain_deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        match timeout(remaining, rx.recv()).await {
            Ok(Some(chunk)) => {
                buffer.push_chunk(&chunk);
            }
            Ok(None) | Err(_) => break,
        }
    }
    buffer.finish();

    match exit {
        Ok(status) if status.success() => Ok(()),
        Ok(_) => Err(CommandFailure {
            summary: buffer.summarize(&format!("Couldn’t finish signing in to {}.", super::name(agent))),
            detail: buffer.detail(),
        }),
        Err(error) => Err(CommandFailure {
            summary: format!("{} sign-in failed: {error}", super::name(agent)),
            detail: buffer.detail(),
        }),
    }
}

/// Interactive terminal-free OAuth login for an OpenCode integration via its v2 HTTP API.
pub(crate) async fn opencode_oauth_login(
    data_dir: &Path,
    env: &Env,
    integration_id: &str,
    method_id: &str,
    mut code_rx: mpsc::UnboundedReceiver<String>,
    mut cancel: watch::Receiver<bool>,
    mut on_prompt: impl FnMut(AuthPrompt),
) -> Result<(), CommandFailure> {
    let attempt = chats::opencode::start_oauth(data_dir, env, integration_id, method_id).await.map_err(|error| CommandFailure {
        summary: format!("Couldn’t start OpenCode sign-in: {error}"),
        detail: None,
    })?;
    let attempt_id = attempt["attemptID"].as_str().ok_or_else(|| CommandFailure {
        summary: "OpenCode did not return an authentication attempt ID.".to_owned(),
        detail: None,
    })?.to_owned();
    let url = attempt["url"].as_str().unwrap_or_default().to_owned();
    let instructions = attempt["instructions"].as_str().unwrap_or("Paste the authorization code").to_owned();
    let paste = attempt["paste"] == true || attempt["mode"].as_str() == Some("code");
    let notice = attempt["notice"].as_str().map(str::to_owned);

    if paste {
        on_prompt(AuthPrompt::PasteCode { url: url.clone(), prompt: instructions.clone(), notice, submitting: false });
    } else if let Some(code) = extract_device_code(&instructions) {
        on_prompt(AuthPrompt::DeviceCode { url: url.clone(), code });
    } else {
        let opened = if url.starts_with("https://") && host_has_display() {
            let open = url.clone();
            tokio::task::spawn_blocking(move || crate::install::open_url(&open)).await.ok().and_then(Result::ok).is_some()
        } else {
            false
        };
        on_prompt(AuthPrompt::Browser { url: (!url.is_empty()).then_some(url.clone()), opened_on_host: opened, can_use_code: false });
    }

    let deadline = Instant::now() + AUTH_TIMEOUT;
    loop {
        if *cancel.borrow() {
            let _ = chats::opencode::cancel_oauth(data_dir, env, integration_id, &attempt_id).await;
            return Err(CommandFailure { summary: "Sign-in was cancelled.".to_owned(), detail: None });
        }
        tokio::select! {
            _ = cancel.changed() => {
                if *cancel.borrow() {
                    let _ = chats::opencode::cancel_oauth(data_dir, env, integration_id, &attempt_id).await;
                    return Err(CommandFailure { summary: "Sign-in was cancelled.".to_owned(), detail: None });
                }
            }
            Some(code) = code_rx.recv() => {
                on_prompt(AuthPrompt::PasteCode { url: url.clone(), prompt: instructions.clone(), notice: None, submitting: true });
                if let Err(error) = chats::opencode::complete_oauth(data_dir, env, integration_id, &attempt_id, Some(code.trim())).await {
                    on_prompt(AuthPrompt::PasteCode { url: url.clone(), prompt: instructions.clone(), notice: Some(error.to_string()), submitting: false });
                }
            }
            () = sleep(Duration::from_secs(1)) => {
                if Instant::now() >= deadline {
                    let _ = chats::opencode::cancel_oauth(data_dir, env, integration_id, &attempt_id).await;
                    return Err(CommandFailure { summary: "Sign-in timed out.".to_owned(), detail: None });
                }
                match chats::opencode::oauth_status(data_dir, env, integration_id, &attempt_id).await {
                    Ok(status) => match status["status"].as_str() {
                        Some("complete") => return Ok(()),
                        Some("failed") => {
                            let message = status["message"].as_str().unwrap_or("Sign-in failed.").to_owned();
                            return Err(CommandFailure { summary: message, detail: None });
                        }
                        Some("expired") => return Err(CommandFailure { summary: "Sign-in expired. Try again.".to_owned(), detail: None }),
                        _ => {}
                    },
                    Err(error) => return Err(CommandFailure { summary: format!("OpenCode sign-in check failed: {error}"), detail: None }),
                }
            }
        }
    }
}

/// Signs out of an Agent (or a specific OpenCode credential).
pub(crate) async fn logout(agent: Agent, program: &Path, env: &Env, data_dir: &Path, credential_id: Option<&str>) -> Result<(), CommandFailure> {
    match agent {
        Agent::ClaudeCode => {
            let mut cmd = Command::new(program);
            cmd.args(["auth", "logout"]).envs(env).current_dir(crate::home());
            #[cfg(windows)]
            cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
            run_logout(&mut cmd, "Couldn’t sign out of Claude Code.").await
        }
        Agent::Antigravity => {
            let mut cmd = Command::new(program);
            cmd.arg("logout").envs(env).current_dir(crate::home());
            #[cfg(windows)]
            cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
            run_logout(&mut cmd, "Couldn’t sign out of Google Antigravity.").await
        }
        Agent::Codex => {
            if timeout(LOGOUT_TIMEOUT, chats::codex::logout(env)).await.is_ok_and(|res| res.is_ok()) {
                return Ok(());
            }
            let mut cmd = Command::new(program);
            cmd.arg("logout").envs(env).current_dir(crate::home());
            #[cfg(windows)]
            cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
            run_logout(&mut cmd, "Couldn’t sign out of Codex.").await
        }
        Agent::Copilot => {
            timeout(LOGOUT_TIMEOUT, chats::copilot::logout(env)).await
                .map_err(|_| CommandFailure { summary: "GitHub Copilot sign-out timed out.".to_owned(), detail: None })?
                .map_err(|error| CommandFailure { summary: format!("Couldn’t sign out of GitHub Copilot: {error}"), detail: None })
        }
        Agent::Opencode => {
            let Some(credential_id) = credential_id else {
                return Err(CommandFailure { summary: "Choose an OpenCode account to sign out of.".to_owned(), detail: None });
            };
            chats::opencode::delete_credential(data_dir, env, credential_id).await
                .map_err(|error| CommandFailure { summary: format!("Couldn’t remove OpenCode account: {error}"), detail: None })
        }
    }
}

// --- Account metadata parsers ---

pub(crate) fn parse_claude_status(stdout: &str, exit_code: i32) -> (Option<bool>, Option<Account>) {
    if let Ok(value) = serde_json::from_str::<Value>(stdout.trim()) {
        let logged_in = value["loggedIn"].as_bool().unwrap_or(exit_code == 0);
        if !logged_in {
            return (Some(false), None);
        }
        let auth_method = value["authMethod"].as_str().unwrap_or("");
        let api_key_source = value["apiKeySource"].as_str().map(str::to_owned);
        let method = match auth_method {
            "api_key" => "api-key",
            "claude.ai" | "console" | "oauth" => "oauth",
            _ if api_key_source.is_some() => "api-key",
            _ => "unknown",
        };
        let email = value["email"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
        let plan = format_claude_plan(value["planTier"].as_str(), value["subscriptionType"].as_str());
        let org = value["orgName"].as_str().filter(|org| {
            !org.is_empty() && email.as_deref().is_none_or(|addr| !org.starts_with(addr))
        });
        let detail = match (plan, org) {
            (Some(plan), Some(org)) => Some(format!("{plan} · {org}")),
            (Some(plan), None) => Some(plan),
            (None, Some(org)) => Some(org.to_owned()),
            (None, None) => (method == "api-key").then(|| "API key".to_owned()),
        };
        let can_sign_out = method != "api-key" || api_key_source.is_none();
        return (Some(true), Some(Account {
            identity: email.or_else(|| (method == "api-key").then(|| "Anthropic API key".to_owned())),
            detail,
            method,
            can_sign_out,
            source_hint: api_key_source,
        }));
    }
    match exit_code {
        0 => (Some(true), None),
        1 => (Some(false), None),
        _ => (None, None),
    }
}

fn format_claude_plan(tier: Option<&str>, subscription: Option<&str>) -> Option<String> {
    match tier.or(subscription)? {
        "max_5x" => Some("Max 5x".to_owned()),
        "max_20x" => Some("Max 20x".to_owned()),
        "max" => Some("Max".to_owned()),
        "pro" => Some("Pro".to_owned()),
        "team" => Some("Team".to_owned()),
        "enterprise" => Some("Enterprise".to_owned()),
        "free" => Some("Free".to_owned()),
        other if !other.is_empty() => Some(other.replace('_', " ")),
        _ => None,
    }
}

pub(crate) fn parse_agy_status(stdout: &str, exit_code: i32) -> (Option<bool>, Option<Account>) {
    let signed = match exit_code {
        0 => Some(true),
        1 => Some(false),
        _ => None,
    };
    if signed != Some(true) {
        return (signed, None);
    }
    for raw in stdout.lines() {
        let line = clean_line(raw);
        let line = strip_glog_prefix(&line);
        if let Some(rest) = line.strip_prefix("Signed in as ") {
            let rest = rest.trim_end_matches('.');
            let (identity, detail) = match rest.rsplit_once(" (") {
                Some((email, method)) if method.ends_with(')') => {
                    let method = method.trim_end_matches(')');
                    let label = if method == "Google OAuth" { "Google" } else { method };
                    (email.trim().to_owned(), Some(label.to_owned()))
                }
                _ => (rest.trim().to_owned(), Some("Google".to_owned())),
            };
            return (Some(true), Some(Account {
                identity: (!identity.is_empty()).then_some(identity),
                detail,
                method: "oauth",
                can_sign_out: true,
                source_hint: None,
            }));
        }
        if let Some(rest) = line.strip_prefix("Signed in via ") {
            let rest = rest.trim_end_matches('.');
            let (identity, source_hint) = match rest.rsplit_once(" (") {
                Some((label, var)) if var.ends_with(')') => (label.trim().to_owned(), Some(var.trim_end_matches(')').to_owned())),
                _ => (rest.trim().to_owned(), None),
            };
            let is_adc = identity.to_ascii_lowercase().contains("adc") || identity.to_ascii_lowercase().contains("application default");
            return (Some(true), Some(Account {
                identity: Some(identity),
                detail: None,
                method: if is_adc { "adc" } else { "api-key" },
                can_sign_out: false,
                source_hint,
            }));
        }
    }
    (Some(true), None)
}

pub(crate) fn parse_codex_status(output: &str, exit_code: i32) -> (Option<bool>, Option<Account>) {
    match exit_code {
        0 => {
            let lower = output.to_ascii_lowercase();
            let account = if lower.contains("chatgpt") {
                Some(Account { identity: None, detail: Some("ChatGPT".to_owned()), method: "oauth", can_sign_out: true, source_hint: None })
            } else if lower.contains("api key") {
                Some(Account { identity: Some("OpenAI API key".to_owned()), detail: None, method: "api-key", can_sign_out: true, source_hint: None })
            } else {
                None
            };
            (Some(true), account)
        }
        1 => (Some(false), None),
        _ => (None, None),
    }
}

pub(crate) fn parse_codex_account(value: &Value, env: &Env) -> Option<Account> {
    let account = value.get("account")?.as_object()?;
    match account.get("type").and_then(Value::as_str)? {
        "chatgpt" => {
            let email = account.get("email").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
            let plan = account.get("planType").and_then(Value::as_str).and_then(format_codex_plan);
            let workspace = account.get("workspaceName").and_then(Value::as_str).filter(|s| !s.is_empty());
            let detail = match (plan, workspace) {
                (Some(plan), Some(ws)) => Some(format!("{plan} · {ws}")),
                (Some(plan), None) => Some(plan),
                (None, Some(ws)) => Some(ws.to_owned()),
                (None, None) => Some("ChatGPT".to_owned()),
            };
            Some(Account { identity: email, detail, method: "oauth", can_sign_out: true, source_hint: None })
        }
        "apiKey" => {
            let from_env = env.contains_key("OPENAI_API_KEY") || std::env::var_os("OPENAI_API_KEY").is_some();
            Some(Account {
                identity: Some("OpenAI API key".to_owned()),
                detail: None,
                method: "api-key",
                can_sign_out: !from_env,
                source_hint: from_env.then(|| "OPENAI_API_KEY".to_owned()),
            })
        }
        "amazonBedrock" => Some(Account { identity: Some("Amazon Bedrock".to_owned()), detail: None, method: "api-key", can_sign_out: true, source_hint: None }),
        "gcp" => Some(Account { identity: Some("Google Cloud Vertex AI".to_owned()), detail: None, method: "adc", can_sign_out: false, source_hint: None }),
        _ => None,
    }
}

fn format_codex_plan(plan: &str) -> Option<String> {
    match plan {
        "free" => Some("Free".to_owned()),
        "go" => Some("Go".to_owned()),
        "plus" => Some("Plus".to_owned()),
        "pro" => Some("Pro".to_owned()),
        "prolite" => Some("Pro Lite".to_owned()),
        "promax" => Some("Pro Max".to_owned()),
        "team" => Some("Team".to_owned()),
        "business" | "self_serve_business_prolite" | "self_serve_business_usage_based" => Some("Business".to_owned()),
        "enterprise" | "ent26" | "enterprise_cbp_automation" | "enterprise_cbp_usage_based" => Some("Enterprise".to_owned()),
        "edu" | "edu_plus" | "edu_pro" => Some("Edu".to_owned()),
        "unknown" | "" => None,
        other => Some(other.replace('_', " ")),
    }
}

pub(crate) fn parse_copilot_status(status: &copilot_sdk::GetAuthStatusResponse) -> (bool, Option<Account>) {
    if !status.is_authenticated {
        return (false, None);
    }
    let auth_type = status.auth_type.as_deref().unwrap_or("user");
    let (method, can_sign_out, source_hint) = match auth_type {
        "env" => ("env", false, Some("COPILOT_GITHUB_TOKEN / GH_TOKEN / GITHUB_TOKEN".to_owned())),
        "gh-cli" => ("gh-cli", false, Some("GitHub CLI (gh auth)".to_owned())),
        "api-key" | "token" => ("api-key", true, None),
        _ => ("oauth", true, None),
    };
    let identity = status.login.as_deref().filter(|s| !s.is_empty()).map(|login| format!("@{login}"));
    let host = status.host.as_deref().filter(|s| !s.is_empty()).map(|host| {
        host.trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/').to_owned()
    });
    (true, Some(Account {
        identity,
        detail: host,
        method,
        can_sign_out,
        source_hint,
    }))
}

pub(crate) fn parse_opencode_integrations(items: &[Value]) -> (Option<bool>, Option<Account>, Vec<Integration>) {
    let mut integrations = Vec::new();
    let mut variables = Vec::new();
    for item in items {
        let Some(id) = item["id"].as_str() else { continue };
        let name = item["name"].as_str().unwrap_or(id).to_owned();
        let connections = item["connections"].as_array().into_iter().flatten();
        let mut accounts = Vec::new();
        for (index, conn) in connections.enumerate() {
            if conn["type"] == "env" {
                variables.push((name.clone(), conn["name"].as_str().unwrap_or("Environment variable").to_owned()));
            }
            if conn["type"] != "credential" {
                continue;
            }
            let Some(cred_id) = conn["id"].as_str() else { continue };
            let label = conn["label"].as_str().unwrap_or("Account").to_owned();
            let method = conn["method"].as_str().unwrap_or("oauth").to_owned();
            let identity = conn["experimental"]["identity"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
            let active = conn["active"].as_bool().unwrap_or(index == 0);
            accounts.push(IntegrationAccount {
                id: cred_id.to_owned(),
                label,
                method,
                active,
                identity,
            });
        }
        if !accounts.is_empty() {
            integrations.push(Integration { id: id.to_owned(), name, accounts });
        }
    }
    if integrations.is_empty() {
        let identity = match variables.as_slice() {
            // OpenCode offers free models with nothing connected.
            [] => return (None, None, Vec::new()),
            [(name, _)] => name.clone(),
            many => format!("{} providers connected", many.len()),
        };
        let source = variables.into_iter().map(|(_, variable)| variable).collect::<Vec<_>>().join(" · ");
        return (Some(true), Some(Account {
            identity: Some(identity),
            detail: Some(source.clone()),
            method: "env",
            can_sign_out: false,
            source_hint: Some(source),
        }), Vec::new());
    }
    let summary = if integrations.len() == 1 {
        integrations[0].name.clone()
    } else {
        format!("{} providers connected", integrations.len())
    };
    let detail = if integrations.len() > 1 {
        Some(integrations.iter().take(3).map(|i| i.name.as_str()).collect::<Vec<_>>().join(" · "))
    } else {
        integrations[0].accounts.iter().find(|a| a.active).map(|a| a.identity.clone().unwrap_or_else(|| a.label.clone()))
    };
    (Some(true), Some(Account {
        identity: Some(summary),
        detail,
        method: "oauth",
        can_sign_out: false,
        source_hint: None,
    }), integrations)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_agy_oauth_and_api_key_status() {
        let (signed, account) = parse_agy_status("Signed in as alice@example.com (Google OAuth).\n", 0);
        assert_eq!(signed, Some(true));
        let account = account.unwrap();
        assert_eq!(account.identity.as_deref(), Some("alice@example.com"));
        assert_eq!(account.detail.as_deref(), Some("Google"));
        assert!(account.can_sign_out);

        let (signed, account) = parse_agy_status("Signed in via Gemini API key (GEMINI_API_KEY).\n", 0);
        assert_eq!(signed, Some(true));
        let account = account.unwrap();
        assert_eq!(account.method, "api-key");
        assert!(!account.can_sign_out);
        assert_eq!(account.source_hint.as_deref(), Some("GEMINI_API_KEY"));

        let (signed, account) = parse_agy_status("Error: not signed in; run 'agy login' to sign in\n", 1);
        assert_eq!(signed, Some(false));
        assert!(account.is_none());
    }

    #[test]
    fn parses_claude_status_json() {
        let (signed, account) = parse_claude_status(r#"{
            "loggedIn": true,
            "authMethod": "claude.ai",
            "email": "alice@example.com",
            "orgName": "alice@example.com's Organization",
            "planTier": "max_5x"
        }"#, 0);
        assert_eq!(signed, Some(true));
        let account = account.unwrap();
        assert_eq!(account.identity.as_deref(), Some("alice@example.com"));
        assert_eq!(account.detail.as_deref(), Some("Max 5x"));
        assert!(account.can_sign_out);

        let (signed, account) = parse_claude_status(r#"{"loggedIn":true,"authMethod":"api_key","apiKeySource":"ANTHROPIC_API_KEY"}"#, 0);
        assert_eq!(signed, Some(true));
        let account = account.unwrap();
        assert!(!account.can_sign_out);
        assert_eq!(account.source_hint.as_deref(), Some("ANTHROPIC_API_KEY"));
    }

    #[test]
    fn parses_codex_account_and_urls_and_device_codes() {
        let account = parse_codex_account(&json!({
            "account": { "type": "chatgpt", "email": "alice@example.com", "planType": "prolite", "workspaceName": null }
        }), &BTreeMap::new()).unwrap();
        assert_eq!(account.identity.as_deref(), Some("alice@example.com"));
        assert_eq!(account.detail.as_deref(), Some("Pro Lite"));

        assert_eq!(
            extract_url("  https://accounts.google.com/o/oauth2/auth?foo=1&bar=2  "),
            Some("https://accounts.google.com/o/oauth2/auth?foo=1&bar=2".to_owned())
        );
        assert_eq!(
            extract_device_code("To authenticate, visit https://github.com/login/device and enter code 1156-9B1E"),
            Some("1156-9B1E".to_owned())
        );
    }

    #[test]
    fn opencode_is_never_signed_out_since_it_needs_no_account() {
        assert_eq!(parse_opencode_integrations(&[]), (None, None, Vec::new()));
        let (signed, account, integrations) = parse_opencode_integrations(&[json!({
            "id": "anthropic", "name": "Anthropic", "connections": [{ "type": "env", "name": "ANTHROPIC_API_KEY" }]
        })]);
        let account = account.unwrap();
        assert_eq!((signed, account.identity.as_deref(), account.detail.as_deref()), (Some(true), Some("Anthropic"), Some("ANTHROPIC_API_KEY")));
        assert!(integrations.is_empty());
    }

    #[test]
    fn output_buffer_strips_ansi_and_extracts_error_summary() {
        let mut buf = OutputBuffer::default();
        buf.push_chunk("\x1b[32m⠋ Downloading...\r\x1b[31mError: token exchange failed: invalid_grant\x1b[0m\n");
        buf.finish();
        assert_eq!(buf.summarize("fallback"), "token exchange failed: invalid_grant");
        assert!(buf.detail().unwrap().contains("token exchange failed"));
    }
}
