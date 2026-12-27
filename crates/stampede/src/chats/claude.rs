use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap, HashSet},
    fmt,
    fs::{self, File},
    io::{self, BufRead, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::Stdio,
};

use futures_util::{StreamExt, stream::FuturesUnordered};
use serde::{
    Deserialize, Deserializer,
    de::{DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor},
};
use serde_json::{Map, Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process,
    sync::{mpsc::{self, UnboundedReceiver, UnboundedSender}, oneshot},
};
use uuid::Uuid;

use crate::ipc::{self, OwnedWriteHalf};

use super::{
    AgentCommand, Answer, Builtin, Cache, Capabilities, Chat, Choice, CommandStatus, Context, Driver, Event, Item, Notice, Outcome, Phase, Setting,
    Queued, Settings, Subagent, Todo, TodoStatus, Tokens, ToolCall, ToolKind, Workflow,
    holder::{self, Frames},
    html,
    protocol::{self, Message},
    shell,
    Request, RequestKind, Image, Scope, AnsweredQuestions, Question, SideAsk, SideOutcome, SideProgress, diff, seconds, unified, words, Lapse, HOUR, MINUTE,
};
use crate::{
    config::{Agent, AgentSettings},
    chats::Status,
    usage::{Reading, Window},
};

const ARGS: [&str; 7] = [
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
    "--include-partial-messages",
    "--permission-prompt-tool=stdio",
];

const SDK_ENV: [(&str, &str); 2] = [("CLAUDE_CODE_ENTRYPOINT", "stampede"), ("CLAUDE_CODE_SDK_READS_SESSION_STATE", "1")];

const WINDOWS: [(Window, &str); 2] = [(Window::FiveHour, "five_hour"), (Window::Weekly, "seven_day")];

const HEAD: u64 = 1 << 20;
const DENIED: &str = "The user denied this request.";

const MANAGEMENT: &[&str] = &[
    "mcp", "hooks", "memory", "permissions", "plugin", "plugins", "statusline", "theme", "export", "add-dir",
    "agents", "login", "logout", "config", "heapdump", "fast", "clear", "btw",
];

pub fn model_choice(models: &[Value], model: &Value) -> Option<Choice> {
    let value = model["value"].as_str()?;
    let label = if value == "default" {
        let resolved = model["resolvedModel"].as_str().and_then(|target| {
            models.iter()
                .find(|other| other["value"] != "default" && other["resolvedModel"] == target)
                .and_then(|other| other["displayName"].as_str())
                .or(Some(target))
        });
        match resolved {
            Some(name) => format!("Default ({name})"),
            None => model["displayName"].as_str().unwrap_or(value).to_owned(),
        }
    } else {
        model["displayName"].as_str().unwrap_or(value).to_owned()
    };
    let detail = (value != "default")
        .then(|| model["resolvedModel"].as_str().filter(|resolved| *resolved != value))
        .flatten()
        .map(|_| "latest".to_owned());
    Some(Choice { value: value.to_owned(), label, detail })
}

pub fn speeds(model: &Value) -> Vec<Choice> {
    if model["supportsFastMode"] != true {
        return Vec::new();
    }
    vec![Choice::speed("standard", "standard", None), Choice::speed("fast", "fast", Some("Costs more; plans use usage credits"))]
}

pub struct Claude {
    commands: UnboundedSender<Command>,
}

enum Command {
    Send(String, Vec<Image>),
    Retry,
    Interrupt,
    Answer(String, Answer),
    Run(Builtin),
    Close,
    Delegated(Item),
    Shell(String, Option<Vec<String>>),
    Checkpoint(usize, oneshot::Sender<Option<String>>),
    SideQuestion(SideAsk),
}

impl Driver for Claude {
    fn send(&self, text: &str, images: &[Image]) {
        let _ = self.commands.send(Command::Send(text.to_owned(), images.to_vec()));
    }

    fn retry(&self) {
        let _ = self.commands.send(Command::Retry);
    }

    fn interrupt(&self) {
        let _ = self.commands.send(Command::Interrupt);
    }

    fn answer(&self, request_id: &str, answer: Answer) {
        let _ = self.commands.send(Command::Answer(request_id.to_owned(), answer));
    }

    fn run(&self, builtin: Builtin) {
        let _ = self.commands.send(Command::Run(builtin));
    }

    fn delegated(&self, item: Item) {
        let _ = self.commands.send(Command::Delegated(item));
    }

    fn close(&self) {
        let _ = self.commands.send(Command::Close);
    }

    fn shell(&self, command: &str, setting: Option<Vec<String>>) {
        let _ = self.commands.send(Command::Shell(command.to_owned(), setting));
    }

    fn checkpoint(&self, index: usize, reply: oneshot::Sender<Option<String>>) {
        let _ = self.commands.send(Command::Checkpoint(index, reply));
    }

    fn side_question(&self, ask: SideAsk) {
        let _ = self.commands.send(Command::SideQuestion(ask));
    }
}

pub async fn options(cwd: &Path, env: &BTreeMap<String, String>, settings: &AgentSettings) -> io::Result<(Vec<Value>, AgentSettings)> {
    let mut child = process::Command::new(crate::programs::resolve("claude", env.get("PATH").map(String::as_str)))
        .args(ARGS).args(settings.claude_flags()).envs(env).envs(SDK_ENV).current_dir(cwd)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
        .kill_on_drop(true).spawn()?;
    let result = async {
        let mut writer = child.stdin.take().unwrap();
        let initialize = json!({ "type": "control_request", "request_id": "models", "request": { "subtype": "initialize" } });
        writer.write_all(format!("{initialize}\n").as_bytes()).await?;
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut models = Vec::new();
        while let Some(line) = lines.next_line().await? {
            let message: Value = serde_json::from_str(&line)?;
            if message["type"] == "control_response" {
                let response = &message["response"];
                let id = response["request_id"].as_str().unwrap_or_default();
                if !["models", "settings"].contains(&id) { continue; }
                if response["subtype"] != "success" {
                    return Err(io::Error::other(response.to_string()));
                }
                if id == "models" {
                    models = response["response"]["models"].as_array().cloned().unwrap_or_default();
                    let request = json!({ "type": "control_request", "request_id": "settings", "request": { "subtype": "get_settings" } });
                    writer.write_all(format!("{request}\n").as_bytes()).await?;
                } else {
                    let applied = &response["response"]["applied"];
                    let settings = AgentSettings {
                        model: applied["model"].as_str().map(|model| model_alias(&models, model)),
                        effort: applied["effort"].as_str().map(str::to_owned),
                        mode: settings.mode.clone(),
                        ..settings.clone()
                    };
                    return Ok((models, settings));
                }
            }
        }
        Err(io::Error::other("Claude Code closed before listing models"))
    }.await;
    let _ = child.kill().await;
    result
}

fn model_alias(models: &[Value], model: &str) -> String {
    let listed = models.iter().find(|listed| listed["value"] == model);
    let resolved = || models.iter().find(|listed| listed["value"] != "default" && listed["resolvedModel"] == model);
    listed.or_else(resolved).and_then(|listed| listed["value"].as_str()).unwrap_or(model).to_owned()
}

pub async fn start(
    data_dir: &Path,
    chat: &Chat,
    env: &BTreeMap<String, String>,
) -> io::Result<(Claude, UnboundedReceiver<Event>)> {
    let location = Location::new(data_dir, chat, env);
    let (frames, writer, transcript, received) = launch(&location, &chat.cwd, &chat.settings.chosen, chat.agent_session.as_deref(), None, false, None).await?;
    Ok((drive(frames, writer, transcript), received))
}

pub async fn resume(
    data_dir: &Path,
    chat: &Chat,
    env: &BTreeMap<String, String>,
) -> io::Result<(Claude, UnboundedReceiver<Event>)> {
    let _ = ipc::remove(&holder::socket_path(data_dir, &chat.id));
    let location = Location::new(data_dir, chat, env);
    let (frames, writer, mut transcript, received) =
        launch(&location, &chat.cwd, &chat.settings.chosen, chat.agent_session.as_deref(), chat.resume_at.as_deref(), chat.forking, None).await?;
    transcript.window = chat.context.map(|context| context.window);
    if chat.status != Status::Done {
        if chat.status == Status::Working { let _ = transcript.events.send(Event::Recoverable); }
        transcript.push(Item::interrupted());
    }
    transcript.restore_shell_context(&chat.shell_context);
    let _ = transcript.events.send(Event::Status(Status::Done));
    Ok((drive(frames, writer, transcript), received))
}

async fn launch(
    location: &Location,
    cwd: &Path,
    settings: &AgentSettings,
    session: Option<&str>,
    at: Option<&str>,
    fork: bool,
    sender: Option<UnboundedSender<Event>>,
) -> io::Result<(Frames, OwnedWriteHalf, Transcript, UnboundedReceiver<Event>)> {
    let Location { data_dir, id, env, routing, errand } = location;
    let variables = [("CLAUDE_CODE_ENABLE_TODO_TOOLS", "1"), ("CLAUDE_CODE_ARTIFACT", "1")].into_iter()
        .chain(env.iter().map(|(name, value)| (name.as_str(), value.as_str())))
        .chain(SDK_ENV);
    let mut config = html::config(data_dir, id);
    config["timeout"] = json!(86400000);
    // A saved prompt would carry the previous interface's instructions across resumes.
    let mut tools = vec!["--append-system-prompt".to_owned(), routing.clone(), "--system-prompt-snapshot".to_owned(), "off".to_owned(),
        "--mcp-config".to_owned(), json!({ "mcpServers": { html::SERVER: config } }).to_string(), "--allowedTools".to_owned()];
    if let Some(errand) = errand {
        // Nothing the user set up for their own Chats comes along, as any of it could act.
        let allowed = if errand.alone { "" } else { crate::assistants::home::CLAUDE_TOOL };
        tools.extend([allowed, "--tools", "", "--setting-sources", "", "--strict-mcp-config", "--disable-slash-commands"].map(str::to_owned));
    } else {
        tools.extend([[html::CLAUDE_TOOL, crate::media::CLAUDE_TOOL, super::delegation::CLAUDE_LIST, super::delegation::CLAUDE_TOOL,
            super::delegation::CLAUDE_READ, super::delegation::CLAUDE_WAIT, super::questions::CLAUDE_TOOL,
            super::terminal_tools::CLAUDE_STAGE, super::terminal_tools::CLAUDE_READ, &super::scoped::claude_names().collect::<Vec<_>>().join(","), crate::cli::CLAUDE_TOOL, crate::pr_reviews::CLAUDE_TOOL, crate::stampede_browser::CLAUDE_TOOL].join(","),
            "--disallowedTools".to_owned(), "AskUserQuestion".to_owned(),
            "--add-dir".to_owned(), super::folders(data_dir).display().to_string()]);
        tools.extend(super::readable(data_dir, env).into_iter().flat_map(|directory| ["--add-dir".to_owned(), directory.display().to_string()]));
    }
    let command = ["claude"].iter().chain(&ARGS).map(|arg| arg.to_string()).chain(settings.claude_flags()).chain(tools);
    let resume = session.into_iter().flat_map(|session| ["--resume".to_owned(), session.to_owned()]);
    let rewind = at.into_iter().flat_map(|at| ["--resume-session-at".to_owned(), at.to_owned()]);
    let fork = (fork && session.is_some()).then(|| "--fork-session".to_owned());
    holder::spawn(data_dir, id, cwd, variables, command.chain(resume).chain(rewind).chain(fork.clone())).await?;
    let (frames, mut writer, _) = holder::connect(data_dir, id).await?;
    let (events, received) = mpsc::unbounded_channel();
    let mut transcript = Transcript::new(sender.unwrap_or(events), cwd);
    transcript.location = Some(location.clone());
    transcript.session = session.map(str::to_owned);
    transcript.forking = fork.is_some();
    if let Some(session) = session {
        transcript = transcript.replay(env, session, at, true).await?;
        transcript.stop_commands();
        transcript.retitle();
    }
    transcript.settings.chosen = settings.clone();
    transcript.discover(&mut writer).await?;
    if session.is_some() {
        writer.write_all(&transcript.request(json!({ "subtype": "get_context_usage", "detail": "summary" }), Asked::Context)).await?;
    }
    Ok((frames, writer, transcript, received))
}

/// Rebuilds the transcript from the session file up to the holder's latest turn, then from the turn the holder replays.
pub async fn reattach(
    data_dir: &Path,
    chat: &Chat,
    env: &BTreeMap<String, String>,
) -> io::Result<(Claude, UnboundedReceiver<Event>)> {
    let (mut frames, mut writer, buffered) = holder::connect(data_dir, &chat.id).await?;
    let mut prefix = Vec::new();
    let mut turn = None;
    while turn.is_none() && prefix.len() < buffered {
        let frame = frames.next().await.ok_or(io::ErrorKind::UnexpectedEof)??;
        let message = protocol::decode(&frame)?;
        if let Some(Message::Input(line)) = &message {
            turn = user(line).and_then(|input| input["uuid"].as_str().map(str::to_owned));
        }
        prefix.push(message);
    }
    let (events, received) = mpsc::unbounded_channel();
    let mut transcript = Transcript::new(events, &chat.cwd);
    transcript.location = Some(Location::new(data_dir, chat, env));
    transcript.session = chat.agent_session.clone();
    transcript.forking = chat.forking;
    transcript.replaying = true;
    transcript.window = chat.context.map(|context| context.window);
    transcript.settings.chosen = chat.settings.chosen.clone();
    if let Some(session) = &chat.agent_session {
        transcript = transcript.replay(env, session, turn.as_deref().or(chat.resume_at.as_deref()), turn.is_none()).await?;
    }
    let mut prefix = prefix.into_iter();
    let mut pending = Value::Null;
    let mut retained = false;
    for _ in 0..buffered {
        let message = match prefix.next() {
            Some(message) => message,
            None => {
                let frame = frames.next().await.ok_or(io::ErrorKind::UnexpectedEof)??;
                protocol::decode(&frame)?
            }
        };
        let (line, input) = match message {
            Some(Message::Line(line)) => (line, false),
            Some(Message::Input(line)) => (line, true),
            _ => continue,
        };
        let Ok(message) = serde_json::from_slice::<Value>(&line) else { continue };
        let delta = !input && message["type"] == "stream_event" && message["event"]["type"] == "content_block_delta";
        if !pending.is_null() {
            if delta && append_delta(&mut pending, &message) { continue; }
            transcript.read(&pending.take());
        }
        if delta {
            pending = message;
        } else if !input {
            if message["type"] == "system" && message["subtype"] == "background_tasks_changed" {
                retained = true;
            }
            transcript.worktree(&message);
            transcript.read(&message);
        } else {
            match message["type"].as_str() {
                Some("user") => transcript.sent(&message),
                Some("control_response") => transcript.resolve(message["response"]["request_id"].as_str().unwrap_or_default()),
                _ => {}
            }
        }
    }
    if !pending.is_null() { transcript.read(&pending); }
    if retained && let Some(snapshot) = transcript.background.snapshot() {
        writer.write_all(&protocol::encode(&Message::Retain(snapshot))).await?;
    }
    transcript.replaying = false;
    transcript.retitle();
    transcript.restore_shell_context(&chat.shell_context);
    for request in std::mem::take(&mut transcript.pending) {
        let _ = transcript.events.send(Event::Request(request));
    }
    let _ = transcript.events.send(Event::Status(transcript.status));
    if transcript.todos_held {
        transcript.report_todos();
    }
    transcript.discover(&mut writer).await?;
    Ok((drive(frames, writer, transcript), received))
}

// The receiver starts after replay. Queue one update per run of deltas to avoid retaining every prefix.
fn append_delta(pending: &mut Value, next: &Value) -> bool {
    if pending["parent_tool_use_id"] != next["parent_tool_use_id"] || pending["event"]["index"] != next["event"]["index"] {
        return false;
    }
    let delta = &next["event"]["delta"];
    if pending["event"]["delta"]["type"] != delta["type"] { return false; }
    let field = match delta["type"].as_str() {
        Some("text_delta") => "text",
        Some("thinking_delta") => "thinking",
        _ => return false,
    };
    let (Value::String(text), Some(more)) = (&mut pending["event"]["delta"][field], delta[field].as_str()) else { return false };
    text.push_str(more);
    true
}

fn drive(mut frames: Frames, mut writer: OwnedWriteHalf, mut transcript: Transcript) -> Claude {
    let (commands, mut pending) = mpsc::unbounded_channel();
    let (progress, mut progressed) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut tails = tokio::time::interval(TAIL_INTERVAL);
        tails.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut sides = FuturesUnordered::new();
        loop {
            tokio::select! {
                _ = tails.tick(), if transcript.following() => {
                    transcript.follow();
                    transcript.end_waits();
                }
                Some(id) = sides.next(), if !sides.is_empty() => {
                    if let Some(cancel) = transcript.cancel_side(id) && writer.write_all(&cancel).await.is_err() {
                        break;
                    }
                }
                command = pending.recv() => match command {
                    Some(Command::Send(text, images)) => {
                        let text = match transcript.take_shell_context() {
                            Some(blocks) => format!("{blocks}\n\n{text}"),
                            None => text,
                        };
                        if send(&mut writer, &mut transcript, &text, &images).await.is_err() {
                            break;
                        }
                    }
                    Some(Command::Shell(command, setting)) => transcript.run_shell(command, setting.as_deref(), &progress),
                    Some(Command::Delegated(item)) => transcript.delegated(item),
                    Some(Command::Checkpoint(index, reply)) => { let _ = reply.send(transcript.checkpoints.get(&index).cloned()); }
                    Some(Command::SideQuestion(SideAsk { question, history, progress, outcome, cancel })) => {
                        let history: Vec<Value> = history.iter().map(|side| {
                            let mut entry = json!({ "question": side.question, "response": side.answer.as_deref().unwrap_or_default() });
                            if let Some(notice) = &side.notice { entry["fallback_notice"] = json!(notice); }
                            entry
                        }).collect();
                        let request = json!({ "subtype": "side_question", "question": question, "history": history });
                        let id = Uuid::new_v4().to_string();
                        let request = input(&json!({ "type": "control_request", "request_id": id, "request": request }));
                        transcript.asked.insert(id.clone(), Asked::Side { progress, outcome });
                        sides.push(async move { let _ = cancel.await; id });
                        if writer.write_all(&request).await.is_err() {
                            break;
                        }
                    }
                    Some(Command::Retry) => {
                        if let Some(content) = transcript.last_input.clone() {
                            let message = json!({ "type": "user", "message": { "role": "user", "content": content },
                                "parent_tool_use_id": null, "uuid": Uuid::new_v4().to_string(), "timestamp": format!("{:.3}", jiff::Timestamp::now()) });
                            transcript.sent(&message);
                            if writer.write_all(&protocol::encode(&Message::Forget)).await.is_err()
                                || writer.write_all(&input(&message)).await.is_err() { break; }
                        }
                    }
                    Some(Command::Run(Builtin::Rewind(request))) => {
                        match rewind(&mut frames, &mut writer, &mut transcript, request).await {
                            Ok(Some(restarted)) => (frames, writer, transcript) = restarted,
                            Ok(None) => {},
                            Err(error) => {
                                transcript.push(Item::Notice { notice: Notice::Error, text: format!("Could not rewind: {error}") });
                                transcript.report(Status::Done);
                            }
                        }
                    }
                    Some(Command::Run(builtin)) => {
                        if run(&mut writer, &mut transcript, builtin).await.is_err() {
                            break;
                        }
                    }
                    Some(Command::Interrupt) => {
                        transcript.stop_shells();
                        let interrupt = json!({
                            "type": "control_request",
                            "request_id": Uuid::new_v4().to_string(),
                            "request": { "subtype": "interrupt", "cancel_queued": true },
                        });
                        if transcript.status != Status::Done && writer.write_all(&input(&interrupt)).await.is_err() {
                            break;
                        }
                    }
                    Some(Command::Answer(id, answer)) => {
                        let original = transcript.inputs.remove(&id).unwrap_or_default();
                        transcript.unblock(&id);
                        let response = match answer {
                            Answer::Responses { .. } | Answer::Redirect { .. } | Answer::Grant(_) => continue,
                            Answer::Allow => json!({ "behavior": "allow" }),
                            Answer::Rules(rules) => {
                                let command = original["input"]["command"].as_str().unwrap_or_default();
                                let powershell = original["tool_name"] == "PowerShell";
                                let parts = if powershell { vec![vec![command.to_owned()]] } else { words(command) };
                                let updates = rules.iter().zip(parts).map(|(rule, part)| {
                                    let (tool, content) = if powershell {
                                        ("PowerShell", command.to_owned())
                                    } else {
                                        let command = shlex::try_join(rule.prefix.iter().map(String::as_str)).unwrap_or_default();
                                        ("Bash", if rule.prefix == part { command } else { format!("{command}:*") })
                                    };
                                    json!({ "type": "addRules", "rules": [{ "toolName": tool, "ruleContent": content }],
                                        "behavior": "allow", "destination": if rule.scope == Scope::Chat { "session" } else { "localSettings" } })
                                }).collect::<Vec<_>>();
                                json!({ "behavior": "allow", "updatedPermissions": updates })
                            }
                            Answer::Answers(answers) => {
                                let mut updated = original["input"].clone();
                                let mut mapped = serde_json::Map::new();
                                for (question, answers) in original["input"]["questions"].as_array().into_iter().flatten().zip(answers) {
                                    if let Some(question) = question["question"].as_str() {
                                        mapped.insert(question.to_owned(), json!(answers.join(", ")));
                                    }
                                }
                                updated["answers"] = json!(mapped);
                                json!({ "behavior": "allow", "updatedInput": updated })
                            }
                            Answer::Deny { instead: Some(instead) } if original["tool_name"] == "AskUserQuestion" => {
                                let mut updated = original["input"].clone();
                                let answers = original["input"]["questions"].as_array().into_iter().flatten()
                                    .filter_map(|q| q["question"].as_str()).map(|q| (q.to_owned(), json!(instead))).collect::<serde_json::Map<_, _>>();
                                updated["answers"] = json!(answers);
                                json!({ "behavior": "allow", "updatedInput": updated })
                            }
                            Answer::Deny { instead: Some(instead) } => json!({ "behavior": "deny", "message": instead }),
                            Answer::Deny { instead: None } => json!({ "behavior": "deny", "message": DENIED, "interrupt": true }),
                        };
                        let response = json!({
                            "type": "control_response",
                            "response": { "subtype": "success", "request_id": id, "response": response },
                        });
                        if writer.write_all(&input(&response)).await.is_err() {
                            break;
                        }
                    }
                    Some(Command::Close) => {
                        let _ = writer.write_all(&protocol::encode(&Message::Hangup)).await;
                    }
                    None => break,
                },
                Some(progress) = progressed.recv() => transcript.shell_progress(progress),
                frame = frames.next() => {
                    let Some(Ok(frame)) = frame else { break };
                    if let Ok(Some(Message::Line(line))) = protocol::decode(&frame)
                        && let Ok(message) = serde_json::from_slice::<Value>(&line)
                    {
                        if let Some(directory) = transcript.worktree(&message)
                            && let Some(session) = transcript.session.as_deref()
                            && let Some(cwd) = super::moved(&transcript.events, session, Some(directory)).await
                        {
                            transcript.cwd = cwd;
                        }
                        transcript.read(&message);
                        if message["type"] == "system" && message["subtype"] == "background_tasks_changed"
                            && let Some(snapshot) = transcript.background.snapshot()
                            && writer.write_all(&protocol::encode(&Message::Retain(snapshot))).await.is_err()
                        {
                            break;
                        }
                    }
                    if transcript.stale && transcript.status == Status::Done {
                        transcript.stale = false;
                        let request = transcript.request(json!({ "subtype": "get_context_usage", "detail": "summary" }), Asked::Context);
                        if writer.write_all(&request).await.is_err() {
                            break;
                        }
                    }
                    if std::mem::take(&mut transcript.recheck_ultracode) {
                        let request = transcript.request(json!({ "subtype": "get_settings" }), Asked::Ultracode);
                        if writer.write_all(&request).await.is_err() {
                            break;
                        }
                    }
                    if std::mem::take(&mut transcript.fast_refused) {
                        let request = transcript.standard_speed();
                        if writer.write_all(&request).await.is_err() {
                            break;
                        }
                    }
                }
            }
        }
        transcript.stop_commands();
    });
    Claude { commands }
}

async fn rewind(
    frames: &mut Frames,
    writer: &mut OwnedWriteHalf,
    transcript: &mut Transcript,
    mut request: super::Rewind,
) -> io::Result<Option<(Frames, OwnedWriteHalf, Transcript)>> {
    let index = request.index;
    if transcript.status != Status::Done { return Ok(None); }
    let checkpoint = transcript.checkpoints.get(&index).cloned().ok_or_else(|| io::Error::other("This message has no rewind checkpoint. Choose another user message."))?;
    let Some(location) = transcript.location.clone() else { return Ok(None) };
    let Some(session) = transcript.session.clone() else { return Ok(None) };
    let parent = parent(&location.env, &session, &checkpoint).await?;
    transcript.report(Status::Working);
    if !request.restore_files().await { transcript.report(Status::Done); return Ok(None); }
    writer.write_all(&protocol::encode(&Message::Hangup)).await?;
    tokio::time::timeout(std::time::Duration::from_secs(5), async { while frames.next().await.is_some() {} }).await.map_err(io::Error::other)?;
    let _ = ipc::remove(&holder::socket_path(&location.data_dir, &location.id));
    let events = transcript.events.clone();
    let _ = events.send(Event::QuestionsTruncated(index));
    let _ = events.send(Event::Truncate(0));
    let _ = events.send(Event::Reset);
    let _ = events.send(Event::ShellContext(Vec::new()));
    let (frames, writer, mut fresh, _) = launch(&location, &transcript.cwd,
        &transcript.settings.chosen, parent.as_ref().map(|_| session.as_str()), parent.as_deref(), transcript.forking, Some(events)).await?;
    let _ = fresh.events.send(if parent.is_none() { Event::SessionCleared } else { Event::ResumeAt(parent) });
    fresh.push(request.completed());
    fresh.report(Status::Done);
    Ok(Some((frames, writer, fresh)))
}

/// The entry `session` ends at when resumed before `message`, or `None` when `message` begins it.
pub async fn parent(env: &BTreeMap<String, String>, session: &str, message: &str) -> io::Result<Option<String>> {
    let path = session_file(env, session).ok_or_else(|| io::Error::other("The session history is unavailable"))?;
    let message = message.to_owned();
    tokio::task::spawn_blocking(move || {
        lines(File::open(path)?).filter_map(|line| serde_json::from_slice::<Link>(&line).ok())
            .find(|link| link.uuid.as_deref() == Some(&message)).and_then(|link| link.parent)
            .ok_or_else(|| io::Error::other("The message's conversation boundary is unavailable"))
    }).await.map_err(io::Error::other)?
}

/// The entry `session` ends at now, which a copy resumes at so the source's later turns stay out of it.
pub async fn leaf(env: &BTreeMap<String, String>, session: &str) -> io::Result<Option<String>> {
    let path = session_file(env, session).ok_or_else(|| io::Error::other("The session history is unavailable"))?;
    tokio::task::spawn_blocking(move || {
        Ok(lines(File::open(path)?).filter_map(|line| serde_json::from_slice::<Link>(&line).ok())
            .filter(|link| link.turn() && !link.sidechain && link.parent.is_some()).last().and_then(|link| link.uuid))
    }).await.map_err(io::Error::other)?
}

/// Asks a fresh `claude` for the plan's windows with the `get_usage` control request, which makes no model call.
pub async fn usage(env: &BTreeMap<String, String>) -> io::Result<Vec<Reading>> {
    let mut claude = process::Command::new(crate::programs::resolve("claude", env.get("PATH").map(String::as_str)))
        .args(ARGS)
        .envs(env)
        .envs(SDK_ENV)
        .current_dir(crate::home())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let mut stdin = claude.stdin.take().unwrap();
    let id = Uuid::new_v4().to_string();
    let request = json!({
        "type": "control_request",
        "request_id": id,
        "request": { "subtype": "get_usage", "skip_behaviors": true },
    });
    stdin.write_all(format!("{request}\n").as_bytes()).await?;
    let mut lines = BufReader::new(claude.stdout.take().unwrap()).lines();
    while let Some(line) = lines.next_line().await? {
        let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
        let response = &message["response"];
        if message["type"] != "control_response" || response["request_id"] != id {
            continue;
        }
        drop(stdin);
        claude.wait().await?;
        if response["subtype"] != "success" {
            return Err(io::Error::other(format!("get_usage: {}", response["error"])));
        }
        let limits = &response["response"]["rate_limits"];
        let readings = WINDOWS.into_iter().filter_map(|(window, name)| {
            let used = limits[name]["utilization"].as_f64()? / 100.0;
            Some(Reading::new(Agent::ClaudeCode, window, used, limits[name]["resets_at"].as_str().and_then(super::epoch_ms)))
        });
        return Ok(readings.collect());
    }
    Err(io::Error::other("claude ended without answering get_usage"))
}

/// Asks one question over the Chat protocol with no tools, MCP servers, settings, hooks or CLAUDE.md files.
pub async fn ask(cwd: &Path, env: &BTreeMap<String, String>, model: Option<&str>, effort: Option<&str>, prompt: &str) -> io::Result<String> {
    let mut claude = process::Command::new(crate::programs::resolve("claude", env.get("PATH").map(String::as_str)))
        .args(ARGS)
        .args(["--tools", "", "--setting-sources", "", "--strict-mcp-config", "--disable-slash-commands", "--no-session-persistence", "--system-prompt", ""])
        .args(model.into_iter().flat_map(|model| ["--model", model]))
        .args(effort.into_iter().flat_map(|effort| ["--effort", effort]))
        .envs(env)
        .envs(SDK_ENV)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut stderr = claude.stderr.take().unwrap();
    let errors = tokio::spawn(async move {
        let mut text = String::new();
        let _ = tokio::io::AsyncReadExt::read_to_string(&mut stderr, &mut text).await;
        text
    });
    let mut stdin = claude.stdin.take().unwrap();
    let initialize = json!({ "type": "control_request", "request_id": Uuid::new_v4().to_string(), "request": { "subtype": "initialize" } });
    let question = json!({ "type": "user", "message": { "role": "user", "content": prompt }, "parent_tool_use_id": null, "uuid": Uuid::new_v4().to_string() });
    stdin.write_all(format!("{initialize}\n{question}\n").as_bytes()).await?;
    let mut lines = BufReader::new(claude.stdout.take().unwrap()).lines();
    while let Some(line) = lines.next_line().await? {
        let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
        if message["type"] != "result" {
            continue;
        }
        drop(stdin);
        let text = message["result"].as_str().or(message["subtype"].as_str()).unwrap_or_default().trim().to_owned();
        return if message["is_error"] == true { Err(io::Error::other(text)) } else { Ok(text) };
    }
    let errors = errors.await.unwrap_or_default();
    Err(io::Error::other(Some(errors.trim()).filter(|errors| !errors.is_empty()).unwrap_or("claude ended without answering").to_owned()))
}

async fn send(writer: &mut OwnedWriteHalf, transcript: &mut Transcript, text: &str, images: &[Image]) -> io::Result<()> {
    let mut message = json!({
        "type": "user",
        "message": { "role": "user", "content": text },
        "parent_tool_use_id": null,
        "uuid": Uuid::new_v4().to_string(),
        "timestamp": format!("{:.3}", jiff::Timestamp::now()),
    });
    if !images.is_empty() {
        let mut content = vec![json!({ "type": "text", "text": text })];
        content.extend(images.iter().map(|image| json!({ "type": "image", "source": {
            "type": "base64", "media_type": image.media_type, "data": image.data
        } })));
        message["message"]["content"] = json!(content);
    }
    let idle = transcript.status == Status::Done;
    if !idle {
        message["priority"] = json!("next");
    }
    transcript.sent(&message);
    if idle {
        writer.write_all(&protocol::encode(&Message::Forget)).await?;
    }
    writer.write_all(&input(&message)).await
}

async fn run(writer: &mut OwnedWriteHalf, transcript: &mut Transcript, builtin: Builtin) -> io::Result<()> {
    let (setting, request, value) = match builtin {
        Builtin::Compact => return send(writer, transcript, "/compact", &[]).await,
        Builtin::Rewind(_) => return Ok(()),
        Builtin::Model(model) => {
            if transcript.settings.chosen.speed.as_deref() == Some("fast") && !transcript.supports_fast(&model) {
                transcript.settings.chosen.speed = None;
                let request = transcript.standard_speed();
                writer.write_all(&request).await?;
            }
            (Setting::Model, json!({ "subtype": "set_model", "model": model }), model)
        }
        Builtin::Effort(effort) => {
            // Moving the effort level without naming Ultracode turns Ultracode off.
            let settings = match transcript.settings.chosen.ultracode.as_deref() {
                Some("on") => json!({ "effortLevel": effort, "ultracode": true }),
                _ => json!({ "effortLevel": effort }),
            };
            (Setting::Effort, json!({ "subtype": "apply_flag_settings", "settings": settings }), effort)
        }
        Builtin::Speed(speed) => {
            let request = json!({ "subtype": "apply_flag_settings", "settings": { "fastMode": speed == "fast" } });
            (Setting::Speed, request, speed)
        }
        Builtin::Ultracode(ultracode) => {
            let request = json!({ "subtype": "apply_flag_settings", "settings": { "ultracode": ultracode == "on" } });
            (Setting::Ultracode, request, ultracode)
        }
        Builtin::Mode(mode) => (Setting::Mode, json!({ "subtype": "set_permission_mode", "mode": mode }), mode),
    };
    *transcript.settings.get_mut(setting) = Some(value.clone());
    transcript.settings.mark_pending(setting);
    transcript.changed(setting);
    let request = transcript.request(request, Asked::Set(setting, value));
    writer.write_all(&request).await
}

fn user(line: &[u8]) -> Option<Value> {
    serde_json::from_slice::<Value>(line).ok().filter(|message| message["type"] == "user")
}

fn image_urls(content: &Value) -> Vec<String> {
    content.as_array().into_iter().flatten().filter(|block| block["type"] == "image").filter_map(|block| {
        let source = &block["source"];
        Some(format!("data:{};base64,{}", source["media_type"].as_str()?, source["data"].as_str()?))
    }).collect()
}

fn session_title(path: &Path, fields: &[&str]) -> Option<String> {
    read_title(path, fields).ok().flatten()
}

pub(super) fn catalogue_title(path: &Path) -> io::Result<Option<String>> {
    read_title(path, &["customTitle", "aiTitle", "lastPrompt", "summary"])
}

fn raw_json_field_before_message<'a>(line: &'a [u8], key: &[u8]) -> Option<&'a [u8]> {
    let prefix = match find_bytes(line, b"\"message\"") {
        Some(pos) => &line[..pos],
        None => line,
    };
    let start = find_bytes(prefix, key)? + key.len();
    let mut rest = &prefix[start..];
    while let Some((&b, tail)) = rest.split_first() {
        if b.is_ascii_whitespace() { rest = tail; } else { break; }
    }
    let rest = rest.strip_prefix(b":")?;
    let mut rest = rest;
    while let Some((&b, tail)) = rest.split_first() {
        if b.is_ascii_whitespace() { rest = tail; } else { break; }
    }
    Some(rest)
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    let (&first, rest) = needle.split_first()?;
    let mut pos = 0;
    while pos + needle.len() <= haystack.len() {
        let rel = haystack[pos..=haystack.len() - needle.len()].iter().position(|&byte| byte == first)?;
        let at = pos + rel;
        if haystack[at + 1..].starts_with(rest) {
            return Some(at);
        }
        pos = at + 1;
    }
    None
}

fn parse_simple_json_str(rest: &[u8]) -> Option<&[u8]> {
    let bytes = rest.strip_prefix(b"\"")?;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\\' { return None; }
        if b == b'"' { return Some(&bytes[..i]); }
    }
    None
}

/// True when every non-empty line in `data` forms a single unbranched parent->child chain without
/// compactions or sidechains, allowing history replay in one JSON pass instead of two.
fn is_linear_chain(data: &[u8]) -> bool {
    let mut prev_uuid: Option<&[u8]> = None;
    let mut count = 0usize;
    for line in data.strip_suffix(b"\n").unwrap_or(data).split(|&b| b == b'\n') {
        if line.is_empty() { continue; }
        if contains_bytes(line, b"\"isSidechain\"") || contains_bytes(line, b"\"compact_boundary\"") {
            return false;
        }
        let Some(uuid_rest) = raw_json_field_before_message(line, b"\"uuid\"") else { return false };
        let Some(uuid) = parse_simple_json_str(uuid_rest) else { return false };
        let Some(parent_rest) = raw_json_field_before_message(line, b"\"parentUuid\"") else { return false };
        if parent_rest.starts_with(b"null") {
            if count != 0 { return false; }
        } else {
            let Some(parent) = parse_simple_json_str(parent_rest) else { return false };
            if prev_uuid != Some(parent) { return false; }
        }
        prev_uuid = Some(uuid);
        count += 1;
    }
    count > 0
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() { return true; }
    find_bytes(haystack, needle).is_some()
}

fn file_contains_bytes(path: &Path, needle: &[u8]) -> bool {
    let Ok(mut file) = File::open(path) else { return false };
    let mut buf = vec![0u8; 64 << 10];
    let overlap = needle.len().saturating_sub(1);
    let mut keep = 0;
    loop {
        match file.read(&mut buf[keep..]) {
            Ok(0) => return false,
            Ok(read) => {
                let total = keep + read;
                if contains_bytes(&buf[..total], needle) {
                    return true;
                }
                if total > overlap {
                    buf.copy_within(total - overlap..total, 0);
                    keep = overlap;
                } else {
                    keep = total;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return false,
        }
    }
}

fn read_title(path: &Path, fields: &[&str]) -> io::Result<Option<String>> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut head = Vec::with_capacity(size.min(HEAD) as usize);
    (&mut file).take(HEAD).read_to_end(&mut head)?;
    let mut tail = Vec::new();
    if size > HEAD {
        tail.reserve(HEAD as usize);
        file.seek(SeekFrom::Start(size.saturating_sub(HEAD)))?;
        (&mut file).take(HEAD).read_to_end(&mut tail)?;
    }
    let needles: Vec<Vec<u8>> = fields.iter().map(|field| format!("\"{field}\"").into_bytes()).collect();
    let mut found: Vec<Option<String>> = vec![None; fields.len()];
    for line in tail.split(|byte| *byte == b'\n').rev().chain(head.split(|byte| *byte == b'\n').rev()) {
        if line.is_empty() || !fields.iter().enumerate().any(|(i, _)| found[i].is_none() && contains_bytes(line, &needles[i])) {
            continue;
        }
        let Ok(entry) = serde_json::from_slice::<Value>(line) else { continue };
        for (i, field) in fields.iter().enumerate() {
            if found[i].is_none()
                && let Some(title) = entry[field].as_str().filter(|title| !title.trim().is_empty())
            {
                found[i] = Some(title.to_owned());
            }
        }
        if found.first().is_some_and(Option::is_some) {
            break;
        }
    }
    if let Some(title) = found.into_iter().flatten().next() {
        return Ok(Some(title));
    }
    Ok(first_prompt(&head))
}

fn first_prompt(head: &[u8]) -> Option<String> {
    let entries = head
        .split(|byte| *byte == b'\n')
        .filter(|line| contains_bytes(line, b"\"user\""))
        .filter_map(|line| serde_json::from_slice::<Value>(line).ok());
    entries.filter(|entry| entry["type"] == "user" && entry["isMeta"] != true && entry["isSidechain"] != true).find_map(|entry| {
        let text = match &entry["message"]["content"] {
            Value::String(text) => text.clone(),
            Value::Array(blocks) => blocks.iter().filter_map(|block| block["text"].as_str()).collect::<Vec<_>>().join("\n"),
            _ => return None,
        };
        if text.starts_with("<command-message>") {
            let args = tagged(&text, "command-args").unwrap_or_default();
            return Some(format!("{} {args}", tagged(&text, "command-name")?).trim_end().to_owned());
        }
        // Local commands, their output, and notifications all arrive as user text wrapped in a tag.
        (!text.is_empty() && !text.starts_with('<')).then_some(text)
    })
}

fn tagged<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let start = text.find(&format!("<{tag}>"))? + tag.len() + 2;
    let end = start + text[start..].find(&format!("</{tag}>"))?;
    Some(&text[start..end])
}

/// Image-heavy sessions run to hundreds of megabytes, so lines stay bytes rather than paying to validate them as text.
fn lines(file: File) -> impl Iterator<Item = Vec<u8>> {
    std::io::BufReader::new(file).split(b'\n').map_while(Result::ok)
}

/// How a session entry chains to the others, which is all replaying needs before reading the entry in full.
#[derive(Deserialize)]
struct Link {
    #[serde(rename = "type")]
    kind: Option<String>,
    subtype: Option<String>,
    uuid: Option<String>,
    #[serde(rename = "parentUuid", default, deserialize_with = "present")]
    parent: Option<Option<String>>,
    #[serde(rename = "isSidechain", default)]
    sidechain: bool,
    message: Option<Linked>,
}

#[derive(Deserialize)]
struct Linked {
    #[serde(default, deserialize_with = "blocks")]
    content: Vec<Block>,
}

#[derive(Deserialize)]
struct Block {
    #[serde(rename = "type")]
    kind: Option<String>,
    id: Option<String>,
    tool_use_id: Option<String>,
}

impl Link {
    fn turn(&self) -> bool {
        matches!(self.kind.as_deref(), Some("user" | "assistant"))
    }

    fn compact(&self) -> bool {
        self.kind.as_deref() == Some("system") && self.subtype.as_deref() == Some("compact_boundary")
    }

    /// Whether replaying reads the entry at all; the kinds it ignores include request blobs heavy with images.
    fn replayed(&self) -> bool {
        matches!(self.kind.as_deref(), Some("user" | "assistant" | "system" | "attachment"))
    }

    fn tool_uses(&self) -> impl Iterator<Item = &str> {
        self.blocks("tool_use").filter_map(|block| block.id.as_deref())
    }

    fn tool_results(&self) -> impl Iterator<Item = &str> {
        self.blocks("tool_result").filter_map(|block| block.tool_use_id.as_deref())
    }

    fn blocks(&self, kind: &str) -> impl Iterator<Item = &Block> {
        self.message.iter().flat_map(|message| &message.content).filter(move |block| block.kind.as_deref() == Some(kind))
    }
}

/// A null `parentUuid` marks the first entry, unlike a missing one.
fn present<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Option<String>>, D::Error> {
    Option::deserialize(deserializer).map(Some)
}

/// A message's content blocks, or none when its content is plain text.
fn blocks<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Block>, D::Error> {
    struct Blocks;

    impl<'de> Visitor<'de> for Blocks {
        type Value = Vec<Block>;

        fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
            formatter.write_str("text or content blocks")
        }

        fn visit_str<E>(self, _: &str) -> Result<Vec<Block>, E> {
            Ok(Vec::new())
        }

        fn visit_unit<E>(self) -> Result<Vec<Block>, E> {
            Ok(Vec::new())
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<Block>, A::Error> {
            let mut blocks = Vec::new();
            while let Some(block) = seq.next_element()? {
                blocks.push(block);
            }
            Ok(blocks)
        }
    }

    deserializer.deserialize_any(Blocks)
}

/// The fields of a session entry, and of its tool result, that replaying reads. The rest of a long line, such as the
/// whole file a Read returned, is skipped rather than held, and anything but an object reads as null.
#[derive(Clone, Copy)]
enum Only {
    Entry,
    Result,
}

impl Only {
    fn keeps(self, key: &str) -> bool {
        match self {
            Only::Entry => matches!(
                key,
                "type" | "subtype" | "uuid" | "isSidechain" | "isMeta" | "isCompactSummary" | "promptSource"
                    | "renderedRole" | "message" | "attachment" | "toolUseResult" | "thinkingDurationMs" | "error"
                    | "timestamp" | "usage" | "task_id" | "tool_use_id" | "status" | "patch" | "summary"
                    | "promptId" | "content"
            ),
            Only::Result => matches!(
                key,
                "type" | "content" | "structuredPatch" | "original_file" | "updated_file" | "filePath"
                    | "notebook_path" | "answers" | "questions" | "task_type" | "task_id" | "task" | "agentId"
                    | "resolvedModel" | "isAsync" | "status" | "totalDurationMs" | "totalToolUseCount"
                    | "totalTokens" | "backgroundTaskId" | "resumedAgentId" | "result" | "commandName"
                    | "background" | "transcriptDir" | "workflowName" | "summary" | "taskId"
            ),
        }
    }
}

fn entry(line: &[u8]) -> Option<Value> {
    let mut deserializer = serde_json::Deserializer::from_slice(line);
    let entry = Only::Entry.deserialize(&mut deserializer).ok()?;
    deserializer.end().ok()?;
    Some(entry)
}

#[derive(Deserialize)]
struct FastLine<'a> {
    #[serde(rename = "type", default, borrow)]
    kind: Cow<'a, str>,
    #[serde(rename = "isSidechain", default)]
    is_sidechain: bool,
    #[serde(rename = "isMeta", default)]
    is_meta: bool,
    #[serde(rename = "isCompactSummary", default)]
    is_compact_summary: bool,
    #[serde(rename = "promptSource", default, borrow)]
    prompt_source: Option<Cow<'a, str>>,
    #[serde(rename = "promptId", default)]
    prompt_id: Option<IgnoredAny>,
    #[serde(rename = "toolUseResult", default)]
    tool_use_result: Option<IgnoredAny>,
    #[serde(rename = "thinkingDurationMs", default)]
    thinking_duration: Option<IgnoredAny>,
    #[serde(default)]
    error: Option<IgnoredAny>,
    #[serde(default, borrow)]
    timestamp: Option<Cow<'a, str>>,
    #[serde(default, borrow)]
    message: Option<FastMessage<'a>>,
}

#[derive(Deserialize)]
struct FastMessage<'a> {
    #[serde(default, borrow)]
    id: Option<Cow<'a, str>>,
    #[serde(default)]
    usage: Option<IgnoredAny>,
    #[serde(default, deserialize_with = "fast_content")]
    content: FastContent<'a>,
}

#[derive(Default)]
enum FastContent<'a> {
    #[default]
    Other,
    Str(Cow<'a, str>),
    Blocks(Vec<FastBlock<'a>>),
}

#[derive(Deserialize)]
struct FastBlock<'a> {
    #[serde(rename = "type", default, borrow)]
    kind: Cow<'a, str>,
    #[serde(default, borrow)]
    text: Option<Cow<'a, str>>,
    #[serde(default, borrow)]
    id: Option<Cow<'a, str>>,
    #[serde(default, borrow)]
    name: Option<Cow<'a, str>>,
    #[serde(default, borrow)]
    input: Option<FastInput<'a>>,
    #[serde(default, borrow)]
    tool_use_id: Option<Cow<'a, str>>,
    #[serde(default)]
    is_error: Option<bool>,
}

#[derive(Deserialize)]
struct FastInput<'a> {
    #[serde(default, borrow)]
    file_path: Option<Cow<'a, str>>,
    #[serde(default, borrow)]
    pattern: Option<Cow<'a, str>>,
    #[serde(default, borrow)]
    url: Option<Cow<'a, str>>,
    #[serde(default, borrow)]
    query: Option<Cow<'a, str>>,
    #[serde(default, borrow)]
    command: Option<Cow<'a, str>>,
}

fn fast_content<'de, D: Deserializer<'de>>(deserializer: D) -> Result<FastContent<'de>, D::Error> {
    struct FastContentVisitor;

    impl<'de> Visitor<'de> for FastContentVisitor {
        type Value = FastContent<'de>;

        fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
            formatter.write_str("message content")
        }

        fn visit_borrowed_str<E>(self, v: &'de str) -> Result<Self::Value, E> {
            Ok(FastContent::Str(Cow::Borrowed(v)))
        }

        fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
            Ok(FastContent::Str(Cow::Owned(v.to_owned())))
        }

        fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
            Ok(FastContent::Str(Cow::Owned(v)))
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut blocks = Vec::new();
            while let Some(block) = seq.next_element()? {
                blocks.push(block);
            }
            Ok(FastContent::Blocks(blocks))
        }

        fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok(FastContent::Other)
        }
    }

    deserializer.deserialize_any(FastContentVisitor)
}

impl<'de> DeserializeSeed<'de> for Only {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Only {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("JSON")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut kept = Map::new();
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            if !self.keeps(key.as_ref()) {
                map.next_value::<IgnoredAny>()?;
            } else if key.as_ref() == "toolUseResult" {
                kept.insert(key.into_owned(), map.next_value_seed(Only::Result)?);
            } else {
                kept.insert(key.into_owned(), map.next_value()?);
            }
        }
        Ok(Value::Object(kept))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(Value::Null)
    }

    fn visit_str<E>(self, _: &str) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_bool<E>(self, _: bool) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_i64<E>(self, _: i64) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_u64<E>(self, _: u64) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_f64<E>(self, _: f64) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
}

pub(super) fn snapshot(store: &str, session: &str, cwd: &Path, data: &Path) -> io::Result<Vec<Item>> {
    snapshot_with_answered(store, session, cwd, data).map(|(_, items, _)| items)
}

pub(super) fn snapshot_with_answered(store: &str, session: &str, cwd: &Path, data: &Path) -> io::Result<(PathBuf, Vec<Item>, Vec<AnsweredQuestions>)> {
    let env = BTreeMap::from([("CLAUDE_CONFIG_DIR".to_owned(), store.to_owned())]);
    let path = session_file(&env, session).ok_or_else(|| io::Error::other("Session is missing"))?;
    File::open(&path)?;
    let (events, mut received) = tokio::sync::mpsc::unbounded_channel();
    let mut transcript = Transcript::new(events, cwd);
    transcript.data_dir = Some(data.to_owned());
    transcript.history(&env, session, None, true, true);
    let mut items = Vec::new();
    let mut answered: Vec<AnsweredQuestions> = Vec::new();
    while let Ok(event) = received.try_recv() {
        match event {
            Event::Item(index, mut item) => {
                super::transform_item(data, cwd, &mut item);
                item.trim_snapshot();
                if let Some(existing) = items.get_mut(index) { *existing = item; } else { items.push(item); }
            }
            Event::Truncate(len) => items.truncate(len),
            Event::QuestionsRecovered(record) => {
                answered.retain(|saved| saved.source != record.source);
                answered.push(record);
            }
            Event::QuestionsTruncated(after) => answered.retain(|record| record.after <= after),
            _ => (),
        }
    }
    Ok((path, items, answered))
}

/// The questions the Session answered, read from its transcript without starting Claude Code.
pub(super) fn answered(store: &str, session: &str, cwd: &Path) -> Vec<AnsweredQuestions> {
    let env = BTreeMap::from([("CLAUDE_CONFIG_DIR".to_owned(), store.to_owned())]);
    let Some(path) = session_file(&env, session) else { return Vec::new() };
    if !file_contains_bytes(&path, b"\"answers\"") {
        return Vec::new();
    }
    let (events, mut received) = tokio::sync::mpsc::unbounded_channel();
    let mut transcript = Transcript::new(events, cwd);
    transcript.history(&env, session, None, true, true);
    let mut answered: Vec<AnsweredQuestions> = Vec::new();
    while let Ok(event) = received.try_recv() {
        match event {
            Event::QuestionsRecovered(record) => {
                answered.retain(|saved| saved.source != record.source);
                answered.push(record);
            }
            Event::QuestionsTruncated(after) => answered.retain(|record| record.after <= after),
            _ => (),
        }
    }
    answered
}

pub(super) fn session_file(env: &BTreeMap<String, String>, session: &str) -> Option<PathBuf> {
    let name = format!("{session}.jsonl");
    let projects = fs::read_dir(config_dir(env)?.join("projects")).ok()?;
    projects.flatten().map(|project| project.path().join(&name)).find(|path| path.is_file())
}

/// Whether the history store has no transcript of `session`, judged only once its `projects` directory and each project in it read without error.
pub(super) fn missing(env: &BTreeMap<String, String>, session: &str) -> io::Result<bool> {
    let store = config_dir(env).ok_or_else(|| io::Error::other("no history store"))?;
    let name = format!("{session}.jsonl");
    for project in fs::read_dir(store.join("projects"))? {
        match fs::metadata(project?.path().join(&name)) {
            Ok(_) => return Ok(false),
            Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(true)
}

pub(crate) fn setting<T>(dir: &Path, read: impl Fn(&Path) -> Option<T>) -> Option<T> {
    let managed = crate::dirs::claude_managed_settings();
    let mut paths: Vec<_> = fs::read_dir(managed.join("managed-settings.d")).into_iter().flatten().flatten()
        .map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|ext| ext == "json") &&
            path.file_name().is_some_and(|name| !name.to_string_lossy().starts_with('.'))).collect();
    paths.sort();
    paths.iter().rev().find_map(|path| read(path))
        .or_else(|| read(&managed.join("managed-settings.json")))
        .or_else(|| read(&dir.join("settings.json")))
}

pub(crate) fn config_dir(env: &BTreeMap<String, String>) -> Option<PathBuf> {
    match env.get("CLAUDE_CONFIG_DIR") {
        Some(dir) => Some(PathBuf::from(dir)),
        None => std::env::var_os("CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .or_else(|| std::env::home_dir().map(|home| home.join(".claude"))),
    }
}

fn request(id: &str, request: &Value) -> RequestKind {
    let id = id.to_owned();
    let input = &request["input"];
    let text = |field: &str| input[field].as_str().unwrap_or_default().to_owned();
    match request["tool_name"].as_str() {
        Some("Bash") => {
            let command = text("command");
            let parts = words(&command);
            let rules = request["permission_suggestions"].as_array().into_iter().flatten()
                .flat_map(|suggestion| suggestion["rules"].as_array().into_iter().flatten())
                .filter(|rule| rule["toolName"] == "Bash")
                .filter_map(|rule| rule["ruleContent"].as_str())
                .flat_map(|rule| words(rule.trim_end_matches(":*"))).collect::<Vec<_>>();
            let suggestion = parts.iter().map(|part| rules.iter().find(|rule| part.starts_with(rule)).unwrap_or(part).clone()).collect();
            RequestKind::Command { id, command, words: parts, suggestion, session_prefixes: true, allow_rules: None, powershell: false }
        }
        // Without a PowerShell parser, only a rule for the exact command is known not to allow more than was shown, and a
        // `*` in a rule is a wildcard that cannot be escaped.
        Some("PowerShell") => {
            let command = text("command");
            let exact = !command.contains('*') && request["permission_suggestions"].as_array().into_iter().flatten()
                .flat_map(|suggestion| suggestion["rules"].as_array().into_iter().flatten())
                .any(|rule| rule["toolName"] == "PowerShell" && rule["ruleContent"] == command.as_str());
            RequestKind::Command { id, command: command.clone(), words: vec![vec![command]], suggestion: Vec::new(), session_prefixes: false, allow_rules: Some(exact), powershell: true }
        }
        Some("AskUserQuestion") => RequestKind::Question {
            id, questions: serde_json::from_value(input["questions"].clone()).unwrap_or_default(),
        },
        Some("ExitPlanMode") => RequestKind::Plan { id, plan: text("plan") },
        Some("Edit") => {
            let diff = diff(&text("old_string"), &text("new_string"));
            RequestKind::edit(id, text("file_path"), diff)
        }
        Some("Write") => RequestKind::edit(id, text("file_path"), diff("", &text("content"))),
        Some("Workflow") if input["script"].is_string() => {
            let title = request["description"].as_str().map_or_else(|| "Claude wants to run a workflow".to_owned(), |description| format!("Claude wants to run a workflow: {description}"));
            RequestKind::Other { id, title, detail: text("script") }
        }
        tool => {
            let name = request["display_name"].as_str().or(tool).unwrap_or("a tool");
            let title = request["title"].as_str().map_or_else(|| format!("Claude wants to use {name}"), str::to_owned);
            RequestKind::Other { id, title, detail: serde_json::to_string_pretty(input).unwrap_or_default() }
        }
    }
}

fn recorded_answers(question: &Question, text: &str) -> Vec<String> {
    if text.is_empty() { return Vec::new(); }
    if !question.multi_select { return vec![text.to_owned()]; }
    let mut remaining = text;
    let mut answers = Vec::new();
    while !remaining.is_empty() {
        let option = question.options.iter().filter(|option| {
            !option.label.is_empty() && (remaining == option.label || remaining.strip_prefix(&option.label).is_some_and(|tail| tail.starts_with(", ")))
        }).max_by_key(|option| option.label.len());
        let Some(option) = option else {
            answers.push(remaining.to_owned());
            break;
        };
        answers.push(option.label.clone());
        remaining = remaining[option.label.len()..].strip_prefix(", ").unwrap_or_default();
    }
    answers
}

fn input(message: &Value) -> Vec<u8> {
    protocol::encode(&Message::Input(message.to_string().into_bytes()))
}

fn interrupted(content: &Value) -> bool {
    let mut blocks = content.as_array().into_iter().flatten();
    blocks.any(|block| block["text"].as_str().is_some_and(|text| text.starts_with("[Request interrupted by user")))
}

#[derive(Clone)]
struct Location {
    data_dir: PathBuf,
    id: String,
    env: BTreeMap<String, String>,
    routing: String,
    errand: Option<super::errand::Errand>,
}

impl Location {
    fn new(data_dir: &Path, chat: &Chat, env: &BTreeMap<String, String>) -> Self {
        Self { data_dir: data_dir.to_owned(), id: chat.id.clone(), env: env.clone(), routing: html::routing(chat), errand: chat.errand.clone() }
    }
}

struct Running {
    item: Item,
    stdout: shell::Capture,
    stderr: shell::Capture,
    stop: Option<oneshot::Sender<()>>,
}

enum Worktree { Enter, Exit }

struct Transcript {
    worktrees: HashMap<String, Worktree>,
    running: HashMap<usize, Running>,
    shell_context: Vec<(usize, Item, String)>,
    shell: Option<(usize, Item)>,
    last_input: Option<Value>,
    location: Option<Location>,
    /// Where a snapshot, which has no `location`, reads saved delegation reports.
    data_dir: Option<PathBuf>,
    session: Option<String>,
    forking: bool,
    checkpoints: HashMap<usize, String>,
    events: UnboundedSender<Event>,
    cwd: PathBuf,
    len: usize,
    streaming: HashMap<u64, (usize, String)>,
    thinking: BTreeMap<u64, (usize, String)>,
    message: Option<String>,
    streamed_text: bool,
    phase: Phase,
    said: Vec<(usize, String, Option<u64>)>,
    /// When Claude recorded the latest block of the message being streamed.
    said_at: Option<u64>,
    tools: Option<(usize, Vec<ToolCall>)>,
    activity: super::Activity,
    commands: HashMap<String, (usize, String, String, u64, bool)>,
    snippets: HashMap<String, Item>,
    /// Calls whose result the transcript shows, by the tool each called.
    showing: HashMap<String, &'static str>,
    delegating: HashSet<String>,
    edits: HashMap<String, bool>,
    subagents: HashMap<String, (Subagent, Transcript)>,
    delegated: HashMap<String, usize>,
    issued: HashMap<String, String>,
    asking: HashMap<String, String>,
    todos: Vec<(String, Todo)>,
    creating: HashSet<String>,
    tasks: HashMap<String, String>,
    todos_held: bool,
    history: Option<PathBuf>,
    nested_replay: bool,
    skip_subagents: bool,
    compacted: bool,
    error_reported: bool,
    status: Status,
    replaying: bool,
    pending: Vec<Request>,
    inputs: HashMap<String, Value>,
    /// The model of the main loop's latest API call, and how many tokens it was sent.
    call: Option<(String, u64)>,
    window: Option<u64>,
    cache: Option<Cache>,
    /// The prompt-cache lifetime the latest call wrote.
    ttl: Option<u64>,
    /// A compact left the meter stale. Claude does not push the new size, so the driver asks once the turn ends,
    /// unless another API call reports it first.
    stale: bool,
    steering: HashSet<String>,
    asked: HashMap<String, Asked>,
    models: Vec<Value>,
    slash_commands: Vec<AgentCommand>,
    settings: Settings,
    applied: AgentSettings,
    ultracode: bool,
    recheck_ultracode: bool,
    fast_refused: bool,
    workflows: HashSet<String>,
    tail: Option<Tail>,
    journal: Option<Tail>,
    /// Its messages have come from the stream or from history, so its session file would only repeat them.
    fed: bool,
    span: Option<(u64, u64)>,
    skills: HashMap<String, String>,
    command: Option<(String, String)>,
    agents: Option<(String, PathBuf)>,
    outputs: HashSet<String>,
    background: Background,
}

/// A finished agent's last entries may still be on their way to its session file.
const TAIL_IDLE_TICKS: u8 = 2;
const TAIL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(500);
const AGENT_TASKS: [&str; 6] = ["local_agent", "remote_agent", "in_process_teammate", "local_workflow", "auto_mode_scan", "local_memory_import"];

struct Tail {
    path: PathBuf,
    read: u64,
    idle: u8,
}

#[derive(Default)]
struct Background {
    live: Option<HashSet<String>>,
    owners: HashMap<String, String>,
    waiting: HashSet<String>,
    commands: HashSet<String>,
}

impl Background {
    /// A task leaves the list while it waits on its own, so its owner is kept to reach the agents above it.
    fn list(&mut self, tasks: &Value, owners: Option<&Value>) {
        let listed = || tasks.as_array().into_iter().flatten();
        let id = |task: &Value, key: &str| task[key].as_str().map(str::to_owned);
        if let Some(owners) = owners.and_then(Value::as_object) {
            self.owners.extend(owners.iter().filter_map(|(task, parent)| Some((task.clone(), parent.as_str()?.to_owned()))));
        }
        self.owners.extend(listed().filter_map(|task| Some((id(task, "task_id")?, id(task, "parent_task_id")?))));
        self.live = Some(listed().filter_map(|task| id(task, "task_id")).collect());
    }

    /// A `background_tasks_changed` snapshot carrying both live tasks and remembered owners across `Message::Forget`.
    fn snapshot(&self) -> Option<Vec<u8>> {
        let live = self.live.as_ref()?;
        let tasks: Vec<Value> = live.iter().map(|task| {
            match self.owners.get(task) {
                Some(parent) => json!({ "task_id": task, "parent_task_id": parent }),
                None => json!({ "task_id": task }),
            }
        }).collect();
        Some(json!({
            "type": "system",
            "subtype": "background_tasks_changed",
            "tasks": tasks,
            "owners": self.owners,
        }).to_string().into_bytes())
    }

    fn owns_live(&self, agent: &str) -> bool {
        self.live.iter().flatten().any(|task| {
            std::iter::successors(self.owners.get(task), |owner| self.owners.get(*owner)).any(|owner| owner == agent)
        })
    }

    fn runs(&self, agent: &str) -> bool {
        self.live.as_ref().is_some_and(|live| live.contains(agent)) || self.owns_live(agent)
    }
}

impl Tail {
    fn new(path: PathBuf) -> Self {
        Self { path, read: 0, idle: 0 }
    }

    fn lines(&mut self, finished: bool) -> Vec<String> {
        let mut bytes = Vec::new();
        let added = File::open(&self.path).and_then(|mut file| {
            file.seek(SeekFrom::Start(self.read))?;
            file.read_to_end(&mut bytes)
        });
        let end = added.ok().and(bytes.iter().rposition(|byte| *byte == b'\n')).map_or(0, |last| last + 1);
        self.read += end as u64;
        self.idle = if end > 0 { 0 } else if finished { self.idle.saturating_add(1) } else { self.idle };
        String::from_utf8_lossy(&bytes[..end]).lines().map(str::to_owned).collect()
    }

    fn open(&self) -> bool {
        self.idle < TAIL_IDLE_TICKS
    }
}

fn timed(subagent: &mut Subagent, transcript: &Transcript) {
    if let Some((first, last)) = transcript.span {
        subagent.started_at = first;
        subagent.duration = Some(last.saturating_sub(first));
    }
}

fn agent_model(subagent: &mut Subagent, entry: &Value) {
    if subagent.model.is_none() {
        subagent.model = entry["message"]["model"].as_str().filter(|model| *model != "<synthetic>").map(str::to_owned);
    }
}

fn agent_prompt(entry: &Value) -> Option<&str> {
    if entry["type"] != "user" { return None; }
    let content = &entry["message"]["content"];
    content.as_str().or_else(|| content[0]["text"].as_str())
}

fn replay_agent(subagent: &mut Subagent, transcript: &mut Transcript, history: &Path, path: &Path, nested: bool) {
    let meta: Value = fs::read(path.with_extension("meta.json")).ok().and_then(|meta| serde_json::from_slice(&meta).ok()).unwrap_or_default();
    // A fork's file opens with the parent's call that spawned it; replaying that call would replay the fork inside itself.
    let spawning = |entry: &Value| meta["toolUseId"].as_str().is_some_and(|tool| {
        entry["message"]["content"].as_array().into_iter().flatten().any(|block| block["type"] == "tool_use" && block["id"] == tool)
    });
    transcript.history = Some(history.to_owned());
    transcript.nested_replay = true;
    transcript.fed = !nested;
    let mut read = 0u64;
    if let Ok(file) = File::open(path) {
        let mut reader = std::io::BufReader::new(file);
        let mut line = Vec::new();
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => break,
                Ok(count) => {
                    if line.ends_with(b"\n") { read += count as u64; }
                    let bytes = line.strip_suffix(b"\n").unwrap_or(&line);
                    if let Some(entry) = entry(bytes).filter(|entry| !spawning(entry)) {
                        if subagent.prompt.is_none() { subagent.prompt = agent_prompt(&entry).map(str::to_owned); }
                        agent_model(subagent, &entry);
                        transcript.saw(&entry);
                        transcript.nested(&entry, &entry["toolUseResult"]);
                    }
                }
            }
        }
    }
    transcript.nested_replay = false;
    transcript.history = None;
    if nested { transcript.tail = Some(Tail { path: path.to_owned(), read, idle: 0 }); }
}

/// A typed forked command is tied to its session file only by the prompt it ran under, which any agent it spawned shares.
fn forked_agent(history: &Path, prompt: &str) -> Option<String> {
    let forked = |file: fs::DirEntry| {
        let name = file.file_name().into_string().ok()?;
        let agent = name.strip_prefix("agent-")?.strip_suffix(".jsonl")?.to_owned();
        let meta: Value = serde_json::from_slice(&fs::read(file.path().with_extension("meta.json")).ok()?).ok()?;
        if meta.get("toolUseId").is_some() || meta.get("parentAgentId").is_some() { return None; }
        let first: Value = serde_json::from_slice(&lines(File::open(file.path()).ok()?).next()?).ok()?;
        (first["promptId"] == prompt).then_some(agent)
    };
    fs::read_dir(history.with_extension("").join("subagents")).ok()?.flatten().find_map(forked)
}

/// An agent spawned by another records no agent id with its result, only its tool call in its own metadata.
fn spawned_agent(history: &Path, tool: &str) -> Option<String> {
    let spawned = |file: fs::DirEntry| {
        let name = file.file_name().into_string().ok()?;
        let agent = name.strip_prefix("agent-")?.strip_suffix(".meta.json")?.to_owned();
        let meta: Value = serde_json::from_slice(&fs::read(file.path()).ok()?).ok()?;
        (meta["toolUseId"] == tool).then_some(agent)
    };
    fs::read_dir(history.with_extension("").join("subagents")).ok()?.flatten().find_map(spawned)
}

enum Asked {
    Initialize,
    Settings,
    Set(Setting, String),
    Ultracode,
    Context,
    Side { progress: UnboundedSender<SideProgress>, outcome: oneshot::Sender<SideOutcome> },
}

impl Transcript {
    fn new(events: UnboundedSender<Event>, cwd: &Path) -> Self {
        Self {
            worktrees: HashMap::new(),
            running: HashMap::new(),
            shell_context: Vec::new(),
            shell: None,
            last_input: None,
            location: None,
            data_dir: None,
            session: None,
            forking: false,
            checkpoints: HashMap::new(),
            events,
            cwd: cwd.to_owned(),
            len: 0,
            streaming: HashMap::new(),
            thinking: BTreeMap::new(),
            message: None,
            streamed_text: false,
            phase: Phase::Final,
            said: Vec::new(),
            said_at: None,
            tools: None,
            activity: super::Activity::default(),
            commands: HashMap::new(),
            snippets: HashMap::new(),
            showing: HashMap::new(),
            delegating: HashSet::new(),
            edits: HashMap::new(),
            subagents: HashMap::new(),
            delegated: HashMap::new(),
            issued: HashMap::new(),
            asking: HashMap::new(),
            todos: Vec::new(),
            creating: HashSet::new(),
            tasks: HashMap::new(),
            todos_held: false,
            history: None,
            nested_replay: false,
            skip_subagents: false,
            compacted: false,
            error_reported: false,
            status: Status::Done,
            replaying: false,
            pending: Vec::new(),
            inputs: HashMap::new(),
            call: None,
            window: None,
            cache: None,
            ttl: None,
            stale: false,
            steering: HashSet::new(),
            asked: HashMap::new(),
            models: Vec::new(),
            tail: None,
            journal: None,
            fed: false,
            span: None,
            skills: HashMap::new(),
            command: None,
            agents: None,
            outputs: HashSet::new(),
            background: Background::default(),
            slash_commands: Vec::new(),
            settings: Settings::default(),
            applied: AgentSettings::default(),
            ultracode: false,
            recheck_ultracode: false,
            fast_refused: false,
            workflows: HashSet::new(),
        }
    }

    /// Asks for the commands, models and settings, which a restarted server has to ask for again.
    async fn discover(&mut self, writer: &mut OwnedWriteHalf) -> io::Result<()> {
        writer.write_all(&self.request(json!({ "subtype": "initialize" }), Asked::Initialize)).await?;
        writer.write_all(&self.request(json!({ "subtype": "get_settings" }), Asked::Settings)).await
    }

    fn request(&mut self, request: Value, asked: Asked) -> Vec<u8> {
        let id = Uuid::new_v4().to_string();
        let message = json!({ "type": "control_request", "request_id": id, "request": request });
        self.asked.insert(id, asked);
        input(&message)
    }

    fn answered(&mut self, response: &Value) {
        let Some(asked) = response["request_id"].as_str().and_then(|id| self.asked.remove(id)) else { return };
        let success = response["subtype"] == "success";
        let body = &response["response"];
        match asked {
            Asked::Initialize if success => {
                self.models = body["models"].as_array().cloned().unwrap_or_default();
                let commands = body["commands"].as_array().into_iter().flatten().filter(|command| {
                    let name = command["name"].as_str().unwrap_or_default();
                    !name.starts_with("__") && !MANAGEMENT.contains(&name)
                });
                self.slash_commands = commands
                    .map(|command| AgentCommand {
                        name: command["name"].as_str().unwrap_or_default().to_owned(),
                        description: command["description"].as_str().unwrap_or_default().to_owned(),
                        hint: command["argumentHint"].as_str().unwrap_or_default().to_owned(),
                    })
                    .collect();
                let model = self.settings.chosen.model.take().map(|model| self.alias(&model));
                self.settings.chosen.model = model;
                if let Some(mode) = body["current_permission_mode"].as_str() {
                    self.settings.chosen.mode = Some(mode.to_owned());
                }
                self.fast_state(body);
                self.declare();
                self.report_settings();
            }
            Asked::Settings if success => {
                let applied = &body["applied"];
                let chosen = self.settings.clone();
                self.settings.chosen.model = applied["model"].as_str().map(|model| self.alias(model));
                self.settings.chosen.effort = applied["effort"].as_str().map(str::to_owned);
                self.read_ultracode(applied);
                self.applied = self.settings.chosen.clone();
                // A setting chosen while this was asked is still being set.
                for &setting in &chosen.pending { *self.settings.get_mut(setting) = chosen.get(setting).clone(); }
                self.declare();
                self.report_settings();
            }
            Asked::Set(setting, value) => {
                if success {
                    self.recheck_ultracode = setting == Setting::Model;
                    let applied = match setting {
                        Setting::Model => &mut self.applied.model,
                        Setting::Effort => &mut self.applied.effort,
                        Setting::Speed => &mut self.applied.speed,
                        Setting::Ultracode => &mut self.applied.ultracode,
                        Setting::Mode => &mut self.applied.mode,
                    };
                    *applied = Some(value.clone());
                }
                let waiting = self.asked.values().any(|asked| matches!(asked, Asked::Set(other, _) if *other == setting));
                if !waiting && self.settings.get(setting).as_deref() == Some(value.as_str()) {
                    self.settings.pending.retain(|pending| *pending != setting);
                    if !success {
                        let applied = match setting {
                            Setting::Model => &self.applied.model,
                            Setting::Effort => &self.applied.effort,
                            Setting::Speed => &self.applied.speed,
                            Setting::Ultracode => &self.applied.ultracode,
                            Setting::Mode => &self.applied.mode,
                        };
                        *self.settings.get_mut(setting) = applied.clone();
                    }
                    self.changed(setting);
                }
            }
            Asked::Ultracode if success => {
                let before = (self.ultracode, self.settings.chosen.ultracode.clone());
                self.read_ultracode(&body["applied"]);
                self.applied.ultracode = self.settings.chosen.ultracode.clone();
                if before != (self.ultracode, self.settings.chosen.ultracode.clone()) {
                    self.declare();
                    self.report_settings();
                }
            }
            Asked::Context if success => {
                let model = self.call.as_ref().map(|(model, _)| model.clone()).or_else(|| body["model"].as_str().map(str::to_owned));
                if let (Some(model), Some(used)) = (model, body["totalTokens"].as_u64()) {
                    self.call = Some((model, used));
                    self.window = self.window.or(body["maxTokens"].as_u64());
                    self.meter(None);
                }
            }
            Asked::Side { outcome, .. } => {
                let answered = match body["response"].as_str() {
                    _ if !success && response["error_code"] == "unsupported_request" => SideOutcome::Unsupported,
                    _ if !success => SideOutcome::Failed(response["error"].as_str().unwrap_or("Claude Code couldn't answer.").to_owned()),
                    Some(text) => SideOutcome::Answered { text: text.to_owned(), synthetic: body["synthetic"] == true },
                    None => SideOutcome::Failed("Claude Code had no answer. Try again, or ask in the main conversation.".to_owned()),
                };
                let _ = outcome.send(answered);
            }
            _ => {}
        }
    }

    fn side_progress(&self, message: &Value) {
        let Some(Asked::Side { progress, .. }) = message["request_id"].as_str().and_then(|id| self.asked.get(id)) else { return };
        let _ = progress.send(match message["status"].as_str() {
            Some("started") => SideProgress::Started,
            Some("api_retry") => SideProgress::Retrying,
            _ => return,
        });
    }

    fn cancel_side(&mut self, id: String) -> Option<Vec<u8>> {
        let Some(Asked::Side { outcome, .. }) = self.asked.remove(&id) else { return None };
        let _ = outcome.send(SideOutcome::Cancelled);
        Some(input(&json!({ "type": "control_cancel_request", "request_id": id })))
    }

    fn alias(&self, model: &str) -> String {
        model_alias(&self.models, model)
    }

    fn supports_fast(&self, model: &str) -> bool {
        self.models.iter().find(|listed| listed["value"] == model).is_some_and(|listed| listed["supportsFastMode"] == true)
    }

    fn standard_speed(&mut self) -> Vec<u8> {
        let request = json!({ "subtype": "apply_flag_settings", "settings": { "fastMode": false } });
        self.request(request, Asked::Set(Setting::Speed, "standard".to_owned()))
    }

    fn read_ultracode(&mut self, applied: &Value) {
        self.ultracode = applied["ultracodeAvailable"] == true;
        if !self.settings.pending.contains(&Setting::Ultracode) {
            self.settings.chosen.ultracode = (applied["ultracode"] == true).then(|| "on".to_owned());
        }
    }

    fn fast_state(&mut self, state: &Value) {
        if self.settings.pending.contains(&Setting::Speed) || state["fast_mode_disabled_reason"] == "pending" {
            return;
        }
        let fast = matches!(state["fast_mode_state"].as_str(), Some("on" | "cooldown"));
        if self.settings.chosen.speed.as_deref() == Some("fast") && !fast {
            let text = match state["fast_mode_disabled_reason"].as_str() {
                Some("extra_usage_disabled") => "Fast mode requires usage credits",
                Some("free") => "Fast mode requires a paid subscription",
                Some("preference") => "Fast mode has been disabled by your organization",
                Some("model_not_allowed") => "Fast mode is not available on this model",
                Some("not_first_party") => "Fast mode is only available through the Anthropic API",
                _ => "Fast mode is not available",
            };
            self.push(Item::Notice { notice: Notice::Speed, text: text.to_owned() });
        }
        self.settings.chosen.speed = fast.then(|| "fast".to_owned());
        self.applied.speed = self.settings.chosen.speed.clone();
    }

    fn changed(&self, setting: Setting) {
        if setting == Setting::Model {
            self.declare();
        }
        self.report_settings();
    }

    fn declare(&self) {
        let model = self.settings.chosen.model.as_deref().unwrap_or("default");
        let listed = self.models.iter().find(|listed| listed["value"] == model);
        let efforts = listed.and_then(|listed| listed["supportedEffortLevels"].as_array()).into_iter().flatten();
        let capabilities = Capabilities {
            ready: !self.asked.values().any(|asked| matches!(asked, Asked::Initialize)),
            forks: true,
            rewinds: true,
            compacts: true,
            models: self.models.iter().filter_map(|model| model_choice(&self.models, model)).collect(),
            efforts: efforts.filter_map(Value::as_str).map(str::to_owned).collect(),
            speeds: listed.map(speeds).unwrap_or_default(),
            ultracode: self.ultracode,
            modes: Agent::ClaudeCode.modes().iter().map(|mode| Choice::mode(mode)).collect(),
            commands: self.slash_commands.clone(),
            ..Capabilities::default()
        };
        let _ = self.events.send(Event::Capabilities(capabilities));
    }

    fn report_settings(&self) {
        let _ = self.events.send(Event::Settings(self.settings.clone()));
    }

    fn observe(&mut self, mode: &str) {
        if !self.settings.pending.contains(&Setting::Mode) && self.settings.chosen.mode.as_deref() != Some(mode) {
            self.settings.chosen.mode = Some(mode.to_owned());
            self.applied.mode = Some(mode.to_owned());
            self.report_settings();
        }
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
        let _ = self.events.send(Event::Item(index, item));
        index
    }

    fn report(&mut self, status: Status) {
        if status == Status::Done { self.activity.clear(&self.events); }
        self.status = status;
        if !self.replaying {
            let _ = self.events.send(Event::Status(status));
            if status == Status::Done { self.retitle(); }
        }
    }

    fn retitle(&self) {
        let (Some(location), Some(session)) = (&self.location, self.session.clone()) else { return };
        let (env, events) = (location.env.clone(), self.events.clone());
        tokio::task::spawn_blocking(move || {
            if let Some(title) = session_file(&env, &session).and_then(|path| session_title(&path, &["customTitle", "aiTitle"])) {
                let _ = events.send(Event::Title(title));
            }
        });
    }

    fn ask(&mut self, request: Request) {
        if self.replaying {
            self.pending.push(request);
        } else {
            let _ = self.events.send(Event::Request(request));
        }
    }

    fn resolve(&mut self, id: &str) {
        self.unblock(id);
        if self.replaying {
            self.pending.retain(|request| request.id() != id);
        } else {
            let _ = self.events.send(Event::Resolved(id.to_owned()));
        }
    }

    fn unblock(&mut self, request: &str) {
        if let Some(subagent) = self.asking.remove(request)
            && !self.asking.values().any(|other| *other == subagent)
        {
            self.subagent_status(&subagent, Status::Working);
        }
    }

    fn subagent_status(&mut self, id: &str, status: Status) {
        self.change(id, &|subagent| {
            let changed = subagent.status != Status::Done && subagent.status != status;
            if changed { subagent.status = status; }
            changed
        });
    }

    fn resume(&mut self, id: &str) {
        let live = !self.replaying && self.history.is_none();
        self.change(id, &|subagent| {
            let resumed = subagent.resume();
            if resumed && live { subagent.started_at = super::now(); }
            resumed
        });
    }

    fn change(&mut self, id: &str, change: &impl Fn(&mut Subagent) -> bool) -> bool {
        for (key, (subagent, transcript)) in &mut self.subagents {
            let changed = if key == id { change(subagent) } else { transcript.change(id, change) && subagent.update() };
            if changed {
                let _ = self.events.send(Event::Item(subagent.index, subagent.item()));
                return true;
            }
        }
        false
    }

    fn report_todos(&mut self) {
        self.todos_held = self.replaying;
        if !self.replaying {
            let todos = self.todos.iter().map(|(_, todo)| todo.clone()).collect();
            let _ = self.events.send(Event::Todos(todos));
        }
    }

    fn checkpoint(&mut self, message: &Value) {
        if let Some(id) = message["uuid"].as_str() { self.checkpoints.insert(self.len, id.to_owned()); }
    }

    fn sent(&mut self, message: &Value) {
        let content = &message["message"]["content"];
        if let Some(text) = content.as_str().map(str::to_owned).or_else(|| content.as_array().map(|blocks| {
            blocks.iter().filter_map(|block| block["text"].as_str()).collect::<Vec<_>>().join("\n")
        })) {
            self.last_input = Some(content.clone());
            let images = content.as_array().into_iter().flatten().filter(|block| block["type"] == "image").count();
            let _ = self.events.send(Event::ResumeAt(None));
            let (parts, typed) = shell::parse(&text);
            if self.replaying { self.shells(parts); }
            self.checkpoint(message);
            self.push(Item::User { text: typed.to_owned(), images, image_urls: image_urls(content), template: None, rewind_from: None, at: recorded_at(message) });
            if message.get("priority").is_some()
                && let Some(uuid) = message["uuid"].as_str()
            {
                self.steering.insert(uuid.to_owned());
            }
            self.report(Status::Working);
        }
    }

    /// Runs `history` on a blocking thread, since a long session takes a while to read.
    async fn replay(mut self, env: &BTreeMap<String, String>, session: &str, until: Option<&str>, inclusive: bool) -> io::Result<Self> {
        let (env, session, until) = (env.clone(), session.to_owned(), until.map(str::to_owned));
        tokio::task::spawn_blocking(move || {
            self.history(&env, &session, until.as_deref(), inclusive, false);
            self
        })
        .await
        .map_err(io::Error::other)
    }

    /// Translates the session file's entries, up to the one whose uuid is `until`. A first pass keeps only how
    /// the entries chain, so a very large session is never held in memory whole.
    fn history(&mut self, env: &BTreeMap<String, String>, session: &str, until: Option<&str>, inclusive: bool, skip_subagents: bool) {
        const BUFFERED_MAX: u64 = 8 << 20;
        self.skip_subagents = skip_subagents;
        let Some(path) = session_file(env, session) else { return };
        let Ok(mut file) = File::open(&path) else { return };
        self.history = Some(path.clone());
        let len = file.metadata().map(|meta| meta.len()).unwrap_or(u64::MAX);
        let buffered = if len <= BUFFERED_MAX {
            let mut data = Vec::with_capacity(len as usize);
            file.read_to_end(&mut data).ok().map(|_| data)
        } else {
            None
        };
        if until.is_none()
            && let Some(data) = &buffered
            && is_linear_chain(data)
        {
            for line in data.strip_suffix(b"\n").unwrap_or(data).split(|&byte| byte == b'\n') {
                if line.is_empty() { continue; }
                if self.skip_subagents && self.try_fast_recorded(line) { continue; }
                if let Some(entry) = entry(line) {
                    self.recorded(&entry);
                }
            }
            let should_trim = data.len() >= (1 << 20);
            drop(buffered);
            if should_trim {
                crate::memory::trim();
            }
            self.history = None;
            self.compact();
            return;
        }
        let links: Vec<Option<Link>> = match &buffered {
            Some(data) => data
                .strip_suffix(b"\n")
                .unwrap_or(data)
                .split(|&byte| byte == b'\n')
                .map(|line| (!line.is_empty()).then(|| serde_json::from_slice(line).ok()).flatten())
                .collect(),
            None => {
                let mut reader = std::io::BufReader::with_capacity(64 << 10, file);
                let mut line = Vec::new();
                let mut links = Vec::new();
                loop {
                    line.clear();
                    match reader.read_until(b'\n', &mut line) {
                        Ok(0) => break,
                        Ok(_) => {
                            let bytes = line.strip_suffix(b"\n").unwrap_or(&line);
                            links.push((!bytes.is_empty()).then(|| serde_json::from_slice(bytes).ok()).flatten());
                            if line.capacity() > (64 << 10) {
                                line.clear();
                                line.shrink_to(64 << 10);
                            }
                        }
                        Err(_) => break,
                    }
                }
                links
            }
        };
        let entries = links.iter().enumerate().filter_map(|(index, link)| Some((index, link.as_ref()?)));
        let chained: HashMap<&str, &Link> = entries.clone().filter(|(_, link)| !link.sidechain).filter_map(|(_, link)| Some((link.uuid.as_deref()?, link))).collect();
        let leaf = until.and_then(|id| entries.clone().find(|(_, link)| link.uuid.as_deref() == Some(id)))
            .or_else(|| entries.clone().rev().find(|(_, link)| link.turn() && !link.sidechain && link.parent.is_some()));
        let mut branch = HashSet::new();
        let mut current = leaf.and_then(|(_, link)| link.uuid.as_deref());
        let mut complete = false;
        while let Some(id) = current {
            if !branch.insert(id) { break; }
            let Some(link) = chained.get(id) else { break };
            current = link.parent.as_ref().and_then(Option::as_deref);
            if link.parent == Some(None) { complete = true; }
        }
        let end = leaf.map(|(index, _)| index).unwrap_or(links.len());
        let boundary = entries.clone().filter(|(index, _)| *index <= end).rev().find(|(_, link)| link.compact()).map(|(index, _)| index);
        let active_tools: HashSet<&str> = entries.filter(|(_, link)| link.uuid.as_deref().is_some_and(|id| branch.contains(id)))
            .flat_map(|(_, link)| link.tool_uses()).collect();
        let mut replay_line = |index: usize, line: &[u8]| -> bool {
            let Some(link) = &links[index] else { return true };
            if complete && boundary.is_none_or(|boundary| index > boundary) && !branch.is_empty() && link.turn()
                && link.uuid.as_deref().is_some_and(|id| !branch.contains(id))
                && !link.tool_results().any(|id| active_tools.contains(id)) { return true; }
            if until.is_some() && link.uuid.as_deref() == until {
                if inclusive {
                    if let Some(entry) = entry(line) { self.recorded(&entry); }
                } else { self.compacted = false; }
                return false;
            }
            if !link.replayed() { return true; }
            if self.skip_subagents && self.try_fast_recorded(line) { return true; }
            let Some(entry) = entry(line) else { return true };
            self.recorded(&entry);
            true
        };
        let mut should_trim = false;
        if let Some(data) = buffered {
            should_trim = data.len() >= (1 << 20);
            for (index, line) in data.strip_suffix(b"\n").unwrap_or(&data).split(|&byte| byte == b'\n').enumerate().take(links.len()) {
                if !replay_line(index, line) { break; }
            }
        } else if let Ok(file) = File::open(&path) {
            should_trim = true;
            let mut reader = std::io::BufReader::with_capacity(64 << 10, file);
            let mut line = Vec::new();
            for index in 0..links.len() {
                line.clear();
                match reader.read_until(b'\n', &mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let bytes = line.strip_suffix(b"\n").unwrap_or(&line);
                        if !replay_line(index, bytes) { break; }
                        if line.capacity() > (64 << 10) {
                            line.clear();
                            line.shrink_to(64 << 10);
                        }
                    }
                }
            }
        }
        drop(active_tools);
        drop(branch);
        drop(chained);
        drop(links);
        if should_trim {
            crate::memory::trim();
        }
        self.history = None;
        self.compact();
    }

    /// Zero-`Value` fast path for common `user` and `assistant` history lines in snapshot mode.
    /// Pre-validates every condition before mutating `self`, returning `false` to fall back to `entry()` + `recorded()`.
    fn try_fast_recorded(&mut self, line: &[u8]) -> bool {
        let Ok(parsed) = serde_json::from_slice::<FastLine<'_>>(line) else { return false };
        match parsed.kind.as_ref() {
            "user" => {
                if parsed.tool_use_result.is_some() || parsed.prompt_id.is_some() {
                    return false;
                }
                let Some(message) = parsed.message else { return false };
                match message.content {
                    FastContent::Str(content) => {
                        if content.contains("<task-notification>") { return false; }
                        if parsed.is_sidechain || parsed.is_meta || parsed.is_compact_summary || parsed.prompt_source.as_deref() == Some("system") {
                            return true;
                        }
                        if content.trim_start().starts_with('<') {
                            return false;
                        }
                        self.push(Item::User { text: content.into_owned(), images: 0, image_urls: Vec::new(), template: None, rewind_from: None, at: parsed.timestamp.as_deref().and_then(super::epoch_ms) });
                        self.compact();
                        true
                    }
                    FastContent::Blocks(blocks) => {
                        if parsed.is_sidechain || parsed.is_meta || parsed.is_compact_summary || parsed.prompt_source.as_deref() == Some("system") {
                            return blocks.iter().all(|block| !block.text.as_deref().is_some_and(|t| t.contains("<task-notification>")));
                        }
                        for block in &blocks {
                            if block.kind != "tool_result" || block.text.is_some() {
                                return false;
                            }
                            let Some(id) = block.tool_use_id.as_deref() else { continue };
                            if self.snippets.contains_key(id)
                                || self.delegating.contains(id)
                                || self.showing.contains_key(id)
                                || self.edits.contains_key(id)
                                || self.creating.contains(id)
                                || self.skills.contains_key(id)
                                || self.subagents.contains_key(id)
                            {
                                return false;
                            }
                        }
                        self.compact();
                        for block in blocks {
                            let Some(id) = block.tool_use_id.as_deref() else { continue };
                            if let Some((index, command, _, _, powershell)) = self.commands.remove(id) {
                                let status = if block.is_error == Some(true) { CommandStatus::Failed } else { CommandStatus::Ok };
                                let _ = self.events.send(Event::Item(index, Item::Command {
                                    elided: false,
                                    command,
                                    status,
                                    output: String::new(),
                                    started_at: None,
                                    powershell,
                                }));
                            }
                        }
                        true
                    }
                    FastContent::Other => false,
                }
            }
            "assistant" => {
                if parsed.is_sidechain || parsed.is_meta || parsed.is_compact_summary {
                    return true;
                }
                if parsed.error.is_some() || parsed.thinking_duration.is_some() {
                    return false;
                }
                let Some(message) = parsed.message else { return false };
                if message.usage.is_some() {
                    return false;
                }
                let FastContent::Blocks(blocks) = message.content else { return false };
                for block in &blocks {
                    match block.kind.as_ref() {
                        "text" => {}
                        "tool_use" => {
                            if block.id.is_none() { return false; }
                            let Some(name) = block.name.as_deref() else { return false };
                            let supported = match name {
                                "Read" | "Grep" | "Glob" | "WebFetch" | "WebSearch" => true,
                                "Bash" => block.input.as_ref().and_then(|input| input.command.as_ref()).is_some(),
                                _ => false,
                            };
                            if !supported { return false; }
                        }
                        _ => return false,
                    }
                }
                self.compact();
                self.begin_id(message.id.as_deref());
                let at = parsed.timestamp.as_deref().and_then(super::epoch_ms);
                for block in blocks {
                    match block.kind.as_ref() {
                        "text" => {
                            let text = block.text.map(Cow::into_owned).unwrap_or_default();
                            let index = self.push(Item::Text { text: text.clone(), streaming: false, phase: self.phase, at });
                            self.said.push((index, text, at));
                        }
                        "tool_use" => {
                            let id = block.id.unwrap();
                            let name = block.name.unwrap();
                            self.phase = Phase::Commentary;
                            for (index, text, at) in self.said.drain(..) {
                                let _ = self.events.send(Event::Item(index, Item::Text { text, streaming: false, phase: Phase::Commentary, at }));
                            }
                            let input = block.input.as_ref();
                            match name.as_ref() {
                                "Bash" => {
                                    let command = input.and_then(|i| i.command.as_deref()).unwrap_or_default().to_owned();
                                    let started_at = parsed.timestamp.as_deref().and_then(super::epoch_ms).unwrap_or_else(super::now);
                                    let running = Item::Command { elided: false, command: command.clone(), status: CommandStatus::Running, output: String::new(), started_at: Some(started_at), powershell: false };
                                    let index = self.push(running);
                                    self.commands.insert(id.into_owned(), (index, command, String::new(), started_at, false));
                                }
                                "Read" => {
                                    let path = input.and_then(|i| i.file_path.as_deref()).unwrap_or_default();
                                    self.call(ToolKind::Read, "Read", self.relative(path));
                                }
                                "Grep" | "Glob" => {
                                    let pattern = input.and_then(|i| i.pattern.as_deref()).unwrap_or_default().to_owned();
                                    self.call(ToolKind::Search, name.as_ref(), pattern);
                                }
                                "WebFetch" => {
                                    let url = input.and_then(|i| i.url.as_deref()).unwrap_or_default().to_owned();
                                    self.call(ToolKind::Fetch, "WebFetch", url);
                                }
                                "WebSearch" => {
                                    let query = input.and_then(|i| i.query.as_deref()).unwrap_or_default().to_owned();
                                    self.call(ToolKind::Web, "WebSearch", query);
                                }
                                _ => unreachable!(),
                            }
                        }
                        _ => unreachable!(),
                    }
                }
                true
            }
            _ => false,
        }
    }

    /// A compaction is recorded before the prompt that asked for it, so its notice waits for that prompt.
    fn recorded(&mut self, entry: &Value) {
        self.task_notification(entry);
        if entry["isSidechain"] == true || entry["isMeta"] == true || entry["isCompactSummary"] == true {
            return;
        }
        match entry["type"].as_str() {
            Some("system") if entry["subtype"] == "compact_boundary" => self.compacted = true,
            Some("system") if entry["subtype"] == "local_command" => {
                let command = self.command.as_ref().map(|(command, _)| command.clone());
                self.recorded_fork();
                if self.skip_subagents {
                    self.snapshot_local_output(&entry["content"], &entry["uuid"], command.unwrap_or_else(|| "Local command".to_owned()));
                } else {
                    self.local_output(&entry["content"], &entry["uuid"]);
                }
            }
            Some("user") if entry["promptSource"] != "system" => match entry["message"]["content"].as_str() {
                Some(content) => {
                    let (parts, typed) = shell::parse(content);
                    let shelled = !parts.is_empty();
                    self.shells(parts);
                    if let Some(text) = prompt(typed).filter(|text| !shelled || !text.is_empty()) {
                        if let Some(id) = entry["promptId"].as_str().filter(|_| text.starts_with('/')) {
                            self.command = Some((text.clone(), id.to_owned()));
                        }
                        if !self.skip_subagents {
                            self.last_input = Some(entry["message"]["content"].clone());
                            self.checkpoint(entry);
                        }
                        self.push(Item::User { text, images: 0, image_urls: Vec::new(), template: None, rewind_from: None, at: recorded_at(entry) });
                        self.compact();
                    }
                }
                None => {
                    let blocks = entry["message"]["content"].as_array().into_iter().flatten();
                    let text = blocks.clone().filter_map(|block| block["text"].as_str()).collect::<Vec<_>>().join("\n");
                    let (parts, typed) = shell::parse(&text);
                    self.shells(parts);
                    let text = typed.to_owned();
                    let images = blocks.filter(|block| block["type"] == "image").count();
                    if !text.is_empty() || images > 0 {
                        if !self.skip_subagents {
                            self.last_input = Some(entry["message"]["content"].clone());
                            self.checkpoint(entry);
                        }
                        self.push(Item::User { text, images, image_urls: image_urls(&entry["message"]["content"]), template: None, rewind_from: None, at: recorded_at(entry) });
                    }
                    self.compact();
                    self.results(&entry["message"]["content"], &entry["toolUseResult"]);
                }
            },
            Some("attachment") if entry["attachment"]["type"] == "queued_command" && entry["renderedRole"] != "system" => {
                if let Some(text) = entry["attachment"]["prompt"].as_str() {
                    self.push(Item::User { text: text.to_owned(), images: 0, image_urls: Vec::new(), template: None, rewind_from: None, at: recorded_at(entry) });
                }
            }
            Some("assistant") => {
                if let Some(at) = entry["timestamp"].as_str().and_then(super::epoch_ms) {
                    self.cached(&entry["message"]["usage"], at);
                }
                self.compact();
                self.assistant(entry, &entry["thinkingDurationMs"], false);
            }
            _ => {}
        }
    }

    fn recorded_fork(&mut self) {
        let (Some((command, prompt)), Some(history)) = (self.command.take(), self.history.clone()) else { return };
        if self.skip_subagents { return; }
        let Some(agent) = forked_agent(&history, &prompt) else { return };
        let task = command.split_whitespace().next().unwrap_or(&command).to_owned();
        let (mut subagent, events) = Subagent::new(&agent, task, super::now());
        subagent.index = self.push(subagent.item());
        let mut transcript = Transcript::new(events, &self.cwd);
        let path = history.with_extension("").join("subagents").join(format!("agent-{agent}.jsonl"));
        replay_agent(&mut subagent, &mut transcript, &history, &path, false);
        subagent.update();
        subagent.finish(Some(Outcome::Completed));
        timed(&mut subagent, &transcript);
        let _ = self.events.send(Event::Item(subagent.index, subagent.item()));
        self.tasks.insert(agent.clone(), agent.clone());
        self.subagents.insert(agent, (subagent, transcript));
    }

    fn snapshot_local_output(&mut self, output: &Value, uuid: &Value, command: String) {
        let output = output.as_str().unwrap_or_default();
        let (status, text) = if let Some(text) = tagged(output, "local-command-stderr") {
            (CommandStatus::Failed, text)
        } else {
            (CommandStatus::Ok, tagged(output, "local-command-stdout").unwrap_or_default())
        };
        if text.is_empty() || uuid.as_str().is_some_and(|uuid| !self.outputs.insert(uuid.to_owned())) { return; }
        self.push(Item::Command { elided: true, command, status, output: String::new(), started_at: None, powershell: false });
    }

    /// Compacting repeats the output of earlier commands under their original uuids.
    fn local_output(&mut self, output: &Value, uuid: &Value) {
        let text = output.as_str().and_then(|output| tagged(output, "local-command-stdout").or_else(|| tagged(output, "local-command-stderr")));
        let Some(text) = text.filter(|text| !text.is_empty()) else { return };
        if uuid.as_str().is_some_and(|uuid| !self.outputs.insert(uuid.to_owned())) { return; }
        self.push(Item::Text { text: text.to_owned(), streaming: false, phase: Phase::Final, at: None });
    }

    /// A forked skill makes no Agent call, and a typed one no tool call at all, so its task is the first sign of it.
    fn task_started(&mut self, message: &Value) {
        let Some(task) = message["task_id"].as_str() else { return };
        let id = message["tool_use_id"].as_str().unwrap_or(task);
        if message["parent_task_id"].is_null()
            && AGENT_TASKS.contains(&message["task_type"].as_str().unwrap_or_default())
            && !self.tasks.contains_key(task)
            && !self.subagents.contains_key(id)
            && !self.issued.contains_key(id)
        {
            self.fork(id, message["description"].as_str().unwrap_or("Subagent").to_owned());
            if id != task && self.history.is_none() { self.activity.start(id, format!("Running {}", self.subagents[id].0.task), &self.events); }
            if let Some((subagent, _)) = self.subagents.get_mut(id) {
                subagent.prompt = message["prompt"].as_str().map(str::to_owned);
                subagent.name = message["subagent_type"].as_str().filter(|kind| *kind != "general-purpose").map(str::to_owned);
                let _ = self.events.send(Event::Item(subagent.index, subagent.item()));
            }
        }
        // SendMessage restarts a task under its own tool use, but the run still belongs to the original Agent call.
        let agent = self.tasks.entry(task.to_owned()).or_insert_with(|| id.to_owned()).clone();
        self.resume(&agent);
        if message["task_type"] == "local_workflow"
            && let Some((subagent, _)) = self.subagents.get_mut(id)
        {
            self.workflows.insert(id.to_owned());
            subagent.workflow.get_or_insert_default();
            subagent.name = message["workflow_name"].as_str().map(str::to_owned);
            if let Some(description) = message["description"].as_str() { subagent.task = description.to_owned(); }
            let _ = self.events.send(Event::Item(subagent.index, subagent.item()));
        }
    }

    /// Until the first list, an agent that recorded its turn as completed may only have been waiting.
    fn background_tasks(&mut self, tasks: &Value, owners: Option<&Value>) {
        let first = self.background.live.is_none();
        self.background.list(tasks, owners);
        self.end_commands(&self.background.live.clone().unwrap_or_default());
        if !first { return; }
        let running: Vec<_> = self.tasks.iter().filter(|(task, _)| self.background.runs(task)).map(|(task, agent)| (task.clone(), agent.clone())).collect();
        for (task, agent) in running {
            self.change(&agent, &Subagent::resume);
            self.background.waiting.insert(task);
        }
    }

    /// An expired Monitor only reports one more event, so leaving the list is what ends it.
    fn end_commands(&mut self, live: &HashSet<String>) {
        let ended: Vec<_> = self.background.commands.extract_if(|task| !live.contains(task)).collect();
        for task in ended { self.task_status(Some(&task), None, Some("stopped"), None, [None; 3]); }
        for (subagent, transcript) in self.subagents.values_mut() {
            transcript.end_commands(live);
            if subagent.update() { let _ = self.events.send(Event::Item(subagent.index, subagent.item())); }
        }
    }

    /// Nothing resumes an agent whose background work was stopped. One being resumed is briefly unlisted too, so only
    /// a tick ends a wait.
    fn end_waits(&mut self) {
        let ended: Vec<_> = self.background.waiting.iter().filter(|task| !self.background.runs(task)).cloned().collect();
        for task in ended {
            self.background.waiting.remove(&task);
            if let Some(agent) = self.tasks.get(&task).cloned() {
                self.change(&agent, &|subagent| {
                    let running = subagent.status != Status::Done;
                    if running { subagent.finish(Some(Outcome::Completed)); }
                    running
                });
            }
        }
    }

    fn fork(&mut self, id: &str, task: String) {
        let (mut subagent, events) = Subagent::new(id, task, super::now());
        let call = self.tools.as_ref().and_then(|(_, calls)| calls.iter().rposition(|call| call.name == "Skill"));
        subagent.index = match (call, self.tools.as_mut()) {
            (Some(call), Some((index, calls))) => {
                calls.remove(call);
                let (index, calls) = (*index, calls.clone());
                if calls.is_empty() {
                    self.tools = None;
                    let _ = self.events.send(Event::Item(index, subagent.item()));
                    index
                } else {
                    let _ = self.events.send(Event::Item(index, Item::Tools { calls }));
                    self.push(subagent.item())
                }
            }
            _ => self.push(subagent.item()),
        };
        self.subagents.insert(id.to_owned(), (subagent, Transcript::new(events, &self.cwd)));
    }

    fn saw(&mut self, entry: &Value) {
        if let Some(at) = entry["timestamp"].as_str().and_then(super::epoch_ms) {
            self.span = Some((self.span.map_or(at, |(first, _)| first), at));
        }
    }

    fn following(&self) -> bool {
        self.subagents.values().any(|(subagent, transcript)| {
            subagent.status != Status::Done
                || transcript.tail.as_ref().is_some_and(Tail::open)
                || transcript.journal.as_ref().is_some_and(Tail::open)
                || transcript.following()
        })
    }

    /// The stream carries only the main conversation's own agents, so the rest are read from their session files.
    fn follow(&mut self) {
        let (Some(location), Some(session)) = (&self.location, &self.session) else { return };
        if self.agents.as_ref().is_none_or(|(known, _)| known != session)
            && let Some(file) = session_file(&location.env, session)
        {
            self.agents = Some((session.clone(), file.with_extension("").join("subagents")));
        }
        if let Some((_, directory)) = self.agents.clone() {
            let tasks: HashMap<String, String> = self.tasks.iter().map(|(task, tool)| (tool.clone(), task.clone())).collect();
            self.attach(&directory, &tasks, false);
        }
        self.read_followed();
    }

    fn attach(&mut self, directory: &Path, tasks: &HashMap<String, String>, nested: bool) {
        if nested {
            let forks: Vec<_> = self.skills.iter().filter(|(id, _)| tasks.contains_key(*id)).map(|(id, skill)| (id.clone(), skill.clone())).collect();
            for (id, skill) in forks {
                self.skills.remove(&id);
                self.fork(&id, format!("/{skill}"));
            }
        }
        for (id, (_, transcript)) in &mut self.subagents {
            if transcript.tail.is_none() && !transcript.fed
                && let Some(task) = tasks.get(id).filter(|task| nested || *task == id)
            {
                transcript.tail = Some(Tail::new(directory.join(format!("agent-{task}.jsonl"))));
            }
            transcript.attach(directory, tasks, true);
        }
    }

    fn read_followed(&mut self) {
        for (subagent, transcript) in self.subagents.values_mut() {
            transcript.read_own(subagent);
            transcript.read_followed();
            if subagent.update() {
                let _ = self.events.send(Event::Item(subagent.index, subagent.item()));
            }
        }
    }

    fn read_own(&mut self, subagent: &mut Subagent) {
        let finished = subagent.status == Status::Done;
        if let Some(mut tail) = self.tail.take() {
            for entry in tail.lines(finished).iter().filter_map(|line| entry(line.as_bytes())) {
                self.saw(&entry);
                if subagent.prompt.is_none() { subagent.prompt = agent_prompt(&entry).map(str::to_owned); }
                agent_model(subagent, &entry);
                self.nested(&entry, &entry["toolUseResult"]);
            }
            self.tail = Some(tail);
        }
        if let Some(mut journal) = self.journal.take() {
            for line in journal.lines(finished) {
                if let (Ok(entry), Some(directory)) = (serde_json::from_str::<Value>(&line), journal.path.parent()) {
                    self.journaled(&entry, directory);
                }
            }
            self.journal = Some(journal);
        }
    }

    fn journaled(&mut self, entry: &Value, directory: &Path) {
        let Some(agent) = entry["agentId"].as_str().filter(|agent| !agent.is_empty()) else { return };
        let path = directory.join(format!("agent-{agent}.jsonl"));
        match entry["type"].as_str() {
            Some("started") if !self.subagents.contains_key(agent) => {
                let label = entry["label"].as_str().unwrap_or("Agent").to_owned();
                let (mut subagent, events) = Subagent::new(agent, label, super::now());
                subagent.name = entry["phase"].as_str().map(str::to_owned);
                subagent.index = self.push(subagent.item());
                let mut transcript = Transcript::new(events, &self.cwd);
                transcript.tail = Some(Tail::new(path));
                self.subagents.insert(agent.to_owned(), (subagent, transcript));
            }
            Some(kind @ ("result" | "failed")) => {
                let Some((subagent, transcript)) = self.subagents.get_mut(agent) else { return };
                transcript.read_own(subagent);
                subagent.update();
                subagent.finish(Some(if kind == "result" { Outcome::Completed } else { Outcome::Failed }));
                timed(subagent, transcript);
                let report = entry["result"].as_str().map(str::to_owned).or_else(|| entry.get("result").map(Value::to_string));
                reported(subagent, report.as_deref(), [None; 3]);
                let _ = self.events.send(Event::Item(subagent.index, subagent.item()));
            }
            _ => {}
        }
    }

    fn settle(&mut self, outcome: Outcome) {
        for (subagent, _) in self.subagents.values_mut().filter(|(subagent, _)| subagent.status != Status::Done) {
            subagent.finish(Some(outcome));
            let _ = self.events.send(Event::Item(subagent.index, subagent.item()));
        }
    }

    fn run_shell(&mut self, command: String, setting: Option<&[String]>, progress: &UnboundedSender<shell::Progress>) {
        let started_at = super::now();
        let item = Item::Shell { elided: false, command: command.clone(), status: CommandStatus::Running, output: String::new(), pending: false, started_at: Some(started_at) };
        let index = self.push(item.clone());
        let env = self.location.as_ref().map(|location| location.env.clone()).unwrap_or_default();
        match shell::spawn(index, &command, setting, &self.cwd, &env, progress.clone()) {
            Ok(stop) => {
                self.running.insert(index, Running { item, stdout: shell::Capture::default(), stderr: shell::Capture::default(), stop: Some(stop) });
            }
            Err(error) => {
                let _ = self.events.send(Event::Item(index, Item::Shell { elided: false, command, status: CommandStatus::Failed, output: error.to_string(), pending: false, started_at: None }));
            }
        }
    }

    fn shell_progress(&mut self, progress: shell::Progress) {
        match progress {
            shell::Progress::Output { index, text, error } => {
                let Some(running) = self.running.get_mut(&index) else { return };
                if error { running.stderr.push(&text) } else { running.stdout.push(&text) }
                if let Item::Shell { output, .. } = &mut running.item && output.len() < shell::SHOWN {
                    output.push_str(&text);
                    if output.len() >= shell::SHOWN { output.push_str("\n… output truncated …"); }
                    let _ = self.events.send(Event::Item(index, running.item.clone()));
                }
            }
            shell::Progress::Exit { index, code } => {
                let Some(Running { mut item, stdout, stderr, .. }) = self.running.remove(&index) else { return };
                let Item::Shell { command, status, pending, started_at, .. } = &mut item else { return };
                *status = if code == Some(0) { CommandStatus::Ok } else { CommandStatus::Failed };
                *pending = true;
                *started_at = None;
                let block = shell::block(command, &stdout.text(), &stderr.text(), code);
                let _ = self.events.send(Event::Item(index, item.clone()));
                self.shell_context.push((index, item, block));
                self.report_shell_context();
            }
        }
    }

    fn stop_shells(&mut self) {
        for running in self.running.values_mut() {
            if let Some(stop) = running.stop.take() { let _ = stop.send(()); }
        }
    }

    fn stop_commands(&mut self) {
        for (id, (index, command, output, _, powershell)) in self.commands.drain() {
            self.activity.finish(&id, &self.events);
            let _ = self.events.send(Event::Item(index, Item::Command { elided: false, command, status: CommandStatus::Failed, output, started_at: None, powershell }));
        }
        for (subagent, transcript) in self.subagents.values_mut() {
            transcript.stop_commands();
            if subagent.update() { let _ = self.events.send(Event::Item(subagent.index, subagent.item())); }
        }
    }

    fn report_shell_context(&self) {
        let _ = self.events.send(Event::ShellContext(self.shell_context.iter().map(|(_, _, block)| block.clone()).collect()));
    }

    fn take_shell_context(&mut self) -> Option<String> {
        if self.shell_context.is_empty() { return None; }
        let blocks = std::mem::take(&mut self.shell_context).into_iter().map(|(index, mut item, block)| {
            if let Item::Shell { pending, .. } = &mut item { *pending = false; }
            let _ = self.events.send(Event::Item(index, item));
            block
        }).collect::<Vec<_>>();
        self.report_shell_context();
        Some(blocks.join("\n"))
    }

    /// Claude Code records a `!` command and its output as separate prompts, so output fills the latest command.
    fn shells(&mut self, parts: Vec<shell::Part>) {
        for part in parts {
            if let shell::Part::Input(command) = part {
                let item = Item::Shell { elided: false, command, status: CommandStatus::Ok, output: String::new(), pending: false, started_at: None };
                self.shell = Some((self.push(item.clone()), item));
                continue;
            }
            let Some((index, Item::Shell { output, status, .. })) = &mut self.shell else { continue };
            match part {
                shell::Part::Output(text) => output.push_str(&text),
                _ => *status = CommandStatus::Failed,
            }
            let (index, item) = (*index, self.shell.as_ref().unwrap().1.clone());
            let _ = self.events.send(Event::Item(index, item));
        }
    }

    fn restore_shell_context(&mut self, blocks: &[String]) {
        for block in blocks {
            self.shells(shell::parse(block).0);
            let Some((index, mut item)) = self.shell.take() else { continue };
            if let Item::Shell { pending, .. } = &mut item { *pending = true; }
            let _ = self.events.send(Event::Item(index, item.clone()));
            self.shell_context.push((index, item, block.clone()));
        }
    }

    fn compact(&mut self) {
        if std::mem::take(&mut self.compacted) {
            self.push(Item::compacted());
        }
    }

    fn worktree(&mut self, message: &Value) -> Option<PathBuf> {
        if !message["parent_tool_use_id"].is_null() || message["isReplay"] == true
            || message["session_id"].as_str()? != self.session.as_deref()? { return None; }
        let blocks = message["message"]["content"].as_array()?;
        match message["type"].as_str()? {
            "assistant" => {
                for block in blocks.iter().filter(|block| block["type"] == "tool_use") {
                    let action = match block["name"].as_str() {
                        Some("EnterWorktree") => Worktree::Enter,
                        Some("ExitWorktree") => Worktree::Exit,
                        _ => continue,
                    };
                    self.worktrees.insert(block["id"].as_str()?.to_owned(), action);
                }
                None
            }
            "user" => {
                let [block] = blocks.as_slice() else { return None };
                if block["type"] != "tool_result" { return None; }
                let action = self.worktrees.remove(block["tool_use_id"].as_str()?)?;
                if block["is_error"] == true { return None; }
                let result = &message["tool_use_result"];
                let path = match action {
                    Worktree::Enter => &result["worktreePath"],
                    Worktree::Exit => result.get("restoredCwd").unwrap_or(&result["originalCwd"]),
                };
                path.as_str().map(PathBuf::from)
            }
            _ => None,
        }
    }

    fn read(&mut self, message: &Value) {
        self.task_notification(message);
        let top = message["parent_tool_use_id"].is_null();
        match message["type"].as_str() {
            Some("system") if message["subtype"] == "task_started" => self.task_started(message),
            Some("system") if message["subtype"] == "background_tasks_changed" => self.background_tasks(&message["tasks"], message.get("owners")),
            Some("system") if message["subtype"] == "task_progress" => {
                if let Some(tool) = message["tool_use_id"].as_str().filter(|tool| self.workflows.contains(*tool))
                    && let Some((subagent, _)) = self.subagents.get_mut(tool)
                {
                    subagent.activity = message["description"].as_str().map(str::to_owned);
                    if let Some(workflow) = workflow(&message["workflow_progress"]) { subagent.workflow = Some(workflow); }
                    let _ = self.events.send(Event::Item(subagent.index, subagent.item()));
                }
            }
            Some("system") if message["subtype"] == "notification" && message["key"] == "fast-mode-overage-rejected" => {
                let text = message["text"].as_str().unwrap_or("Fast mode disabled").to_owned();
                self.push(Item::Notice { notice: Notice::Speed, text });
                if !self.replaying {
                    self.settings.chosen.speed = None;
                    self.fast_refused = true;
                    self.report_settings();
                }
            }
            Some("system") if message["subtype"] == "session_state_changed" => {
                if message["state"] == "running" && self.status == Status::Done {
                    self.report(Status::Working);
                }
            }
            Some("system") if message["subtype"] == "control_request_progress" => self.side_progress(message),
            Some("system") if message["subtype"] == "compact_boundary" => {
                self.push(Item::compacted());
                self.stale = !self.replaying;
            }
            Some("system") => {
                if top && message["subtype"] == "init"
                    && let Some(session) = message["session_id"].as_str()
                {
                    self.session = Some(session.to_owned());
                    self.forking = false;
                    let _ = self.events.send(Event::Session(session.to_owned()));
                    if let Some(version) = message["claude_code_version"].as_str() {
                        let _ = self.events.send(Event::Version(version.to_owned()));
                    }
                }
                if message["subtype"] == "init" {
                    // A finished background Workflow wakes Claude for a turn nobody sent.
                    if self.status == Status::Done { self.report(Status::Working); }
                    if !self.replaying {
                        let speed = self.settings.chosen.speed.clone();
                        self.fast_state(message);
                        if speed != self.settings.chosen.speed { self.report_settings(); }
                    }
                }
                if let Some(mode) = message["permissionMode"].as_str() {
                    self.observe(mode);
                }
            }
            Some("stream_event") if top => {
                if message["event"]["type"] == "message_start" {
                    let started = super::now().saturating_sub(message["ttft_ms"].as_u64().unwrap_or(0));
                    self.cached(&message["event"]["message"]["usage"], started);
                }
                self.stream(&message["event"])
            }
            Some("assistant") if top && message["local_command_source"].is_string() => self.local_output(&message["local_command_source"], &message["uuid"]),
            Some("assistant") if top => self.assistant(message, &message["thinking_duration_ms"], true),
            Some("user") if top => self.results(&message["message"]["content"], &message["tool_use_result"]),
            Some("assistant" | "user" | "stream_event") => {
                if let Some(parent) = message["parent_tool_use_id"].as_str() {
                    for block in message["message"]["content"].as_array().into_iter().flatten().filter(|block| block["type"] == "tool_use") {
                        if let Some(tool) = block["id"].as_str() { self.issued.insert(tool.to_owned(), parent.to_owned()); }
                    }
                    self.route(parent, message);
                }
            }
            Some("command_lifecycle") if message["state"] != "queued" => {
                if let Some(uuid) = message["command_uuid"].as_str() {
                    self.steering.remove(uuid);
                }
            }
            Some("control_request") if message["request"]["subtype"] == "can_use_tool" => {
                if let Some(id) = message["request_id"].as_str() {
                    let asked = &message["request"];
                    let agent = asked["agent_id"].as_str().and_then(|agent| self.tasks.get(agent));
                    let subagent = agent.or_else(|| asked["tool_use_id"].as_str().and_then(|tool| self.issued.get(tool))).cloned();
                    if let Some(subagent) = &subagent {
                        self.asking.insert(id.to_owned(), subagent.clone());
                        self.subagent_status(subagent, Status::Waiting);
                    }
                    self.inputs.insert(id.to_owned(), asked.clone());
                    self.ask(Request { kind: request(id, asked), subagent });
                }
            }
            Some("control_cancel_request") => self.resolve(message["request_id"].as_str().unwrap_or_default()),
            Some("result") => {
                let error_reported = std::mem::take(&mut self.error_reported);
                if !error_reported && message["terminal_reason"] != "aborted_streaming"
                    && (message["is_error"] == true || message["subtype"].as_str().is_some_and(|subtype| subtype.starts_with("error")))
                {
                    let errors = message["errors"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join("\n");
                    let text = if errors.is_empty() { format!("Claude Code did not complete the turn: {}", message["subtype"].as_str().unwrap_or("error")) } else { errors };
                    self.push(Item::Notice { notice: Notice::Error, text });
                }
                self.total(&message["modelUsage"]);
                // A steer Claude has not started yet runs as a turn of its own after this result.
                if self.steering.is_empty() {
                    self.report(Status::Done);
                }
            }
            Some("rate_limit_event") if !self.replaying => {
                let windows = &message["rate_limit_info"]["unifiedWindows"];
                let readings = WINDOWS.into_iter().filter_map(|(window, name)| {
                    let used = windows[name]["utilization"].as_f64()?;
                    let resets_at = windows[name]["resetsAt"].as_u64().map(|seconds| seconds * 1000);
                    Some(Reading::new(Agent::ClaudeCode, window, used, resets_at))
                });
                let _ = self.events.send(Event::Usage(readings.collect()));
            }
            Some("control_response") => self.answered(&message["response"]),
            Some("conversation_reset") => {
                let _ = self.events.send(Event::QuestionsTruncated(0));
                self.activity.clear(&self.events);
                self.call = None;
                self.window = None;
                self.len = 0;
                self.streaming.clear();
                self.thinking.clear();
                self.tools = None;
                self.commands.clear();
                self.snippets.clear();
                self.showing.clear();
                self.delegating.clear();
                self.edits.clear();
                self.subagents.clear();
                self.delegated.clear();
                self.issued.clear();
                self.asking.clear();
                self.todos.clear();
                self.creating.clear();
                self.tasks.clear();
                self.skills.clear();
                self.agents = None;
                self.background = Background::default();
                self.todos_held = false;
                self.pending.clear();
                self.checkpoints.clear();
                self.steering.clear();
                self.error_reported = false;
                let _ = self.events.send(Event::Reset);
                let _ = self.events.send(Event::Truncate(0));
            }
            _ => {}
        }
    }

    fn route(&mut self, parent: &str, message: &Value) -> bool {
        for (id, (subagent, transcript)) in &mut self.subagents {
            if id == parent {
                transcript.fed = true;
                transcript.saw(message);
                agent_model(subagent, message);
                transcript.nested(message, &message["tool_use_result"]);
            } else if !transcript.route(parent, message) {
                continue;
            }
            if subagent.update() {
                let _ = self.events.send(Event::Item(subagent.index, subagent.item()));
            }
            return true;
        }
        false
    }

    fn task_notification(&mut self, message: &Value) {
        match message["type"].as_str() {
            Some("system") if message["subtype"] == "task_updated" || message["subtype"] == "task_notification" => {
                // An agent can finish before the next tick has found it.
                if self.history.is_none() { self.follow(); }
                let task = message["task_id"].as_str();
                let status = message["status"].as_str().or_else(|| message["patch"]["status"].as_str());
                // An agent that stops to wait for its own background work is completed too, but has handed nothing back.
                if status == Some("completed") && message["handback"].is_null()
                    && let Some(task) = task.filter(|task| self.background.owns_live(task))
                {
                    self.background.waiting.insert(task.to_owned());
                    return;
                }
                let usage = &message["usage"];
                self.task_status(
                    task,
                    message["tool_use_id"].as_str(),
                    status,
                    message["summary"].as_str(),
                    [&usage["duration_ms"], &usage["tool_uses"], &usage["total_tokens"]].map(Value::as_u64),
                );
            }
            Some("user") => {
                let content = &message["message"]["content"];
                if let Some(text) = content.as_str() {
                    self.task_text(text);
                } else {
                    for block in content.as_array().into_iter().flatten() {
                        if let Some(text) = block["text"].as_str() { self.task_text(text); }
                    }
                }
            }
            Some("attachment") if message["attachment"]["type"] == "queued_command" => {
                if let Some(text) = message["attachment"]["prompt"].as_str() { self.task_text(text); }
            }
            _ => {}
        }
    }

    fn task_text(&mut self, text: &str) {
        for notification in text.split("<task-notification>").skip(1) {
            if let Some((notification, _)) = notification.split_once("</task-notification>") {
                let usage = tagged(notification, "usage").unwrap_or_default();
                let total = |tag: &str| tagged(usage, tag).and_then(|total| total.trim().parse().ok());
                self.task_status(
                    tagged(notification, "task-id"),
                    tagged(notification, "tool-use-id"),
                    tagged(notification, "status"),
                    tagged(notification, "result"),
                    [total("duration_ms"), total("tool_uses"), total("subagent_tokens").or_else(|| total("total_tokens"))],
                );
            }
        }
    }

    fn task_status(&mut self, task: Option<&str>, tool: Option<&str>, status: Option<&str>, report: Option<&str>, totals: [Option<u64>; 3]) {
        for (subagent, transcript) in self.subagents.values_mut() {
            transcript.task_status(task, tool, status, report, totals);
            if subagent.update() {
                let _ = self.events.send(Event::Item(subagent.index, subagent.item()));
            }
        }
        let resumed = tool.is_some_and(|tool| !self.subagents.contains_key(tool) && !self.commands.contains_key(tool));
        let tool = tool.filter(|tool| self.subagents.contains_key(*tool) || self.commands.contains_key(*tool))
            .or_else(|| task.and_then(|task| self.tasks.get(task).map(String::as_str))).map(str::to_owned);
        if let Some(outcome) = outcome(status) {
            if let Some((subagent, transcript)) = tool.as_ref().and_then(|tool| self.subagents.get_mut(tool)) {
                subagent.finish(Some(outcome));
                if task == tool.as_deref() { timed(subagent, transcript); }
                if transcript.journal.is_some() {
                    transcript.settle(outcome);
                    subagent.update();
                }
                // A resumed run's notification only says where its report went, and a forked skill's repeats its command.
                let report = report.filter(|report| !resumed && *report != subagent.task);
                reported(subagent, report, totals);
                let _ = self.events.send(Event::Item(subagent.index, subagent.item()));
            }
            if let Some((index, command, output, _, powershell)) = tool.as_ref().and_then(|tool| self.commands.remove(tool)) {
                let status = if status == Some("completed") { CommandStatus::Ok } else { CommandStatus::Failed };
                let _ = self.events.send(Event::Item(index, Item::Command { elided: false, command, status, output, started_at: None, powershell }));
            }
        }
    }

    fn called(&mut self, message: &Value) {
        let usage = &message["usage"];
        let sent = ["input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens"];
        let used = sent.iter().filter_map(|field| usage[field].as_u64()).sum();
        self.call = message["model"].as_str().map(|model| (model.to_owned(), used));
        self.stale = false;
        self.meter(None);
    }

    fn cached(&mut self, usage: &Value, started: u64) {
        let wrote = |field: &str| usage["cache_creation"][field].as_u64().is_some_and(|tokens| tokens > 0);
        let ttl = if wrote("ephemeral_5m_input_tokens") { Some(5 * MINUTE) } else if wrote("ephemeral_1h_input_tokens") { Some(HOUR) } else { None };
        self.ttl = ttl.or(self.ttl);
        let fields = ["cache_creation_input_tokens", "cache_read_input_tokens"];
        if !fields.iter().any(|field| usage[field].as_u64().is_some_and(|tokens| tokens > 0)) {
            return;
        }
        self.cache = Some(match self.ttl {
            Some(ttl) => Cache { expires: started + ttl, then: Lapse::Cold, settles: None },
            None => Cache { expires: started + 5 * MINUTE, then: Lapse::ProbablyCold, settles: Some(started + HOUR) },
        });
    }

    fn total(&mut self, models: &Value) {
        let Some(models) = models.as_object().filter(|models| !models.is_empty()) else { return };
        let count = |fields: &[&str]| {
            models.values().flat_map(|usage| fields.iter().filter_map(|field| usage[field].as_u64())).sum()
        };
        let input = count(&["inputTokens", "cacheReadInputTokens", "cacheCreationInputTokens"]);
        let output = count(&["outputTokens"]);
        if let Some((model, _)) = &self.call
            && let Some(window) = models.get(model).and_then(|usage| usage["contextWindow"].as_u64())
        {
            self.window = Some(window);
        }
        self.meter(Some(Tokens { input, output }));
    }

    fn meter(&self, tokens: Option<Tokens>) {
        let context = self.call.as_ref().zip(self.window).map(|((_, used), window)| Context { used: *used, window, cache: self.cache });
        if context.is_some() || tokens.is_some() {
            let _ = self.events.send(Event::Meters(context, tokens));
        }
    }

    /// Text blocks of a `streamed` message already arrived as stream events.
    fn assistant(&mut self, message: &Value, thinking: &Value, streamed: bool) {
        // A holder can replay a message start and final assistant block without its deltas.
        let missing_text = self.replaying && !self.streamed_text && self.message.as_deref().is_some_and(|id| message["message"]["id"] == id);
        self.begin(&message["message"]);
        let at = recorded_at(message);
        self.said_at = at;
        let blocks = message["message"]["content"].as_array().into_iter().flatten();
        if let Some(error) = message["error"].as_str() {
            self.error_reported |= streamed;
            let text: Vec<&str> = blocks.filter_map(|block| block["text"].as_str()).collect();
            let notice = if error == "rate_limit" { Notice::Limit } else { Notice::Error };
            self.push(Item::Notice { notice, text: text.join("\n") });
            return;
        }
        for block in blocks {
            match block["type"].as_str() {
                Some("text") if !streamed || missing_text => {
                    let text = block["text"].as_str().unwrap_or_default().to_owned();
                    let index = self.push(Item::Text { text: text.clone(), streaming: false, phase: self.phase, at });
                    self.said.push((index, text, at));
                }
                Some("thinking") => {
                    let streamed = self.thinking.pop_first().map(|(_, item)| item);
                    let text = block["thinking"].as_str().filter(|text| !text.is_empty()).map(str::to_owned)
                        .or_else(|| streamed.as_ref().map(|(_, text)| text.clone()).filter(|text| !text.is_empty()));
                    let item = Item::Thinking { elided: false, seconds: seconds(thinking.as_u64().unwrap_or_default()), text };
                    if let Some((index, _)) = streamed {
                        let _ = self.events.send(Event::Item(index, item));
                    } else {
                        self.push(item);
                    }
                }
                Some("tool_use") => {
                    if !presents(block["name"].as_str().unwrap_or_default()) {
                        self.phase = Phase::Commentary;
                        for (index, text, at) in self.said.drain(..) {
                            let _ = self.events.send(Event::Item(index, Item::Text { text, streaming: false, phase: Phase::Commentary, at }));
                        }
                    }
                    self.tool(block, &message["timestamp"]);
                }
                _ => {}
            }
        }
    }

    /// Only a tool call later in the same message shows that its text was said while working.
    fn begin(&mut self, message: &Value) {
        self.begin_id(message["id"].as_str());
    }

    fn begin_id(&mut self, id: Option<&str>) {
        if id.is_none() || self.message.as_deref() != id {
            self.message = id.map(str::to_owned);
            self.streamed_text = false;
            self.phase = Phase::Final;
            self.said.clear();
            self.said_at = None;
            self.thinking.clear();
        }
    }

    fn tool(&mut self, block: &Value, timestamp: &Value) {
        let (Some(id), Some(name)) = (block["id"].as_str(), block["name"].as_str()) else { return };
        let input = &block["input"];
        let text = |key: &str| input[key].as_str().unwrap_or_default().to_owned();
        let command = || input["command"].as_str().or(input["ws"]["url"].as_str()).unwrap_or_default().to_owned();
        if self.history.is_none() && name != super::questions::CLAUDE_TOOL {
            let label = match name {
                "Bash" | "PowerShell" | "Monitor" => format!("Running {}", command()),
                "Read" => format!("Reading {}", self.relative(&text("file_path"))),
                "Grep" | "Glob" => format!("Searching {}", text("pattern")),
                "WebFetch" => format!("Fetching {}", text("url")),
                "WebSearch" => format!("Searching the web for {}", text("query")),
                "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => format!("Editing {}", self.relative(&text("file_path"))),
                "Agent" | "Task" => format!("Starting agent: {}", text("description")),
                "Workflow" => "Starting workflow".to_owned(),
                _ => format!("Using {name}"),
            };
            self.activity.start(id, label, &self.events);
        }
        match name {
            super::delegation::CLAUDE_TOOL => { self.delegating.insert(id.to_owned()); }
            crate::media::CLAUDE_TOOL => { self.showing.insert(id.to_owned(), crate::media::TOOL); }
            crate::assistants::home::CLAUDE_TOOL => { self.showing.insert(id.to_owned(), crate::assistants::home::TOOL); }
            crate::assistants::linked::CLAUDE_TOOL => { self.showing.insert(id.to_owned(), crate::assistants::linked::TOOL); }
            crate::assistants::memory::CLAUDE_TOOL => { self.showing.insert(id.to_owned(), crate::assistants::memory::TOOL); }
            crate::assistants::integrations::CLAUDE_TOOL => { self.showing.insert(id.to_owned(), crate::assistants::integrations::TOOL); }
            crate::automations::CLAUDE_TOOL => { self.showing.insert(id.to_owned(), crate::automations::TOOL); }
            super::questions::CLAUDE_TOOL => {}
            html::CLAUDE_TOOL => {
                if let Some(item) = html::item(input) {
                    self.snippets.insert(id.to_owned(), item);
                } else {
                    self.call(ToolKind::Mcp, name, input.to_string());
                }
            }
            "Bash" | "PowerShell" | "Monitor" => {
                let command = command();
                let powershell = name == "PowerShell";
                let started_at = timestamp.as_str().and_then(super::epoch_ms).unwrap_or_else(super::now);
                let running = Item::Command { elided: false, command: command.clone(), status: CommandStatus::Running, output: String::new(), started_at: Some(started_at), powershell };
                let index = self.push(running);
                self.commands.insert(id.to_owned(), (index, command, String::new(), started_at, powershell));
            }
            "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => {
                self.edits.insert(id.to_owned(), name == "Write");
            }
            "Read" => self.call(ToolKind::Read, name, self.relative(&text("file_path"))),
            "Grep" | "Glob" => self.call(ToolKind::Search, name, text("pattern")),
            "WebFetch" => self.call(ToolKind::Fetch, name, text("url")),
            "WebSearch" => self.call(ToolKind::Web, name, text("query")),
            "Agent" | "Task" | "Workflow" => {
                let replaying = self.replaying || self.history.is_some();
                let started_at = timestamp.as_str().filter(|_| replaying).and_then(super::epoch_ms).unwrap_or_else(super::now);
                let task = if name == "Workflow" { "Workflow".to_owned() } else { text("description") };
                let (mut subagent, events) = Subagent::new(id, task, started_at);
                subagent.name = input["subagent_type"].as_str().filter(|kind| *kind != "general-purpose").map(str::to_owned);
                subagent.prompt = input["prompt"].as_str().or(input["script"].as_str()).map(str::to_owned);
                subagent.model = input["model"].as_str().map(str::to_owned);
                subagent.index = self.push(subagent.item());
                self.subagents.insert(id.to_owned(), (subagent, Transcript::new(events, &self.cwd)));
            }
            "Skill" => {
                self.skills.insert(id.to_owned(), text("skill"));
                self.call(ToolKind::Other, name, input.to_string());
            }
            "TodoWrite" => {
                let todos = input["todos"].as_array().into_iter().flatten().map(|todo| {
                    let text = todo["content"].as_str().unwrap_or_default().to_owned();
                    (String::new(), Todo { text, status: todo_status(todo["status"].as_str().unwrap_or_default()) })
                });
                self.todos = todos.collect();
                self.report_todos();
            }
            "SubagentHandback" => {
                self.push(Item::Text { text: text("message"), streaming: false, phase: Phase::Final, at: timestamp.as_str().and_then(super::epoch_ms) });
            }
            "TaskCreate" => {
                self.creating.insert(id.to_owned());
            }
            "TaskUpdate" => {
                let task = input["taskId"].as_str().unwrap_or_default();
                if input["status"] == "deleted" {
                    self.todos.retain(|(id, _)| id != task);
                } else if let Some((_, todo)) = self.todos.iter_mut().find(|(id, _)| id == task) {
                    if let Some(status) = input["status"].as_str() {
                        todo.status = todo_status(status);
                    }
                    if let Some(subject) = input["subject"].as_str() {
                        todo.text = subject.to_owned();
                    }
                }
                self.report_todos();
            }
            _ if name.starts_with("mcp__") => self.call(ToolKind::Mcp, name, input.to_string()),
            _ => self.call(ToolKind::Other, name, input.to_string()),
        }
    }

    fn nested(&mut self, message: &Value, result: &Value) {
        let content = &message["message"]["content"];
        match message["type"].as_str() {
            Some("assistant") => {
                let streamed = self.message.as_deref().is_some_and(|id| message["message"]["id"] == id)
                    && (!self.said.is_empty() || !self.streaming.is_empty());
                self.assistant(message, &message["thinking_duration_ms"], streamed);
            }
            Some("stream_event") => self.stream(&message["event"]),
            Some("user") => self.results(content, result),
            _ => {}
        }
    }

    fn results(&mut self, content: &Value, result: &Value) {
        for block in content.as_array().into_iter().flatten().filter(|block| block["type"] == "tool_result") {
            let Some(id) = block["tool_use_id"].as_str() else { continue };
            if block["is_error"] != true && result["answers"].is_object()
                && let Ok(questions) = serde_json::from_value::<Vec<Question>>(result["questions"].clone())
                && !questions.is_empty()
            {
                let answers = questions.iter().map(|question| {
                    recorded_answers(question, result["answers"][&question.question].as_str().unwrap_or_default())
                }).collect();
                let record = AnsweredQuestions { source: Some(id.to_owned()), after: self.len, questions, answers, responses: Default::default(), cancelled: false, instruction: None, images: Vec::new() };
                let _ = self.events.send(Event::QuestionsRecovered(record));
            }
            self.activity.finish(id, &self.events);
            if block["is_error"] != true && result["task_type"] == "local_bash" {
                self.task_status(result["task_id"].as_str(), None, Some("stopped"), None, [None; 3]);
            }
            if let Some(item) = self.snippets.remove(id) {
                if block["is_error"] != true {
                    self.push(item);
                }
            }
            if self.delegating.remove(id)
                && let Some(item) = super::delegation::item(block, self.location.as_ref().map(|location| location.data_dir.as_path()).or(self.data_dir.as_deref()))
            {
                if let Item::Subagent { id, .. } = &item
                    && !self.delegated.contains_key(id)
                {
                    self.delegated(item);
                }
            }
            if let Some(tool) = self.showing.remove(id) && block["is_error"] != true
                && let Some(item) = html::shown(tool, block)
            {
                self.push(item);
            }
            if let Some(write) = self.edits.remove(id) && block["is_error"] != true {
                self.edit(result, write);
            }
            if self.creating.remove(id)
                && let (Some(task), Some(text)) = (result["task"]["id"].as_str(), result["task"]["subject"].as_str())
            {
                self.todos.push((task.to_owned(), Todo { text: text.to_owned(), status: TodoStatus::Pending }));
                self.report_todos();
            }
            if let Some(agent) = result["resumedAgentId"].as_str().and_then(|agent| self.tasks.get(agent)).cloned() {
                self.resume(&agent);
            }
            self.skills.remove(id);
            let forked = result["status"] == "forked";
            if forked && !self.subagents.contains_key(id) {
                self.fork(id, format!("/{}", result["commandName"].as_str().unwrap_or("skill")));
            }
            if let Some((subagent, transcript)) = self.subagents.get_mut(id) {
                if let Some(task) = result["agentId"].as_str() { self.tasks.insert(task.to_owned(), id.to_owned()); }
                if !self.skip_subagents && let Some(history) = &self.history
                    && let Some(agent) = result["agentId"].as_str().map(str::to_owned).or_else(|| spawned_agent(history, id))
                {
                    let path = history.with_extension("").join("subagents").join(format!("agent-{agent}.jsonl"));
                    replay_agent(subagent, transcript, history, &path, self.nested_replay);
                }
                if let Some(name) = result["workflowName"].as_str() {
                    self.workflows.insert(id.to_owned());
                    subagent.workflow.get_or_insert_default();
                    subagent.name = Some(name.to_owned());
                    if let Some(summary) = result["summary"].as_str() { subagent.task = summary.to_owned(); }
                }
                if !self.skip_subagents && let Some(directory) = result["transcriptDir"].as_str() {
                    transcript.journal = Some(Tail::new(Path::new(directory).join("journal.jsonl")));
                    if self.history.is_some() {
                        transcript.read_own(subagent);
                        transcript.read_followed();
                    }
                }
                subagent.update();
                if forked || result["totalDurationMs"].is_null() { timed(subagent, transcript); }
                if let Some(model) = result["resolvedModel"].as_str() {
                    subagent.model = Some(model.to_owned());
                }
                if result["isAsync"] != true && result["status"] != "async_launched" && result["background"] != true {
                    let texts: Vec<&str> = result["content"].as_array().into_iter().flatten().filter_map(|block| block["text"].as_str()).collect();
                    let text = texts.join("\n");
                    let text = text.split_once("</tools-used-before-summary>").map_or(text.as_str(), |(_, rest)| rest).trim_start();
                    let report = Some(text.to_owned()).filter(|report| !report.is_empty()).or_else(|| result["result"].as_str().map(str::to_owned));
                    let fallback = if block["is_error"] == true { Outcome::Failed } else { Outcome::Completed };
                    subagent.finish(Some(outcome(result["status"].as_str()).unwrap_or(fallback)));
                    let totals = [&result["totalDurationMs"], &result["totalToolUseCount"], &result["totalTokens"]].map(Value::as_u64);
                    reported(subagent, report.as_deref(), totals);
                }
                let _ = self.events.send(Event::Item(subagent.index, subagent.item()));
            }
            let Some((index, command, _, started_at, powershell)) = self.commands.remove(id) else {
                continue;
            };
            let output = match &block["content"] {
                Value::String(text) => text.clone(),
                blocks => {
                    let texts: Vec<&str> = blocks.as_array().into_iter().flatten().filter_map(|block| block["text"].as_str()).collect();
                    texts.join("\n")
                }
            };
            let task = result["backgroundTaskId"].as_str().or(result["taskId"].as_str());
            let status = if block["is_error"] == true {
                CommandStatus::Failed
            } else if let Some(task) = task {
                self.tasks.insert(task.to_owned(), id.to_owned());
                self.background.commands.insert(task.to_owned());
                self.commands.insert(id.to_owned(), (index, command.clone(), output.clone(), started_at, powershell));
                CommandStatus::Running
            } else {
                CommandStatus::Ok
            };
            let _ = self.events.send(Event::Item(index, Item::Command { elided: false, command, status, output, started_at: (status == CommandStatus::Running).then_some(started_at), powershell }));
        }
        if interrupted(content) {
            self.push(Item::interrupted());
        }
    }

    /// A created file's patch is empty, and a notebook edit reports the whole notebook before and after instead.
    fn edit(&mut self, result: &Value, write: bool) {
        let text = |key: &str| result[key].as_str().unwrap_or_default();
        let diff = match result["structuredPatch"].as_array() {
            Some(_) if result["type"] == "create" => unified("", text("content")),
            Some(hunks) => hunks.iter().map(hunk).collect(),
            None => unified(text("original_file"), text("updated_file")),
        };
        let path = result["filePath"].as_str().unwrap_or(text("notebook_path"));
        if !path.is_empty() {
            self.push(Item::edit(self.relative(path), diff, write));
        }
    }

    fn call(&mut self, kind: ToolKind, name: &str, detail: String) {
        let call = ToolCall::new(kind, name, detail);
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

    fn relative(&self, path: &str) -> String {
        super::relative(&self.cwd, path)
    }

    fn stream(&mut self, event: &Value) {
        if event["type"] == "message_start" {
            self.begin(&event["message"]);
            return self.called(&event["message"]);
        }
        let Some(block) = event["index"].as_u64() else { return };
        let activity_id = format!("block:{block}");
        if event["type"] == "content_block_start" {
            let content = &event["content_block"];
            match content["type"].as_str() {
                Some("thinking") => self.activity.start(&activity_id, "Thinking…".to_owned(), &self.events),
                Some("text") => self.activity.start(&activity_id, "Writing response…".to_owned(), &self.events),
                Some("tool_use") => {
                    if let (Some(id), Some(name)) = (content["id"].as_str(), content["name"].as_str())
                        && name != super::questions::CLAUDE_TOOL
                    {
                        self.activity.start(id, format!("Using {name}"), &self.events);
                    }
                }
                _ => {}
            }
        }
        if event["type"] == "content_block_stop" { self.activity.finish(&activity_id, &self.events); }
        match event["type"].as_str() {
            Some("content_block_start") if event["content_block"]["type"] == "thinking" => {
                let text = event["content_block"]["thinking"].as_str().unwrap_or_default().to_owned();
                let index = self.push(Item::Thinking { elided: false, seconds: 0, text: Some(text.clone()) });
                self.thinking.insert(block, (index, text));
            }
            Some("content_block_delta") if event["delta"]["type"] == "thinking_delta" => {
                if let Some((index, text)) = self.thinking.get_mut(&block) {
                    text.push_str(event["delta"]["thinking"].as_str().unwrap_or_default());
                    let _ = self.events.send(Event::Item(*index, Item::Thinking { elided: false, seconds: 0, text: Some(text.clone()) }));
                }
            }
            Some("content_block_start") if event["content_block"]["type"] == "text" => {
                self.streamed_text = true;
                let text = event["content_block"]["text"].as_str().unwrap_or_default().to_owned();
                let index = self.push(Item::Text { text: text.clone(), streaming: true, phase: self.phase, at: None });
                self.streaming.insert(block, (index, text));
            }
            Some("content_block_delta") if event["delta"]["type"] == "text_delta" => {
                if let Some((index, text)) = self.streaming.get_mut(&block) {
                    text.push_str(event["delta"]["text"].as_str().unwrap_or_default());
                    let item = Item::Text { text: text.clone(), streaming: true, phase: self.phase, at: None };
                    let _ = self.events.send(Event::Item(*index, item));
                }
            }
            Some("content_block_stop") => {
                if let Some((index, text)) = self.streaming.remove(&block) {
                    let _ = self.events.send(Event::Item(index, Item::Text { text: text.clone(), streaming: false, phase: self.phase, at: self.said_at }));
                    self.said.push((index, text, self.said_at));
                }
            }
            _ => {}
        }
    }
}

fn recorded_at(message: &Value) -> Option<u64> {
    message["timestamp"].as_str().and_then(super::epoch_ms)
}

fn presents(name: &str) -> bool {
    name == "ExitPlanMode" || name.strip_prefix("mcp__").and_then(|name| name.split_once("__")).is_some_and(|(server, tool)| super::presents(server, tool))
}

fn hunk(hunk: &Value) -> String {
    let count = |key: &str| hunk[key].as_u64().unwrap_or_default();
    let mut text = format!("@@ -{},{} +{},{} @@\n", count("oldStart"), count("oldLines"), count("newStart"), count("newLines"));
    for line in hunk["lines"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        text.push_str(line);
        text.push('\n');
    }
    text
}

fn outcome(status: Option<&str>) -> Option<Outcome> {
    match status? {
        "completed" => Some(Outcome::Completed),
        "failed" => Some(Outcome::Failed),
        "stopped" | "killed" => Some(Outcome::Stopped),
        _ => None,
    }
}

/// A Subagent the script has called but not yet started carries no agent id.
fn workflow(progress: &Value) -> Option<Workflow> {
    let entries = progress.as_array()?;
    let agents = || entries.iter().filter(|entry| entry["type"] == "workflow_agent");
    Some(Workflow {
        phases: entries.iter().filter(|entry| entry["type"] == "workflow_phase").filter_map(|phase| phase["title"].as_str().map(str::to_owned)).collect(),
        queued: agents().filter(|agent| agent["agentId"].is_null() && agent["state"] == "start")
            .map(|agent| Queued { label: agent["label"].as_str().unwrap_or("Agent").to_owned(), phase: agent["phaseTitle"].as_str().map(str::to_owned) }).collect(),
        attempts: agents().filter_map(|agent| Some((agent["agentId"].as_str()?.to_owned(), agent["attempt"].as_u64().filter(|attempt| *attempt > 1)?))).collect(),
    })
}

fn reported(subagent: &mut Subagent, report: Option<&str>, [duration, tools, tokens]: [Option<u64>; 3]) {
    if let Some(report) = report {
        subagent.report = Some(report.to_owned());
    }
    subagent.duration = duration.or(subagent.duration);
    subagent.tools = tools.map(|tools| tools as usize).or(subagent.tools);
    subagent.tokens = tokens.or(subagent.tokens);
}

fn todo_status(status: &str) -> TodoStatus {
    match status {
        "in_progress" => TodoStatus::Active,
        "completed" => TodoStatus::Done,
        _ => TodoStatus::Pending,
    }
}

/// The prompt a session-file user entry records: slash commands are stored as tags, and their output is not a prompt.
fn prompt(content: &str) -> Option<String> {
    if content.starts_with("<local-command-") {
        return None;
    }
    if !content.starts_with("<command-") {
        return Some(content.to_owned());
    }
    let tag = |name: &str| {
        let start = content.find(&format!("<{name}>"))? + name.len() + 2;
        let end = content[start..].find(&format!("</{name}>"))?;
        Some(content[start..start + end].trim())
    };
    let name = tag("command-name")?;
    Some(match tag("command-args") {
        Some(args) if !args.is_empty() => format!("{name} {args}"),
        _ => name.to_owned(),
    })
}

#[cfg(test)]
mod request_tests {
    use super::*;

    #[test]
    fn a_powershell_command_offers_no_rule_broader_than_itself() {
        let command = "Get-ChildItem -Recurse | Where-Object Length -gt 1mb; Remove-Item build -Recurse";
        let wildcard = "Get-ChildItem *.log | Remove-Item; git status";
        for (command, rule, allowed) in [(command, "Get-ChildItem:*", false), (command, "Get-ChildItem -Recurse", false), (command, command, true), (wildcard, wildcard, false)] {
            let asked = json!({
                "tool_name": "PowerShell", "input": { "command": command },
                "permission_suggestions": [{ "type": "addRules", "rules": [{ "toolName": "PowerShell", "ruleContent": rule }], "behavior": "allow", "destination": "localSettings" }],
            });
            let RequestKind::Command { words, suggestion, allow_rules, powershell, .. } = request("id", &asked) else { panic!("{asked}") };
            assert_eq!((words, suggestion, allow_rules, powershell), (vec![vec![command.to_owned()]], Vec::new(), Some(allowed), true), "{command} {rule}");
        }
    }
}

#[cfg(test)]
mod result_tests {
    use super::*;

    #[test]
    fn a_turn_claude_starts_itself_shows_as_working() {
        let (events, mut received) = mpsc::unbounded_channel();
        let mut transcript = Transcript::new(events, Path::new("/project"));
        transcript.read(&json!({ "type": "system", "subtype": "session_state_changed", "state": "running" }));
        transcript.read(&json!({ "type": "result", "subtype": "success" }));
        transcript.read(&json!({ "type": "system", "subtype": "session_state_changed", "state": "idle" }));
        transcript.read(&json!({ "type": "system", "subtype": "session_state_changed", "state": "running" }));
        let mut statuses = Vec::new();
        while let Ok(event) = received.try_recv() {
            if let Event::Status(status) = event { statuses.push(status); }
        }
        assert_eq!(statuses, [Status::Working, Status::Done, Status::Working]);
    }

    #[test]
    fn api_errors_are_reported_once_without_hiding_later_failures() {
        let (events, mut received) = mpsc::unbounded_channel();
        let mut transcript = Transcript::new(events, Path::new("/project"));
        transcript.read(&json!({
            "type": "assistant", "error": "model_not_found",
            "message": { "content": [{ "type": "text", "text": "Unknown model" }] },
        }));
        transcript.read(&json!({
            "type": "result", "subtype": "success", "is_error": true,
            "terminal_reason": "api_error", "result": "Unknown model",
        }));
        transcript.read(&json!({
            "type": "result", "subtype": "error_during_execution", "is_error": true,
            "errors": ["Next turn failed"],
        }));
        let mut errors = Vec::new();
        while let Ok(event) = received.try_recv() {
            if let Event::Item(_, Item::Notice { notice: Notice::Error, text }) = event {
                errors.push(text);
            }
        }
        assert_eq!(errors, ["Unknown model", "Next turn failed"]);
    }

    #[test]
    fn aborted_streams_finish_without_error_notices() {
        for reason in [Value::Null, json!("aborted_streaming"), json!("error")] {
            let (events, mut received) = mpsc::unbounded_channel();
            let mut transcript = Transcript::new(events, Path::new("/project"));
            transcript.read(&json!({
                "type": "result", "subtype": "error_during_execution", "is_error": true,
                "terminal_reason": reason, "errors": ["diagnostic"],
            }));
            let mut errors = Vec::new();
            let mut done = false;
            while let Ok(event) = received.try_recv() {
                match event {
                    Event::Item(_, Item::Notice { notice: Notice::Error, text }) => errors.push(text),
                    Event::Status(Status::Done) => done = true,
                    _ => {}
                }
            }
            assert!(done);
            let expected = if reason == "aborted_streaming" { vec![] } else { vec!["diagnostic"] };
            assert_eq!(errors, expected, "{reason}");
        }
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;

    fn usage(five_minute: u64, hour: u64) -> Value {
        json!({
            "input_tokens": 2, "cache_read_input_tokens": 15481, "cache_creation_input_tokens": five_minute + hour,
            "cache_creation": { "ephemeral_5m_input_tokens": five_minute, "ephemeral_1h_input_tokens": hour },
        })
    }

    fn call(transcript: &mut Transcript, usage: Value, ttft: u64, lifetime: u64) -> Cache {
        let message = json!({ "id": Uuid::new_v4().to_string(), "model": "claude-opus-5-5", "content": [], "usage": usage });
        let before = super::super::now();
        transcript.read(&json!({ "type": "stream_event", "ttft_ms": ttft, "event": { "type": "message_start", "message": message } }));
        let after = super::super::now();
        let cache = transcript.cache.unwrap();
        assert!((before - ttft + lifetime..=after - ttft + lifetime).contains(&cache.expires), "{cache:?}");
        cache
    }

    #[test]
    fn a_call_keeps_the_cache_warm_for_the_lifetime_it_wrote() {
        let mut transcript = Transcript::new(mpsc::unbounded_channel().0, Path::new("/project"));
        let cache = call(&mut transcript, usage(0, 8933), 2 * MINUTE, HOUR);
        assert_eq!(cache.then, Lapse::Cold);
        call(&mut transcript, usage(0, 0), MINUTE, HOUR);
        call(&mut transcript, usage(120, 8933), 1000, 5 * MINUTE);
    }

    #[test]
    fn a_read_of_unknown_lifetime_is_probably_cold_after_five_minutes_and_cold_after_an_hour() {
        let mut transcript = Transcript::new(mpsc::unbounded_channel().0, Path::new("/project"));
        let cache = call(&mut transcript, usage(0, 0), 2 * MINUTE, 5 * MINUTE);
        assert_eq!(cache.then, Lapse::ProbablyCold);
        assert_eq!(cache.settles.map(|settles| settles - cache.expires), Some(HOUR - 5 * MINUTE));
    }

    #[test]
    fn a_replayed_session_dates_its_cache_from_the_last_response() {
        let mut transcript = Transcript::new(mpsc::unbounded_channel().0, Path::new("/project"));
        for (id, timestamp) in [("msg_1", "2026-10-16T20:38:11.100Z"), ("msg_2", "2026-10-16T20:41:23.293Z")] {
            transcript.recorded(&json!({
                "type": "assistant", "timestamp": timestamp,
                "message": { "id": id, "role": "assistant", "content": [], "usage": usage(0, 8933) },
            }));
        }
        assert_eq!(transcript.cache, Some(Cache { expires: 1792183283293 + HOUR, then: Lapse::Cold, settles: None }));
    }
}

#[cfg(test)]
mod subagent_tests {
    use super::*;
    struct Files {
        root: tempfile::TempDir,
        env: BTreeMap<String, String>,
        session: PathBuf,
        agents: PathBuf,
    }

    fn files() -> Files {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("projects/project");
        let agents = project.join("session/subagents");
        fs::create_dir_all(&agents).unwrap();
        let session = project.join("session.jsonl");
        fs::write(&session, "").unwrap();
        let env = BTreeMap::from([("CLAUDE_CONFIG_DIR".to_owned(), root.path().display().to_string())]);
        Files { root, env, session, agents }
    }

    fn lines_of(entries: &[Value]) -> String {
        entries.iter().map(|entry| format!("{entry}\n")).collect()
    }

    fn append(path: &Path, text: &str) {
        use std::io::Write;
        fs::OpenOptions::new().create(true).append(true).open(path).unwrap().write_all(text.as_bytes()).unwrap();
    }

    fn live(files: &Files) -> (Transcript, UnboundedReceiver<Event>) {
        let (events, received) = mpsc::unbounded_channel();
        let mut transcript = Transcript::new(events, Path::new("/project"));
        transcript.location = Some(Location { data_dir: files.root.path().to_owned(), id: "chat".to_owned(), env: files.env.clone(), routing: String::new(), errand: None });
        transcript.session = Some("session".to_owned());
        (transcript, received)
    }

    fn apply(received: &mut UnboundedReceiver<Event>, items: &mut BTreeMap<usize, Item>) {
        while let Ok(event) = received.try_recv() {
            if let Event::Item(index, item) = event { items.insert(index, item); }
        }
    }

    fn agent_entries() -> Vec<Value> {
        vec![
            json!({ "type": "user", "promptId": "prompt", "timestamp": "2026-11-05T14:00:00.000Z", "isSidechain": true, "message": { "content": "Do the thing" } }),
            json!({ "type": "assistant", "timestamp": "2026-11-05T14:00:01.000Z", "isSidechain": true, "message": { "id": "one", "content": [
                { "type": "tool_use", "id": "echo", "name": "Bash", "input": { "command": "echo one" } },
            ] } }),
            json!({ "type": "user", "timestamp": "2026-11-05T14:00:02.000Z", "isSidechain": true, "message": { "content": [
                { "type": "tool_result", "tool_use_id": "echo", "content": "one" },
            ] } }),
            json!({ "type": "assistant", "timestamp": "2026-11-05T14:00:03.000Z", "isSidechain": true, "message": { "id": "two", "content": [{ "type": "text", "text": "All done." }] } }),
        ]
    }

    fn assert_agent(item: Option<&Item>, id: &str, label: &str, outcome: Option<Outcome>) {
        let Some(Item::Subagent { id: found, task, status, outcome: ended, prompt, report, items, .. }) = item else { panic!("{item:?}") };
        assert_eq!((found.as_str(), task.as_str(), *status, *ended), (id, label, Status::Done, outcome));
        assert_eq!(report.as_deref(), Some("All done."));
        assert_eq!(prompt.as_deref(), Some("Do the thing"));
        assert!(matches!(items.as_slice(), [Item::Command { command, status: CommandStatus::Ok, output, .. }] if command == "echo one" && output == "one"), "{items:?}");
    }

    #[test]
    fn a_tail_returns_only_complete_new_lines() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("agent.jsonl");
        let mut tail = Tail::new(path.clone());
        assert!(tail.lines(false).is_empty());
        append(&path, "one\ntw");
        assert_eq!(tail.lines(false), ["one"]);
        assert!(tail.lines(false).is_empty());
        append(&path, "o\n");
        assert_eq!(tail.lines(false), ["two"]);
        assert!(tail.open());
        for _ in 0..TAIL_IDLE_TICKS { tail.lines(true); }
        assert!(!tail.open());
        append(&path, "three\n");
        assert_eq!(tail.lines(true), ["three"]);
        assert!(tail.open());
    }

    #[test]
    fn a_forked_skill_called_by_a_subagent_is_read_from_its_session_file() {
        let files = files();
        let (mut transcript, mut received) = live(&files);
        let mut items = BTreeMap::new();
        append(&files.agents.join("agent-forktask.jsonl"), &lines_of(&agent_entries()));
        for message in [
            json!({ "type": "assistant", "parent_tool_use_id": null, "message": { "content": [{ "type": "tool_use", "id": "outer", "name": "Agent", "input": { "description": "outer" } }] } }),
            json!({ "type": "system", "subtype": "task_started", "task_id": "outertask", "tool_use_id": "outer", "task_type": "local_agent", "description": "outer" }),
            json!({ "type": "assistant", "parent_tool_use_id": "outer", "message": { "content": [{ "type": "tool_use", "id": "skill", "name": "Skill", "input": { "skill": "forky" } }] } }),
            json!({ "type": "system", "subtype": "task_started", "task_id": "forktask", "tool_use_id": "skill", "task_type": "local_agent", "parent_task_id": "outertask", "description": "/forky" }),
            json!({ "type": "system", "subtype": "task_notification", "task_id": "forktask", "tool_use_id": "skill", "status": "completed", "summary": "/forky" }),
        ] { transcript.read(&message); }
        transcript.follow();
        apply(&mut received, &mut items);
        let Some(Item::Subagent { items: nested, .. }) = items.get(&0) else { panic!("{items:?}") };
        assert_agent(nested.first(), "skill", "/forky", Some(Outcome::Completed));
    }

    #[test]
    fn a_typed_forked_command_is_followed_live_and_restored_from_history() {
        let files = files();
        let (mut transcript, mut received) = live(&files);
        let mut items = BTreeMap::new();
        let path = files.agents.join("agent-forktask.jsonl");
        transcript.read(&json!({ "type": "system", "subtype": "task_started", "task_id": "forktask", "task_type": "local_agent",
            "description": "/forky", "prompt": "Do the thing", "subagent_type": "general-purpose", "skip_transcript": true, "ambient": true }));
        assert!(transcript.following());
        let entries = agent_entries();
        append(&path, &lines_of(&entries[..2]));
        transcript.follow();
        apply(&mut received, &mut items);
        let Some(Item::Subagent { status: Status::Working, items: nested, .. }) = items.get(&0) else { panic!("{items:?}") };
        assert!(matches!(nested.as_slice(), [Item::Command { status: CommandStatus::Running, .. }]), "{nested:?}");
        append(&path, &lines_of(&entries[2..]));
        transcript.read(&json!({ "type": "system", "subtype": "task_notification", "task_id": "forktask", "status": "completed", "summary": "/forky" }));
        transcript.follow();
        transcript.read(&json!({ "type": "assistant", "parent_tool_use_id": "forked-command-forky", "message": { "content": [{ "type": "tool_use", "id": "echo", "name": "Bash", "input": { "command": "echo one" } }] } }));
        apply(&mut received, &mut items);
        assert_agent(items.get(&0), "forktask", "/forky", Some(Outcome::Completed));
        for _ in 0..=TAIL_IDLE_TICKS { transcript.follow(); }
        assert!(!transcript.following());

        fs::write(files.agents.join("agent-forktask.meta.json"), json!({ "agentType": "general-purpose" }).to_string()).unwrap();
        append(&files.agents.join("agent-inner.jsonl"), &lines_of(&[json!({ "type": "user", "promptId": "prompt", "message": { "content": "Inner" } })]));
        fs::write(files.agents.join("agent-inner.meta.json"), json!({ "toolUseId": "t", "parentAgentId": "forktask" }).to_string()).unwrap();
        append(&files.session, &lines_of(&[
            json!({ "type": "user", "uuid": "a", "parentUuid": null, "promptId": "prompt", "message": { "content": "/forky now" } }),
            json!({ "type": "system", "subtype": "local_command", "uuid": "b", "parentUuid": "a", "isMeta": false, "content": "<local-command-stdout>All done.</local-command-stdout>" }),
        ]));
        let (mut restored, mut received) = live(&files);
        restored.history(&files.env, "session", None, true, false);
        let mut items = BTreeMap::new();
        apply(&mut received, &mut items);
        assert!(matches!(items.get(&0), Some(Item::User { text, .. }) if text == "/forky now"), "{items:?}");
        assert_agent(items.get(&1), "forktask", "/forky", Some(Outcome::Completed));
        let Some(Item::Subagent { totals: Some(totals), .. }) = items.get(&1) else { panic!("{items:?}") };
        assert_eq!(totals.duration_ms, 3000);
        assert!(matches!(items.get(&2), Some(Item::Text { text, phase: Phase::Final, .. }) if text == "All done."), "{items:?}");
        assert_eq!(items.len(), 3);
        restored.follow();
        apply(&mut received, &mut items);
        assert_agent(items.get(&1), "forktask", "/forky", Some(Outcome::Completed));
    }

    #[test]
    fn an_agent_nested_under_an_agent_fills_from_its_session_file() {
        let files = files();
        let (mut transcript, mut received) = live(&files);
        let mut items = BTreeMap::new();
        for message in [
            json!({ "type": "assistant", "parent_tool_use_id": null, "message": { "content": [{ "type": "tool_use", "id": "outer", "name": "Agent", "input": { "description": "outer" } }] } }),
            json!({ "type": "system", "subtype": "task_started", "task_id": "outertask", "tool_use_id": "outer", "task_type": "local_agent", "description": "outer" }),
            json!({ "type": "assistant", "parent_tool_use_id": "outer", "message": { "content": [{ "type": "tool_use", "id": "inner", "name": "Agent", "input": { "description": "inner", "prompt": "Do the thing" } }] } }),
            json!({ "type": "system", "subtype": "task_started", "task_id": "innertask", "tool_use_id": "inner", "parent_task_id": "outertask", "task_type": "local_agent", "description": "inner" }),
        ] { transcript.read(&message); }
        append(&files.agents.join("agent-innertask.jsonl"), &lines_of(&agent_entries()));
        append(&files.agents.join("agent-outertask.jsonl"), &lines_of(&[json!({ "type": "assistant", "message": { "content": [{ "type": "text", "text": "Duplicated from the stream" }] } })]));
        transcript.follow();
        transcript.read(&json!({ "type": "system", "subtype": "task_notification", "task_id": "innertask", "tool_use_id": "inner", "status": "completed", "summary": "All done." }));
        apply(&mut received, &mut items);
        let Some(Item::Subagent { items: outer, .. }) = items.get(&0) else { panic!("{items:?}") };
        assert_eq!(outer.len(), 1, "{outer:?}");
        assert_agent(outer.first(), "inner", "inner", Some(Outcome::Completed));

        fs::write(files.agents.join("agent-innertask.meta.json"), json!({ "toolUseId": "inner", "parentAgentId": "outertask" }).to_string()).unwrap();
        fs::write(files.agents.join("agent-outertask.meta.json"), json!({ "toolUseId": "outer", "isFork": true }).to_string()).unwrap();
        fs::write(files.agents.join("agent-outertask.jsonl"), lines_of(&[
            json!({ "type": "fork-context-ref", "agentId": "outertask" }),
            json!({ "type": "assistant", "parentUuid": null, "message": { "id": "o", "content": [{ "type": "tool_use", "id": "outer", "name": "Agent", "input": { "description": "outer", "subagent_type": "fork" } }] } }),
            json!({ "type": "user", "message": { "content": [{ "type": "tool_result", "tool_use_id": "outer", "content": [{ "type": "text", "text": "Fork started — that fork is you." }] }] } }),
            json!({ "type": "user", "message": { "content": "Outer prompt" } }),
            json!({ "type": "assistant", "message": { "id": "a", "content": [{ "type": "tool_use", "id": "inner", "name": "Agent", "input": { "description": "inner", "prompt": "Do the thing" } }] } }),
            json!({ "type": "user", "message": { "content": [{ "type": "tool_result", "tool_use_id": "inner", "content": [{ "type": "text", "text": "All done." }] }] } }),
        ])).unwrap();
        append(&files.session, &lines_of(&[
            json!({ "type": "assistant", "uuid": "a", "parentUuid": null, "message": { "content": [{ "type": "tool_use", "id": "outer", "name": "Agent", "input": { "description": "outer" } }] } }),
            json!({ "type": "user", "uuid": "b", "parentUuid": "a", "message": { "content": [{ "type": "tool_result", "tool_use_id": "outer", "content": "x" }] }, "toolUseResult": {
                "status": "completed", "agentId": "outertask", "content": [{ "type": "text", "text": "  <tools-used-before-summary>Agent</tools-used-before-summary>\nOuter report" }], "totalDurationMs": 5 } }),
        ]));
        let (mut restored, mut received) = live(&files);
        restored.history(&files.env, "session", None, true, false);
        let mut items = BTreeMap::new();
        apply(&mut received, &mut items);
        let Some(Item::Subagent { report, items: outer, .. }) = items.get(&0) else { panic!("{items:?}") };
        assert_eq!(report.as_deref(), Some("Outer report"));
        assert_agent(outer.first(), "inner", "inner", Some(Outcome::Completed));
        let Some(Item::Subagent { totals: Some(totals), .. }) = outer.first() else { panic!("{outer:?}") };
        assert_eq!(totals.duration_ms, 3000);
    }

    #[test]
    fn a_workflows_agents_are_explorable_live_and_from_history() {
        let files = files();
        let directory = files.agents.join("workflows/run");
        fs::create_dir_all(&directory).unwrap();
        let (mut transcript, mut received) = live(&files);
        let mut items = BTreeMap::new();
        let call = json!({ "type": "tool_use", "id": "run", "name": "Workflow", "input": { "script": "phase('Go')" } });
        let launched = json!({ "status": "async_launched", "taskId": "wf", "taskType": "local_workflow", "workflowName": "probe", "summary": "Probe", "transcriptDir": directory });
        let launch = json!({ "type": "tool_result", "tool_use_id": "run", "content": "Workflow launched" });
        transcript.read(&json!({ "type": "assistant", "parent_tool_use_id": null, "message": { "content": [call] } }));
        transcript.read(&json!({ "type": "system", "subtype": "task_started", "task_id": "wf", "tool_use_id": "run", "task_type": "local_workflow", "workflow_name": "probe", "description": "Probe" }));
        transcript.read(&json!({ "type": "user", "parent_tool_use_id": null, "message": { "content": [launch] }, "tool_use_result": launched }));
        append(&directory.join("journal.jsonl"), &lines_of(&[
            json!({ "type": "launched" }),
            json!({ "type": "started", "key": "k", "agentId": "one", "label": "Finder", "phase": "Go" }),
            json!({ "type": "started", "key": "l", "agentId": "two", "label": "Abandoned", "phase": "Go" }),
        ]));
        append(&directory.join("agent-one.jsonl"), &lines_of(&agent_entries()[..2]));
        transcript.follow();
        apply(&mut received, &mut items);
        let Some(Item::Subagent { name, items: agents, .. }) = items.get(&0) else { panic!("{items:?}") };
        assert_eq!(name.as_deref(), Some("probe"));
        assert_eq!(agents.len(), 2, "{agents:?}");
        assert!(matches!(&agents[0], Item::Subagent { task, name: Some(phase), status: Status::Working, items, .. } if task == "Finder" && phase == "Go" && items.len() == 1), "{agents:?}");
        append(&directory.join("agent-one.jsonl"), &lines_of(&agent_entries()[2..]));
        append(&directory.join("journal.jsonl"), &lines_of(&[json!({ "type": "result", "key": "k", "agentId": "one", "result": "All done." })]));
        transcript.follow();
        transcript.read(&json!({ "type": "system", "subtype": "task_notification", "task_id": "wf", "tool_use_id": "run", "status": "completed", "summary": "Finished" }));
        for _ in 0..=TAIL_IDLE_TICKS { transcript.follow(); }
        assert!(!transcript.following());
        apply(&mut received, &mut items);
        let check = |item: Option<&Item>| {
            let Some(Item::Subagent { task, name, status: Status::Done, items: agents, .. }) = item else { panic!("{item:?}") };
            assert_eq!((task.as_str(), name.as_deref()), ("Probe", Some("probe")));
            assert_agent(agents.first(), "one", "Finder", Some(Outcome::Completed));
            assert!(matches!(agents.get(1), Some(Item::Subagent { status: Status::Done, outcome: Some(Outcome::Completed), .. })), "{agents:?}");
        };
        check(items.get(&0));

        append(&files.session, &lines_of(&[
            json!({ "type": "assistant", "uuid": "a", "parentUuid": null, "message": { "content": [call] } }),
            json!({ "type": "user", "uuid": "b", "parentUuid": "a", "message": { "content": [launch] }, "toolUseResult": launched }),
            json!({ "type": "user", "uuid": "c", "parentUuid": "b", "isMeta": true, "message": { "content":
                "<task-notification>\n<task-id>wf</task-id>\n<tool-use-id>run</tool-use-id>\n<status>completed</status>\n<result>Finished</result>\n</task-notification>" } }),
        ]));
        let (mut restored, mut received) = live(&files);
        restored.history(&files.env, "session", None, true, false);
        let mut items = BTreeMap::new();
        apply(&mut received, &mut items);
        check(items.get(&0));
        for _ in 0..=TAIL_IDLE_TICKS { restored.follow(); }
        assert!(!restored.following());
        apply(&mut received, &mut items);
        check(items.get(&0));
    }

    #[test]
    fn typed_command_output_shows_once_live_and_from_history() {
        let files = files();
        let (mut transcript, mut received) = live(&files);
        let mut items = BTreeMap::new();
        let output = |uuid: &str, source: &str, text: &str| json!({ "type": "assistant", "parent_tool_use_id": null, "uuid": uuid, "local_command_source": source,
            "message": { "id": uuid, "model": "<synthetic>", "content": [{ "type": "text", "text": text }] } });
        for message in [
            output("usage", "<local-command-stdout>## Usage</local-command-stdout>", "## Usage"),
            output("failed", "<local-command-stderr>Bad arguments</local-command-stderr>", "Bad arguments"),
            output("silent", "<local-command-stdout></local-command-stdout>", ""),
            json!({ "type": "system", "subtype": "compact_boundary" }),
            output("usage", "<local-command-stdout>## Usage</local-command-stdout>", "## Usage"),
            json!({ "type": "user", "parent_tool_use_id": null, "message": { "content": "<local-command-stdout>Compacted PostCompact [hook output]</local-command-stdout>" } }),
            json!({ "type": "assistant", "parent_tool_use_id": null, "message": { "id": "model", "content": [{ "type": "text", "text": "Not streamed" }] } }),
        ] { transcript.read(&message); }
        apply(&mut received, &mut items);
        let texts: Vec<_> = items.values().filter_map(|item| match item { Item::Text { text, phase: Phase::Final, streaming: false, .. } => Some(text.as_str()), _ => None }).collect();
        assert_eq!(texts, ["## Usage", "Bad arguments"], "{items:?}");
        assert_eq!(items.values().filter(|item| matches!(item, Item::Text { .. })).count(), 2);

        append(&files.session, &lines_of(&[
            json!({ "type": "user", "uuid": "a", "parentUuid": null, "promptId": "p", "message": { "content": "<command-name>/usage</command-name>\n<command-message>usage</command-message>\n<command-args></command-args>" } }),
            json!({ "type": "system", "subtype": "local_command", "uuid": "b", "parentUuid": "a", "isMeta": false, "content": "<local-command-stdout>## Usage</local-command-stdout>" }),
            json!({ "type": "system", "subtype": "local_command", "uuid": "c", "parentUuid": "b", "isMeta": false, "content": "<local-command-stdout></local-command-stdout>" }),
        ]));
        let (mut restored, mut received) = live(&files);
        restored.history(&files.env, "session", None, true, false);
        let mut items = BTreeMap::new();
        apply(&mut received, &mut items);
        assert!(matches!(items.get(&0), Some(Item::User { text, .. }) if text == "/usage"), "{items:?}");
        assert!(matches!(items.get(&1), Some(Item::Text { text, .. }) if text == "## Usage"), "{items:?}");
        assert_eq!(items.len(), 2, "{items:?}");
    }

    #[test]
    fn user_started_tasks_are_rows_and_memory_housekeeping_stays_hidden() {
        let (events, mut received) = mpsc::unbounded_channel();
        let mut transcript = Transcript::new(events, Path::new("/project"));
        let mut items = BTreeMap::new();
        for (task, kind) in [("scan", "auto_mode_scan"), ("import", "local_memory_import"), ("dream", "dream"), ("save", "post_turn_memory")] {
            transcript.read(&json!({ "type": "system", "subtype": "task_started", "task_id": task, "task_type": kind, "description": kind, "skip_transcript": true, "ambient": true }));
        }
        transcript.read(&json!({ "type": "system", "subtype": "task_notification", "task_id": "scan", "status": "completed", "skip_transcript": true, "ambient": true }));
        apply(&mut received, &mut items);
        assert_eq!(items.len(), 2, "{items:?}");
        assert!(matches!(items.get(&0), Some(Item::Subagent { id, task, status: Status::Done, outcome: Some(Outcome::Completed), .. }) if id == "scan" && task == "auto_mode_scan"), "{items:?}");
        assert!(matches!(items.get(&1), Some(Item::Subagent { id, status: Status::Working, .. }) if id == "import"), "{items:?}");
    }

    #[test]
    fn an_unforked_skill_stays_a_tool_call_and_a_task_with_no_agent_stays_hidden() {
        let (events, mut received) = mpsc::unbounded_channel();
        let mut transcript = Transcript::new(events, Path::new("/project"));
        let mut items = BTreeMap::new();
        transcript.read(&json!({ "type": "assistant", "parent_tool_use_id": null, "message": { "content": [{ "type": "tool_use", "id": "skill", "name": "Skill", "input": { "skill": "plain" } }] } }));
        transcript.read(&json!({ "type": "user", "parent_tool_use_id": null, "message": { "content": [{ "type": "tool_result", "tool_use_id": "skill", "content": "Launching skill" }] },
            "tool_use_result": { "success": true, "commandName": "plain" } }));
        transcript.read(&json!({ "type": "system", "subtype": "task_started", "task_id": "dream", "task_type": "dream", "description": "Dreaming", "skip_transcript": true }));
        transcript.read(&json!({ "type": "system", "subtype": "task_started", "task_id": "shell", "task_type": "local_bash", "description": "sleep" }));
        apply(&mut received, &mut items);
        assert!(matches!(items.get(&0), Some(Item::Tools { calls }) if calls[0].name == "Skill"), "{items:?}");
        assert_eq!(items.len(), 1);
    }

    #[test]
    fn a_workflow_keeps_working_past_its_launch_until_its_task_finishes() {
        let (events, mut received) = mpsc::unbounded_channel();
        let mut transcript = Transcript::new(events, Path::new("/project"));
        let mut latest = move || std::iter::from_fn(|| received.try_recv().ok()).filter_map(|event| match event {
            Event::Item(_, item @ Item::Subagent { .. }) => Some(item),
            _ => None,
        }).last().unwrap();
        transcript.read(&json!({ "type": "assistant", "message": { "content": [{
            "type": "tool_use", "id": "run", "name": "Workflow", "input": { "script": "phase('Reply')" },
        }] } }));
        transcript.read(&json!({ "type": "system", "subtype": "task_started", "task_id": "task", "tool_use_id": "run",
            "task_type": "local_workflow", "workflow_name": "pair", "description": "Two agents" }));
        transcript.read(&json!({ "type": "user", "message": { "content": [{ "type": "tool_result", "tool_use_id": "run", "content": "Workflow launched" }] },
            "tool_use_result": { "status": "async_launched" } }));
        transcript.read(&json!({ "type": "system", "subtype": "task_progress", "task_id": "task", "tool_use_id": "run", "description": "Reply: alpha", "workflow_progress": [
            { "type": "workflow_phase", "index": 1, "title": "Reply" },
            { "type": "workflow_phase", "index": 2, "title": "Check" },
            { "type": "workflow_agent", "label": "alpha", "phaseTitle": "Reply", "agentId": "one", "state": "start", "attempt": 2 },
            { "type": "workflow_agent", "label": "beta", "phaseTitle": "Reply", "state": "start" },
        ] }));
        // Claude Code leaves the snapshot out of some progress messages.
        transcript.read(&json!({ "type": "system", "subtype": "task_progress", "task_id": "task", "tool_use_id": "run", "description": "Reply: alpha" }));
        let Item::Subagent { name, task, status, activity, prompt, workflow, .. } = latest() else { unreachable!() };
        assert_eq!((name.as_deref(), task.as_str(), status), (Some("pair"), "Two agents", Status::Working));
        assert_eq!((activity.as_deref(), prompt.as_deref()), (Some("Reply: alpha"), Some("phase('Reply')")));
        assert_eq!(workflow, Some(Workflow {
            phases: vec!["Reply".to_owned(), "Check".to_owned()],
            queued: vec![Queued { label: "beta".to_owned(), phase: Some("Reply".to_owned()) }],
            attempts: [("one".to_owned(), 2)].into(),
        }));

        transcript.read(&json!({ "type": "system", "subtype": "task_notification", "task_id": "task", "tool_use_id": "run", "status": "failed", "summary": "It broke" }));
        let Item::Subagent { status, outcome, report, workflow, .. } = latest() else { unreachable!() };
        assert_eq!((status, outcome, report.as_deref()), (Status::Done, Some(Outcome::Failed), Some("It broke")));
        assert!(workflow.unwrap().queued.is_empty(), "a Subagent still queued when the Workflow ends never runs");
    }

    #[test]
    fn a_refused_fast_request_drops_to_standard_and_says_so() {
        let (events, mut received) = mpsc::unbounded_channel();
        let mut transcript = Transcript::new(events, Path::new("/project"));
        transcript.settings.chosen.speed = Some("fast".to_owned());
        transcript.read(&json!({ "type": "system", "subtype": "notification", "key": "fast-mode-overage-rejected", "text": "Fast mode disabled · Out of usage credits" }));
        assert_eq!(transcript.settings.chosen.speed, None);
        assert!(transcript.fast_refused, "the driver stops Claude asking for Fast");
        assert!(std::iter::from_fn(|| received.try_recv().ok()).any(|event| matches!(event,
            Event::Item(_, Item::Notice { notice: Notice::Speed, text }) if text == "Fast mode disabled · Out of usage credits")));
    }

    #[test]
    fn a_fast_choice_claude_cannot_serve_drops_to_standard_and_says_why() {
        let (events, mut received) = mpsc::unbounded_channel();
        let mut transcript = Transcript::new(events, Path::new("/project"));
        transcript.settings.chosen.speed = Some("fast".to_owned());

        transcript.fast_state(&json!({ "fast_mode_state": "off", "fast_mode_disabled_reason": "pending" }));
        assert_eq!(transcript.settings.chosen.speed.as_deref(), Some("fast"), "the organization's status is still loading");
        transcript.fast_state(&json!({ "fast_mode_state": "cooldown" }));
        assert_eq!(transcript.settings.chosen.speed.as_deref(), Some("fast"), "a rate-limit pause ends by itself");

        transcript.fast_state(&json!({ "fast_mode_state": "off", "fast_mode_disabled_reason": "extra_usage_disabled" }));
        assert_eq!(transcript.settings.chosen.speed, None);
        assert!(std::iter::from_fn(|| received.try_recv().ok()).any(|event| matches!(event,
            Event::Item(_, Item::Notice { notice: Notice::Speed, text }) if text == "Fast mode requires usage credits")));
    }

    #[test]
    fn a_turn_nobody_sent_reports_the_chat_as_working() {
        let (events, mut received) = mpsc::unbounded_channel();
        let mut transcript = Transcript::new(events, Path::new("/project"));
        transcript.read(&json!({ "type": "system", "subtype": "init", "session_id": "session" }));
        assert!(std::iter::from_fn(|| received.try_recv().ok()).any(|event| matches!(event, Event::Status(Status::Working))));
    }

    #[test]
    fn subagents_stream_partial_text_and_thinking_without_duplicates() {
        let (events, mut received) = mpsc::unbounded_channel();
        let mut transcript = Transcript::new(events, Path::new("/project"));
        transcript.read(&json!({ "type": "assistant", "message": { "content": [{
            "type": "tool_use", "id": "child", "name": "Agent", "input": { "description": "Review" },
        }] } }));
        for event in [
            json!({ "type": "message_start", "message": { "id": "reply" } }),
            json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "thinking", "thinking": "" } }),
            json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "thinking_delta", "thinking": "Checking the implementation." } }),
            json!({ "type": "content_block_stop", "index": 0 }),
            json!({ "type": "content_block_start", "index": 1, "content_block": { "type": "text", "text": "" } }),
            json!({ "type": "content_block_delta", "index": 1, "delta": { "type": "text_delta", "text": "The first finding" } }),
        ] {
            transcript.read(&json!({ "type": "stream_event", "parent_tool_use_id": "child", "event": event }));
        }
        let items = std::iter::from_fn(|| received.try_recv().ok()).filter_map(|event| match event {
            Event::Item(_, Item::Subagent { status: Status::Working, items, .. }) => Some(items),
            _ => None,
        }).last().unwrap();
        assert!(items.iter().any(|item| matches!(item, Item::Thinking { text, .. } if text.as_deref() == Some("Checking the implementation."))), "{items:?}");
        assert!(items.iter().any(|item| matches!(item, Item::Text { text, streaming: true, .. } if text == "The first finding")), "{items:?}");
        transcript.read(&json!({ "type": "stream_event", "parent_tool_use_id": "child", "event": { "type": "content_block_stop", "index": 1 } }));
        transcript.read(&json!({ "type": "assistant", "parent_tool_use_id": "child", "message": { "id": "reply", "content": [
            { "type": "thinking", "thinking": "Checking the implementation." },
            { "type": "text", "text": "The first finding" },
        ] } }));
        let items = &transcript.subagents["child"].0.items;
        assert_eq!(items.iter().filter(|item| matches!(item, Item::Thinking { .. })).count(), 1);
        assert_eq!(items.iter().filter(|item| matches!(item, Item::Text { .. })).count(), 1);
    }

    #[test]
    fn subagents_publish_text_and_thinking_while_working() {
        let (events, mut received) = mpsc::unbounded_channel();
        let mut transcript = Transcript::new(events, Path::new("/project"));
        transcript.read(&json!({ "type": "assistant", "message": { "content": [{
            "type": "tool_use", "id": "child", "name": "Agent", "input": { "description": "Review" },
        }] } }));
        transcript.read(&json!({ "type": "assistant", "parent_tool_use_id": "child", "message": { "content": [
            { "type": "thinking", "thinking": "Checking the implementation." },
            { "type": "text", "text": "Reading the relevant files." },
            { "type": "tool_use", "id": "read", "name": "Read", "input": { "file_path": "/project/main.rs" } },
        ] } }));
        let items = std::iter::from_fn(|| received.try_recv().ok()).filter_map(|event| match event {
            Event::Item(_, Item::Subagent { status: Status::Working, items, .. }) => Some(items),
            _ => None,
        }).last().unwrap();
        assert!(items.iter().any(|item| matches!(item, Item::Thinking { text, .. } if text.as_deref() == Some("Checking the implementation."))), "{items:?}");
        assert!(items.iter().any(|item| matches!(item, Item::Text { text, .. } if text == "Reading the relevant files.")), "{items:?}");
        assert!(items.iter().any(|item| matches!(item, Item::Tools { calls } if calls.iter().any(|call| call.name == "Read"))), "{items:?}");
    }

    #[tokio::test]
    async fn shell_output_waits_for_the_next_prompt_and_returns_from_history() {
        let (events, mut received) = mpsc::unbounded_channel();
        let cwd = tempfile::tempdir().unwrap();
        let mut transcript = Transcript::new(events, cwd.path());
        let (progress, mut progressed) = mpsc::unbounded_channel();
        let script = if cfg!(windows) { "[Console]::Write('out'); [Console]::Error.Write('<err>'); exit 3" } else { "printf out; printf '<err>' >&2; exit 3" };
        transcript.run_shell(script.to_owned(), None, &progress);
        while !transcript.running.is_empty() {
            transcript.shell_progress(progressed.recv().await.unwrap());
        }
        let blocks = transcript.take_shell_context().unwrap();
        assert!(blocks.contains("<bash-stderr>&lt;err&gt;</bash-stderr><bash-exit-code>3</bash-exit-code>"), "{blocks}");
        let (mut items, mut contexts) = (BTreeMap::new(), Vec::new());
        while let Ok(event) = received.try_recv() {
            match event {
                Event::Item(index, item) => { items.insert(index, item); }
                Event::ShellContext(blocks) => contexts.push(blocks.len()),
                _ => {}
            }
        }
        assert_eq!(contexts, [1, 0]);
        assert!(matches!(&items[&0], Item::Shell { status: CommandStatus::Failed, output, pending: false, .. } if output.contains("out") && output.contains("<err>")));

        let (events, mut received) = mpsc::unbounded_channel();
        let mut history = Transcript::new(events, Path::new("/"));
        for content in [format!("{blocks}\n\nWhy?"), "<bash-input> ls</bash-input>".to_owned(), "<bash-stdout>a &gt; b</bash-stdout><bash-stderr></bash-stderr>".to_owned()] {
            history.recorded(&json!({ "type": "user", "message": { "content": content } }));
        }
        let mut items = BTreeMap::new();
        while let Ok(event) = received.try_recv() {
            if let Event::Item(index, item) = event { items.insert(index, item); }
        }
        assert_eq!(items.len(), 3);
        assert!(matches!(&items[&0], Item::Shell { command, status: CommandStatus::Failed, output, .. } if command == script && output.ends_with("<err>")));
        assert!(matches!(&items[&1], Item::User { text, .. } if text == "Why?"));
        assert!(matches!(&items[&2], Item::Shell { command, status: CommandStatus::Ok, output, .. } if command == "ls" && output == "a > b"));
    }

    #[test]
    fn background_shells_remain_running_until_ended_live_and_from_history() {
        for (tool, key) in [("Bash", "backgroundTaskId"), ("Monitor", "taskId")] {
            for recorded in [false, true] {
                for status in ["completed", "failed", "stopped", "killed", "unlisted"] {
                    let (events, mut received) = mpsc::unbounded_channel();
                    let mut transcript = Transcript::new(events, Path::new("/project"));
                    let feed = |transcript: &mut Transcript, message: &Value| {
                        if recorded { transcript.recorded(&entry(message.to_string().as_bytes()).unwrap()); } else { transcript.read(message); }
                    };
                    let list = |tasks: Value| json!({ "type": "system", "subtype": "background_tasks_changed", "tasks": tasks });
                    feed(&mut transcript, &json!({ "type": "assistant", "timestamp": "2026-11-05T14:00:00Z", "message": { "content": [{
                        "type": "tool_use", "id": "shell", "name": tool, "input": { "command": "pnpm dev" },
                    }] } }));
                    let mut result = json!({ "type": "user", "message": { "content": [{
                        "type": "tool_result", "tool_use_id": "shell", "content": "Server starting",
                    }] } });
                    result[if recorded { "toolUseResult" } else { "tool_use_result" }] = json!({ key: "task" });
                    feed(&mut transcript, &result);
                    transcript.read(&list(json!([{ "task_id": "task" }])));
                    feed(&mut transcript, &json!({ "type": "user", "promptSource": "system", "message": { "content":
                        "<task-notification><task-id>task</task-id><event>Ready</event></task-notification>"
                    } }));
                    let mut items = BTreeMap::new();
                    while let Ok(event) = received.try_recv() {
                        if let Event::Item(index, item) = event { items.insert(index, item); }
                    }
                    assert!(matches!(items.get(&0), Some(Item::Command { status: CommandStatus::Running, output, started_at, .. }) if output == "Server starting" && *started_at == Some(1_793_887_200_000)));
                    if status == "unlisted" {
                        transcript.read(&list(json!([])));
                    } else {
                        feed(&mut transcript, &json!({ "type": "user", "promptSource": "system", "message": { "content": format!(
                            "<task-notification><task-id>task</task-id><status>{status}</status></task-notification>"
                        ) } }));
                    }
                    while let Ok(event) = received.try_recv() {
                        if let Event::Item(index, item) = event { items.insert(index, item); }
                    }
                    let expected = if status == "completed" { CommandStatus::Ok } else { CommandStatus::Failed };
                    assert!(matches!(items.get(&0), Some(Item::Command { status, output, started_at, .. }) if *status == expected && output == "Server starting" && started_at.is_none()));
                    assert_eq!(items.len(), 1);
                    assert!(transcript.commands.is_empty());
                }
            }
        }
    }

    #[test]
    fn task_stop_finishes_only_the_stopped_shell_after_success() {
        for recorded in [false, true] {
            for error in [true, false] {
                let (events, mut received) = mpsc::unbounded_channel();
                let mut transcript = Transcript::new(events, Path::new("/project"));
                for id in ["finished", "active"] {
                    let assistant = json!({ "type": "assistant", "message": { "content": [{
                        "type": "tool_use", "id": id, "name": "Bash", "input": { "command": id, "run_in_background": true },
                    }] } });
                    let mut result = json!({ "type": "user", "message": { "content": [{
                        "type": "tool_result", "tool_use_id": id, "content": "Ready",
                    }] } });
                    result[if recorded { "toolUseResult" } else { "tool_use_result" }] = json!({ "backgroundTaskId": format!("task-{id}") });
                    for entry in [assistant, result] {
                        if recorded { transcript.recorded(&entry); } else { transcript.read(&entry); }
                    }
                }
                let mut result = json!({ "type": "user", "message": { "content": [{
                    "type": "tool_result", "tool_use_id": "stop", "is_error": error, "content": "TaskStop result",
                }] } });
                result[if recorded { "toolUseResult" } else { "tool_use_result" }] = json!({
                    "message": "Successfully stopped task: task-finished (finished)",
                    "task_id": "task-finished", "task_type": "local_bash", "command": "finished",
                });
                if recorded { transcript.recorded(&result); } else { transcript.read(&result); }
                let mut items = BTreeMap::new();
                while let Ok(event) = received.try_recv() {
                    if let Event::Item(index, item) = event { items.insert(index, item); }
                }
                let expected = if error { CommandStatus::Running } else { CommandStatus::Failed };
                assert!(matches!(&items[&0], Item::Command { status, output, .. } if *status == expected && output == "Ready"));
                assert!(matches!(&items[&1], Item::Command { status: CommandStatus::Running, .. }));
            }
        }
    }

    #[test]
    fn background_completion_is_restored_without_hiding_active_agents() {
        for status in ["completed", "failed", "stopped", "killed"] {
            for recorded in [false, true] {
                for shape in ["system", "updated", "text", "blocks", "attachment"] {
                    let (events, mut received) = mpsc::unbounded_channel();
                    let mut transcript = Transcript::new(events, Path::new("/project"));
                    let mut entries = Vec::new();
                    for id in ["finished", "active"] {
                        entries.push(json!({ "type": "assistant", "message": { "content": [{
                            "type": "tool_use", "id": id, "name": "Agent", "input": { "description": id },
                        }] } }));
                        let mut result = json!({ "type": "user", "message": { "content": [{
                            "type": "tool_result", "tool_use_id": id, "content": "Async agent launched successfully.",
                        }] } });
                        result[if recorded { "toolUseResult" } else { "tool_use_result" }] = json!({ "isAsync": true, "agentId": format!("agent-{id}") });
                        entries.push(result);
                    }
                    let notification = format!("<task-notification>\n<task-id>agent-finished</task-id>\n<status>{status}</status>\n</task-notification>");
                    entries.push(match shape {
                        "system" => json!({ "type": "system", "subtype": "task_notification", "task_id": "agent-finished", "tool_use_id": "resumed-tool", "status": status }),
                        "updated" => json!({ "type": "system", "subtype": "task_updated", "tool_use_id": "finished", "patch": { "status": status } }),
                        "text" => json!({ "type": "user", "promptSource": "system", "message": { "content": notification } }),
                        "blocks" => json!({ "type": "user", "promptSource": "system", "message": { "content": [{ "type": "text", "text": notification }] } }),
                        _ => json!({ "type": "attachment", "isMeta": true, "renderedRole": "system", "attachment": { "type": "queued_command", "prompt": notification } }),
                    });
                    if recorded {
                        let directory = tempfile::tempdir().unwrap();
                        let project = directory.path().join("projects/test");
                        fs::create_dir_all(&project).unwrap();
                        fs::write(project.join("session.jsonl"), entries.iter().map(Value::to_string).collect::<Vec<_>>().join("\n")).unwrap();
                        let env = BTreeMap::from([("CLAUDE_CONFIG_DIR".to_owned(), directory.path().to_str().unwrap().to_owned())]);
                        transcript.history(&env, "session", None, false, false);
                    } else {
                        for entry in entries { transcript.read(&entry); }
                    }
                    let mut items = BTreeMap::new();
                    while let Ok(event) = received.try_recv() {
                        if let Event::Item(index, item) = event { items.insert(index, item); }
                    }
                    let statuses: Vec<_> = items.values().filter_map(|item| match item {
                        Item::Subagent { task, status, outcome, .. } => Some((task.as_str(), *status, *outcome)),
                        _ => None,
                    }).collect();
                    let outcome = match status {
                        "completed" => Outcome::Completed,
                        "failed" => Outcome::Failed,
                        _ => Outcome::Stopped,
                    };
                    assert_eq!(statuses, [("finished", Status::Done, Some(outcome)), ("active", Status::Working, None)], "{status}, recorded: {recorded}, {shape}");
                    assert!(!items.values().any(|item| matches!(item, Item::User { .. })));
                }
            }
        }
    }

    fn latest_subagent(received: &mut mpsc::UnboundedReceiver<Event>) -> Option<(Status, Option<Outcome>, Option<String>)> {
        let mut latest = None;
        while let Ok(event) = received.try_recv() {
            if let Event::Item(_, Item::Subagent { status, outcome, report, .. }) = event {
                latest = Some((status, outcome, report));
            }
        }
        latest
    }

    #[test]
    fn resumed_subagent_runs_until_its_new_run_finishes() {
        let (events, mut received) = mpsc::unbounded_channel();
        let mut transcript = Transcript::new(events, Path::new("/project"));
        for message in [
            json!({ "type": "assistant", "message": { "content": [{ "type": "tool_use", "id": "agent", "name": "Agent", "input": { "description": "Review" } }] } }),
            json!({ "type": "system", "subtype": "task_started", "task_id": "reviewer", "tool_use_id": "agent" }),
            json!({ "type": "user", "tool_use_result": { "status": "completed", "agentId": "reviewer", "content": [{ "type": "text", "text": "First report" }] }, "message": { "content": [
                { "type": "tool_result", "tool_use_id": "agent", "content": "First report" },
            ] } }),
        ] {
            transcript.read(&message);
        }
        assert_eq!(latest_subagent(&mut received), Some((Status::Done, Some(Outcome::Completed), Some("First report".to_owned()))));

        for message in [
            json!({ "type": "assistant", "message": { "content": [{ "type": "tool_use", "id": "resume", "name": "SendMessage", "input": { "to": "reviewer" } }] } }),
            json!({ "type": "system", "subtype": "task_started", "task_id": "reviewer", "tool_use_id": "resume", "is_backgrounded": true }),
            json!({ "type": "user", "tool_use_result": { "success": true, "resumedAgentId": "reviewer" }, "message": { "content": [
                { "type": "tool_result", "tool_use_id": "resume", "content": "Resuming agent" },
            ] } }),
            json!({ "type": "result", "subtype": "success" }),
        ] {
            transcript.read(&message);
        }
        assert_eq!(latest_subagent(&mut received), Some((Status::Working, None, None)));

        let listed = |tasks: Value| json!({ "type": "system", "subtype": "background_tasks_changed", "tasks": tasks });
        let mut status = |messages: &[Value]| {
            for message in messages { transcript.read(message); }
            transcript.end_waits();
            transcript.subagents["agent"].0.status
        };
        assert_eq!(status(&[
            listed(json!([])),
            listed(json!([{ "task_id": "reviewer" }, { "task_id": "helper", "parent_task_id": "reviewer" }])),
            listed(json!([{ "task_id": "reviewer" }, { "task_id": "tests", "parent_task_id": "helper" }])),
            json!({ "type": "system", "subtype": "task_updated", "task_id": "reviewer", "patch": { "status": "completed" } }),
            json!({ "type": "system", "subtype": "task_notification", "task_id": "reviewer", "tool_use_id": "agent", "status": "completed", "summary": "Not reported yet" }),
            listed(json!([{ "task_id": "tests", "parent_task_id": "helper" }])),
        ]), Status::Working, "it waits on its own background work");
        assert_eq!(status(&[listed(json!([])), listed(json!([{ "task_id": "reviewer" }]))]), Status::Working, "its work resumes it");
        assert_eq!(status(&[listed(json!([]))]), Status::Done, "nothing is left to resume it");
        assert_eq!(status(&[
            json!({ "type": "system", "subtype": "task_started", "task_id": "reviewer", "tool_use_id": "agent", "is_backgrounded": true }),
        ]), Status::Working, "Claude resumed it");

        for message in [
            json!({ "type": "assistant", "parent_tool_use_id": "agent", "message": { "content": [
                { "type": "tool_use", "id": "handback", "name": "SubagentHandback", "input": { "message": "Second report" } },
            ] } }),
            listed(json!([{ "task_id": "reviewer" }, { "task_id": "server", "parent_task_id": "reviewer" }])),
            json!({ "type": "system", "subtype": "task_updated", "task_id": "reviewer", "patch": { "status": "completed" } }),
            json!({ "type": "system", "subtype": "task_notification", "task_id": "reviewer", "tool_use_id": "resume", "status": "completed", "summary": "Agent \"Review\" finished", "handback": "send" }),
        ] {
            transcript.read(&message);
        }
        assert_eq!(latest_subagent(&mut received), Some((Status::Done, Some(Outcome::Completed), Some("Second report".to_owned()))));
    }

    #[test]
    fn resumed_subagent_is_restored_from_history() {
        let directory = tempfile::tempdir().unwrap();
        let project = directory.path().join("projects/test");
        let nested = project.join("session/subagents");
        fs::create_dir_all(&nested).unwrap();
        let handback = json!({ "type": "assistant", "message": { "content": [
            { "type": "tool_use", "id": "handback", "name": "SubagentHandback", "input": { "message": "Second report" } },
        ] } });
        let helped = [
            json!({ "type": "assistant", "message": { "content": [{ "type": "tool_use", "id": "inner", "name": "Agent", "input": { "description": "Help" } }] } }),
            json!({ "type": "user", "toolUseResult": { "status": "completed", "agentId": "helper", "content": [{ "type": "text", "text": "Helped" }] }, "message": { "content": [
                { "type": "tool_result", "tool_use_id": "inner", "content": "Helped" },
            ] } }),
            handback,
        ];
        fs::write(nested.join("agent-reviewer.jsonl"), helped.map(|entry| format!("{entry}\n")).concat()).unwrap();
        let read = json!({ "type": "assistant", "message": { "content": [{ "type": "tool_use", "id": "read", "name": "Read", "input": { "file_path": "/project/notes.txt" } }] } });
        fs::write(nested.join("agent-helper.jsonl"), format!("{read}\n")).unwrap();
        let env = BTreeMap::from([("CLAUDE_CONFIG_DIR".to_owned(), directory.path().to_str().unwrap().to_owned())]);
        let mut entries = vec![
            json!({ "type": "assistant", "message": { "content": [{ "type": "tool_use", "id": "agent", "name": "Agent", "input": { "description": "Review" } }] } }),
            json!({ "type": "user", "toolUseResult": { "status": "completed", "agentId": "reviewer", "content": [{ "type": "text", "text": "First report" }] }, "message": { "content": [
                { "type": "tool_result", "tool_use_id": "agent", "content": "First report" },
            ] } }),
            json!({ "type": "assistant", "message": { "content": [{ "type": "tool_use", "id": "resume", "name": "SendMessage", "input": { "to": "reviewer" } }] } }),
            json!({ "type": "user", "toolUseResult": { "success": true, "resumedAgentId": "reviewer" }, "message": { "content": [
                { "type": "tool_result", "tool_use_id": "resume", "content": "Resuming agent" },
            ] } }),
        ];
        let replay = |entries: &[Value]| {
            let (events, mut received) = mpsc::unbounded_channel();
            let mut transcript = Transcript::new(events, Path::new("/project"));
            fs::write(project.join("session.jsonl"), entries.iter().map(Value::to_string).collect::<Vec<_>>().join("\n")).unwrap();
            transcript.history(&env, "session", None, false, false);
            let latest = latest_subagent(&mut received);
            (transcript, latest, received)
        };
        assert_eq!(replay(&entries).1, Some((Status::Working, None, None)));

        entries.push(json!({ "type": "attachment", "isMeta": true, "attachment": { "type": "queued_command", "prompt":
            "<task-notification><task-id>reviewer</task-id><tool-use-id>resume</tool-use-id><status>completed</status><result>This agent's report was delivered to you.</result></task-notification>",
        } }));
        let (mut transcript, latest, mut received) = replay(&entries);
        assert_eq!(latest, Some((Status::Done, Some(Outcome::Completed), Some("Second report".to_owned()))));

        let mut list = |tasks: Value| {
            transcript.read(&json!({ "type": "system", "subtype": "background_tasks_changed", "tasks": tasks }));
            transcript.end_waits();
            transcript.subagents["agent"].0.status
        };
        assert_eq!(list(json!([{ "task_id": "tests", "parent_task_id": "reviewer" }])), Status::Working, "it was only waiting");
        assert_eq!(list(json!([])), Status::Done, "its work ended without resuming it");

        transcript.attach(&nested, &HashMap::from([("inner".to_owned(), "helper".to_owned())]), false);
        while received.try_recv().is_ok() {}
        transcript.read_followed();
        assert!(received.try_recv().is_err(), "a nested agent restored from history was read again");
    }

    #[test]
    fn lost_commands_stop_in_main_and_nested_transcripts() {
        let (events, mut received) = mpsc::unbounded_channel();
        let mut transcript = Transcript::new(events, Path::new("/project"));
        for message in [
            json!({ "type": "assistant", "message": { "content": [
                { "type": "tool_use", "id": "main", "name": "Bash", "input": { "command": "pnpm dev" } },
                { "type": "tool_use", "id": "child", "name": "Agent", "input": { "description": "Build" } },
            ] } }),
            json!({ "type": "user", "tool_use_result": { "backgroundTaskId": "task" }, "message": { "content": [
                { "type": "tool_result", "tool_use_id": "main", "content": "Ready" },
            ] } }),
            json!({ "type": "assistant", "parent_tool_use_id": "child", "message": { "content": [
                { "type": "tool_use", "id": "nested", "name": "Bash", "input": { "command": "pnpm watch" } },
            ] } }),
        ] { transcript.read(&message); }
        transcript.stop_commands();
        let mut items = BTreeMap::new();
        while let Ok(event) = received.try_recv() {
            if let Event::Item(index, item) = event { items.insert(index, item); }
        }
        assert!(matches!(&items[&0], Item::Command { status: CommandStatus::Failed, output, .. } if output == "Ready"));
        assert!(matches!(&items[&1], Item::Subagent { items, .. } if matches!(items[0], Item::Command { status: CommandStatus::Failed, .. })));
        assert!(transcript.commands.is_empty());
        assert!(transcript.subagents["child"].1.commands.is_empty());
    }

    #[test]
    fn nested_subagents_fill_and_finish_at_any_depth() {
        let (events, mut received) = mpsc::unbounded_channel();
        let mut transcript = Transcript::new(events, Path::new("/project"));
        let messages = [
            json!({ "type": "assistant", "parent_tool_use_id": null, "message": { "content": [{
                "type": "tool_use", "id": "A", "name": "Agent", "input": { "description": "outer" },
            }] } }),
            json!({ "type": "assistant", "parent_tool_use_id": "A", "message": { "content": [{
                "type": "tool_use", "id": "B", "name": "Agent", "input": { "description": "inner" },
            }] } }),
            json!({ "type": "assistant", "parent_tool_use_id": "B", "message": { "content": [{
                "type": "tool_use", "id": "read", "name": "Read", "input": { "file_path": "/project/notes.txt" },
            }] } }),
            json!({ "type": "user", "parent_tool_use_id": "B", "message": { "content": [{
                "type": "tool_result", "tool_use_id": "read", "content": "notes",
            }] } }),
            json!({ "type": "user", "parent_tool_use_id": "A", "message": { "content": [{
                "type": "tool_result", "tool_use_id": "B", "content": [{ "type": "text", "text": "Found." }],
            }] }, "tool_use_result": {
                "status": "completed", "content": [{ "type": "text", "text": "Found." }],
                "totalDurationMs": 1000, "totalToolUseCount": 1, "totalTokens": 500,
            } }),
        ];
        for message in messages { transcript.read(&message); }
        let outer = std::iter::from_fn(|| received.try_recv().ok()).filter_map(|event| match event {
            Event::Item(_, Item::Subagent { id, items, .. }) if id == "A" => Some(items),
            _ => None,
        }).last().unwrap();
        let [Item::Subagent { id, status, outcome, items, .. }] = outer.as_slice() else { panic!("{outer:?}") };
        assert_eq!((id.as_str(), *status, *outcome), ("B", Status::Done, Some(Outcome::Completed)));
        let read = ToolCall::new(ToolKind::Read, "Read", "notes.txt".to_owned());
        assert!(matches!(items.as_slice(), [Item::Tools { calls }] if calls == &[read]), "{items:?}");
    }

    #[test]
    fn reattach_replay_preserves_command_activity_wakeup_status_and_workflows() {
        let (events, mut received) = mpsc::unbounded_channel();
        let mut transcript = Transcript::new(events, Path::new("/project"));
        transcript.replaying = true;
        transcript.read(&json!({ "type": "system", "subtype": "init", "session_id": "s1" }));
        assert_eq!(transcript.status, Status::Working, "background wakeup init keeps Working status across replay");
        transcript.read(&json!({ "type": "stream_event", "parent_tool_use_id": null, "event": {
            "type": "content_block_start", "index": 0, "content_block": { "type": "tool_use", "id": "wait", "name": "Bash" }
        } }));
        transcript.read(&json!({ "type": "assistant", "parent_tool_use_id": null, "message": { "id": "m1", "content": [{
            "type": "tool_use", "id": "wait", "name": "Bash", "input": { "command": "sleep 60" }
        }] } }));
        let last_activity = std::iter::from_fn(|| received.try_recv().ok()).filter_map(|event| match event {
            Event::Activity(activity) => Some(activity),
            _ => None,
        }).last();
        assert_eq!(last_activity, Some(Some("Running sleep 60".to_owned())));

        // Retained background_tasks_changed snapshots preserve multi-hop task ownership across Forget.
        transcript.read(&json!({ "type": "system", "subtype": "background_tasks_changed", "tasks": [
            { "task_id": "reviewer" },
            { "task_id": "helper", "parent_task_id": "reviewer" },
        ] }));
        transcript.read(&json!({ "type": "system", "subtype": "background_tasks_changed", "tasks": [
            { "task_id": "tests", "parent_task_id": "helper" },
        ] }));
        let snapshot: Value = serde_json::from_slice(&transcript.background.snapshot().unwrap()).unwrap();
        let (events2, _rx2) = mpsc::unbounded_channel();
        let mut restored = Transcript::new(events2, Path::new("/project"));
        restored.read(&snapshot);
        assert!(restored.background.runs("reviewer"));
        assert!(!restored.background.runs("other"));

        // A workflow replayed from history stays registered for live task_progress updates.
        transcript.replaying = false;
        transcript.recorded(&json!({ "type": "assistant", "message": { "content": [{
            "type": "tool_use", "id": "wf", "name": "Workflow", "input": { "script": "pass" }
        }] } }));
        transcript.recorded(&json!({ "type": "user", "toolUseResult": {
            "status": "async_launched", "taskId": "wf-task", "workflowName": "checks", "summary": "Run checks"
        }, "message": { "content": [{ "type": "tool_result", "tool_use_id": "wf", "content": "launched" }] } }));
        transcript.read(&json!({ "type": "system", "subtype": "task_progress", "tool_use_id": "wf", "description": "Running phase 2",
            "workflow_progress": [{ "type": "workflow_phase", "title": "Phase 2" }] }));
        assert_eq!(transcript.subagents["wf"].0.activity.as_deref(), Some("Running phase 2"));
        assert_eq!(transcript.subagents["wf"].0.workflow.as_ref().unwrap().phases, ["Phase 2"]);
    }
}

#[cfg(test)]
mod render_tests {
    use super::*;

    #[test]
    fn html_renders_only_after_success_live_and_from_history() {
        let arguments = json!({ "title": "Flow", "html": "<b>Start → Finish</b>" });
        let assistant = json!({ "type": "assistant", "message": { "content": [{
            "type": "tool_use", "id": "snippet", "name": html::CLAUDE_TOOL, "input": arguments,
        }] } });
        for recorded in [false, true] {
            for denied in [false, true] {
                let (events, mut received) = mpsc::unbounded_channel();
                let mut transcript = Transcript::new(events, Path::new("/project"));
                let result = json!({ "type": "user", "message": { "content": [{
                    "type": "tool_result", "tool_use_id": "snippet", "is_error": denied, "content": "done",
                }] } });
                if recorded { transcript.recorded(&assistant); } else { transcript.read(&assistant); }
                assert!(!std::iter::from_fn(|| received.try_recv().ok()).any(|event| matches!(event, Event::Item(..))));
                if recorded { transcript.recorded(&result); } else { transcript.read(&result); }
                let items: Vec<_> = std::iter::from_fn(|| received.try_recv().ok()).filter_map(|event| match event {
                    Event::Item(index, item) => Some((index, item)),
                    _ => None,
                }).collect();
                if denied {
                    assert!(items.is_empty());
                } else {
                    assert_eq!(items, [(0, Item::Html { elided: false, title: "Flow".to_owned(), html: "<b>Start → Finish</b>".to_owned() })]);
                }
                assert!(transcript.snippets.is_empty());
            }
        }
    }

    #[test]
    fn media_renders_only_after_success_live_and_from_history_without_the_source_file() {
        let asset = json!({ "title": "Screenshot", "asset": "f382e7e5-ff76-42cc-b150-cb8b59c8aefa.png" });
        let assistant = json!({ "type": "assistant", "message": { "content": [{
            "type": "tool_use", "id": "media", "name": crate::media::CLAUDE_TOOL,
            "input": { "path": "/removed/screenshot.png", "title": "Screenshot" },
        }] } });
        for content in [json!(asset.to_string()), json!([{ "type": "text", "text": asset.to_string() }])] {
            for recorded in [false, true] {
                for denied in [false, true] {
                    let (events, mut received) = mpsc::unbounded_channel();
                    let mut transcript = Transcript::new(events, Path::new("/project"));
                    let block = json!({ "type": "tool_result", "tool_use_id": "media", "is_error": denied, "content": content });
                    let result = json!({ "type": "user", "message": { "content": [block] } });
                    if recorded { transcript.recorded(&assistant); } else { transcript.read(&assistant); }
                    assert!(!std::iter::from_fn(|| received.try_recv().ok()).any(|event| matches!(event, Event::Item(..))));
                    if recorded { transcript.recorded(&result); } else { transcript.read(&result); }
                    let items: Vec<_> = std::iter::from_fn(|| received.try_recv().ok()).filter_map(|event| match event {
                        Event::Item(_, item) => Some(item),
                        _ => None,
                    }).collect();
                    if denied { assert!(items.is_empty()); }
                    else { assert_eq!(items, [Item::Media { title: "Screenshot".to_owned(), asset: "f382e7e5-ff76-42cc-b150-cb8b59c8aefa.png".to_owned() }]); }
                    assert!(transcript.showing.is_empty());
                }
            }
        }
    }
}

#[cfg(test)]
mod phase_tests {
    use super::*;

    #[test]
    fn text_keeps_its_time_and_turns_to_commentary_once_its_message_calls_a_working_tool_live_and_from_history() {
        let entry = |id: &str, block: Value| json!({ "type": "assistant", "timestamp": "2026-11-05T14:00:00.250Z", "message": { "id": id, "content": [block] } });
        let text = |text: &str| json!({ "type": "text", "text": text });
        let tool = json!({ "type": "tool_use", "id": "read", "name": "Read", "input": { "file_path": "/project/notes.txt" } });
        let ask = json!({ "type": "tool_use", "id": "ask", "name": super::super::questions::CLAUDE_TOOL, "input": { "questions": [] } });
        let started = |id: &str| json!({ "type": "message_start", "message": { "id": id } });
        let streamed = |id: &str, text: &str| {
            [
                started(id),
                json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "text", "text": "" } }),
                json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": text } }),
                json!({ "type": "content_block_stop", "index": 0 }),
            ]
            .map(|event| json!({ "type": "stream_event", "event": event, "parent_tool_use_id": null }))
        };
        for (recorded, replaying) in [(false, false), (true, false), (false, true)] {
            let (events, mut received) = mpsc::unbounded_channel();
            let mut transcript = Transcript::new(events, Path::new("/project"));
            transcript.replaying = replaying;
            for (id, words, call) in [("working", "Reading.", Some(&tool)), ("asking", "Pick one.", Some(&ask)), ("answer", "Done.", None)] {
                if recorded {
                    transcript.recorded(&entry(id, text(words)));
                    if let Some(call) = call { transcript.recorded(&entry(id, call.clone())); }
                    continue;
                }
                if replaying {
                    transcript.read(&json!({ "type": "stream_event", "event": started(id) }));
                    transcript.read(&entry(id, text(words)));
                } else {
                    let [start, block, delta, stop] = streamed(id, words);
                    for message in [start, block, delta, entry(id, text(words)), stop] { transcript.read(&message); }
                }
                if let Some(call) = call { transcript.read(&entry(id, call.clone())); }
            }
            let mut items = BTreeMap::new();
            while let Ok(event) = received.try_recv() {
                if let Event::Item(index, item) = event {
                    items.insert(index, item);
                }
            }
            let texts: Vec<_> = items.into_values().filter_map(|item| match item {
                Item::Text { text, phase, at, .. } => Some((text, phase, at)),
                _ => None,
            }).collect();
            let expected = [("Reading.", Phase::Commentary), ("Pick one.", Phase::Final), ("Done.", Phase::Final)].map(|(text, phase)| (text.to_owned(), phase, Some(1_793_887_200_250)));
            assert_eq!(texts, expected, "recorded: {recorded}, replaying: {replaying}");
        }
    }

    #[test]
    fn fast_recorded_matches_full_recorded_in_snapshot_mode() {
        let lines = [
            json!({ "type": "user", "uuid": "u0", "parentUuid": null, "message": { "role": "user", "content": "Check `parser.ts` and run tests." } }),
            json!({ "type": "assistant", "uuid": "a0", "parentUuid": "u0", "message": { "id": "m0", "role": "assistant", "content": [
                { "type": "text", "text": "Reading first." },
                { "type": "tool_use", "id": "t1", "name": "Read", "input": { "file_path": "/project/parser.ts" } },
                { "type": "tool_use", "id": "t2", "name": "Bash", "input": { "command": "pnpm test" } }
            ] } }),
            json!({ "type": "user", "uuid": "r0", "parentUuid": "a0", "message": { "role": "user", "content": [
                { "type": "tool_result", "tool_use_id": "t1", "content": "export const x = 1;" },
                { "type": "tool_result", "tool_use_id": "t2", "is_error": true, "content": "failed" }
            ] } }),
            json!({ "type": "assistant", "uuid": "f0", "parentUuid": "r0", "message": { "id": "m1", "role": "assistant", "content": [
                { "type": "text", "text": "All fixed.\nLine two." }
            ] } }),
            json!({ "type": "user", "uuid": "u1", "parentUuid": "f0", "message": { "role": "user", "content": "<bash-input>ls</bash-input>\n<bash-stdout>a</bash-stdout><bash-stderr></bash-stderr><bash-exit-code>0</bash-exit-code>\nDone?" } }),
        ].map(|v| v.to_string().into_bytes());

        let replay = |fast: bool| {
            let (events, mut received) = mpsc::unbounded_channel();
            let mut transcript = Transcript::new(events, Path::new("/project"));
            transcript.skip_subagents = true;
            for line in &lines {
                if fast && transcript.try_fast_recorded(line) { continue; }
                if let Some(parsed) = entry(line) { transcript.recorded(&parsed); }
            }
            let mut items = Vec::new();
            while let Ok(event) = received.try_recv() {
                if let Event::Item(index, mut item) = event {
                    item.trim_snapshot();
                    if let Some(existing) = items.get_mut(index) { *existing = item; } else { items.push(item); }
                }
            }
            items
        };

        assert_eq!(serde_json::to_value(replay(true)).unwrap(), serde_json::to_value(replay(false)).unwrap());
    }
}
