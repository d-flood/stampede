//! Shows OpenCode's messages as a Chat's Items: whole messages from history, and the same messages as their events stream in.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedSender;

use super::super::{
    Capabilities, CommandStatus, Event, Image, Item, Notice, Phase, Settings, Status, Todo, TodoStatus, ToolCall, ToolKind, delegation, html, presents, questions,
    relative, seconds, unified,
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
            let mut parts: Vec<_> = content.enumerate().map(|(index, part)| (index, part_items(part, cwd, data_dir, open.contains(&index)))).collect();
            parts.extend(failure(&message["error"]).map(|item| (ERROR, vec![item])));
            parts
        }
        _ => Vec::new(),
    }
}

fn user(message: &Value) -> Item {
    let images: Vec<String> = message["files"].as_array().into_iter().flatten()
        .filter(|file| file["mime"].as_str().is_some_and(|mime| mime.starts_with("image/")))
        .filter_map(|file| Some(format!("data:{};base64,{}", file["mime"].as_str()?, file["data"].as_str()?)))
        .collect();
    Item::User { text: message["text"].as_str().unwrap_or_default().to_owned(), images: images.len(), image_urls: images, template: None, rewind_from: None }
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

fn part_items(part: &Value, cwd: &Path, data_dir: &Path, streaming: bool) -> Vec<Item> {
    let text = part["text"].as_str().unwrap_or_default();
    match part["type"].as_str() {
        Some("text") if !text.is_empty() => vec![Item::Text { text: text.to_owned(), streaming, phase: Phase::Commentary }],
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
        Some(crate::media::TOOL) if status == Some("completed") => crate::media::item(&result()),
        Some(delegation::TOOL) if matches!(status, Some("completed" | "error")) => delegation::item(&result(), Some(data_dir)),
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
    vec![Item::Tools { calls: vec![ToolCall::new(kind, name, detail)] }]
}

/// A patch's hunks, without the file headers before its first.
fn hunks(patch: &str) -> String {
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
    open: HashMap<String, HashSet<usize>>,
    pub(super) settings: Settings,
    pub(super) capabilities: Capabilities,
    pub(super) status: Status,
    pub(super) last_input: Option<(String, Vec<Image>)>,
}

impl Transcript {
    pub(super) fn new(cwd: &Path, data_dir: &Path, events: UnboundedSender<Event>, settings: Settings) -> Self {
        Self {
            cwd: cwd.to_owned(), data_dir: data_dir.to_owned(), delegations: None, events, items: Vec::new(), slots: HashMap::new(), messages: HashMap::new(), open: HashMap::new(),
            settings, capabilities: Capabilities::default(), status: Status::Done, last_input: None,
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

    pub(super) fn user(&mut self, text: &str, images: &[Image]) {
        let image_urls = images.iter().map(|image| format!("data:{};base64,{}", image.media_type, image.data)).collect();
        self.push(Item::User { text: text.to_owned(), images: images.len(), image_urls, template: None, rewind_from: None });
    }

    /// Shows a Session's history, each turn's last reply addressed to the user.
    pub(super) fn history(&mut self, messages: &[Value], session: &str) {
        for message in messages {
            if message["type"] == "user" { self.conclude(); }
            let Some(id) = message["id"].as_str() else { continue };
            for (index, mut items) in parts(message, &self.cwd, &self.data_dir, &HashSet::new()) {
                if let Some(part) = message["content"].get(index) {
                    if presenting(part) { self.presented(); }
                    if let Some(item) = self.recover(part, &items, session) { items = vec![item]; }
                }
                self.place(id, vec![(index, items)]);
            }
        }
        self.conclude();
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
                info["content"].get(part).map(|content| part_items(content, &self.cwd, &self.data_dir, streaming)).unwrap_or_default()
            }
        };
        self.place(message, vec![(part, items)]);
    }

    /// Applies a streamed event to its assistant message, as OpenCode's own clients rebuild it, and shows the part it changed.
    pub(super) fn event(&mut self, event: &Value) {
        let data = &event["data"];
        let (Some(kind), Some(id)) = (event["type"].as_str(), data["assistantMessageID"].as_str()) else { return };
        let created = event["created"].clone();
        let message = self.messages.entry(id.to_owned()).or_insert_with(|| json!({ "id": id, "type": "assistant", "content": [], "time": { "created": data["started"] } }));
        let open = self.open.entry(id.to_owned()).or_default();
        let content = message["content"].as_array_mut().unwrap();
        let last = |content: &[Value], kind: &str| content.iter().rposition(|part| part["type"] == kind);
        let mut started = false;
        let tool = |content: &[Value]| content.iter().position(|part| part["type"] == "tool" && part["id"] == data["id"]);
        let part = match kind {
            "session.text.started" | "session.reasoning.started" => {
                let kind = if kind == "session.text.started" { "text" } else { "reasoning" };
                content.push(json!({ "type": kind, "text": "", "time": { "created": created } }));
                open.insert(content.len() - 1);
                Some(content.len() - 1)
            }
            "session.text.delta" | "session.reasoning.delta" => last(content, if kind == "session.text.delta" { "text" } else { "reasoning" }).inspect(|&index| {
                let text = format!("{}{}", content[index]["text"].as_str().unwrap_or_default(), data["delta"].as_str().unwrap_or_default());
                content[index]["text"] = json!(text);
            }),
            "session.text.ended" | "session.reasoning.ended" => last(content, if kind == "session.text.ended" { "text" } else { "reasoning" }).inspect(|&index| {
                content[index]["text"] = data["text"].clone();
                content[index]["time"]["completed"] = created.clone();
                open.remove(&index);
            }),
            "session.tool.input.started" => {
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
        let failed = part["name"].as_str().and_then(stampede) == Some(delegation::TOOL) && part["state"]["status"] == "error";
        if !failed || items.iter().any(|item| matches!(item, Item::Subagent { .. })) { return None; }
        let replay = self.delegations.get_or_insert_with(|| delegation::Replay::load(&self.data_dir, session));
        replay.recover(&input(&part["state"]), &self.items)
    }

    /// Shows a delegation's Subagent in place of its call, or updates the one shown.
    pub(super) fn delegated(&mut self, item: Item) {
        let Item::Subagent { id, name, prompt, .. } = &item else { return };
        let index = self.items.iter().position(|shown| matches!(shown, Item::Subagent { id: other, .. } if other == id)).or_else(|| {
            self.messages.iter().find_map(|(message, info)| {
                info["content"].as_array()?.iter().enumerate().find_map(|(part, content)| {
                    let input = input(&content["state"]);
                    let calling = content["type"] == "tool" && content["name"].as_str().and_then(stampede) == Some(delegation::TOOL)
                        && name.as_deref().is_some_and(|name| input["rig"] == name) && prompt.as_deref().is_some_and(|prompt| input["task"] == prompt);
                    calling.then(|| self.slots.get(&(message.clone(), part))?.first().copied()).flatten()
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
            if let Item::Command { status, started_at, .. } = &mut self.items[index] && *status == CommandStatus::Running {
                *status = CommandStatus::Failed;
                *started_at = None;
                let _ = self.events.send(Event::Item(index, self.items[index].clone()));
            }
        }
    }
}

