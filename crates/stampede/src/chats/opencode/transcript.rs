//! Shows OpenCode's messages as a Chat's Items: whole messages from history, and the same messages as their events stream in.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedSender;

use super::super::{
    Capabilities, CommandStatus, Event, Image, Item, Notice, Outcome, Phase, Settings, Status, Subagent, Todo, TodoStatus, ToolCall, ToolKind, delegation, html, presents,
    questions, relative, seconds, unified,
};

/// Where a message's error shows among its parts.
const ERROR: usize = usize::MAX;

/// Each part of an OpenCode `Session.Message.Info` with the Items it shows, keyed by its place in the message; `open` parts are
/// still streaming.
fn parts(message: &Value, cwd: &Path, data_dir: &Path, open: &HashSet<usize>) -> Vec<(usize, Vec<Item>)> {
    match message["type"].as_str() {
        Some("user") => vec![(0, vec![user(message)])],
        Some("assistant") => {
            let content = message["content"].as_array().into_iter().flatten();
            let mut parts: Vec<_> = content.enumerate().map(|(index, part)| (index, part_items(part, message["time"]["completed"].as_u64(), cwd, data_dir, open.contains(&index)))).collect();
            parts.extend(failure(&message["error"]).map(|item| (ERROR, vec![item])));
            parts
        }
        Some("shell") => vec![(0, vec![shell(message)])],
        Some("compaction") => match message["status"].as_str() {
            Some("completed") => vec![(0, vec![Item::compacted()])],
            Some("failed") => failure(&message["error"]).map(|item| (0, vec![item])).into_iter().collect(),
            _ => Vec::new(),
        },
        Some("idle") if message["outcome"] == "failed" => failure(&message["error"]).map(|item| (0, vec![item])).into_iter().collect(),
        _ => Vec::new(),
    }
}

/// A user message's text and images, as sending it again would.
fn prompt(message: &Value) -> (String, Vec<Image>) {
    let images = message["files"].as_array().into_iter().flatten().filter_map(|file| Some(Image {
        media_type: file["mime"].as_str().filter(|mime| mime.starts_with("image/"))?.to_owned(),
        data: file["data"].as_str()?.to_owned(),
    })).collect();
    (message["text"].as_str().unwrap_or_default().to_owned(), images)
}

fn user(message: &Value) -> Item {
    let (text, images) = prompt(message);
    let image_urls: Vec<String> = images.iter().map(|image| format!("data:{};base64,{}", image.media_type, image.data)).collect();
    Item::User { text, images: image_urls.len(), image_urls, template: None, rewind_from: None, at: message["time"]["created"].as_u64() }
}

/// A `!` command, from its `Session.Message.Shell` record or one rebuilt from its events.
fn shell(message: &Value) -> Item {
    let status = match message["status"].as_str() {
        Some("running") => CommandStatus::Running,
        Some("exited") if message["exit"].as_f64() == Some(0.0) => CommandStatus::Ok,
        _ => CommandStatus::Failed,
    };
    let started_at = (status == CommandStatus::Running).then(|| message["time"]["created"].as_u64()).flatten();
    let (command, output) = (message["command"].as_str().unwrap_or_default(), message["output"]["output"].as_str().unwrap_or_default());
    Item::Shell { elided: false, command: command.to_owned(), status, output: output.to_owned(), pending: false, started_at }
}

/// What a message's Items are placed by: a `!` command's shell id, which its live events name, or the message's own id.
fn key(message: &Value) -> Option<&str> {
    message["shellID"].as_str().or(message["id"].as_str())
}

fn failure(error: &Value) -> Option<Item> {
    let message = error["message"].as_str()?;
    let kind = error["type"].as_str().unwrap_or_default();
    if kind.contains("abort") || kind.contains("interrupt") { return None; }
    Some(Item::Notice { notice: Notice::Error, text: message.to_owned() })
}

/// The Stampede tool an OpenCode tool calls, if it calls one.
fn stampede(name: &str) -> Option<&str> {
    name.strip_prefix(html::SERVER)?.strip_prefix('_')
}

/// Whether the part calls a tool that shows the user something, which addresses them the text before it.
fn presenting(part: &Value) -> bool {
    part["type"] == "tool" && part["name"].as_str().and_then(stampede).is_some_and(|tool| presents(html::SERVER, tool))
}

fn part_items(part: &Value, completed: Option<u64>, cwd: &Path, data_dir: &Path, streaming: bool) -> Vec<Item> {
    let text = part["text"].as_str().unwrap_or_default();
    match part["type"].as_str() {
        Some("text") if !text.is_empty() => vec![Item::Text { text: text.to_owned(), streaming, phase: Phase::Commentary, at: part["time"]["completed"].as_u64().or(completed) }],
        Some("reasoning") if !text.is_empty() => {
            let time = &part["time"];
            let took = time["completed"].as_u64().zip(time["created"].as_u64()).map_or(0, |(end, start)| end.saturating_sub(start));
            vec![Item::Thinking { elided: false, seconds: seconds(took), text: Some(text.to_owned()) }]
        }
        Some("tool") => tool(part, cwd, data_dir),
        _ => Vec::new(),
    }
}

/// A tool's input, which streams in as JSON text before the call runs.
fn input(state: &Value) -> Value {
    match &state["input"] {
        Value::String(text) => serde_json::from_str(text).unwrap_or(Value::Null),
        input => input.clone(),
    }
}

fn output(state: &Value) -> String {
    let texts: Vec<&str> = state["content"].as_array().into_iter().flatten().filter(|content| content["type"] == "text").filter_map(|content| content["text"].as_str()).collect();
    if !texts.is_empty() { return texts.join("\n"); }
    state["metadata"]["output"].as_str().or(state["error"]["message"].as_str()).unwrap_or_default().to_owned()
}

fn tool(part: &Value, cwd: &Path, data_dir: &Path) -> Vec<Item> {
    let name = part["name"].as_str().unwrap_or("tool");
    let state = &part["state"];
    let status = state["status"].as_str();
    let input = input(state);
    let path = input["path"].as_str().map(|path| relative(cwd, path));
    let result = || json!({ "content": state["content"], "isError": status == Some("error") });
    let shown = match stampede(name) {
        Some(questions::TOOL) => return Vec::new(),
        Some(html::TOOL) if status == Some("completed") => html::item(&input),
        Some(delegation::TOOL) if matches!(status, Some("completed" | "error")) => delegation::item(&result(), Some(data_dir)),
        Some(tool) if status == Some("completed") => html::shown(tool, &result()),
        _ => None,
    };
    if let Some(item) = shown { return vec![item]; }
    match name {
        "shell" | "bash" => {
            let exit = state["metadata"]["exit"].as_i64().or(state["metadata"]["exitCode"].as_i64());
            let status = match status {
                Some("completed") if exit.is_none_or(|exit| exit == 0) => CommandStatus::Ok,
                Some("completed" | "error") => CommandStatus::Failed,
                _ => CommandStatus::Running,
            };
            let started_at = (status == CommandStatus::Running).then(|| part["time"]["ran"].as_u64().or(part["time"]["created"].as_u64())).flatten();
            let command = input["command"].as_str().unwrap_or_default().to_owned();
            return vec![Item::Command { elided: false, command, status, output: output(state), started_at, powershell: false }];
        }
        "todowrite" => return Vec::new(),
        "edit" | "write" | "patch" | "apply_patch" if status == Some("completed") => {
            let files = state["metadata"]["files"].as_array().into_iter().flatten().filter_map(|file| {
                Some(Item::edit(relative(cwd, file["file"].as_str()?), hunks(file["patch"].as_str()?), file["status"] == "added"))
            });
            let edits: Vec<Item> = files.collect();
            if !edits.is_empty() { return edits; }
            if let Some(path) = path.clone() {
                let text = |key: &str| input[key].as_str().unwrap_or_default().to_owned();
                match name {
                    "edit" => return vec![Item::edit(path, unified(&text("oldString"), &text("newString")), false)],
                    "write" => return vec![Item::edit(path, unified("", &text("content")), true)],
                    _ => {}
                }
            }
        }
        _ => {}
    }
    let text = |key: &str| input[key].as_str().map(str::to_owned);
    let (kind, detail) = match name {
        "read" => (ToolKind::Read, path.unwrap_or_default()),
        "glob" | "grep" | "list" => (ToolKind::Search, text("pattern").or(path).unwrap_or_default()),
        "webfetch" => (ToolKind::Fetch, text("url").unwrap_or_default()),
        "websearch" => (ToolKind::Web, text("query").unwrap_or_default()),
        "edit" | "write" | "patch" | "apply_patch" => (ToolKind::Other, path.unwrap_or_default()),
        _ => (if stampede(name).is_some() { ToolKind::Mcp } else { ToolKind::Other }, if input.is_null() { String::new() } else { input.to_string() }),
    };
    let mut call = ToolCall::new(kind, name, detail);
    if kind == ToolKind::Mcp {
        call.status = Some(match status {
            Some("completed") => CommandStatus::Ok,
            Some("error") => CommandStatus::Failed,
            _ => CommandStatus::Running,
        });
    }
    vec![Item::Tools { calls: vec![call] }]
}

/// The Subagent Session a `subagent` call started, once OpenCode reports it.
fn spawned(part: &Value) -> Option<&str> {
    if part["type"] != "tool" || part["name"] != "subagent" { return None; }
    let metadata = &part["state"]["metadata"];
    metadata["sessionID"].as_str().or(metadata["sessionId"].as_str())
}

/// The context a Session's messages fill: its last step's, or the summary of a compaction no step has followed yet.
pub(super) fn filled(messages: &[Value]) -> Option<u64> {
    let compacted = messages.iter().rposition(|message| message["type"] == "compaction" && message["status"] == "completed");
    let after = compacted.map_or(0, |index| index + 1);
    let step = messages[after..].iter().rev().find(|message| message["type"] == "assistant" && message["tokens"].is_object());
    step.map(|message| used(&message["tokens"])).or_else(|| compacted.map(|index| summarized(&messages[index])))
}

/// The tokens a step sent and received, which is how much of the context window it filled.
pub(super) fn used(tokens: &Value) -> u64 {
    let count = |value: &Value| value.as_u64().unwrap_or_default();
    count(&tokens["input"]) + count(&tokens["output"]) + count(&tokens["cache"]["read"]) + count(&tokens["cache"]["write"])
}

/// The size of a compaction's summary, which is what remains of the conversation it compacted.
fn summarized(compaction: &Value) -> u64 {
    compaction["tokens"]["output"].as_u64().filter(|tokens| *tokens > 0)
        .unwrap_or_else(|| (compaction["summary"].as_str().or(compaction["text"].as_str()).unwrap_or_default().len() / 4) as u64)
}

/// A patch's hunks, without the file headers before its first.
pub(super) fn hunks(patch: &str) -> String {
    patch.split_inclusive('\n').skip_while(|line| !line.starts_with("@@")).collect()
}

fn todos(part: &Value) -> Option<Vec<Todo>> {
    (part["type"] == "tool" && part["name"] == "todowrite" && part["state"]["status"] == "completed").then_some(())?;
    Some(part["state"]["input"]["todos"].as_array()?.iter().filter_map(|todo| Some(Todo {
        text: todo["content"].as_str()?.to_owned(),
        status: match todo["status"].as_str() {
            Some("in_progress") => TodoStatus::Active,
            Some("completed" | "cancelled") => TodoStatus::Done,
            _ => TodoStatus::Pending,
        },
    })).collect())
}

pub(super) struct Transcript {
    pub(super) cwd: PathBuf,
    data_dir: PathBuf,
    delegations: Option<delegation::Replay>,
    pub(super) events: UnboundedSender<Event>,
    pub(super) items: Vec<Item>,
    /// The Items each part of each message shows, by message id and the part's place.
    slots: HashMap<(String, usize), Vec<usize>>,
    /// The assistant messages streaming in, rebuilt from their events.
    messages: HashMap<String, Value>,
    /// The assistant messages history showed finished, whose events can only repeat them.
    completed: HashSet<String>,
    open: HashMap<String, HashSet<usize>>,
    pub(super) settings: Settings,
    pub(super) capabilities: Capabilities,
    pub(super) status: Status,
    pub(super) last_input: Option<(String, Vec<Image>)>,
    /// The Subagent Sessions this Session started, each shown as a Subagent with its own transcript.
    children: HashMap<String, (Subagent, Transcript)>,
    /// The Item of the call that started each Subagent Session, with the call's input.
    spawns: HashMap<String, (usize, Value)>,
    /// The OpenCode message id of each user Item, by the Item's index.
    pub(super) checkpoints: HashMap<usize, String>,
}

impl Transcript {
    pub(super) fn new(cwd: &Path, data_dir: &Path, events: UnboundedSender<Event>, settings: Settings) -> Self {
        Self {
            cwd: cwd.to_owned(), data_dir: data_dir.to_owned(), delegations: None, events, items: Vec::new(), slots: HashMap::new(), messages: HashMap::new(), completed: HashSet::new(), open: HashMap::new(),
            settings, capabilities: Capabilities::default(), status: Status::Done, last_input: None, children: HashMap::new(), spawns: HashMap::new(),
            checkpoints: HashMap::new(),
        }
    }

    pub(super) fn push(&mut self, item: Item) -> usize {
        let index = self.items.len();
        self.items.push(item.clone());
        let _ = self.events.send(Event::Item(index, item));
        index
    }

    pub(super) fn status(&mut self, status: Status) {
        self.status = status;
        let _ = self.events.send(Event::Status(status));
    }

    pub(super) fn error(&mut self, text: String) {
        self.close();
        self.push(Item::Notice { notice: Notice::Error, text });
    }

    pub(super) fn report_settings(&self) {
        let _ = self.events.send(Event::Settings(self.settings.clone()));
        let _ = self.events.send(Event::Capabilities(self.capabilities.clone()));
    }

    pub(super) fn user(&mut self, text: &str, images: &[Image]) -> usize {
        let image_urls = images.iter().map(|image| format!("data:{};base64,{}", image.media_type, image.data)).collect();
        self.push(Item::User { text: text.to_owned(), images: images.len(), image_urls, template: None, rewind_from: None, at: Some(super::super::now()) })
    }

    /// Drops the Item at `index` and every later one, as a rewind before it does.
    pub(super) fn truncate(&mut self, index: usize) {
        self.items.truncate(index);
        self.checkpoints.retain(|at, _| *at < index);
        self.slots.retain(|_, slots| { slots.retain(|at| *at < index); !slots.is_empty() });
        self.children.retain(|_, (subagent, _)| subagent.index < index);
        self.spawns.retain(|_, (at, _)| *at < index);
        let _ = self.events.send(Event::Truncate(index));
    }

    /// Shows a Session's history, each turn's last reply addressed to the user.
    pub(super) fn history(&mut self, messages: &[Value], session: &str) {
        for message in messages {
            if message["type"] == "user" {
                self.conclude();
                self.last_input = Some(prompt(message));
            }
            let Some(id) = key(message) else { continue };
            for (index, mut items) in parts(message, &self.cwd, &self.data_dir, &HashSet::new()) {
                // A failed turn's outcome repeats the error its failed step already shows.
                if message["type"] == "idle" && items.first() == self.items.last() { continue; }
                if let Some(part) = message["content"].get(index) {
                    if presenting(part) { self.presented(); }
                    if let Some(item) = self.recover(part, &items, session) { items = vec![item]; }
                }
                self.place(id, vec![(index, items)]);
                if let Some(part) = message["content"].get(index) { self.spawn(id, index, part); }
            }
            if message["type"] == "user" && let Some(&index) = self.slots.get(&(id.to_owned(), 0)).and_then(|slots| slots.first()) {
                self.checkpoints.insert(index, id.to_owned());
            }
            // A step still running continues with the events that follow.
            if message["type"] == "assistant" && message["time"]["completed"].is_null() {
                self.messages.insert(id.to_owned(), message.clone());
                let content = message["content"].as_array().map(Vec::as_slice).unwrap_or_default();
                if let Some(last) = content.len().checked_sub(1).filter(|&last| matches!(content[last]["type"].as_str(), Some("text" | "reasoning"))) {
                    self.open.entry(id.to_owned()).or_default().insert(last);
                }
            } else if message["type"] == "assistant" {
                self.completed.insert(id.to_owned());
            }
        }
        if self.messages.is_empty() { self.conclude(); }
        let todos = messages.iter().rev().flat_map(|message| message["content"].as_array().into_iter().flatten().rev()).find_map(todos);
        if let Some(todos) = todos { let _ = self.events.send(Event::Todos(todos)); }
    }

    fn place(&mut self, message: &str, parts: Vec<(usize, Vec<Item>)>) {
        for (part, items) in parts {
            let slots = self.slots.entry((message.to_owned(), part)).or_default();
            for (position, item) in items.into_iter().enumerate() {
                match slots.get(position) {
                    // A delegation shows its live Subagent until its result replaces it.
                    Some(&index) if self.items[index] == item || matches!(self.items[index], Item::Subagent { .. }) && !matches!(item, Item::Subagent { .. }) => {}
                    Some(&index) => {
                        self.items[index] = item.clone();
                        let _ = self.events.send(Event::Item(index, item));
                    }
                    None => {
                        slots.push(self.items.len());
                        self.items.push(item.clone());
                        let _ = self.events.send(Event::Item(self.items.len() - 1, item));
                    }
                }
            }
        }
    }

    fn show(&mut self, message: &str, part: usize) {
        let Some(info) = self.messages.get(message) else { return };
        let items = match part {
            ERROR => failure(&info["error"]).into_iter().collect(),
            part => {
                let streaming = self.open.get(message).is_some_and(|open| open.contains(&part));
                info["content"].get(part).map(|content| part_items(content, info["time"]["completed"].as_u64(), &self.cwd, &self.data_dir, streaming)).unwrap_or_default()
            }
        };
        self.place(message, vec![(part, items)]);
        if let Some(content) = self.messages.get(message).and_then(|info| info["content"].get(part)).cloned() { self.spawn(message, part, &content); }
    }

    /// Notes the Item of a `subagent` call once OpenCode names the Session it started.
    fn spawn(&mut self, message: &str, part: usize, content: &Value) {
        let Some(child) = spawned(content) else { return };
        let Some(&index) = self.slots.get(&(message.to_owned(), part)).and_then(|slots| slots.first()) else { return };
        self.spawns.entry(child.to_owned()).or_insert_with(|| (index, input(&content["state"])));
    }

    /// The `subagent` call that started Subagent Session `info` before OpenCode names it, with its input: the call its
    /// title describes, or else the earliest.
    fn unnamed(&self, info: &Value) -> Option<(usize, Value)> {
        let calls = self.messages.iter().flat_map(|(message, streamed)| {
            streamed["content"].as_array().into_iter().flatten().enumerate()
                .filter(|(_, part)| part["type"] == "tool" && part["name"] == "subagent" && part["state"]["status"] != "error" && spawned(part).is_none())
                .filter_map(|(part, content)| Some((*self.slots.get(&(message.clone(), part))?.first()?, input(&content["state"]))))
        });
        calls.filter(|(index, _)| !self.spawns.values().any(|(bound, _)| bound == index)).min_by_key(|(index, input)| (input["description"] != info["title"], *index))
    }

    /// Whether a call this Session still shows started Subagent Session `session`.
    pub(super) fn started(&self, session: &str) -> bool {
        self.spawns.contains_key(session)
    }

    /// Shows a Subagent Session this Session started, in place of the call that started it, giving false if it was
    /// shown already.
    pub(super) fn adopt(&mut self, id: &str, info: &Value) -> bool {
        if self.children.contains_key(id) { return false; }
        let call = self.spawns.get(id).cloned().or_else(|| self.unnamed(info));
        let input = call.as_ref().map(|(_, input)| input.clone()).unwrap_or_default();
        let task = input["description"].as_str().or(info["title"].as_str()).filter(|task| !task.is_empty()).unwrap_or("Subagent").to_owned();
        let (mut subagent, events) = Subagent::new(id, task, info["time"]["created"].as_u64().unwrap_or_else(super::super::now));
        subagent.name = input["agent"].as_str().or(info["agent"].as_str()).map(str::to_owned);
        subagent.prompt = input["prompt"].as_str().map(str::to_owned);
        subagent.model = info["model"]["id"].as_str().map(str::to_owned);
        subagent.index = match call {
            Some((index, _)) => {
                self.spawns.insert(id.to_owned(), (index, input));
                self.items[index] = subagent.item();
                let _ = self.events.send(Event::Item(index, self.items[index].clone()));
                index
            }
            None => self.push(subagent.item()),
        };
        let transcript = Self::new(&self.cwd, &self.data_dir, events, Settings::default());
        self.children.insert(id.to_owned(), (subagent, transcript));
        true
    }

    /// The transcript of a Subagent Session this Session started, or one of those started in turn.
    pub(super) fn find(&mut self, session: &str) -> Option<&mut Self> {
        if self.children.contains_key(session) { return self.children.get_mut(session).map(|(_, transcript)| transcript); }
        self.children.values_mut().find_map(|(_, transcript)| transcript.find(session))
    }

    /// Shows a Subagent Session this Session started as finished at `time`, the way it ended.
    pub(super) fn ended(&mut self, session: &str, time: Option<u64>, outcome: Option<Outcome>) {
        let Some((subagent, _)) = self.children.get_mut(session) else { return };
        subagent.update();
        subagent.finish(outcome);
        if let Some(time) = time { subagent.finished_at = time.max(subagent.started_at); }
        self.items[subagent.index] = subagent.item();
        let _ = self.events.send(Event::Item(subagent.index, self.items[subagent.index].clone()));
    }

    /// Whether any Subagent Session this Session started, or one of those started in turn, is still running.
    pub(super) fn busy(&self) -> bool {
        self.children.values().any(|(_, transcript)| transcript.status != Status::Done || transcript.busy())
    }

    /// The Subagent Sessions under this Session that are still running.
    pub(super) fn running(&self) -> Vec<String> {
        self.children.iter().flat_map(|(id, (_, transcript))| (transcript.status != Status::Done).then(|| id.clone()).into_iter().chain(transcript.running())).collect()
    }

    /// Shows what changed in each Subagent's transcript.
    pub(super) fn refresh(&mut self) {
        let Self { children, items, events, .. } = self;
        for (subagent, transcript) in children.values_mut() {
            transcript.refresh();
            if subagent.update() {
                items[subagent.index] = subagent.item();
                let _ = events.send(Event::Item(subagent.index, items[subagent.index].clone()));
            }
        }
    }

    /// Applies a streamed event to its assistant message, as OpenCode's own clients rebuild it, and shows the part it changed.
    pub(super) fn event(&mut self, event: &Value) {
        let data = &event["data"];
        if matches!(event["type"].as_str(), Some("session.shell.started" | "session.shell.ended")) {
            let info = &data["shell"];
            let Some(id) = info["id"].as_str() else { return };
            let message = json!({ "command": info["command"], "status": info["status"], "exit": info["exit"], "output": data["output"], "time": { "created": info["time"]["started"] } });
            return self.place(id, vec![(0, vec![shell(&message)])]);
        }
        let (Some(kind), Some(id)) = (event["type"].as_str(), data["assistantMessageID"].as_str()) else { return };
        if self.completed.contains(id) { return; }
        let created = event["created"].clone();
        let message = self.messages.entry(id.to_owned()).or_insert_with(|| json!({ "id": id, "type": "assistant", "content": [], "time": { "created": data["started"] } }));
        let open = self.open.entry(id.to_owned()).or_default();
        let content = message["content"].as_array_mut().unwrap();
        // Each step numbers its text and its reasoning, so an event replayed over a message already shown changes nothing.
        let nth = |content: &[Value], kind: &str| {
            let mut parts = content.iter().enumerate().filter(|(_, part)| part["type"] == kind).map(|(index, _)| index);
            match data["ordinal"].as_u64() {
                Some(ordinal) => parts.nth(ordinal as usize),
                None => parts.last(),
            }
        };
        let mut started = false;
        let tool = |content: &[Value]| content.iter().position(|part| part["type"] == "tool" && part["id"] == data["id"]);
        let part = match kind {
            "session.text.started" | "session.reasoning.started" => {
                let kind = if kind == "session.text.started" { "text" } else { "reasoning" };
                if data["ordinal"].is_u64() && nth(content, kind).is_some() { return; }
                content.push(json!({ "type": kind, "text": "", "time": { "created": created } }));
                open.insert(content.len() - 1);
                Some(content.len() - 1)
            }
            // A delta that arrives after its part ended is already in the part's text.
            "session.text.delta" | "session.reasoning.delta" => nth(content, if kind == "session.text.delta" { "text" } else { "reasoning" }).filter(|index| open.contains(index)).inspect(|&index| {
                let text = format!("{}{}", content[index]["text"].as_str().unwrap_or_default(), data["delta"].as_str().unwrap_or_default());
                content[index]["text"] = json!(text);
            }),
            "session.text.ended" | "session.reasoning.ended" => nth(content, if kind == "session.text.ended" { "text" } else { "reasoning" }).inspect(|&index| {
                content[index]["text"] = data["text"].clone();
                content[index]["time"]["completed"] = created.clone();
                open.remove(&index);
            }),
            "session.tool.input.started" => {
                if tool(content).is_some() { return; }
                content.push(json!({ "type": "tool", "id": data["id"], "name": data["name"], "time": { "created": created }, "state": { "status": "streaming", "input": "" } }));
                started = true;
                Some(content.len() - 1)
            }
            "session.tool.input.delta" | "session.tool.input.ended" => tool(content).inspect(|&index| {
                let state = &mut content[index]["state"];
                if state["status"] != "streaming" { return; }
                state["input"] = match data["delta"].as_str() {
                    Some(delta) => json!(format!("{}{delta}", state["input"].as_str().unwrap_or_default())),
                    None => data["text"].clone(),
                };
            }),
            "session.tool.called" => {
                let index = tool(content).unwrap_or_else(|| {
                    content.push(json!({ "type": "tool", "id": data["id"], "name": data["name"], "time": { "created": created } }));
                    started = true;
                    content.len() - 1
                });
                content[index]["time"]["ran"] = created.clone();
                content[index]["state"] = json!({ "status": "running", "input": data["input"], "metadata": {} });
                Some(index)
            }
            "session.tool.progress" => tool(content).inspect(|&index| {
                if content[index]["state"]["status"] == "running" { content[index]["state"]["metadata"] = data["metadata"].clone(); }
            }),
            "session.tool.success" | "session.tool.failed" => tool(content).inspect(|&index| {
                let previous = content[index]["state"]["input"].clone();
                let input = if previous.is_string() { json!({}) } else { previous };
                content[index]["state"] = if kind == "session.tool.success" {
                    json!({ "status": "completed", "input": input, "metadata": data["metadata"], "content": data["content"] })
                } else {
                    json!({ "status": "error", "input": input, "error": data["error"], "metadata": data["metadata"], "content": data["content"] })
                };
                content[index]["time"]["completed"] = created.clone();
            }),
            "session.step.failed" => {
                message["error"] = data["error"].clone();
                Some(ERROR)
            }
            _ => None,
        };
        let Some(part) = part else { return };
        if let Some(todos) = self.messages[id]["content"].get(part).and_then(todos) { let _ = self.events.send(Event::Todos(todos)); }
        if started && self.messages[id]["content"].get(part).is_some_and(presenting) { self.presented(); }
        self.show(id, part);
    }

    /// Addresses the user the text just before a tool that shows them something.
    fn presented(&mut self) {
        for index in (0..self.items.len()).rev() {
            match &mut self.items[index] {
                Item::Text { phase, .. } => *phase = Phase::Final,
                Item::Thinking { .. } => continue,
                _ => break,
            }
            let _ = self.events.send(Event::Item(index, self.items[index].clone()));
        }
    }

    /// A delegation's Subagent from its saved report, when Stampede stopped before the call could return it.
    fn recover(&mut self, part: &Value, items: &[Item], session: &str) -> Option<Item> {
        let failed = part["name"].as_str().and_then(stampede) == Some(delegation::TOOL) && part["state"]["status"] == "error"
            && part["state"]["content"].as_array().is_none_or(Vec::is_empty);
        if !failed || items.iter().any(|item| matches!(item, Item::Subagent { .. })) { return None; }
        let replay = self.delegations.get_or_insert_with(|| delegation::Replay::load(&self.data_dir, session));
        replay.recover(&input(&part["state"]), &self.items)
    }

    /// Shows a delegation's Subagent in place of its call, or updates the one shown; adds any other Item last.
    pub(super) fn delegated(&mut self, item: Item) {
        let Item::Subagent { id, .. } = &item else {
            self.push(item);
            return;
        };
        let index = self.items.iter().position(|shown| matches!(shown, Item::Subagent { id: other, .. } if other == id)).or_else(|| {
            self.messages.iter().find_map(|(message, info)| {
                info["content"].as_array()?.iter().enumerate().find_map(|(part, content)| {
                    let calling = content["type"] == "tool" && content["name"].as_str().and_then(stampede) == Some(delegation::TOOL)
                        && !matches!(content["state"]["status"].as_str(), Some("completed" | "error"))
                        && delegation::started(&input(&content["state"]), &item, &self.items);
                    calling.then(|| self.slots.get(&(message.clone(), part))?.first().copied()).flatten()
                        .filter(|&index| !matches!(self.items[index], Item::Subagent { .. }))
                })
            })
        });
        match index {
            Some(index) => {
                self.items[index] = item.clone();
                let _ = self.events.send(Event::Item(index, item));
            }
            None => { self.push(item); }
        }
    }

    /// Ends whatever is still streaming.
    pub(super) fn close(&mut self) {
        let open: Vec<(String, usize)> = self.open.iter_mut().flat_map(|(id, parts)| parts.drain().map(|part| (id.clone(), part)).collect::<Vec<_>>()).collect();
        for (id, part) in open { self.show(&id, part); }
    }

    /// Marks the turn's last reply as addressed to the user.
    fn conclude(&mut self) {
        if let Some(index) = self.items.iter().rposition(|item| matches!(item, Item::Text { .. }))
            && let Item::Text { phase, .. } = &mut self.items[index] && *phase != Phase::Final
        {
            *phase = Phase::Final;
            let _ = self.events.send(Event::Item(index, self.items[index].clone()));
        }
    }

    /// Notes the turn as interrupted, before it finishes.
    pub(super) fn interrupted(&mut self) {
        self.close();
        self.conclude();
        self.push(Item::interrupted());
    }

    pub(super) fn finish(&mut self) {
        self.close();
        self.messages.clear();
        self.open.clear();
        self.conclude();
        let _ = self.events.send(Event::Activity(None));
        self.status(Status::Done);
    }

    pub(super) fn stop_commands(&mut self) {
        for index in 0..self.items.len() {
            if self.items[index].stop_command() {
                let _ = self.events.send(Event::Item(index, self.items[index].clone()));
            }
        }
        for (_, transcript) in self.children.values_mut() { transcript.stop_commands(); }
        self.refresh();
    }
}

