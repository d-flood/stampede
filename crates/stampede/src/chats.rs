pub(crate) mod antigravity;
pub(crate) mod claude;
pub(crate) mod codex;
pub(crate) mod copilot;
mod delegation;
pub(crate) mod errand;
mod terminal_tools;
pub(crate) mod holder;
mod html;
pub(crate) mod opencode;
pub(crate) mod protocol;
mod questions;
mod scoped;
mod project_search;
pub(crate) mod shell;
mod side_run;
mod spill;
mod websites;
pub(crate) mod sessions;

pub use html::structured;
pub(crate) use delegation::pick;
pub use scoped::{project, reply as tool_reply};
pub use spill::Stored;

use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap, HashSet},
    fs, io,
    ops::Range,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, OnceLock, atomic::{AtomicUsize, Ordering}},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use base64ct::{Base64, Encoding};
use tokio::sync::{
    broadcast,
    mpsc::{self, UnboundedReceiver, UnboundedSender},
    oneshot, watch,
};
use uuid::Uuid;

use crate::{
    attention::{Attention, Feed, Source, Tab, Why},
    config::{Agent, AgentSettings, Config, Rig},
    holder::Owner,
    projects::{Project, Projects},
    templates,
    usage::{Reading, Snapshot, Usage},
};
pub use holder::{HoldChatArgs, hold_chat};
pub use html::{ChatToolsArgs, serve as chat_tools};
pub use delegation::{bind as bind_delegations, listen as listen_delegations};

const SIDE_CONTEXT_CHARS: usize = 100_000;
const SIDE_TOOL_OUTPUT_CHARS: usize = 2_000;
const BRIEF: usize = 2 << 10;
/// The least JSON worth sending as the first page of a transcript, and as each page before it.
const LATEST_PAGE: usize = 128 << 10;
const EARLIER_PAGE: usize = 512 << 10;

const CLOSING: Duration = Duration::from_secs(5);
const STARTING: Duration = Duration::from_secs(60);
const ONE_CHAT: &str = "A Thread keeps one Chat. Start a new Session in it, or a new Thread, instead.";
/// How long an Agent may take to resume after its last shell finishes before its Chat counts as done.
const RESUMING: Duration = Duration::from_millis(1500);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", rename_all_fields = "camelCase")]
pub enum Item {
    User {
        text: String,
        images: usize,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        image_urls: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        template: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rewind_from: Option<usize>,
    },
    Text { text: String, streaming: bool, phase: Phase },
    Thinking {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        elided: bool,
        seconds: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    Tools { calls: Vec<ToolCall> },
    Html { title: String, html: String, #[serde(default, skip_serializing_if = "std::ops::Not::not")] elided: bool },
    Media { title: String, asset: String },
    /// A proposed Automation, shown live from the Host's record of it.
    Automation { id: String, message: String },
    /// A Chat Home drafted, shown live from the Host's record of it.
    Draft { id: String, title: String },
    /// A Linked Chat an Assistant started or queued.
    Linked { id: String, title: String },
    /// What a Temporary Thread offers to keep, all of which is here as nothing else has it.
    Copy { id: String, task: crate::assistants::copies::Task },
    /// An integration the Agent proposed or offered, shown live from the Host's record of it.
    Integration { id: String, name: String },
    /// Something Home remembered or offered, shown live from the Host's record of it. `revision` is the save it can undo.
    Memory { id: String, #[serde(default, skip_serializing_if = "Option::is_none")] revision: Option<i64> },
    /// A change Home proposed to what it is, shown live from the Host's record of it.
    Identity { id: String },
    Edit {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        elided: bool,
        path: String,
        diff: String,
        added: usize,
        removed: usize,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        write: bool,
    },
    Canvas {
        canvas: String,
        added: usize,
        removed: usize,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        write: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        missing: bool,
    },
    Command {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        elided: bool,
        command: String,
        status: CommandStatus,
        output: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        started_at: Option<u64>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        powershell: bool,
    },
    Shell {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        elided: bool,
        command: String,
        status: CommandStatus,
        output: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        pending: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        started_at: Option<u64>,
    },
    Subagent {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        elided: bool,
        id: String,
        /// Shared by the rows of one delegated conversation; a row without one is a conversation of its own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        conversation: Option<String>,
        origin: SubagentOrigin,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<crate::config::Agent>,
        task: String,
        status: Status,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outcome: Option<Outcome>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        report: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
        started_at: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        totals: Option<Totals>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        activity: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workflow: Option<Workflow>,
        items: Vec<Item>,
    },
    Notice { notice: Notice, text: String },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Workflow {
    pub phases: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queued: Vec<Queued>,
    /// By Subagent id, where above one.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attempts: BTreeMap<String, u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Queued {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Completed,
    Failed,
    Stopped,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SubagentOrigin {
    Harness,
    Stampede,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Totals {
    pub duration_ms: u64,
    pub tools: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub kind: ToolKind,
    pub name: String,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<CommandStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rationale: Option<String>,
}

impl ToolCall {
    pub fn new(kind: ToolKind, name: impl Into<String>, detail: String) -> Self {
        Self { kind, name: name.into(), detail, status: None, rationale: None }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolKind {
    Read,
    Search,
    Fetch,
    Web,
    Mcp,
    Approval,
    Swarm,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Commentary,
    Final,
}

/// Text just before a call to one of these tools addresses the user.
fn presents(server: &str, tool: &str) -> bool {
    server == html::SERVER && [questions::TOOL, html::TOOL, crate::media::TOOL, crate::automations::TOOL, crate::assistants::home::TOOL, crate::assistants::linked::TOOL, crate::assistants::memory::TOOL, crate::assistants::integrations::TOOL, terminal_tools::STAGE].contains(&tool)
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CommandStatus {
    Running,
    Ok,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Notice {
    Compacted,
    Error,
    Limit,
    Interrupted,
    Rewound,
    Delegation,
    Tickets,
    Speed,
    Unprotected,
}

fn transform_item(data: &Path, cwd: &Path, item: &mut Item) {
    if let Item::User { text, .. } = item && let Some(report) = delegation::delivery(text) {
        *item = report;
        return;
    }
    crate::media::cache_images(data, item);
    crate::canvas::recognize(data, cwd, item);
    if let Item::User { text, .. } = item && let Some(typed) = templates::untaught(text) { *text = typed.to_owned(); }
    if let Item::User { text, template, .. } = item
        && let Some((name, typed)) = templates::recognize(text, data)
    {
        (*template, *text) = (Some(name.to_owned()), typed);
    }
    if matches!(item, Item::User { template: Some(name), .. } if name == "tickets") {
        *item = Item::Notice { notice: Notice::Tickets, text: "Building Tickets".to_owned() };
    }
}

fn brief_command(command: &str) -> String {
    if command.len() <= BRIEF { return command.to_owned(); }
    format!("{}…", &command[..command.floor_char_boundary(BRIEF)])
}

fn brief_output(output: &str) -> String {
    if output.len() > BRIEF { String::new() } else { output.to_owned() }
}

impl Item {
    fn stop_command(&mut self) -> bool {
        match self {
            Self::Command { status, started_at, .. } | Self::Shell { status, started_at, .. } if *status == CommandStatus::Running => {
                *status = CommandStatus::Failed;
                *started_at = None;
                true
            }
            Self::Tools { calls } => {
                let mut stopped = false;
                for call in calls {
                    if call.status == Some(CommandStatus::Running) {
                        call.status = Some(CommandStatus::Failed);
                        stopped = true;
                    }
                }
                stopped
            }
            _ => false,
        }
    }

    /// Keep nested Subagents visible, but leave their histories and long commands and output for expansion.
    pub fn brief(&self) -> Cow<'_, Self> {
        match self {
            Self::Command { command, status, output, started_at, powershell, elided: _ }
                if *status != CommandStatus::Running && output.len().max(command.len()) > BRIEF => Cow::Owned(Self::Command {
                    command: brief_command(command), status: *status, output: brief_output(output), started_at: *started_at, powershell: *powershell, elided: true,
                }),
            Self::Shell { command, status, output, pending, started_at, elided: _ }
                if *status != CommandStatus::Running && output.len().max(command.len()) > BRIEF => Cow::Owned(Self::Shell {
                    command: brief_command(command), status: *status, output: brief_output(output), pending: *pending, started_at: *started_at, elided: true,
                }),
            Self::Subagent { id, conversation, origin, name, role, agent, task, status, outcome, prompt, report, model, effort, started_at, totals, activity, workflow, items, elided: _ }
                if *status != Status::Done || !items.is_empty() => Cow::Owned(Self::Subagent {
                    id: id.clone(), conversation: conversation.clone(), origin: *origin, name: name.clone(), role: role.clone(), agent: *agent, task: task.clone(),
                    status: *status, outcome: *outcome, prompt: prompt.clone(), report: report.clone(), model: model.clone(), effort: effort.clone(),
                    started_at: *started_at, totals: *totals, activity: activity.clone(), workflow: workflow.clone(), elided: true,
                    items: items.iter().filter(|item| matches!(item, Self::Subagent { .. })).map(|item| item.brief().into_owned()).collect(),
                }),
            _ => Cow::Borrowed(self),
        }
    }

    /// What stands in for an item until its page is sent: only what the interface shows outside the transcript.
    fn outline(&self) -> Option<Cow<'_, Self>> {
        fn trim(item: &mut Item) {
            if let Item::Subagent { prompt, report, items, elided, .. } = item {
                (*prompt, *report, *elided) = (None, None, true);
                items.iter_mut().for_each(trim);
            }
        }
        match self {
            Self::User { .. } => Some(Cow::Borrowed(self)),
            Self::Subagent { .. } => {
                let mut item = self.brief().into_owned();
                trim(&mut item);
                Some(Cow::Owned(item))
            }
            _ => None,
        }
    }

    fn trim_snapshot(&mut self) {
        match self {
            Self::Edit { diff, elided, .. } => { diff.clear(); *elided = true; }
            Self::Command { output, elided, .. } | Self::Shell { output, elided, .. } => { output.clear(); *elided = true; }
            Self::Thinking { text, elided, .. } => { *text = None; *elided = true; }
            Self::Html { html, elided, .. } => { html.clear(); *elided = true; }
            Self::Subagent { items, elided, .. } => { items.clear(); *elided = true; }
            _ => (),
        }
    }

    fn compacted() -> Self {
        Item::Notice { notice: Notice::Compacted, text: "Conversation compacted".to_owned() }
    }

    fn interrupted() -> Self {
        Item::Notice { notice: Notice::Interrupted, text: "Interrupted".to_owned() }
    }

    fn edit(path: String, diff: String, write: bool) -> Self {
        let count = |sign: char| diff.lines().skip_while(|line| !line.starts_with("@@")).filter(|line| line.starts_with(sign)).count();
        Item::Edit { elided: false, path, added: count('+'), removed: count('-'), diff, write }
    }
}

fn seconds(milliseconds: u64) -> u64 {
    (milliseconds + 500) / 1000
}

fn relative(cwd: &Path, path: &str) -> String {
    Path::new(path).strip_prefix(cwd).ok().and_then(crate::paths::wire).unwrap_or_else(|| path.to_owned())
}

pub(crate) fn unified(old: &str, new: &str) -> String {
    if old == new {
        return String::new();
    }
    let (old, new): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let prefix = old.iter().zip(&new).take_while(|(old, new)| old == new).count();
    let suffix = old[prefix..].iter().rev().zip(new[prefix..].iter().rev()).take_while(|(old, new)| old == new).count();
    let (start, after) = (prefix.saturating_sub(3), suffix.min(3));
    let (old_end, new_end) = (old.len() - suffix, new.len() - suffix);
    let range = |end: usize| {
        let count = end + after - start;
        format!("{},{count}", if count == 0 { start } else { start + 1 })
    };
    let mut diff = format!("@@ -{} +{} @@\n", range(old_end), range(new_end));
    let lines = old[start..prefix].iter().map(|line| (' ', line))
        .chain(old[prefix..old_end].iter().map(|line| ('-', line)))
        .chain(new[prefix..new_end].iter().map(|line| ('+', line)))
        .chain(old[old_end..old_end + after].iter().map(|line| (' ', line)));
    for (sign, line) in lines {
        diff.push(sign);
        diff.push_str(line);
        diff.push('\n');
    }
    diff
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Todo {
    pub text: String,
    pub status: TodoStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TodoStatus {
    Pending,
    Active,
    Done,
}

struct Subagent {
    index: usize,
    id: String,
    name: Option<String>,
    role: Option<String>,
    task: String,
    status: Status,
    outcome: Option<Outcome>,
    prompt: Option<String>,
    report: Option<String>,
    model: Option<String>,
    started_at: u64,
    finished_at: u64,
    duration: Option<u64>,
    tools: Option<usize>,
    tokens: Option<u64>,
    activity: Option<String>,
    workflow: Option<Workflow>,
    events: UnboundedReceiver<Event>,
    items: Vec<Item>,
    spill: spill::Spill,
}

impl Subagent {
    fn new(id: &str, task: String, started_at: u64) -> (Self, UnboundedSender<Event>) {
        let (sender, events) = mpsc::unbounded_channel();
        let subagent = Self {
            index: 0,
            id: id.to_owned(),
            name: None,
            role: None,
            task,
            status: Status::Working,
            outcome: None,
            prompt: None,
            report: None,
            model: None,
            started_at,
            finished_at: started_at,
            duration: None,
            tools: None,
            tokens: None,
            activity: None,
            workflow: None,
            events,
            items: Vec::new(),
            spill: spill::Spill::default(),
        };
        (subagent, sender)
    }

    fn update(&mut self) -> bool {
        let mut changed = false;
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Item(index, mut item) => {
                    self.spill.put(index, &mut item);
                    match self.items.get_mut(index) {
                        Some(existing) => *existing = item,
                        None => self.items.push(item),
                    }
                }
                Event::Truncate(len) => {
                    self.items.truncate(len);
                    self.spill.truncate(len);
                }
                Event::Activity(activity) => self.activity = activity,
                Event::Status(Status::Done) => self.finish(None),
                Event::Status(status) => self.status = status,
                Event::Meters(_, Some(tokens)) => self.tokens = Some(tokens.input + tokens.output),
                _ => continue,
            }
            changed = true;
        }
        changed
    }

    fn finish(&mut self, outcome: Option<Outcome>) {
        self.spill.finish_thinking();
        if self.status != Status::Done {
            self.finished_at = now();
        }
        self.status = Status::Done;
        self.outcome = outcome.or(self.outcome);
    }

    fn resume(&mut self) -> bool {
        if self.status != Status::Done { return false; }
        self.status = Status::Working;
        self.outcome = None;
        self.report = None;
        self.duration = None;
        self.tools = None;
        true
    }

    fn item(&self) -> Item {
        let done = self.status == Status::Done;
        let last = self.items.iter().rposition(|item| matches!(item, Item::Text { phase: Phase::Final, .. })).filter(|_| done);
        let report = last.and_then(|index| match &self.items[index] { Item::Text { text, .. } => Some(text.clone()), _ => None });
        let items: Vec<Item> = self.items.iter().enumerate().filter(|(index, _)| Some(*index) != last).map(|(index, item)| self.spill.full(index, item)).collect();
        let totals = done.then(|| Totals {
            duration_ms: self.duration.unwrap_or(self.finished_at.saturating_sub(self.started_at)),
            tools: self.tools.unwrap_or_else(|| items.iter().map(|item| match item {
                Item::Tools { calls } => calls.iter().filter(|call| call.kind != ToolKind::Approval).count(),
                Item::Command { .. } | Item::Edit { .. } | Item::Canvas { .. } | Item::Html { .. } => 1,
                _ => 0,
            }).sum()),
            tokens: self.tokens,
        });
        Item::Subagent {
            elided: false,
            id: self.id.clone(),
            conversation: None,
            origin: SubagentOrigin::Harness,
            name: self.name.clone(),
            role: self.role.clone(),
            agent: None,
            task: self.task.clone(),
            status: self.status,
            outcome: self.outcome.filter(|_| done),
            prompt: self.prompt.clone(),
            report: self.report.clone().or(report),
            model: self.model.clone(),
            effort: None,
            started_at: self.started_at,
            totals,
            activity: self.activity.clone().filter(|_| !done),
            workflow: self.workflow.clone().map(|workflow| if done { Workflow { queued: Vec::new(), ..workflow } } else { workflow }),
            items,
        }
    }
}

fn appended(existing: &Item, item: &Item) -> Option<String> {
    let (before, after) = match (existing, item) {
        (Item::Text { text: before, streaming: true, phase }, Item::Text { text: after, streaming: true, phase: same }) if phase == same => (before, after),
        (Item::Command { command, status, output: before, started_at, elided: false, .. }, Item::Command { command: same, status: unchanged, output: after, started_at: same_start, elided: false, .. })
            if command == same && status == unchanged && started_at == same_start => (before, after),
        (Item::Shell { command, status, output: before, pending, started_at, elided: false, .. }, Item::Shell { command: same, status: unchanged, output: after, pending: still, started_at: same_start, elided: false, .. })
            if command == same && status == unchanged && pending == still && started_at == same_start => (before, after),
        _ => return None,
    };
    after.strip_prefix(before.as_str()).map(str::to_owned)
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis() as u64)
}

#[derive(Default)]
struct Activity(Vec<(String, String)>);

impl Activity {
    fn start(&mut self, id: &str, label: String, events: &UnboundedSender<Event>) {
        self.0.retain(|(other, _)| other != id);
        self.0.push((id.to_owned(), label));
        self.report(events);
    }

    fn finish(&mut self, id: &str, events: &UnboundedSender<Event>) {
        let before = self.0.len();
        self.0.retain(|(other, _)| other != id);
        if before != self.0.len() { self.report(events); }
    }

    fn clear(&mut self, events: &UnboundedSender<Event>) {
        if self.0.is_empty() { return; }
        self.0.clear();
        self.report(events);
    }

    fn report(&self, events: &UnboundedSender<Event>) {
        let _ = events.send(Event::Activity(self.0.last().map(|(_, label)| label.clone())));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Context {
    pub used: u64,
    pub window: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache: Option<Cache>,
}

/// The prompt cache is warm until `expires`, then `then`, and cold from `settles`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Cache {
    pub expires: u64,
    pub then: Lapse,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settles: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Lapse {
    ProbablyWarm,
    ProbablyCold,
    Cold,
}

const MINUTE: u64 = 60_000;
const HOUR: u64 = 60 * MINUTE;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Request {
    #[serde(flatten)]
    pub kind: RequestKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subagent: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase", rename_all_fields = "camelCase")]
pub enum RequestKind {
    Command {
        id: String,
        #[serde(skip)]
        command: String,
        words: Vec<Vec<String>>,
        suggestion: Vec<Vec<String>>,
        session_prefixes: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        allow_rules: Option<bool>,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        powershell: bool,
    },
    Question { id: String, questions: Vec<Question> },
    Plan { id: String, plan: String },
    Edit { id: String, path: String, diff: String, #[serde(skip)] targets: Vec<String> },
    Other { id: String, title: String, detail: String },
    Website { id: String, website: String, level: crate::website_access::Level, #[serde(skip_serializing_if = "std::ops::Not::not")] drawer: bool },
}

impl Request {
    pub fn id(&self) -> &str {
        self.kind.id()
    }
}

impl RequestKind {
    fn edit(id: String, path: String, diff: String) -> Self {
        Self::Edit { id, targets: vec![path.clone()], path, diff }
    }

    pub fn id(&self) -> &str {
        match self {
            RequestKind::Command { id, .. } | RequestKind::Edit { id, .. } | RequestKind::Other { id, .. }
            | RequestKind::Question { id, .. } | RequestKind::Plan { id, .. } | RequestKind::Website { id, .. } => id,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(from = "Decision")]
pub enum Answer {
    Allow,
    Rules(Vec<Rule>),
    Answers(Vec<Vec<String>>),
    Responses { responses: HashMap<String, questions::Response>, images: Vec<Image> },
    Redirect { responses: HashMap<String, questions::Response>, instead: String, images: Vec<Image> },
    Grant(crate::website_access::Level),
    Deny { instead: Option<String> },
}

impl Answer {
    /// Whether it tells the Agent what to do beyond what it asked.
    pub fn instructs(&self) -> bool {
        matches!(self, Answer::Redirect { instead, .. } | Answer::Deny { instead: Some(instead) } if !instead.trim().is_empty())
    }
}

#[derive(Deserialize)]
struct Decision {
    #[serde(default)]
    allow: bool,
    #[serde(default)]
    rule: Vec<Rule>,
    answers: Option<Vec<Vec<String>>>,
    responses: Option<HashMap<String, questions::Response>>,
    #[serde(default)]
    instead: Option<String>,
    #[serde(default)]
    images: Vec<Image>,
    grant: Option<crate::website_access::Level>,
}

impl From<Decision> for Answer {
    fn from(Decision { allow, instead, rule, answers, responses, images, grant }: Decision) -> Self {
        if let Some(responses) = responses {
            match instead {
                Some(instead) => Answer::Redirect { responses, instead, images },
                None => Answer::Responses { responses, images },
            }
        }
        else if let Some(answers) = answers { Answer::Answers(answers) }
        else if let Some(level) = grant.filter(|_| allow) { Answer::Grant(level) }
        else if allow && !rule.is_empty() { Answer::Rules(rule) }
        else if allow { Answer::Allow } else { Answer::Deny { instead } }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    #[serde(default)]
    pub id: String,
    pub header: String,
    pub question: String,
    #[serde(default)]
    pub options: Vec<ChoiceDescription>,
    #[serde(default)]
    pub multi_select: bool,
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub answer_type: Option<questions::Type>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<questions::Image>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChoiceDescription {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recommended: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<questions::Image>,
    pub label: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnsweredQuestions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub after: usize,
    pub questions: Vec<Question>,
    pub answers: Vec<Vec<String>>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub responses: HashMap<String, questions::Response>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cancelled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instruction: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<questions::Image>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Rule {
    pub prefix: Vec<String>,
    pub scope: Scope,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope { Chat, Always }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Image {
    pub media_type: String,
    pub data: String,
}

impl Image {
    fn valid(&self) -> bool {
        matches!(self.media_type.as_str(), "image/png" | "image/jpeg" | "image/gif" | "image/webp")
            && self.data.len() <= 5 * 1024 * 1024 * 4 / 3 + 4
            && Base64::decode_vec(&self.data).is_ok_and(|data| !data.is_empty() && data.len() <= 5 * 1024 * 1024)
    }

    fn all_valid(images: &[Image]) -> bool {
        images.iter().map(|image| image.data.len()).sum::<usize>() <= 20 * 1024 * 1024 * 4 / 3 + 4 && images.len() <= 20 && images.iter().all(Image::valid)
    }
}

async fn moved(events: &UnboundedSender<Event>, session: &str, directory: Option<PathBuf>) -> Option<PathBuf> {
    let (verified, result) = oneshot::channel();
    events.send(Event::Moved { session: session.to_owned(), directory, verified }).ok()?;
    result.await.ok()
}

pub enum Event {
    Moved { session: String, directory: Option<PathBuf>, verified: oneshot::Sender<PathBuf> },
    Recoverable,
    Session(String),
    Version(String),
    SessionCleared,
    ResumeAt(Option<String>),
    PlanResolved(String),
    QuestionsTruncated(usize),
    QuestionsRecovered(AnsweredQuestions),
    Status(Status),
    Activity(Option<String>),
    Title(String),
    /// Appends the Item when its index is the transcript's length, and replaces the one there otherwise.
    Item(usize, Item),
    /// Replaces whichever of the Chat's context fill and token counts it carries.
    Meters(Option<Context>, Option<Tokens>),
    Usage(Vec<Reading>),
    Truncate(usize),
    Request(Request),
    Resolved(String),
    Todos(Vec<Todo>),
    Reset,
    Settings(Settings),
    TurnSettings { applied: Vec<(Setting, Option<String>)>, selected: Settings },
    Capabilities(Capabilities),
    ShellContext(Vec<String>),
}

/// One Agent's wire protocol. A driver's events end when its Agent has stopped.
pub trait Driver: Send + Sync {
    /// Starts a turn, or steers the running one.
    fn send(&self, text: &str, images: &[Image]);
    fn retry(&self);
    fn interrupt(&self);
    fn answer(&self, request_id: &str, answer: Answer);
    fn run(&self, builtin: Builtin);
    fn close(&self);
    /// Shows an Item Stampede made: a delegation's Subagent, in place of its call or updated, or else a new last Item.
    fn delegated(&self, item: Item);
    fn shell(&self, command: &str, setting: Option<Vec<String>>);
    /// Answers with the Agent's own id for the user message at `index`, before which a fork ends.
    fn checkpoint(&self, index: usize, reply: oneshot::Sender<Option<String>>);
    /// Answers a Side question from the conversation so far, without starting a turn.
    fn side_question(&self, ask: SideAsk) {
        let _ = ask.outcome.send(SideOutcome::Unsupported);
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SideQuestion {
    pub question: String,
    pub state: SideState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    /// The Agent's fallback text or the no-tools notice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Answered from a text copy of the conversation.
    #[serde(default)]
    pub copy: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SideState {
    Asking,
    Answered,
    Failed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SideProgress {
    Started,
    Retrying,
}

pub enum SideOutcome {
    /// `synthetic` marks the Agent's fallback text rather than an answer.
    Answered { text: String, synthetic: bool },
    ToolStopped(String),
    Failed(String),
    Cancelled,
    Unsupported,
}

pub struct SideAsk {
    pub question: String,
    /// The thread's earlier answered Side questions.
    pub history: Vec<SideQuestion>,
    pub progress: UnboundedSender<SideProgress>,
    pub outcome: oneshot::Sender<SideOutcome>,
    /// Resolves once the question is cancelled or no longer awaited.
    pub cancel: oneshot::Receiver<()>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    /// Whether the Agent has answered with its models, or failed to.
    pub ready: bool,
    pub forks: bool,
    pub rewinds: bool,
    pub compacts: bool,
    pub models: Vec<Choice>,
    pub efforts: Vec<String>,
    pub speeds: Vec<Choice>,
    pub ultracode: bool,
    pub modes: Vec<Choice>,
    pub commands: Vec<AgentCommand>,
    pub side_questions: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Choice {
    pub value: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl Choice {
    pub fn mode(value: &str) -> Self {
        let mut label = String::new();
        for character in value.chars() {
            match character {
                '-' => label.push(' '),
                upper if upper.is_ascii_uppercase() => label.extend([' ', upper.to_ascii_lowercase()]),
                other => label.push(other),
            }
        }
        Self { value: value.to_owned(), label, detail: None }
    }

    pub fn speed(value: &str, label: &str, detail: Option<&str>) -> Self {
        Self { value: value.to_owned(), label: label.to_lowercase(), detail: detail.map(str::to_owned) }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AgentCommand {
    pub name: String,
    pub description: String,
    pub hint: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(flatten)]
    pub chosen: AgentSettings,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending: Vec<Setting>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct SettingChange {
    after: usize,
    setting: Setting,
    from: Option<String>,
    to: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pending: bool,
}

impl Settings {
    pub fn get(&self, setting: Setting) -> &Option<String> {
        match setting {
            Setting::Model => &self.chosen.model,
            Setting::Effort => &self.chosen.effort,
            Setting::Speed => &self.chosen.speed,
            Setting::Ultracode => &self.chosen.ultracode,
            Setting::Mode => &self.chosen.mode,
        }
    }

    pub fn get_mut(&mut self, setting: Setting) -> &mut Option<String> {
        match setting {
            Setting::Model => &mut self.chosen.model,
            Setting::Effort => &mut self.chosen.effort,
            Setting::Speed => &mut self.chosen.speed,
            Setting::Ultracode => &mut self.chosen.ultracode,
            Setting::Mode => &mut self.chosen.mode,
        }
    }

    fn display_value(&self, setting: Setting) -> Option<&str> {
        match (setting, self.get(setting).as_deref()) {
            (Setting::Speed, Some("default" | "standard")) | (Setting::Ultracode, Some("off")) => None,
            (_, value) => value,
        }
    }

    pub fn mark_pending(&mut self, setting: Setting) {
        if !self.pending.contains(&setting) {
            self.pending.push(setting);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Setting {
    Model,
    Effort,
    Speed,
    Ultracode,
    Mode,
}

#[derive(Deserialize)]
#[serde(tag = "command", content = "value", rename_all = "lowercase")]
pub enum Builtin {
    Model(String),
    Effort(String),
    Speed(String),
    Ultracode(String),
    Mode(String),
    Compact,
    Rewind(Rewind),
}

impl Builtin {
    fn selection(&self) -> Option<(Setting, &str)> {
        Some(match self {
            Self::Model(value) => (Setting::Model, value),
            Self::Effort(value) => (Setting::Effort, value),
            Self::Speed(value) => (Setting::Speed, value),
            Self::Ultracode(value) => (Setting::Ultracode, value),
            Self::Mode(value) => (Setting::Mode, value),
            Self::Compact | Self::Rewind(_) => return None,
        })
    }
}

#[derive(Deserialize)]
#[serde(transparent)]
pub struct Rewind {
    pub(crate) index: usize,
    #[serde(skip)]
    pub(crate) files: Option<Box<crate::snapshots::RewindFiles>>,
}

impl Rewind {
    async fn restore_files(&mut self) -> bool {
        match &mut self.files {
            Some(files) => files.restore().await,
            None => true,
        }
    }

    fn completed(self) -> Item {
        let text = if let Some(files) = self.files {
            files.complete();
            "Conversation rewound. Stampede restored the reviewed files."
        } else {
            "Conversation rewound. Files are unchanged."
        };
        Item::Notice { notice: Notice::Rewound, text: text.to_owned() }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Render {
    Card { index: usize },
    Artifact { artifact: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
enum ReportedRender {
    Card { index: usize, #[serde(default)] digest: Option<String> },
    Artifact { artifact: String, modified: u64 },
}

#[derive(Clone, Serialize, Deserialize)]
struct RenderError {
    title: String,
    message: String,
}

/// A message sent to the Agent that its transcript doesn't show yet.
#[derive(Clone, Serialize)]
pub struct Unread {
    text: String,
    images: usize,
    /// The driver has it, so the Agent's next new message is this one.
    #[serde(skip)]
    delivered: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Chat {
    pub id: String,
    #[serde(alias = "projectId", deserialize_with = "stored_owner")]
    pub owner: Owner,
    pub rig: String,
    pub agent: Agent,
    pub cwd: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery: Option<Vec<sessions::Recovery>>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub moved: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_gap: Option<usize>,
    pub created: u128,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_session: Option<String>,
    /// The version its running Agent reports, for Agents that a restart moves to the installed one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_version: Option<String>,
    #[serde(default)]
    pub session_store: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_resolved: Option<String>,
    pub status: Status,
    #[serde(default)]
    pub status_since: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    attention_why: Option<Why>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    attention_failed: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub closing: bool,
    #[serde(default, skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub activity: Option<String>,
    /// A shell or Subagent is still running, so a done Chat will pick up again when it finishes.
    #[serde(default, skip_deserializing, skip_serializing_if = "std::ops::Not::not")]
    pub background: bool,
    #[serde(default, skip_deserializing, skip_serializing_if = "Vec::is_empty")]
    pub running: Vec<Running>,
    #[serde(default, skip_deserializing, skip_serializing_if = "Vec::is_empty")]
    pub compute: Vec<crate::compute::Job>,
    pub viewed_since_done: bool,
    /// What it last told the user of, waiting or done, and since when, so a listener that missed that can still learn of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub called: Option<(Status, u64)>,
    #[serde(default)]
    pub context: Option<Context>,
    #[serde(default)]
    pub tokens: Option<Tokens>,
    #[serde(default)]
    pub settings: Settings,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    setting_changes: Vec<SettingChange>,
    #[serde(default)]
    pub queued: Vec<String>,
    #[serde(default)]
    pub queue_revision: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queued_images: Vec<Vec<Image>>,
    #[serde(default, skip_deserializing, skip_serializing_if = "Vec::is_empty")]
    pub unread: Vec<Unread>,
    #[serde(default, skip_serializing_if = "HashSet::is_empty", deserialize_with = "known_renders")]
    reported_renders: HashSet<ReportedRender>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pending_render_errors: Vec<RenderError>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    create_epic: Option<usize>,
    #[serde(default)]
    pub todos: Vec<Todo>,
    #[serde(default)]
    pub answered_questions: Vec<AnsweredQuestions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked_from: Option<String>,
    /// Claude Code copies `agent_session` up to `resume_at` into a session of the fork's own only once it sends.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub forking: bool,
    /// The Agent has not started; the transcript is the Session's snapshot.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dormant: bool,
    /// Apply the saved or explicitly chosen Rig's settings, never an inferred Rig's defaults over native history.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    restore_settings: bool,
    /// The Rigs a Dormant Chat can resume with: its Agent's, sharing its history store.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rigs: Vec<String>,
    /// Why the Session can never resume.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<sessions::Ended>,
    /// The Session's directory no longer exists, so it continues only in a new Chat.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gone: bool,
    /// The title of the Session whose messages this Chat received as context.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continued_from: Option<String>,
    /// The context file the first message sent has yet to name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuation: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landing: Option<Landing>,
    /// The digest of what its Session was last given of its Assistant's identity and memory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taught: Option<String>,
    /// The memories its Session was given beyond that, each with the revision.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub recalled: BTreeMap<String, i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duty: Option<Duty>,
    /// Set for a Chat an Automation started, whose id is then the `parent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub errand: Option<errand::Errand>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<String>,
    /// Media-store URLs of images waiting in the Composer with `draft`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub draft_images: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shell_context: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disabled_tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub side_questions: Vec<SideQuestion>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub side_runs: Vec<String>,
}

/// Where a Chat opened from a search result lands.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Landing {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
}

/// Why a Dormant Chat's Session can't resume, when its driver knows for certain.
#[derive(Debug)]
pub(crate) enum Unresumable {
    /// The Agent's history store holds no such Session.
    Missing,
    /// The Session's directory no longer exists.
    Gone,
    Checkout(String, Vec<sessions::Recovery>),
}

impl std::fmt::Display for Unresumable {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Unresumable::Missing => "its Agent no longer has this Session's history",
            Unresumable::Gone => "this Session's worktree no longer exists",
            Unresumable::Checkout(message, _) => message,
        })
    }
}

impl std::error::Error for Unresumable {}

fn unresumable(error: &io::Error) -> Option<&Unresumable> {
    error.get_ref()?.downcast_ref()
}

/// What a new Chat starts with besides its Rig.
#[derive(Default)]
struct Seed {
    id: Option<String>,
    handoff_from: Option<String>,
    forked_from: Option<String>,
    continued_from: Option<String>,
    draft: Option<String>,
    draft_images: Vec<String>,
    /// The earlier conversation, written to the Chat's scratch directory before its Agent launches.
    context: Option<String>,
    errand: Option<errand::Errand>,
}

/// What a Run started a Chat to do, which decides the actions of its `epic` tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Duty {
    Ticket,
    Resolver,
    Reviewer,
    Remediator,
}

const SESSION_TITLE: usize = 200;

pub struct NativeSession {
    pub directory: String,
    pub session_id: String,
    pub title: String,
    pub updated_at: u64,
}

impl NativeSession {
    fn new(directory: &str, session_id: &str, title: &str, updated_at: u64) -> Self {
        Self { directory: directory.to_owned(), session_id: session_id.to_owned(), title: title.chars().take(SESSION_TITLE).collect(), updated_at }
    }
}

/// What closing a Chat stops besides its Agent.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", content = "label", rename_all = "lowercase")]
pub enum Running {
    Command(String),
    Subagent(String),
}

#[derive(Clone)]
pub enum Change {
    Relocated { from: String, chat: Arc<Chat> },
    Chats(Owner),
    Status(String, Status, u64),
    Background(String, Vec<Running>),
    Compute(String, Vec<crate::compute::Job>),
    Activity(String, Option<String>),
    Queued(String, Vec<String>, u64),
    Unread(String, Vec<Unread>),
    Truncated(String),
    Item { chat_id: String, seq: u64, index: usize, item: Arc<Item>, stored: Stored },
    Appended { chat_id: String, seq: u64, index: usize, text: String },
    Meters { chat_id: String, context: Option<Context>, tokens: Option<Tokens> },
    Request { chat_id: String, seq: u64, request: Request },
    Resolved { chat_id: String, seq: u64, request_id: String },
    Todos { chat_id: String, todos: Vec<Todo> },
    Settings(String, Settings, Vec<SettingChange>),
    Capabilities(String, Capabilities),
    SideQuestions { chat_id: String, thread: Vec<SideQuestion>, progress: Option<SideProgress> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Working,
    Waiting,
    Done,
}

/// Whether a Chat is at work: its turn, a Subagent, or background work. One waiting on the user is not.
pub fn working(status: Status, background: bool) -> bool {
    status == Status::Working || background
}

/// A step in a Chat's life, the same for every Agent: what the loop follows instead of the drivers' events.
#[derive(Clone)]
#[expect(dead_code, reason = "scheduling needs only which Chat changed; releasing and recovering Chats read what changed")]
pub enum Lifecycle {
    Status(String, Status),
    Session(String, String),
    /// An interrupted turn, or one cut off by a usage limit.
    Notice(String, Notice),
    /// The Chat has stopped and its record is gone; this is its last state.
    Ended(Box<Chat>),
    /// A Dormant Chat's Agent has no history of its Session.
    Missing(String, sessions::SessionKey),
    /// The Chat waits on the user, or finished a turn with nothing of it still running, as `called` says.
    Called(Box<Chat>),
    /// A message waits because the checkout its Thread works in is gone or was replaced.
    Adrift(String),
    /// Main's checkout changed, or couldn't be verified.
    Moved(String),
}

impl Lifecycle {
    pub fn chat(&self) -> &str {
        match self {
            Lifecycle::Status(chat, _) | Lifecycle::Session(chat, _) | Lifecycle::Notice(chat, _) | Lifecycle::Missing(chat, _) | Lifecycle::Adrift(chat) | Lifecycle::Moved(chat) => chat,
            Lifecycle::Ended(chat) | Lifecycle::Called(chat) => &chat.id,
        }
    }
}

pub struct Chats {
    projects: Arc<Projects>,
    data_dir: PathBuf,
    chats: Mutex<Vec<Arc<Entry>>>,
    sessions: OnceLock<std::sync::Weak<sessions::Sessions>>,
    changed: broadcast::Sender<Change>,
    lifecycle: broadcast::Sender<Lifecycle>,
    views: Mutex<HashMap<Uuid, (Option<String>, Vec<String>)>>,
    attention: Arc<Feed>,
    busy: watch::Sender<bool>,
    /// Chats whose background work has ended but not yet been announced.
    settling: AtomicUsize,
    usage: Arc<Usage>,
    config: watch::Receiver<Arc<Config>>,
    snapshots: Arc<crate::snapshots::Snapshots>,
}

struct Entry {
    chat: Mutex<Chat>,
    writing: Mutex<()>,
    transcript: Mutex<Transcript>,
    capabilities: Mutex<Capabilities>,
    /// Unset while the Chat is Dormant; set once, under the Chat's lock, when its Agent starts.
    driver: OnceLock<Box<dyn Driver>>,
    storage: OnceLock<crate::storage::Session>,
    /// How a Dormant Chat's last start ended, once its Agent has replayed the Session or failed to launch.
    started: watch::Sender<Option<Result<(), String>>>,
    side: Mutex<Side>,
    handoff: Mutex<Side>,
    forgotten: std::sync::atomic::AtomicBool,
    /// What a Chat on an errand tried to do beyond it.
    overstep: watch::Sender<Option<String>>,
    /// Takes this entry's place in a restarted Chat, and starts its Agent once this one's has stopped.
    successor: OnceLock<Arc<Entry>>,
    /// Set by the first prompt that waits on a "before" Snapshot; every later prompt follows it in order.
    prompts: OnceLock<UnboundedSender<Prompt>>,
}

/// A prompt for the Agent once its Project's "before" Snapshot, if any, is recorded.
struct Prompt {
    before: Option<(String, PathBuf, crate::snapshots::Turn)>,
    text: String,
    images: Vec<Image>,
}

impl Entry {
    fn dormant(chat: Chat, transcript: Transcript, capabilities: Capabilities) -> Self {
        Self {
            chat: Mutex::new(chat),
            writing: Mutex::default(),
            transcript: Mutex::new(transcript),
            capabilities: Mutex::new(capabilities),
            driver: OnceLock::new(),
            storage: OnceLock::new(),
            started: watch::Sender::new(None),
            side: Mutex::default(), handoff: Mutex::default(), forgotten: Default::default(), overstep: watch::Sender::new(None), successor: OnceLock::new(), prompts: OnceLock::new(),
        }
    }

    fn driver(&self) -> &dyn Driver {
        self.driver.get().map_or(&Inert, |driver| driver.as_ref())
    }

    fn deliver(&self, text: &str, images: &[Image]) {
        if let Some(unread) = self.chat.lock().unwrap().unread.iter_mut().find(|unread| !unread.delivered) { unread.delivered = true; }
        self.driver().send(text, images);
    }
}

/// The Side question in flight.
#[derive(Default)]
struct Side {
    /// Counts the questions given up, so a late outcome can't settle a newer one.
    run: u64,
    cancel: Option<oneshot::Sender<()>>,
    progress: Option<SideProgress>,
}

impl Side {
    /// Gives up the question in flight, which cancels its run, and numbers the next.
    fn retire(&mut self) -> u64 {
        self.cancel = None;
        self.progress = None;
        self.run += 1;
        self.run
    }
}

/// Stands in for a Dormant Chat's Agent.
struct Inert;

impl Driver for Inert {
    fn send(&self, _: &str, _: &[Image]) {}
    fn retry(&self) {}
    fn interrupt(&self) {}
    fn answer(&self, _: &str, _: Answer) {}
    fn run(&self, _: Builtin) {}
    fn close(&self) {}
    fn delegated(&self, _: Item) {}
    fn shell(&self, _: &str, _: Option<Vec<String>>) {}
    fn checkpoint(&self, _: usize, _: oneshot::Sender<Option<String>>) {}
}

/// The newest turns of `items` before `before` as Markdown within `budget` characters, and where they start.
pub fn rendered(agent: Agent, items: &[Item], data_dir: &Path, before: Option<usize>, budget: usize) -> (String, usize) {
    render_newest(agent, &items[..before.unwrap_or(usize::MAX).min(items.len())], data_dir, budget)
}

/// The page of a closed Session's `items` that ends at `before`, or its latest, and where that page starts.
pub fn session_page(items: Vec<Item>, before: Option<usize>) -> (usize, Vec<Item>) {
    let mut transcript = Transcript::new(Status::Done);
    transcript.replace_all(items);
    let end = before.unwrap_or(usize::MAX).min(transcript.items.len());
    let start = transcript.page_start(end, end, if before.is_some() { EARLIER_PAGE } else { LATEST_PAGE });
    (start, (start..end).filter_map(|index| transcript.brief_item(index)).collect())
}

/// Serialized items of a transcript from `start`, as they were at `seq`.
pub struct Page {
    pub start: usize,
    pub seq: u64,
    pub json: String,
}

struct Transcript {
    delegations: HashMap<String, delegation::Pending>,
    recoverable: bool,
    seq: u64,
    items: Vec<Item>,
    spill: spill::Spill,
    requests: Vec<Request>,
    reported: Status,
    /// How many turns have started, so a delayed alert can tell whether the Agent resumed.
    turns: u64,
    questions: HashMap<String, oneshot::Sender<questions::Reply>>,
    websites: HashMap<String, oneshot::Sender<websites::Reply>>,
    /// A Dormant Chat's Agent is launching.
    starting: bool,
    /// Match user choices to Agent reports so startup and replay don't create changes.
    selections: Vec<(Setting, String)>,
    /// How many items there were when the Agent last finished or was prompted while idle, where a running turn's own items begin.
    settled: Option<usize>,
}

impl Transcript {
    fn new(reported: Status) -> Self {
        Self { delegations: HashMap::new(), recoverable: false, seq: 0, items: Vec::new(), spill: spill::Spill::default(), requests: Vec::new(), reported, turns: 0, questions: HashMap::new(), websites: HashMap::new(), starting: false, selections: Vec::new(), settled: None }
    }

    fn put(&mut self, index: usize, mut item: Item) -> Stored {
        let stored = self.spill.put(index, &mut item);
        match self.items.get_mut(index) {
            Some(existing) => *existing = item,
            None => self.items.push(item),
        }
        stored
    }

    fn replace_all(&mut self, items: Vec<Item>) {
        self.items.clear();
        self.spill.clear();
        self.items.reserve(items.len());
        for (index, mut item) in items.into_iter().enumerate() {
            self.spill.put(index, &mut item);
            self.items.push(item);
        }
        self.spill.finish_thinking();
        self.items.shrink_to_fit();
    }

    fn truncate(&mut self, len: usize) {
        self.items.truncate(len);
        self.spill.truncate(len);
    }

    fn clear(&mut self) {
        self.items.clear();
        self.spill.clear();
    }

    fn brief_item(&self, index: usize) -> Option<Item> {
        Some(self.spill.brief(index, self.items.get(index)?).into_owned())
    }

    /// Where the page ending at `end` starts, reaching back to at least `from`. A page starts at a message,
    /// so no run of activity or Subagents, which the interface groups, is split between pages.
    fn page_start(&self, end: usize, from: usize, least: usize) -> usize {
        let mut start = end.min(from);
        let mut size = 0;
        while start > 0 && (size < least || !matches!(self.items[start], Item::User { .. } | Item::Text { .. })) {
            start -= 1;
            size += serde_json::to_vec(self.spill.brief(start, &self.items[start]).as_ref()).map_or(0, |json| json.len());
        }
        start
    }

    fn serialize_page(&self, kind: &str, chat_id: &str, range: Range<usize>, outline: bool, expanded: &dyn Fn(usize) -> bool) -> String {
        struct Items<'a>(&'a Transcript, Range<usize>, &'a dyn Fn(usize) -> bool);
        impl Serialize for Items<'_> {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                let Self(transcript, range, expanded) = self;
                serializer.collect_seq(range.clone().map(|index| {
                    let item = &transcript.items[index];
                    if expanded(index) { Cow::Owned(transcript.spill.full(index, item)) } else { transcript.spill.brief(index, item) }
                }))
            }
        }
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Page<'a> {
            #[serde(rename = "type")]
            kind: &'a str,
            chat_id: &'a str,
            start: usize,
            #[serde(skip_serializing_if = "Vec::is_empty")]
            outline: Vec<(usize, Cow<'a, Item>)>,
            items: Items<'a>,
        }
        let start = range.start;
        let outline = self.items[..if outline { start } else { 0 }].iter().enumerate().filter_map(|(index, item)| Some((index, item.outline()?))).collect();
        let mut buf = Vec::with_capacity(64 + range.len().saturating_mul(256));
        serde_json::to_writer(&mut buf, &Page { kind, chat_id, start, outline, items: Items(self, range, expanded) }).expect("a page serializes to JSON");
        String::from_utf8(buf).expect("serde_json produces valid UTF-8")
    }

    fn full_item(&self, index: usize) -> Option<Item> {
        Some(self.spill.full(index, self.items.get(index)?))
    }

    pub(super) fn full_items(&self) -> Vec<Item> {
        self.items.iter().enumerate().map(|(index, item)| self.spill.full(index, item)).collect()
    }

    pub(super) fn full_slice(&self, start: usize) -> Vec<Item> {
        self.items[start..].iter().enumerate().map(|(offset, item)| self.spill.full(start + offset, item)).collect()
    }
    fn attention_reason(&self, status: Status, chat: &Chat, usage: &Usage, since: u64) -> (Option<Why>, bool) {
        let text = |text: &str| {
            let text = plain_line(text);
            (!text.is_empty()).then_some(Why { text, code: None })
        };
        let code = |text: &str, code: &str| {
            let code = short_line(code);
            Some(Why { text: text.to_owned(), code: (!code.is_empty()).then_some(code) })
        };
        if status == Status::Waiting {
            let why = match self.requests.first().map(|request| &request.kind) {
                Some(RequestKind::Command { command, .. }) => code("Wants to run", command.lines().next().unwrap_or_default()),
                Some(RequestKind::Edit { path, .. }) => code("Wants to edit", path.rsplit(['/', '\\']).next().unwrap_or(path)),
                Some(RequestKind::Question { questions, .. }) if questions.len() > 1 => text(&format!("Asks {} questions", questions.len())),
                Some(RequestKind::Question { questions, .. }) => questions.first().and_then(|question| text(&question.question)),
                Some(RequestKind::Plan { .. }) => text("Plan ready for review"),
                Some(RequestKind::Other { title, .. }) => text(title),
                Some(RequestKind::Website { website, .. }) => text(&format!("Wants to use {website}")),
                None => None,
            };
            return (why, false);
        }
        if status != Status::Done { return (None, false); }
        for item in self.items.iter().rev() {
            match item {
                Item::User { .. } => break,
                Item::Notice { notice: Notice::Error, text: message } => return (text(message), true),
                Item::Notice { notice: Notice::Limit, text: message } => {
                    let reset = usage.readings().into_iter()
                        .filter(|reading| reading.agent == chat.agent
                            && reading.chat_id.as_ref().is_none_or(|id| id == &chat.id)
                            && reading.session_id.as_ref().is_none_or(|id| Some(id) == chat.agent_session.as_ref())
                            && reading.used.is_some_and(|used| used >= 1.0))
                        .filter_map(|reading| reading.resets_at)
                        .filter(|&at| at >= since)
                        .max();
                    let message = if let Some((_, reset)) = message.split_once("resets ") {
                        format!("Usage limit reached · resets {reset}")
                    } else if let Some(at) = reset {
                        format!("Usage limit reached · resets {}", resets_utc(at, since))
                    } else { "Usage limit reached".to_owned() };
                    return (text(&message), false);
                }
                Item::Text { text: message, phase: Phase::Final, streaming: false } if !plain_line(message).is_empty() => return (text(message), false),
                _ => (),
            }
        }
        (None, false)
    }

    /// The running turn's user message, which forks stop before and side runs render from; `None` while idle or when the Agent began the turn itself.
    fn running_turn(&self) -> Option<usize> {
        if self.reported == Status::Done { return None; }
        let start = self.settled.unwrap_or_else(|| self.items.iter().rposition(|item| matches!(item, Item::User { .. })).unwrap_or(0));
        self.items.iter().enumerate().skip(start).find_map(|(index, item)| match item {
            Item::User { rewind_from, .. } => Some(rewind_from.unwrap_or(index)),
            _ => None,
        })
    }

    /// A turn runs that the Agent began itself, so it has no user message to fork before.
    fn unprompted(&self) -> bool {
        self.reported != Status::Done && self.running_turn().is_none()
    }
}

/// How a Chat answers a Side question.
#[derive(Clone, Copy, PartialEq)]
enum Strategy {
    Native,
    EphemeralFork,
    DisposableFork,
    /// A one-shot ask with a text copy of the conversation.
    Snapshot,
}

impl Strategy {
    fn of(chat: &Chat, transcript: &Transcript) -> Self {
        match chat.agent {
            Agent::ClaudeCode if !chat.dormant => Self::Native,
            Agent::Codex => Self::EphemeralFork,
            Agent::Copilot | Agent::Opencode if chat.dormant || !transcript.unprompted() => Self::DisposableFork,
            Agent::ClaudeCode | Agent::Copilot | Agent::Opencode | Agent::Antigravity => Self::Snapshot,
        }
    }
}

impl Chats {
    pub fn new(data_dir: PathBuf, projects: Arc<Projects>, attention: Arc<Feed>, usage: Arc<Usage>, config: watch::Receiver<Arc<Config>>, snapshots: Arc<crate::snapshots::Snapshots>) -> Self {
        Self {
            data_dir,
            projects,
            chats: Mutex::default(),
            sessions: OnceLock::new(),
            changed: broadcast::Sender::new(1024),
            lifecycle: broadcast::Sender::new(256),
            views: Mutex::default(),
            attention,
            busy: watch::Sender::default(),
            settling: AtomicUsize::default(),
            usage,
            config,
            snapshots,
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Change> {
        self.changed.subscribe()
    }

    /// Whether any Chat is working or has background work.
    pub fn busy(&self) -> watch::Receiver<bool> {
        self.busy.subscribe()
    }

    pub fn lifecycle(&self) -> broadcast::Receiver<Lifecycle> {
        self.lifecycle.subscribe()
    }

    pub fn session_keys(&self) -> HashSet<sessions::SessionKey> {
        self.chats.lock().unwrap().iter().filter_map(|entry| entry.chat.lock().unwrap().session_key()).collect()
    }

    pub fn session_chat(&self, id: &str) -> Option<Chat> {
        self.get(id).map(|entry| entry.chat.lock().unwrap().clone())
    }

    /// An open Chat and its transcript so far, with the newest turns before `before` rendered within `budget` characters and where those start.
    pub fn excerpt(&self, id: &str, before: Option<usize>, budget: usize) -> Option<(Chat, String, usize)> {
        let entry = self.get(id)?;
        let items = entry.transcript.lock().unwrap().full_items();
        let chat = entry.chat.lock().unwrap().clone();
        let (text, start) = rendered(chat.agent, &items, &self.data_dir, before, budget);
        Some((chat, text, start))
    }

    /// How many items an open Chat's transcript has so far.
    pub fn length(&self, id: &str) -> Option<usize> {
        self.get(id).map(|entry| entry.transcript.lock().unwrap().items.len())
    }

    /// What the user of an open Chat asked last.
    pub fn asked(&self, id: &str) -> Option<String> {
        let entry = self.get(id)?;
        let transcript = entry.transcript.lock().unwrap();
        transcript.items.iter().rev().find_map(|item| if let Item::User { text, .. } = item { Some(text.clone()) } else { None })
    }

    /// The latest message the user of an open Chat sent that `matches`, leaving out the first `skipped`.
    pub fn said(&self, id: &str, skipped: usize, matches: impl Fn(&str) -> bool) -> Option<String> {
        let entry = self.get(id)?;
        let transcript = entry.transcript.lock().unwrap();
        let said = transcript.items.iter().filter_map(|item| match item {
            Item::User { text, template, .. } => Some((text, template.as_deref())),
            _ => None,
        }).skip(skipped);
        said.filter_map(|(text, template)| {
            if matches!(template, Some("directed" | "summary")) { return None; }
            if matches!(template, Some("continued" | "render-errors")) {
                let typed = templates::typed(text, template);
                if typed.starts_with("/directed ") || typed.starts_with("/summary ") { return None; }
            }
            matches(text).then_some(text)
        }).last().cloned()
    }

    /// A Dormant Chat and the transcript it shows.
    pub(crate) fn dormant(&self, id: &str) -> Option<(Chat, Vec<Item>)> {
        let entry = self.get(id)?;
        let transcript = entry.transcript.lock().unwrap();
        let chat = entry.chat.lock().unwrap();
        chat.dormant.then(|| (chat.clone(), transcript.full_items()))
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn list(&self) -> Vec<Chat> {
        self.chats.lock().unwrap().iter().map(|entry| entry.chat.lock().unwrap().clone()).filter(|chat| chat.parent.is_none()).collect()
    }

    /// The working Chats a server restart would interrupt: Claude Code's and Antigravity's holders, Codex's Unix daemon
    /// and OpenCode's detached daemon carry a turn across one, while Copilot's processes end with the server, and
    /// delegated Chats close on restoration.
    pub fn interrupts(&self) -> Vec<crate::release::Interrupt> {
        let chats: Vec<Chat> = self.chats.lock().unwrap().iter().map(|entry| entry.chat.lock().unwrap().clone()).collect();
        let active = |chat: &Chat| !chat.closing && working(chat.status, chat.background);
        let delegating = |id: &str| chats.iter().any(|child| child.parent.as_deref() == Some(id) && active(child));
        let interrupted = |chat: &&Chat| {
            chat.parent.is_none() && ((chat.agent == Agent::Copilot || cfg!(windows) && chat.agent == Agent::Codex) && active(chat) || delegating(&chat.id))
        };
        let chats = chats.iter().filter(interrupted).cloned();
        chats.map(|chat| crate::release::Interrupt { chat_id: chat.id, owner: chat.owner, title: chat.title.unwrap_or(chat.rig) }).collect()
    }

    pub fn rename_rig(&self, original: &str, name: &str) -> io::Result<()> {
        for entry in self.chats.lock().unwrap().iter() {
            let mut chat = entry.chat.lock().unwrap();
            if chat.rig == original || chat.rigs.iter().any(|rig| rig == original) {
                let mut renamed = chat.clone();
                if renamed.rig == original { name.clone_into(&mut renamed.rig); }
                for rig in renamed.rigs.iter_mut().filter(|rig| *rig == original) { name.clone_into(rig); }
                let _writing = entry.writing.lock().unwrap();
                write_record(&self.data_dir, &renamed)?;
                *chat = renamed;
                let _ = self.changed.send(Change::Chats(chat.owner.clone()));
            }
        }
        self.refresh();
        Ok(())
    }

    fn children(&self, id: &str) -> Vec<String> {
        self.chats.lock().unwrap().iter().filter_map(|entry| {
            let chat = entry.chat.lock().unwrap();
            (chat.parent.as_deref() == Some(id)).then(|| chat.id.clone())
        }).collect()
    }

    pub fn owned(&self, owner: &Owner) -> Vec<Chat> {
        self.list().into_iter().filter(|chat| chat.owner == *owner).collect()
    }

    pub fn hand_over(&self, from: &str, to: &str) {
        let entries = self.chats.lock().unwrap().clone();
        for entry in entries {
            let mut chat = entry.chat.lock().unwrap();
            if chat.owner == Owner::Project(from.to_owned()) {
                chat.owner = Owner::Project(to.to_owned());
                self.save(&entry, chat);
            }
        }
        let _ = self.changed.send(Change::Chats(Owner::Project(to.to_owned())));
        let _ = self.changed.send(Change::Chats(Owner::Project(from.to_owned())));
        self.refresh();
    }

    /// Starts a Chat owned by `project` that runs in `cwd`: the Project's own directory, or a Ticket Worktree.
    pub async fn create(self: &Arc<Self>, project: &Project, cwd: &Path, rig: &Rig, session: Option<&str>, duty: Option<Duty>) -> io::Result<Chat> {
        self.start(Owner::Project(project.id.clone()), Some(cwd), rig, session, Seed::default(), None, duty).await
    }

    /// Starts a Chat owned by the Drawer in a scratch folder of its own.
    pub async fn create_in_drawer(self: &Arc<Self>, rig: &Rig) -> io::Result<Chat> {
        self.start(Owner::Drawer, None, rig, None, Seed::default(), None, None).await
    }

    /// Opens a Dormant Chat with no Session yet, whose first message starts its Agent.
    pub async fn create_dormant(self: &Arc<Self>, owner: Owner, cwd: &Path, rig: &Rig) -> io::Result<Chat> {
        let cloned = rig.clone();
        let store = tokio::task::spawn_blocking(move || sessions::store(cloned.agent, &cloned.env)).await.map_err(io::Error::other)?;
        let chat = Chat { dormant: true, ..Chat::new(owner, cwd, rig, store, None)? };
        fs::create_dir_all(self.data_dir.join("chats"))?;
        write_record(&self.data_dir, &chat)?;
        self.adopt_dormant(chat.clone(), Vec::new());
        let _ = self.changed.send(Change::Chats(chat.owner.clone()));
        Ok(chat)
    }

    /// Moves a Dormant Chat that has no Session onto `rig`, whatever its Agent.
    pub async fn refit(&self, id: &str, rig: &Rig) -> io::Result<()> {
        let Some(entry) = self.get(id) else { return Ok(()) };
        let cloned = rig.clone();
        let store = tokio::task::spawn_blocking(move || sessions::store(cloned.agent, &cloned.env)).await.map_err(io::Error::other)?;
        let transcript = entry.transcript.lock().unwrap();
        let mut chat = entry.chat.lock().unwrap();
        if !chat.dormant || chat.agent_session.is_some() || transcript.starting { return Ok(()); }
        chat.rig.clone_from(&rig.name);
        chat.agent = rig.agent;
        chat.session_store = store;
        chat.settings = Settings { chosen: rig.settings(), pending: Vec::new() };
        chat.disabled_tools.clone_from(&rig.disabled_tools);
        let owner = chat.owner.clone();
        self.save(&entry, chat);
        let _ = self.changed.send(Change::Chats(owner));
        Ok(())
    }

    /// Starts a Chat in `cwd` with nothing of any earlier conversation, failing unless its Agent gets ready for a message.
    pub async fn create_ready(self: &Arc<Self>, owner: Owner, cwd: &Path, rig: &Rig) -> io::Result<Chat> {
        self.start_ready(owner, cwd, rig, Seed::default(), None).await
    }

    /// Starts a Project's Chat like `create_ready`, under an `id` its caller has already recorded.
    pub async fn create_linked(self: &Arc<Self>, id: String, project: String, cwd: &Path, rig: &Rig) -> io::Result<Chat> {
        self.start_ready(Owner::Project(project), cwd, rig, Seed { id: Some(id), ..Seed::default() }, None).await
    }

    async fn start_ready(self: &Arc<Self>, owner: Owner, cwd: &Path, rig: &Rig, seed: Seed, parent: Option<String>) -> io::Result<Chat> {
        let mut changed = self.subscribe();
        let chat = self.start(owner, Some(cwd), rig, None, seed, parent, None).await?;
        let ready = async {
            while !self.get(&chat.id)?.capabilities.lock().unwrap().ready {
                if let Err(broadcast::error::RecvError::Closed) = changed.recv().await { return None; }
            }
            self.get(&chat.id)
        };
        // Most Agents launch after their Chat opens, so a failure shows only as an error in it.
        let failure = match tokio::time::timeout(STARTING, ready).await {
            Ok(Some(entry)) => entry.transcript.lock().unwrap().items.iter().find_map(|item| match item {
                Item::Notice { notice: Notice::Error, text } => Some(text.clone()),
                _ => None,
            }),
            Ok(None) => Some(format!("{} stopped before it was ready.", rig.name)),
            Err(_) => Some(format!("{} took too long to start.", rig.name)),
        };
        let Some(failure) = failure else { return Ok(chat) };
        self.end(&chat.id);
        Err(io::Error::other(failure))
    }

    /// Whether an open Chat has never been sent a message.
    pub fn unused(&self, id: &str) -> bool {
        self.get(id).is_some_and(|entry| {
            let transcript = entry.transcript.lock().unwrap();
            let chat = entry.chat.lock().unwrap();
            // A restored Chat still replaying its Session has no items yet, but has kept its title.
            chat.title.is_none() && chat.queued.is_empty() && chat.unread.is_empty()
                && !transcript.items.iter().any(|item| matches!(item, Item::User { .. }))
        })
    }

    pub fn idle(&self, id: &str) -> bool {
        self.get(id).is_none_or(|entry| Self::settled(&entry, &entry.transcript.lock().unwrap()))
    }

    /// Closes a Chat only if that cuts nothing short.
    pub fn close_idle(&self, id: &str) -> bool {
        let Some(entry) = self.get(id) else { return true };
        // Sending takes this lock first, so no message slips in before the Chat closes.
        let transcript = entry.transcript.lock().unwrap();
        if !Self::settled(&entry, &transcript) { return false; }
        if entry.driver.get().is_some() {
            self.close(id);
            return true;
        }
        entry.chat.lock().unwrap().closing = true;
        // Forgetting a Dormant Chat takes the lock again.
        drop(transcript);
        self.close(id);
        true
    }

    fn settled(entry: &Entry, transcript: &Transcript) -> bool {
        let chat = entry.chat.lock().unwrap();
        !transcript.starting && transcript.reported == Status::Done && transcript.requests.is_empty()
            && !working(chat.status, chat.background) && chat.queued.is_empty() && chat.unread.is_empty()
    }

    /// Starts a Chat with `text` waiting in its Composer for the user to send.
    pub async fn create_drafted(self: &Arc<Self>, project: String, cwd: &Path, rig: &Rig, text: String) -> io::Result<Chat> {
        self.start(Owner::Project(project), Some(cwd), rig, None, Seed { draft: Some(text), ..Seed::default() }, None, None).await
    }

    /// Starts a Chat beside `source`, with its owner and working directory, from a brief of it.
    pub async fn create_handoff(self: &Arc<Self>, source: &Chat, rig: &Rig, text: String) -> io::Result<Chat> {
        self.start(source.owner.clone(), Some(&source.cwd), rig, None, Seed { handoff_from: Some(source.id.clone()), draft: Some(text), ..Seed::default() }, None, None).await
    }

    fn catalogue(&self) -> io::Result<Arc<sessions::Sessions>> {
        self.sessions.get().and_then(std::sync::Weak::upgrade).ok_or_else(|| io::Error::other("Session catalogue unavailable."))
    }

    pub async fn recover(self: &Arc<Self>, id: &str, token: &str, fork: bool) -> io::Result<Chat> {
        let entry = self.get(id).ok_or_else(|| io::Error::other("The Chat is no longer open."))?;
        let source = entry.chat.lock().unwrap().clone();
        if !source.dormant || source.closing || source.recovery.is_none() { return Err(io::Error::other("This Session is no longer awaiting a checkout.")); }
        let (owner, cwd) = self.catalogue()?.choose_checkout(&source, token, fork).await?;
        if fork {
            let rig = sessions::matching_rig(&self.config.borrow().rigs, source.agent, &source.session_store, Some(&source.rig))
                .ok_or_else(|| io::Error::other("No Rig matches the Session's history store."))?;
            let items = entry.transcript.lock().unwrap().full_items();
            if items.is_empty() { return Err(io::Error::other("The conversation has not loaded yet.")); }
            let seed = self.continuation(&source, &items, source.draft.clone(), source.draft_images.clone());
            return self.start(owner, Some(&cwd), &rig, None, seed, None, None).await;
        }
        let mut chat = entry.chat.lock().unwrap();
        let Owner::Project(from) = chat.owner.clone() else { return Err(io::Error::other("No Project.")) };
        if chat.closing || !chat.dormant || chat.ended.is_some() { return Err(io::Error::other("This Session can’t resume.")); }
        chat.owner = owner;
        chat.cwd = cwd;
        chat.gone = false;
        chat.moved = true;
        chat.rigs = sessions::eligible_rigs(&self.config.borrow().rigs, chat.agent, &chat.session_store, &chat.rig);
        chat.recovery = None;
        chat.location_error = None;
        let record = chat.clone();
        self.save(&entry, chat);
        let _ = self.changed.send(Change::Relocated { from, chat: Arc::new(record.clone()) });
        self.reoffer(&entry, &entry.transcript.lock().unwrap());
        Ok(record)
    }

    fn continuation(&self, source: &Chat, items: &[Item], draft: Option<String>, draft_images: Vec<String>) -> Seed {
        let title = source.title.clone().filter(|title| !title.trim().is_empty()).unwrap_or_else(|| "an earlier Session".to_owned());
        let context = context(&title, source.agent, items, &self.data_dir);
        Seed { forked_from: Some(source.id.clone()), continued_from: Some(title), draft, draft_images, context: Some(context), ..Seed::default() }
    }

    /// Starts a Chat on `rig` that receives an Ended or gone Session's messages as context: those before its user message at `index`,
    /// which waits in the new Chat's Composer, or else all of them, with `text` sent after.
    pub async fn continue_session(self: &Arc<Self>, id: &str, rig: &Rig, projects: &[Project], index: Option<usize>, text: &str, images: &[Image]) -> io::Result<Chat> {
        let entry = self.get(id).ok_or_else(|| io::Error::other("The Chat is no longer open."))?;
        let (source, items) = {
            let transcript = entry.transcript.lock().unwrap();
            let chat = entry.chat.lock().unwrap();
            (chat.clone(), transcript.full_items())
        };
        let mut checked = source.clone();
        self.catalogue()?.verify(&mut checked, false).await?;
        if checked.location_error.is_some() || source.recovery.is_some() { return Err(io::Error::other("Choose a verified checkout first.")); }
        let gone = source.gone || !tokio::fs::metadata(&source.cwd).await.is_ok_and(|metadata| metadata.is_dir());
        if !source.dormant || source.closing || (source.ended.is_none() && !gone) {
            return Err(io::Error::other("Only an Ended Session, or one whose worktree is gone, continues in a new Chat."));
        }
        let (cut, draft, draft_images) = match index {
            Some(index) => match items.get(index) {
                Some(Item::User { text, template, image_urls, .. }) => {
                    let typed = templates::typed(text, template.as_deref());
                    (index, Some(typed.to_owned()).filter(|typed| !typed.is_empty()), image_urls.clone())
                }
                _ => return Err(io::Error::other("Choose a user message to fork from.")),
            },
            None if Image::all_valid(images) && (!text.trim().is_empty() || !images.is_empty()) => (items.len(), None, Vec::new()),
            None => return Err(io::Error::other("Type a message to continue with.")),
        };
        let (owner, cwd) = match &source.owner {
            Owner::Project(id) => {
                let project = projects.iter().find(|project| project.id == *id).ok_or_else(|| io::Error::other("The Session's Project is no longer open."))?;
                let project = if gone { project.worktree.as_ref().and_then(|worktree| projects.iter().find(|other| other.id == worktree.parent)).unwrap_or(project) } else { project };
                (Owner::Project(project.id.clone()), if gone { PathBuf::from(&project.path) } else { source.cwd.clone() })
            }
            Owner::Assistant(_) => return Err(io::Error::other(ONE_CHAT)),
            Owner::Drawer => {
                fs::create_dir_all(&source.cwd)?;
                (Owner::Drawer, source.cwd.clone())
            }
        };
        let seed = self.continuation(&source, &items[..cut], draft, draft_images);
        let chat = self.start(owner, Some(&cwd), rig, None, seed, None, None).await?;
        if index.is_none() { self.send(&chat.id, text, false, images); }
        Ok(chat)
    }

    /// Starts a Chat in `cwd`, or with none, in a scratch folder of its own under the Drawer's.
    async fn start(self: &Arc<Self>, owner: Owner, cwd: Option<&Path>, rig: &Rig, session: Option<&str>, seed: Seed, parent: Option<String>, duty: Option<Duty>) -> io::Result<Chat> {
        let cloned = rig.clone();
        let session_store = tokio::task::spawn_blocking(move || sessions::store(cloned.agent, &cloned.env)).await.map_err(io::Error::other)?;
        if session.is_some_and(|session_id| self.session_keys().contains(&sessions::SessionKey { agent: rig.agent, store: session_store.clone(), session_id: session_id.to_owned() })) {
            return Err(io::Error::other("Another Chat is still running that conversation."));
        }
        let mut chat = Chat {
            handoff_from: seed.handoff_from, forked_from: seed.forked_from, continued_from: seed.continued_from, draft: seed.draft, draft_images: seed.draft_images,
            parent, duty, errand: seed.errand, ..Chat::new(owner, cwd.unwrap_or(Path::new("")), rig, session_store, session)?
        };
        if let Some(id) = seed.id { chat.id = id; }
        if cwd.is_none() {
            chat.cwd = drawer_dir(&self.data_dir, &chat.id);
            fs::create_dir_all(&chat.cwd)?;
        }
        fs::create_dir_all(self.data_dir.join("chats"))?;
        let mut env = rig.env.clone();
        sessions::apply_store(rig.agent, &chat.session_store, &mut env);
        let storage = crate::storage::Storage::new(&self.data_dir).prepare(&chat.id, &chat.cwd, &env).await?;
        if let Some(context) = seed.context {
            let path = storage.scratch().join("continued.md");
            fs::write(&path, context)?;
            chat.continuation = Some(path);
        }
        write_record(&self.data_dir, &chat)?;
        let started = match rig.agent {
            Agent::ClaudeCode => claude::start(&self.data_dir, &chat, &storage.env)
                .await
                .map(|(driver, events)| (Box::new(driver) as Box<dyn Driver>, events)),
            Agent::Codex if session.is_some() => codex::resume(&self.data_dir, &chat, &storage.env)
                .await
                .map(|(driver, events)| (Box::new(driver) as Box<dyn Driver>, events)),
            Agent::Codex => codex::start(&self.data_dir, &chat, &storage.env)
                .await
                .map(|(driver, events)| (Box::new(driver) as Box<dyn Driver>, events)),
            Agent::Copilot => copilot::start(&self.data_dir, &chat, &storage.env)
                .await
                .map(|(driver, events)| (Box::new(driver) as Box<dyn Driver>, events)),
            Agent::Antigravity => Ok(antigravity::start(&self.data_dir, &chat, &storage.env).await)
                .map(|(driver, events)| (Box::new(driver) as Box<dyn Driver>, events)),
            Agent::Opencode => opencode::start(&self.data_dir, &chat, &storage.env)
                .await
                .map(|(driver, events)| (Box::new(driver) as Box<dyn Driver>, events)),
        };
        let (driver, events) = started.inspect_err(|_| {
            let _ = fs::remove_file(record_path(&self.data_dir, &chat.id));
        })?;
        let _ = self.adopt(chat.clone(), driver, events, storage).await;
        let _ = self.changed.send(Change::Chats(chat.owner.clone()));
        Ok(chat)
    }

    /// Opens a Dormant Chat on a past Session, showing `items` without starting its Agent.
    async fn open_dormant(self: &Arc<Self>, owner: Owner, cwd: &Path, rig: &Rig, rigs: Vec<String>, key: &sessions::SessionKey, snapshot: sessions::Snapshot, selection: Option<sessions::Selection>, landing: Option<Landing>, gone: bool, sessions: &Arc<sessions::Sessions>) -> io::Result<Chat> {
        if self.session_keys().contains(key) {
            return Err(io::Error::other("Another Chat is still running that conversation."));
        }
        let title = Some(snapshot.title).filter(|title| !title.trim().is_empty());
        let mut chat = Chat { title, dormant: true, rigs, ended: snapshot.ended, gone, answered_questions: snapshot.answered, landing, ..Chat::new(owner, cwd, rig, key.store.clone(), Some(&key.session_id))? };
        sessions.verify(&mut chat, true).await?;
        if let Some(saved) = selection {
            chat.setting_changes = saved.changes;
            if saved.rig == rig.name {
                chat.settings = saved.settings;
                chat.restore_settings = saved.restore_settings;
            } else {
                chat.setting_changes.retain(|change| !change.pending);
            }
        }
        fs::create_dir_all(self.data_dir.join("chats"))?;
        write_record(&self.data_dir, &chat)?;
        let entry = self.adopt_dormant(chat.clone(), snapshot.items);
        if !snapshot.current { self.fill(entry, key.clone(), Arc::clone(sessions), true); }
        let _ = self.changed.send(Change::Chats(chat.owner.clone()));
        Ok(chat)
    }

    fn adopt_dormant(self: &Arc<Self>, chat: Chat, items: Vec<Item>) -> Arc<Entry> {
        let forks = chat.ended.is_none() && !chat.gone && matches!(chat.agent, Agent::ClaudeCode | Agent::Codex | Agent::Copilot | Agent::Opencode);
        let mut transcript = Transcript::new(Status::Done);
        transcript.replace_all(items);
        let side_questions = Self::asks(&chat, &transcript);
        let entry = Arc::new(Entry::dormant(chat, transcript, Capabilities { ready: true, forks, side_questions, ..Capabilities::default() }));
        self.chats.lock().unwrap().push(Arc::clone(&entry));
        entry
    }

    /// Fills a Dormant Chat's transcript once its Session's snapshot is indexed or, with `current`, up to date.
    fn fill(self: &Arc<Self>, entry: Arc<Entry>, key: sessions::SessionKey, sessions: Arc<sessions::Sessions>, current: bool) {
        let chats = Arc::clone(self);
        let id = entry.chat.lock().unwrap().id.clone();
        tokio::spawn(async move {
            let mut updated = sessions.subscribe();
            updated.mark_changed();
            loop {
                if updated.changed().await.is_err() || !chats.get(&id).is_some_and(|other| Arc::ptr_eq(&other, &entry)) { return; }
                let Some(items) = sessions.stored(&key, current).await else { continue };
                let mut transcript = entry.transcript.lock().unwrap();
                if transcript.starting || !entry.chat.lock().unwrap().dormant { return; }
                transcript.replace_all(items);
                chats.reoffer(&entry, &transcript);
                transcript.seq += 1;
                let _ = chats.changed.send(Change::Truncated(id));
                return;
            }
        });
    }

    /// Marks a Dormant Chat's Agent as launching; true when the caller must wake it.
    fn begin(entry: &Entry, transcript: &mut Transcript) -> bool {
        if std::mem::replace(&mut transcript.starting, true) { return false; }
        entry.started.send_replace(None);
        true
    }

    /// Switches a Dormant Chat to another Rig sharing its Session's history store, with that Rig's settings.
    pub async fn choose_rig(&self, id: &str, name: &str) -> io::Result<()> {
        let entry = self.get(id).ok_or_else(|| io::Error::other("The Chat is no longer open."))?;
        let (agent, store) = {
            let chat = entry.chat.lock().unwrap();
            if !chat.dormant || !chat.rigs.iter().any(|rig| rig == name) {
                return Err(io::Error::other("Only a Dormant Chat can switch to a Rig that shares its history store."));
            }
            (chat.agent, chat.session_store.clone())
        };
        let (rigs, wanted) = (self.config.borrow().rigs.clone(), name.to_owned());
        let rig = tokio::task::spawn_blocking(move || sessions::matching_rig(&rigs, agent, &store, Some(&wanted))).await.map_err(io::Error::other)?
            .filter(|rig| rig.name == name)
            .ok_or_else(|| io::Error::other("That Rig no longer shares the Session's history store."))?;
        let transcript = entry.transcript.lock().unwrap();
        let mut chat = entry.chat.lock().unwrap();
        if !chat.dormant || transcript.starting {
            return Err(io::Error::other("The Session is already resuming."));
        }
        let settings = Settings { chosen: rig.settings(), pending: Vec::new() };
        chat.restore_settings = true;
        chat.rig = rig.name;
        chat.disabled_tools = rig.disabled_tools;
        let owner = chat.owner.clone();
        self.update_settings(&entry, chat, settings, transcript.items.len(), true);
        drop(transcript);
        let _ = self.changed.send(Change::Chats(owner));
        Ok(())
    }

    /// Starts a Dormant Chat to fork it, from its user message at `index` or its end, and gives that message's index once the Agent has replayed the Session.
    async fn wake_to_fork(self: &Arc<Self>, entry: &Arc<Entry>, index: Option<usize>) -> io::Result<Option<usize>> {
        let ordinal = {
            let mut transcript = entry.transcript.lock().unwrap();
            let chat = entry.chat.lock().unwrap();
            if !chat.dormant { return Ok(index); }
            if chat.location_error.is_some() || chat.ended.is_some() || chat.gone || chat.closing { return Err(io::Error::other("This Session can't resume.")); }
            if index.is_some_and(|index| !matches!(transcript.items.get(index), Some(Item::User { .. }))) { return Err(io::Error::other("Choose a user message to fork from.")); }
            let ordinal = index.map(|index| transcript.items[..index].iter().filter(|item| matches!(item, Item::User { .. })).count());
            drop(chat);
            if Self::begin(entry, &mut transcript) {
                drop(transcript);
                self.wake(Arc::clone(entry));
            }
            ordinal
        };
        let mut started = entry.started.subscribe();
        let result = started.wait_for(Option::is_some).await.map_err(io::Error::other)?.clone();
        if let Some(Err(error)) = result { return Err(io::Error::other(format!("Couldn't resume this Session: {error}"))); }
        if entry.chat.lock().unwrap().closing { return Err(io::Error::other("The Chat is no longer open.")); }
        let Some(ordinal) = ordinal else { return Ok(None) };
        let transcript = entry.transcript.lock().unwrap();
        transcript.items.iter().enumerate().filter(|(_, item)| matches!(item, Item::User { .. })).nth(ordinal).map(|(index, _)| Some(index))
            .ok_or_else(|| io::Error::other("That message is no longer in the Session."))
    }

    /// Launches a Dormant Chat's Agent, which resumes its Session, then delivers what was sent meanwhile.
    fn wake(self: &Arc<Self>, entry: Arc<Entry>) {
        let chats = Arc::clone(self);
        tokio::spawn(async move {
            let id = entry.chat.lock().unwrap().id.clone();
            let error = match chats.launch(&entry).await {
                Ok(()) => {
                    entry.started.send_replace(Some(Ok(())));
                    return;
                }
                Err(error) => error,
            };
            eprintln!("cannot resume chat {id}: {error}");
            let mut transcript = entry.transcript.lock().unwrap();
            transcript.starting = false;
            entry.started.send_replace(Some(Err(error.to_string())));
            if entry.chat.lock().unwrap().closing { return; }
            if let Some(reason) = unresumable(&error) {
                drop(transcript);
                chats.unresumable(&entry, reason);
                return;
            }
            let index = transcript.items.len();
            let failed = if entry.chat.lock().unwrap().agent_session.is_some() { "Couldn't resume this Session" } else { "Couldn't start the Agent" };
            let item = Item::Notice { notice: Notice::Error, text: format!("{failed}: {error}") };
            transcript.items.push(item.clone());
            transcript.seq += 1;
            let _ = chats.changed.send(Change::Item { chat_id: id, seq: transcript.seq, index, item: Arc::new(item), stored: Stored::InMemory });
        });
    }

    /// Turns a Dormant Chat whose Session can't resume into one that continues in a new Chat, with what was waiting to resume it in its Composer.
    fn unresumable(&self, entry: &Entry, reason: &Unresumable) {
        let mut chat = entry.chat.lock().unwrap();
        match reason {
            Unresumable::Missing => chat.ended = Some(sessions::Ended::Missing),
            Unresumable::Gone => chat.gone = true,
            Unresumable::Checkout(message, choices) => {
                chat.location_error = Some(message.clone());
                chat.recovery = Some(choices.clone());
            }
        }
        if chat.recovery.is_none() { chat.rigs.clear(); }
        let waiting: Vec<String> = chat.queued.drain(..).filter(|text| !text.trim().is_empty()).collect();
        let images: Vec<String> = std::mem::take(&mut chat.queued_images).into_iter().flatten().filter_map(|image| crate::media::cache_image(&self.data_dir, &format!("data:{};base64,{}", image.media_type, image.data))
            .inspect_err(|error| eprintln!("cannot cache a queued image: {error}")).ok()).collect();
        chat.draft_images.extend(images);
        if !waiting.is_empty() { chat.draft = Some(waiting.join("\n\n")); }
        let (id, owner, key) = (chat.id.clone(), chat.owner.clone(), chat.session_key());
        self.queued(entry, chat);
        self.reoffer(entry, &entry.transcript.lock().unwrap());
        let _ = self.changed.send(Change::Chats(owner));
        if let (Unresumable::Missing, Some(key)) = (reason, key) {
            let _ = self.lifecycle.send(Lifecycle::Missing(id, key));
        }
    }

    async fn check_launch(&self, source: &Chat) -> io::Result<()> {
        let mut checked = source.clone();
        self.catalogue()?.verify(&mut checked, false).await?;
        match checked.location_error {
            Some(message) => Err(io::Error::other(Unresumable::Checkout(message, checked.recovery.unwrap_or_default()))),
            None => Ok(()),
        }
    }

    async fn launch(self: &Arc<Self>, entry: &Arc<Entry>) -> io::Result<()> {
        let source = entry.chat.lock().unwrap().clone();
        let rigs = self.config.borrow().rigs.clone();
        let (agent, store, name) = (source.agent, source.session_store.clone(), source.rig.clone());
        let rig = tokio::task::spawn_blocking(move || sessions::matching_rig(&rigs, agent, &store, Some(&name))).await.map_err(io::Error::other)?
            .ok_or_else(|| io::Error::other("No Rig matches the Session's history store."))?;
        if let Owner::Assistant(_) = source.owner && rig.name != source.rig {
            return Err(io::Error::other(format!("The Rig {} is no longer configured. Choose another Rig.", source.rig)));
        }
        if rig.name != source.rig {
            let mut chat = entry.chat.lock().unwrap();
            chat.rig.clone_from(&rig.name);
            chat.restore_settings = false;
            chat.setting_changes.retain(|change| !change.pending);
            chat.settings = Settings { chosen: rig.settings(), pending: Vec::new() };
            chat.disabled_tools.clone_from(&rig.disabled_tools);
            self.save(entry, chat);
        }
        let mut env = rig.env.clone();
        sessions::apply_store(source.agent, &source.session_store, &mut env);
        self.check_launch(&source).await?;
        if !tokio::fs::metadata(&source.cwd).await.is_ok_and(|metadata| metadata.is_dir()) {
            return Err(io::Error::other(Unresumable::Gone));
        }
        if source.agent == Agent::ClaudeCode && let Some(session) = source.agent_session.clone() {
            let env = env.clone();
            let missing = tokio::task::spawn_blocking(move || claude::missing(&env, &session)).await.map_err(io::Error::other)?
                .map_err(|error| io::Error::other(format!("Claude Code's history couldn't be read: {error}")))?;
            if missing { return Err(io::Error::other(Unresumable::Missing)); }
        }
        let storage = crate::storage::Storage::new(&self.data_dir).prepare(&source.id, &source.cwd, &env).await?;
        let chat = entry.chat.lock().unwrap().clone();
        let (driver, mut events) = match self.resume(&chat, &storage.env).await {
            Ok(driver) => driver,
            Err(error) if unresumable(&error).is_some() => return Err(error),
            Err(error) => return Err(self.catalogue()?.resume_failure(&chat, error).await),
        };
        let committed = {
            let mut chat = entry.chat.lock().unwrap();
            let _ = entry.driver.set(driver);
            let _ = entry.storage.set(storage);
            (!chat.closing).then(|| {
                chat.dormant = false;
                chat.agent_version = None;
                chat.restore_settings = false;
                chat.rigs.clear();
                let owner = chat.owner.clone();
                self.save(entry, chat);
                owner
            })
        };
        let Some(owner) = committed else {
            entry.driver().close();
            let entry = Arc::clone(entry);
            tokio::spawn(async move {
                while events.recv().await.is_some() {}
                drop(entry);
            });
            return Ok(());
        };
        let _ = fs::create_dir_all(folder(&self.data_dir, &source.id));
        {
            let mut transcript = entry.transcript.lock().unwrap();
            transcript.clear();
            transcript.requests.clear();
            transcript.starting = false;
            transcript.seq += 1;
        }
        *entry.capabilities.lock().unwrap() = Capabilities::default();
        let _ = self.changed.send(Change::Capabilities(source.id.clone(), Capabilities::default()));
        let _ = self.changed.send(Change::Truncated(source.id.clone()));
        let _ = self.changed.send(Change::Chats(owner));
        let (caught_up, applied) = oneshot::channel();
        tokio::spawn(Arc::clone(self).follow(Arc::clone(entry), events, caught_up));
        let _ = applied.await;
        // Replay that ends in Done has already delivered the first queued message.
        self.send_if_idle(entry, &mut entry.transcript.lock().unwrap());
        Ok(())
    }

    fn send_if_idle(&self, entry: &Arc<Entry>, transcript: &mut Transcript) {
        if transcript.reported != Status::Done || !transcript.requests.is_empty() { return; }
        let mut chat = entry.chat.lock().unwrap();
        if !chat.closing && chat.location_error.is_none() && !chat.queued.is_empty() && !self.adrift(&chat) {
            let text = chat.queued.remove(0);
            let images = if chat.queued_images.is_empty() { Vec::new() } else { chat.queued_images.remove(0) };
            self.queued(entry, chat);
            self.send_prompt(entry, transcript, &text, &images, true);
        }
    }

    /// Whether a Chat holds a Thread whose checkout is gone or was replaced, so nothing may reach its Agent until the user chooses another.
    fn adrift(&self, chat: &Chat) -> bool {
        if chat.parent.is_some() || !matches!(chat.owner, Owner::Assistant(_)) { return false; }
        let adrift = self.catalogue().and_then(|sessions| crate::assistants::target::lost(&self.data_dir, sessions.host(), &chat.id).map_err(io::Error::other))
            .unwrap_or_else(|error| { eprintln!("cannot check a Thread's target: {error}"); true });
        if adrift { let _ = self.lifecycle.send(Lifecycle::Adrift(chat.id.clone())); }
        adrift
    }

    /// Sends what waited for a Thread's checkout.
    pub fn release(self: &Arc<Self>, id: &str) {
        let Some(entry) = self.get(id) else { return };
        let mut transcript = entry.transcript.lock().unwrap();
        let dormant = {
            let chat = entry.chat.lock().unwrap();
            if chat.closing || chat.ended.is_some() || chat.gone || chat.queued.is_empty() || self.adrift(&chat) { return; }
            chat.dormant
        };
        if !dormant { return self.send_if_idle(&entry, &mut transcript); }
        if Self::begin(&entry, &mut transcript) {
            drop(transcript);
            self.wake(entry);
        }
    }

    /// Whether an open Chat's Agent is in a turn or about to be.
    pub fn running(&self, id: &str) -> bool {
        self.get(id).is_some_and(|entry| {
            let transcript = entry.transcript.lock().unwrap();
            transcript.starting || transcript.reported != Status::Done
        })
    }

    /// Whether an open Chat has work under way or stopped for the user's answer. Messages an interrupted turn left queued don't count.
    pub fn engaged(&self, id: &str) -> bool {
        self.get(id).is_some_and(|entry| {
            let transcript = entry.transcript.lock().unwrap();
            let chat = entry.chat.lock().unwrap();
            transcript.starting || !chat.dormant && (transcript.reported != Status::Done || !transcript.requests.is_empty() || working(chat.status, chat.background))
        })
    }

    /// The Chat driving a Session, if any.
    pub fn driving(&self, key: &sessions::SessionKey) -> Option<Chat> {
        self.chats.lock().unwrap().iter().map(|entry| entry.chat.lock().unwrap().clone()).find(|chat| chat.session_key().as_ref() == Some(key))
    }

    pub async fn restore(self: &Arc<Self>, rigs: &[Rig], sessions: &Arc<sessions::Sessions>) -> io::Result<()> {
        let _ = self.sessions.set(Arc::downgrade(sessions));
        let entries = match fs::read_dir(self.data_dir.join("chats")) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            entries => entries?,
        };
        let mut chats = Vec::new();
        for entry in entries {
            let path = entry?.path();
            if path.extension() != Some("json".as_ref()) {
                continue;
            }
            match read_record(&path) {
                Ok(chat) => chats.push(chat),
                Err(error) => eprintln!("cannot read {}: {error}", path.display()),
            }
        }
        chats.sort_by_key(|chat| chat.created);
        for mut chat in chats {
            if !chat.side_runs.is_empty() {
                let mut env = rigs.iter().find(|rig| rig.name == chat.rig).map(|rig| rig.env.clone()).unwrap_or_default();
                sessions::apply_store(chat.agent, &chat.session_store, &mut env);
                for id in chat.side_runs.clone() {
                    if let Err(error) = sessions.exclude_side_run(&chat, &id).await { eprintln!("cannot hide Side question Session {id}: {error}"); }
                    match self.delete_side_run(&chat, &env, &id).await {
                        Ok(()) => {
                            sessions.side_run_deleted(&chat, &id).await;
                            chat.side_runs.retain(|run| run != &id);
                        },
                        Err(error) => eprintln!("cannot delete Side question Session {id}: {error}"),
                    }
                }
                write_record(&self.data_dir, &chat)?;
            }
            if let Some(lost) = chat.side_questions.iter_mut().find(|side| side.state == SideState::Asking) {
                (lost.state, lost.error) = (SideState::Failed, Some("Stampede restarted before the answer arrived".to_owned()));
                if let Err(error) = write_record(&self.data_dir, &chat) { eprintln!("cannot save chat {}: {error}", chat.id); }
            }
            if chat.dormant && chat.closing {
                if chat.side_runs.is_empty() { let _ = fs::remove_file(record_path(&self.data_dir, &chat.id)); }
                continue;
            }
            let mut env = rigs.iter().find(|rig| rig.name == chat.rig).map(|rig| rig.env.clone()).unwrap_or_default();
            if chat.session_store.is_empty() {
                let (agent, cloned) = (chat.agent, env.clone());
                chat.session_store = tokio::task::spawn_blocking(move || sessions::store(agent, &cloned)).await.map_err(io::Error::other)?;
                write_record(&self.data_dir, &chat)?;
            }
            sessions::apply_store(chat.agent, &chat.session_store, &mut env);
            if let Owner::Assistant(_) = chat.owner && !chat.closing && !chat.dormant && chat.parent.is_none() && !rigs.iter().any(|rig| rig.name == chat.rig) {
                (chat.dormant, chat.status) = (true, Status::Done);
                if let Err(error) = holder::end(&self.data_dir, &chat.id).await { eprintln!("cannot stop the Agent of chat {}: {error}", chat.id); }
                write_record(&self.data_dir, &chat)?;
            }
            if !chat.closing && !chat.dormant && chat.agent == Agent::ClaudeCode && chat.location_error.is_some() {
                let storage = match crate::storage::Storage::new(&self.data_dir).prepare(&chat.id, &chat.cwd, &env).await {
                    Ok(storage) => storage,
                    Err(error) => { eprintln!("cannot restore storage for chat {}: {error}", chat.id); continue }
                };
                match claude::reattach(&self.data_dir, &chat, &storage.env).await {
                    Ok((driver, events)) => {
                        let _ = self.adopt(chat, Box::new(driver), events, storage).await;
                        continue;
                    }
                    Err(error) if crate::ipc::gone(&error) => {}
                    Err(error) => { eprintln!("cannot reattach chat {}: {error}", chat.id); continue; }
                }
            }
            if !chat.closing && chat.session_key().is_some() {
                if let Err(error) = sessions.verify(&mut chat, true).await {
                    chat.location_error = Some(error.to_string());
                    chat.recovery = Some(Vec::new());
                }
                if chat.location_error.is_some() {
                    chat.recovery.get_or_insert_default();
                    chat.dormant = true;
                    chat.status = Status::Done;
                    if let Err(error) = holder::end(&self.data_dir, &chat.id).await { eprintln!("cannot stop the Agent of chat {}: {error}", chat.id); }
                }
                write_record(&self.data_dir, &chat)?;
            }
            if chat.dormant {
                let Some(key) = chat.session_key() else {
                    if let Owner::Assistant(_) = chat.owner { self.adopt_dormant(chat, Vec::new()); }
                    continue;
                };
                if chat.ended.is_none() && !chat.gone {
                    let (rigs, agent, store, current) = (rigs.to_vec(), chat.agent, chat.session_store.clone(), chat.rig.clone());
                    chat.rigs = tokio::task::spawn_blocking(move || sessions::eligible_rigs(&rigs, agent, &store, &current)).await.map_err(io::Error::other)?;
                }
                let items = sessions.stored(&key, false).await;
                let filled = items.is_some();
                let entry = self.adopt_dormant(chat, items.unwrap_or_default());
                if !filled { self.fill(entry, key, Arc::clone(sessions), false); }
                continue;
            }
            let storage = match crate::storage::Storage::new(&self.data_dir).prepare(&chat.id, &chat.cwd, &env).await {
                Ok(storage) => storage,
                Err(error) => { eprintln!("cannot restore storage for chat {}: {error}", chat.id); continue }
            };
            let env = &storage.env;
            let reattached = match chat.agent {
                Agent::ClaudeCode => match claude::reattach(&self.data_dir, &chat, env).await {
                    Err(error) if crate::ipc::gone(&error) => {
                        chat.agent_version = None;
                        self.resume(&chat, env).await
                    }
                    reattached => reattached.map(|(driver, events)| (Box::new(driver) as Box<dyn Driver>, events)),
                },
                Agent::Antigravity => match antigravity::reattach(&self.data_dir, &chat, env).await {
                    Err(error) if crate::ipc::gone(&error) => {
                        self.resume(&chat, env).await
                    }
                    reattached => reattached.map(|(driver, events)| (Box::new(driver) as Box<dyn Driver>, events)),
                },
                _ => self.resume(&chat, env).await,
            };
            match reattached {
                Ok((driver, events)) => {
                    let closing = chat.closing || chat.parent.is_some();
                    let id = chat.id.clone();
                    let _ = self.adopt(chat, driver, events, storage).await;
                    if closing { self.close(&id); }
                },
                Err(error) => eprintln!("cannot restore chat {}: {error}", chat.id),
            }
        }
        self.refresh();
        crate::memory::trim();
        Ok(())
    }

    async fn resume(&self, chat: &Chat, env: &BTreeMap<String, String>) -> io::Result<(Box<dyn Driver>, UnboundedReceiver<Event>)> {
        match chat.agent {
            Agent::ClaudeCode => claude::resume(&self.data_dir, chat, env)
                .await
                .map(|(driver, events)| (Box::new(driver) as Box<dyn Driver>, events)),
            // A first-turn fork, or a Chat Codex never started, has no thread yet, while a Run's Chat without one lost it.
            Agent::Codex if chat.agent_session.is_none() && chat.duty.is_none() => codex::start(&self.data_dir, chat, env)
                .await
                .map(|(driver, events)| (Box::new(driver) as Box<dyn Driver>, events)),
            Agent::Codex => codex::resume(&self.data_dir, chat, env)
                .await
                .map(|(driver, events)| (Box::new(driver) as Box<dyn Driver>, events)),
            Agent::Copilot => copilot::start(&self.data_dir, chat, env)
                .await
                .map(|(driver, events)| (Box::new(driver) as Box<dyn Driver>, events)),
            Agent::Antigravity => Ok(antigravity::start(&self.data_dir, chat, env).await)
                .map(|(driver, events)| (Box::new(driver) as Box<dyn Driver>, events)),
            Agent::Opencode => opencode::start(&self.data_dir, chat, env)
                .await
                .map(|(driver, events)| (Box::new(driver) as Box<dyn Driver>, events)),
        }
    }

    pub fn movable(&self, id: &str) -> io::Result<Chat> {
        let entry = self.get(id).ok_or_else(|| io::Error::other("The Chat is no longer open."))?;
        let transcript = entry.transcript.lock().unwrap();
        let chat = entry.chat.lock().unwrap();
        if let Some(error) = &chat.location_error { return Err(io::Error::other(error.clone())); }
        if chat.closing {
            return Err(io::Error::other("The Chat is closing."));
        }
        if chat.dormant {
            return Err(io::Error::other("Send a message to resume the Session before moving its Chat."));
        }
        if chat.status != Status::Done || transcript.reported != Status::Done || !transcript.requests.is_empty() || !chat.queued.is_empty() {
            return Err(io::Error::other("Wait for the Chat to finish before moving it."));
        }
        if chat.side_questions.iter().any(|side| side.state == SideState::Asking) {
            return Err(io::Error::other("Wait for the Side question to finish before moving the Chat."));
        }
        Ok(chat.clone())
    }

    /// Replaces an idle Chat's Agent with a newly started one that resumes its Session.
    pub async fn restart(&self, id: &str) -> io::Result<()> {
        let entry = self.get(id).ok_or_else(|| io::Error::other("The Chat is no longer open."))?;
        let (agent, session) = { let chat = entry.chat.lock().unwrap(); (chat.agent, chat.agent_session.clone()) };
        // Claude Code deletes old history even under a running Session, which only its current process could then continue.
        if agent == Agent::ClaudeCode && let (Some(session), Some(storage)) = (session, entry.storage.get()) {
            let env = storage.env.clone();
            if tokio::task::spawn_blocking(move || claude::missing(&env, &session)).await.map_err(io::Error::other)?? {
                return Err(io::Error::other("Claude Code no longer has this Session's history, so only its running Agent can continue it."));
            }
        }
        let owner = {
            let mut transcript = entry.transcript.lock().unwrap();
            let mut chats = self.chats.lock().unwrap();
            let chat = entry.chat.lock().unwrap();
            if chat.closing || chat.dormant || chat.location_error.is_some() || chat.agent_session.is_none() || chat.agent_version.is_none() {
                return Err(io::Error::other("This Chat's Agent can't restart."));
            }
            if working(chat.status, chat.background) || transcript.reported != Status::Done || !transcript.requests.is_empty()
                || !chat.queued.is_empty() || !chat.unread.is_empty() || chat.side_questions.iter().any(|side| side.state == SideState::Asking) {
                return Err(io::Error::other("Wait for the Chat to finish before restarting its Agent."));
            }
            let index = chats.iter().position(|other| Arc::ptr_eq(other, &entry)).ok_or_else(|| io::Error::other("The Chat is no longer open."))?;
            let next = Chat { dormant: true, restore_settings: true, agent_version: None, ..chat.clone() };
            {
                let _writing = entry.writing.lock().unwrap();
                write_record(&self.data_dir, &next)?;
            }
            let shown = Transcript { seq: transcript.seq, items: std::mem::take(&mut transcript.items), spill: std::mem::take(&mut transcript.spill), starting: true, ..Transcript::new(Status::Done) };
            let capabilities = entry.capabilities.lock().unwrap().clone();
            let next = entry.successor.get_or_init(|| Arc::new(Entry::dormant(next, shown, capabilities)));
            chats[index] = Arc::clone(next);
            chat.owner.clone()
        };
        entry.handoff.lock().unwrap().retire();
        entry.driver().close();
        let _ = self.changed.send(Change::Chats(owner));
        Ok(())
    }

    pub async fn stop(&self, id: &str) -> io::Result<()> {
        let mut lifecycle = self.lifecycle.subscribe();
        if self.get(id).is_none() {
            return Err(io::Error::other("The Chat is no longer open."));
        }
        self.close(id);
        while self.get(id).is_some() {
            if let Err(broadcast::error::RecvError::Closed) = lifecycle.recv().await {
                return Err(io::Error::other("Stampede is shutting down."));
            }
        }
        Ok(())
    }

    pub async fn relocate(self: &Arc<Self>, source: &Chat, project_id: &str, cwd: &Path, note: &str, rigs: &[Rig], continuation: Option<String>) -> io::Result<Chat> {
        let draft = match &source.draft {
            Some(draft) => format!("{note}\n\n{draft}"),
            None => note.to_owned(),
        };
        let created = SystemTime::now().duration_since(UNIX_EPOCH).map_err(io::Error::other)?.as_nanos();
        let chat = Chat {
            id: format!("{:016x}", Uuid::new_v4().as_u64_pair().1),
            owner: Owner::Project(project_id.to_owned()),
            cwd: cwd.to_owned(),
            location_error: None,
            recovery: None,
            moved: false,
            snapshot_gap: None,
            created,
            status_since: (created / 1_000_000) as u64,
            viewed_since_done: true,
            called: None,
            handoff_from: None,
            draft: Some(draft),
            side_runs: Vec::new(),
            ..source.clone()
        };
        let chat = self.reopen(chat, rigs, continuation).await?;
        if source.owner != Owner::Drawer && let Some(key) = chat.session_key()
            && let Ok(checkout) = self.projects.checkout(project_id, cwd).await {
            self.catalogue()?.remember_checkout(key, &checkout).await?;
        }
        Ok(chat)
    }

    /// Reopens a stopped Chat, rewriting into its scratch directory the context its first message has yet to name.
    pub async fn reopen(self: &Arc<Self>, mut chat: Chat, rigs: &[Rig], continuation: Option<String>) -> io::Result<Chat> {
        let mut env = rigs.iter().find(|rig| rig.name == chat.rig).map(|rig| rig.env.clone()).unwrap_or_default();
        sessions::apply_store(chat.agent, &chat.session_store, &mut env);
        let storage = crate::storage::Storage::new(&self.data_dir).prepare(&chat.id, &chat.cwd, &env).await?;
        chat.continuation = match continuation {
            Some(context) => {
                let path = storage.scratch().join("continued.md");
                fs::write(&path, context)?;
                Some(path)
            }
            None => None,
        };
        self.open(chat, storage).await
    }

    /// Starts a Chat that continues `id`'s conversation, optionally on another `rig` of its Agent:
    /// from before its user message at `index`, with that message in its Composer, or without `index` through its latest finished turn, with `draft`.
    pub async fn fork(self: &Arc<Self>, id: &str, index: Option<usize>, rig: Option<&str>, draft: Option<String>, rigs: &[Rig]) -> io::Result<Chat> {
        let entry = self.get(id).ok_or_else(|| io::Error::other("The Chat is no longer open."))?;
        let (agent, current) = {
            let chat = entry.chat.lock().unwrap();
            if let Some(error) = &chat.location_error { return Err(io::Error::other(error.clone())); }
            if let Owner::Assistant(_) = chat.owner { return Err(io::Error::other(ONE_CHAT)); }
            (chat.agent, chat.rig.clone())
        };
        let target = match rig.filter(|name| *name != current) {
            Some(name) => {
                let rig = rigs.iter().find(|rig| rig.name == name).ok_or_else(|| io::Error::other("That Rig is no longer configured."))?;
                if rig.agent != agent { return Err(io::Error::other("A Fork continues on the same Agent. Choose one of its Rigs.")); }
                Some(rig.clone())
            }
            None => None,
        };
        let index = self.wake_to_fork(&entry, index).await?;
        let (cut, draft) = {
            let transcript = entry.transcript.lock().unwrap();
            match index {
                Some(index) => {
                    let start = match transcript.items.get(index) {
                        Some(Item::User { rewind_from, .. }) => rewind_from.unwrap_or(index),
                        _ => return Err(io::Error::other("Choose a user message to fork from.")),
                    };
                    let Some(Item::User { text, template, .. }) = transcript.items.get(start) else { return Err(io::Error::other("Choose a user message to fork from.")) };
                    (Some(start), Some(templates::typed(text, template.as_deref()).to_owned()))
                }
                None if transcript.unprompted() => return Err(io::Error::other("The running turn has no checkpoint to fork before yet. Try again in a moment.")),
                None => (transcript.running_turn(), draft.filter(|draft| !draft.is_empty())),
            }
        };
        let checkpoint = match cut {
            Some(cut) => {
                let (reply, answer) = oneshot::channel();
                entry.driver().checkpoint(cut, reply);
                Some(answer.await.ok().flatten().ok_or_else(|| io::Error::other(match index {
                    Some(_) => "This message has no checkpoint to fork from. Choose another user message.",
                    None => "The running turn has no checkpoint to fork before yet. Try again in a moment.",
                }))?)
            }
            None => None,
        };
        let source = entry.chat.lock().unwrap().clone();
        let session = source.agent_session.clone().ok_or_else(|| io::Error::other("The Chat has no conversation to fork yet."))?;
        let resume_at = source.resume_at.clone();
        let mut env = target.as_ref().or_else(|| rigs.iter().find(|rig| rig.name == source.rig)).map(|rig| rig.env.clone()).unwrap_or_default();
        sessions::apply_store(source.agent, &source.session_store, &mut env);
        let created = SystemTime::now().duration_since(UNIX_EPOCH).map_err(io::Error::other)?.as_nanos();
        let mut chat = Chat {
            id: format!("{:016x}", Uuid::new_v4().as_u64_pair().1),
            created,
            agent_session: None,
            resume_at: None,
            plan_resolved: None,
            status: Status::Done,
            status_since: (created / 1_000_000) as u64,
            attention_why: None,
            attention_failed: false,
            closing: false,
            activity: None,
            background: false,
            running: Vec::new(),
            compute: Vec::new(),
            viewed_since_done: true,
            called: None,
            context: None,
            tokens: None,
            settings: Settings { chosen: source.settings.chosen.clone(), pending: Vec::new() },
            queued: Vec::new(),
            queue_revision: 0,
            queued_images: Vec::new(),
            unread: Vec::new(),
            reported_renders: HashSet::new(),
            pending_render_errors: Vec::new(),
            create_epic: None,
            todos: Vec::new(),
            setting_changes: source.setting_changes.iter().filter(|change| cut.is_none_or(|cut| change.after <= cut)).cloned().collect(),
            answered_questions: source.answered_questions.iter().filter(|record| cut.is_none_or(|cut| record.after <= cut)).cloned().collect(),
            handoff_from: None,
            forked_from: Some(source.id.clone()),
            forking: false,
            dormant: false,
            restore_settings: false,
            rigs: Vec::new(),
            ended: None,
            gone: false,
            continuation: None,
            landing: None,
            taught: None,
            recalled: BTreeMap::new(),
            parent: None,
            duty: None,
            errand: None,
            draft,
            draft_images: Vec::new(),
            shell_context: Vec::new(),
            side_questions: Vec::new(), side_runs: Vec::new(),
            snapshot_gap: None,
            ..source
        };
        if let Some(rig) = target {
            chat.settings.chosen = rig.settings();
            (chat.rig, chat.disabled_tools) = (rig.name, rig.disabled_tools);
        }
        let storage = crate::storage::Storage::new(&self.data_dir).prepare(&chat.id, &chat.cwd, &env).await?;
        match chat.agent {
            Agent::ClaudeCode => {
                let at = match (&checkpoint, resume_at) {
                    (Some(checkpoint), _) => claude::parent(&storage.env, &session, checkpoint).await?,
                    (None, Some(at)) => Some(at),
                    (None, None) => claude::leaf(&storage.env, &session).await?,
                };
                if checkpoint.is_none() || at.is_some() {
                    (chat.agent_session, chat.resume_at, chat.forking) = (Some(session), at, true);
                }
            }
            Agent::Codex => chat.agent_session = codex::fork(&self.data_dir, &chat, &storage.env, &session, checkpoint.as_deref()).await?,
            Agent::Copilot => chat.agent_session = Some(copilot::fork(&chat.cwd, &storage.env, &session, checkpoint.as_deref()).await?),
            Agent::Antigravity => return Err(io::Error::other("Google Antigravity can't fork Chats.")),
            Agent::Opencode => chat.agent_session = Some(opencode::fork(&self.data_dir, &storage.env, &session, checkpoint.as_deref()).await?),
        }
        self.open(chat, storage).await
    }

    async fn open(self: &Arc<Self>, mut chat: Chat, storage: crate::storage::Session) -> io::Result<Chat> {
        chat.agent_version = None;
        write_record(&self.data_dir, &chat)?;
        let (driver, events) = self.resume(&chat, &storage.env).await.inspect_err(|_| {
            let _ = fs::remove_file(record_path(&self.data_dir, &chat.id));
        })?;
        let _ = self.adopt(chat.clone(), driver, events, storage).await;
        let _ = self.changed.send(Change::Chats(chat.owner.clone()));
        Ok(chat)
    }

    fn adopt(self: &Arc<Self>, chat: Chat, driver: Box<dyn Driver>, events: UnboundedReceiver<Event>, storage: crate::storage::Session) -> oneshot::Receiver<()> {
        let transcript = Transcript::new(chat.status);
        let entry = Arc::new(Entry {
            storage: OnceLock::from(storage),
            chat: Mutex::new(chat),
            writing: Mutex::default(),
            transcript: Mutex::new(transcript),
            capabilities: Mutex::default(),
            driver: OnceLock::from(driver),
            started: watch::Sender::new(None),
            side: Mutex::default(), handoff: Mutex::default(), forgotten: Default::default(), overstep: watch::Sender::new(None), successor: OnceLock::new(), prompts: OnceLock::new(),
        });
        let _ = fs::create_dir_all(folder(&self.data_dir, &entry.chat.lock().unwrap().id));
        self.chats.lock().unwrap().push(Arc::clone(&entry));
        let (caught_up, applied) = oneshot::channel();
        tokio::spawn(Arc::clone(self).follow(entry, events, caught_up));
        applied
    }

    async fn follow_main(&self, entry: &Arc<Entry>, session: &str, directory: Option<PathBuf>) -> Option<PathBuf> {
        let (from, key, previous) = {
            let mut chat = entry.chat.lock().unwrap();
            if chat.duty.is_some() || chat.parent.is_some() || chat.closing || chat.agent_session.as_deref() != Some(session) { return None; }
            let Owner::Project(from) = chat.owner.clone() else { return None };
            if chat.location_error.is_none() && directory.as_ref() == Some(&chat.cwd) { return None; }
            let key = chat.session_key()?;
            chat.location_error = Some("Checking Main’s checkout…".into());
            (from, key, chat.cwd.clone())
        };
        let destination = match directory {
            Some(cwd) => async {
                if let Some(local) = self.projects.plain_descendant(&from, &cwd).await { return Ok(local); }
                let checkout = self.projects.checkout(&from, &cwd).await?;
                let project = self.projects.adopt(&checkout)?;
                self.catalogue().map_err(|e| e.to_string())?.remember_checkout(key.clone(), &checkout).await.map_err(|e| e.to_string())?;
                Ok::<_, String>((project, checkout.cwd))
            }.await
                .map_err(|error| format!("Cannot verify Main’s checkout at {}. {}", cwd.display(), error.trim_end_matches('.'))),
            None => Err("Main did not report a local checkout".into()),
        };
        if destination.is_err() && let Ok(sessions) = self.catalogue()
            && let Err(error) = sessions.mismatch(key, &from, &previous).await {
            eprintln!("cannot record unresolved checkout: {error}");
        }
        let mut transcript = entry.transcript.lock().unwrap();
        let mut chat = entry.chat.lock().unwrap();
        let verified = match destination {
            Ok((project, cwd)) => {
                chat.moved = true;
                if project.id != from { chat.snapshot_gap = transcript.running_turn(); }
                chat.owner = Owner::Project(project.id);
                chat.cwd.clone_from(&cwd);
                chat.location_error = None;
                Some(cwd)
            }
            Err(error) => {
                chat.location_error = Some(format!("{error}. Project actions are disabled. If Main doesn’t return, close the Chat and reopen it from History to choose a checkout."));
                None
            }
        };
        let recheck = verified.is_none() || chat.owner != Owner::Project(from.clone());
        let record = Arc::new(chat.clone());
        self.save(entry, chat);
        let _ = self.changed.send(Change::Relocated { from, chat: record.clone() });
        let _ = self.lifecycle.send(Lifecycle::Moved(record.id.clone()));
        if recheck && !transcript.websites.is_empty() {
            for id in transcript.websites.keys().cloned().collect::<Vec<_>>() {
                self.resolve(&mut transcript, &record.id, &id);
            }
            self.settle(entry, &transcript);
        }
        if verified.is_some() { self.send_if_idle(entry, &mut transcript); }
        drop(transcript);
        self.refresh();
        verified
    }

    async fn follow(self: Arc<Self>, entry: Arc<Entry>, mut events: UnboundedReceiver<Event>, caught_up: oneshot::Sender<()>) {
        let initial = entry.chat.lock().unwrap().clone();
        let (id, mut cwd) = (initial.id.clone(), initial.cwd.clone());
        if initial.session_key().is_some() && let Ok(sessions) = self.catalogue()
            && let Err(error) = sessions.remember_start(&initial).await {
            eprintln!("cannot record initial checkout: {error}");
        }
        drop(initial);
        let mut caught_up = Some(caught_up);
        let mut auto_allowed_edit = false;
        loop {
            let event = match events.try_recv() {
                Ok(event) => event,
                Err(_) => {
                    if let Some(caught_up) = caught_up.take() { let _ = caught_up.send(()); }
                    let Some(event) = events.recv().await else { break };
                    event
                }
            };
            if entry.successor.get().is_some() { continue; }
            match event {
                Event::Moved { session, directory, verified } => {
                    if let Some(destination) = self.follow_main(&entry, &session, directory).await {
                        cwd = destination;
                        let _ = verified.send(cwd.clone());
                    }
                }
                Event::Recoverable => entry.transcript.lock().unwrap().recoverable = true,
                Event::Activity(activity) => {
                    let mut chat = entry.chat.lock().unwrap();
                    if chat.activity != activity {
                        chat.activity = activity.clone();
                        let _ = self.changed.send(Change::Activity(id.clone(), activity));
                    }
                }
                Event::Title(title) => self.retitle(&entry, &title, true),
                Event::PlanResolved(id) => {
                    let mut chat = entry.chat.lock().unwrap();
                    chat.plan_resolved = Some(id);
                    self.save(&entry, chat);
                }
                Event::QuestionsTruncated(after) => {
                    let mut chat = entry.chat.lock().unwrap();
                    chat.answered_questions.retain(|record| record.after <= after);
                    chat.setting_changes.retain(|change| change.after <= after);
                    let owner = chat.owner.clone();
                    self.save(&entry, chat);
                    let _ = self.changed.send(Change::Chats(owner));
                }
                Event::QuestionsRecovered(record) => {
                    let mut chat = entry.chat.lock().unwrap();
                    let existing = chat.answered_questions.iter_mut().find(|saved| {
                        saved.source == record.source || (saved.source.is_none() && saved.questions == record.questions
                            && saved.answers.iter().map(|answers| answers.join(", ")).eq(record.answers.iter().map(|answers| answers.join(", "))))
                    });
                    if let Some(existing) = existing {
                        if *existing == record { continue; }
                        *existing = record;
                    } else {
                        chat.answered_questions.push(record);
                    }
                    let owner = chat.owner.clone();
                    self.save(&entry, chat);
                    let _ = self.changed.send(Change::Chats(owner));
                }
                Event::Version(version) => {
                    let mut chat = entry.chat.lock().unwrap();
                    if chat.agent_version.as_ref() == Some(&version) { continue; }
                    chat.agent_version = Some(version);
                    let owner = chat.owner.clone();
                    self.save(&entry, chat);
                    let _ = self.changed.send(Change::Chats(owner));
                }
                Event::SessionCleared => {
                    let mut chat = entry.chat.lock().unwrap();
                    chat.agent_session = None;
                    chat.unteach();
                    chat.resume_at = None;
                    chat.forking = false;
                    let owner = chat.owner.clone();
                    self.save(&entry, chat);
                    let _ = self.changed.send(Change::Chats(owner));
                }
                Event::ResumeAt(at) => {
                    let mut chat = entry.chat.lock().unwrap();
                    chat.resume_at = at;
                    self.save(&entry, chat);
                }
                Event::ShellContext(blocks) => {
                    let mut chat = entry.chat.lock().unwrap();
                    chat.shell_context = blocks;
                    self.save(&entry, chat);
                }
                Event::Session(session) => {
                    let record = {
                        let mut chat = entry.chat.lock().unwrap();
                        if chat.agent_session.as_ref() == Some(&session) { continue; }
                        if chat.agent_session.is_some() && !chat.forking {
                            chat.answered_questions.clear();
                            chat.setting_changes.clear();
                        }
                        chat.agent_session = Some(session.clone());
                        chat.forking = false;
                        let record = chat.clone();
                        self.save(&entry, chat);
                        record
                    };
                    if let Ok(sessions) = self.catalogue() && let Err(error) = sessions.remember_start(&record).await {
                        eprintln!("cannot record initial checkout: {error}");
                    }
                    let _ = self.changed.send(Change::Chats(record.owner));
                    let _ = self.lifecycle.send(Lifecycle::Session(id.clone(), session));
                }
                Event::Status(Status::Waiting) if auto_allowed_edit => {}
                Event::Status(status) => {
                    auto_allowed_edit = false;
                    // A failed or interrupted turn never shows what it was sent.
                    if status == Status::Done { self.read(&entry, usize::MAX); }
                    let mut transcript = entry.transcript.lock().unwrap();
                    if status == Status::Done {
                        transcript.spill.finish_thinking();
                        transcript.settled = Some(transcript.items.len());
                    }
                    let mut chat = entry.chat.lock().unwrap();
                    if status == Status::Done && let Some(after) = chat.create_epic.filter(|after| *after < transcript.items.len()) {
                        chat.create_epic = None;
                        let items = &transcript.items[after..];
                        let failed = items.iter().any(|item| matches!(item, Item::Notice { notice: Notice::Error | Notice::Interrupted | Notice::Limit, .. }));
                        let finished = items.iter().any(|item| matches!(item, Item::Text { text, streaming: false, phase: Phase::Final } if !text.trim().is_empty()));
                        let advance = finished && !failed && !chat.closing && chat.location_error.is_none();
                        self.save(&entry, chat);
                        if advance {
                            transcript.reported = Status::Working;
                            entry.driver().send(&templates::TICKETS.setup_opening(&self.data_dir, self.config.borrow().shell.as_deref()), &[]);
                            continue;
                        }
                        chat = entry.chat.lock().unwrap();
                    }
                    let cut_off = matches!(
                        transcript.items.last(),
                        Some(Item::Notice { notice: Notice::Interrupted | Notice::Limit, .. })
                    );
                    if status == Status::Done && chat.location_error.is_none() && !chat.queued.is_empty() && !cut_off && !self.adrift(&chat) {
                        let text = chat.queued.remove(0);
                        let images = if chat.queued_images.is_empty() { Vec::new() } else { chat.queued_images.remove(0) };
                        self.queued(&entry, chat);
                        self.send_prompt(&entry, &mut transcript, &text, &images, true);
                        continue;
                    }
                    drop(chat);
                    if status == Status::Working {
                        transcript.recoverable = false;
                        transcript.turns += 1;
                    }
                    transcript.reported = status;
                    if status == Status::Done {
                        let pending: Vec<_> =
                            transcript.requests.iter().filter(|request| !transcript.delegations.values().any(|run| {
                                request.id().split_once('/').is_some_and(|(child, _)| child == run.conversation)
                            })).map(|request| request.id().to_owned()).collect();
                        for request_id in pending {
                            self.resolve(&mut transcript, &id, &request_id);
                        }
                    }
                    self.settle(&entry, &transcript);
                }
                Event::Request(request) => {
                    auto_allowed_edit = false;
                    if let RequestKind::Edit { id: request_id, targets, .. } = &request.kind {
                        let owner = { let chat = entry.chat.lock().unwrap(); chat.location_error.is_none().then(|| chat.owner.clone()) };
                        if let Some(Owner::Project(project)) = owner
                            && self.snapshots.protects_edit(&id, &project, &cwd, targets).await
                        {
                            auto_allowed_edit = true;
                            entry.driver().answer(request_id, Answer::Allow);
                            continue;
                        }
                    }
                    let mut transcript = entry.transcript.lock().unwrap();
                    transcript.recoverable = false;
                    transcript.requests.retain(|other| other.id() != request.id());
                    transcript.requests.push(request.clone());
                    transcript.seq += 1;
                    let seq = transcript.seq;
                    let _ = self.changed.send(Change::Request { chat_id: id.clone(), seq, request });
                    self.settle(&entry, &transcript);
                }
                Event::Resolved(request_id) => {
                    let mut transcript = entry.transcript.lock().unwrap();
                    if self.resolve(&mut transcript, &id, &request_id) {
                        self.settle(&entry, &transcript);
                    }
                }
                Event::Meters(context, tokens) => {
                    let mut chat = entry.chat.lock().unwrap();
                    let before = (chat.context, chat.tokens);
                    let kept = chat.context.and_then(|context| context.cache);
                    chat.context = context.map(|context| Context { cache: context.cache.or(kept), ..context }).or(chat.context);
                    chat.tokens = tokens.or(chat.tokens);
                    if (chat.context, chat.tokens) == before {
                        continue;
                    }
                    let (context, tokens) = (chat.context, chat.tokens);
                    self.save(&entry, chat);
                    let _ = self.changed.send(Change::Meters { chat_id: id.clone(), context, tokens });
                }
                Event::Todos(todos) => {
                    let mut chat = entry.chat.lock().unwrap();
                    if chat.todos == todos {
                        continue;
                    }
                    chat.todos = todos.clone();
                    self.save(&entry, chat);
                    let _ = self.changed.send(Change::Todos { chat_id: id.clone(), todos });
                }
                Event::Item(index, mut item) => {
                    let prompt = matches!(&item, Item::User { .. });
                    transform_item(&self.data_dir, &cwd, &mut item);
                    if let Item::Edit { path, .. } = &mut item {
                        let chat = entry.chat.lock().unwrap();
                        if chat.agent == Agent::Codex && let Owner::Project(owner) = &chat.owner
                            && let Some(project) = self.projects.list().iter().find(|project| project.id == *owner)
                            && cwd != Path::new(&project.path) {
                            let target = cwd.join(crate::paths::from_wire(path));
                            *path = relative(Path::new(&project.path), &target.to_string_lossy());
                        }
                    }
                    if let Item::User { text, template, .. } = &item {
                        let typed = templates::typed(text, template.as_deref());
                        self.retitle(&entry, typed, false);
                    }
                    let mut transcript = entry.transcript.lock().unwrap();
                    let user = matches!(&item, Item::User { .. });
                    if user { transcript.recoverable = false; }
                    let read = prompt && index >= transcript.items.len() && !matches!(item, Item::Notice { notice: Notice::Delegation, .. });
                    let shells = matches!(&item, Item::Command { .. } | Item::Subagent { .. });
                    transcript.seq += 1;
                    let seq = transcript.seq;
                    let appended_text = transcript.items.get(index).and_then(|existing| appended(existing, &item));
                    let new_notice = if index >= transcript.items.len() {
                        match &item {
                            Item::Notice { notice: notice @ (Notice::Interrupted | Notice::Limit), .. } => Some(*notice),
                            _ => None,
                        }
                    } else {
                        None
                    };
                    // A summary of the conversation can drop what its Agent was given.
                    if index >= transcript.items.len() && matches!(item, Item::Notice { notice: Notice::Compacted, .. }) {
                        let mut chat = entry.chat.lock().unwrap();
                        if chat.unteach() { self.save(&entry, chat); }
                    }
                    let stored = transcript.put(index, item);
                    if let Some(notice) = new_notice {
                        let _ = self.lifecycle.send(Lifecycle::Notice(id.clone(), notice));
                    }
                    let change = match appended_text {
                        Some(text) => Change::Appended { chat_id: id.clone(), seq, index, text },
                        None => Change::Item { chat_id: id.clone(), seq, index, item: Arc::new(transcript.items[index].clone()), stored },
                    };
                    let _ = self.changed.send(change);
                    if read { self.read(&entry, 1); }
                    if shells { self.background(&entry, &transcript); }
                    if user { self.reoffer(&entry, &transcript); }
                }
                Event::Usage(readings) => self.usage.record(readings),
                Event::Truncate(len) => {
                    let mut transcript = entry.transcript.lock().unwrap();
                    let mut chat = entry.chat.lock().unwrap();
                    chat.create_epic = None;
                    chat.unteach();
                    self.save(&entry, chat);
                    transcript.recoverable = false;
                    transcript.truncate(len);
                    transcript.settled = transcript.settled.map(|settled| settled.min(len));
                    transcript.requests.clear();
                    transcript.seq += 1;
                    let _ = self.changed.send(Change::Truncated(id.clone()));
                    self.background(&entry, &transcript);
                    self.reoffer(&entry, &transcript);
                }
                Event::Reset => {
                    let mut chat = entry.chat.lock().unwrap();
                    chat.create_epic = None;
                    chat.activity = None;
                    let _ = self.changed.send(Change::Activity(id.clone(), None));
                    chat.title = None;
                    chat.context = None;
                    chat.tokens = None;
                    chat.queued.clear();
                    chat.queued_images.clear();
                    chat.todos.clear();
                    chat.reported_renders.retain(|render| matches!(render, ReportedRender::Artifact { .. }));
                    chat.pending_render_errors.clear();
                    self.queued(&entry, chat);
                    let _ = self.changed.send(Change::Todos { chat_id: id.clone(), todos: Vec::new() });
                    let _ = self.changed.send(Change::Meters { chat_id: id.clone(), context: None, tokens: None });
                }
                Event::TurnSettings { applied, selected } => {
                    let transcript = entry.transcript.lock().unwrap();
                    let mut chat = entry.chat.lock().unwrap();
                    let start = transcript.settled.unwrap_or(transcript.items.len());
                    // A second choice can arrive before the Agent confirms the first.
                    let mut used = selected.clone();
                    for (key, value) in applied {
                        *used.get_mut(key) = value;
                        used.pending.retain(|other| *other != key);
                    }
                    chat.record_settings(used, start, true);
                    self.update_settings(&entry, chat, selected, transcript.items.len().max(start + 1), true);
                }
                Event::Settings(settings) => {
                    let mut transcript = entry.transcript.lock().unwrap();
                    let chat = entry.chat.lock().unwrap();
                    let requested = transcript.selections.iter().position(|(key, value)| settings.get(*key).as_ref() == Some(value));
                    if let Some(index) = requested { transcript.selections.remove(index); }
                    if chat.settings == settings { continue; }
                    self.update_settings(&entry, chat, settings, transcript.items.len(), requested.is_some());
                }
                Event::Capabilities(mut capabilities) => {
                    let transcript = entry.transcript.lock().unwrap();
                    capabilities.side_questions = Self::asks(&entry.chat.lock().unwrap(), &transcript);
                    *entry.capabilities.lock().unwrap() = capabilities.clone();
                    let _ = self.changed.send(Change::Capabilities(id.clone(), capabilities));
                }
            }
        }
        {
            let mut transcript = entry.transcript.lock().unwrap();
            let pending: Vec<_> = transcript.questions.keys().chain(transcript.websites.keys()).cloned().collect();
            for request in pending { self.resolve(&mut transcript, &id, &request); }
        }
        match entry.successor.get() {
            Some(next) => if self.get(&id).is_some_and(|open| Arc::ptr_eq(&open, next)) { self.wake(Arc::clone(next)); },
            None => self.forget(&entry),
        }
    }

    /// Drops a Chat whose Agent has stopped, or never started, along with its record.
    fn forget(&self, entry: &Arc<Entry>) {
        {
            let mut chats = self.chats.lock().unwrap();
            let Some(index) = chats.iter().position(|other| Arc::ptr_eq(other, entry)) else { return };
            if let Some(sessions) = self.sessions.get().and_then(std::sync::Weak::upgrade) {
                sessions.remember_selection(&entry.chat.lock().unwrap());
            }
            chats.remove(index);
        }
        let chat = {
            let mut chat = entry.chat.lock().unwrap();
            entry.forgotten.store(true, Ordering::Relaxed);
            entry.side.lock().unwrap().retire();
            entry.handoff.lock().unwrap().retire();
            let _writing = entry.writing.lock().unwrap();
            if chat.side_runs.is_empty() {
                let _ = fs::remove_file(record_path(&self.data_dir, &chat.id));
            } else {
                chat.closing = true;
                if let Err(error) = write_record(&self.data_dir, &chat) { eprintln!("cannot save chat {}: {error}", chat.id); }
            }
            chat.clone()
        };
        let released = {
            let mut transcript = entry.transcript.lock().unwrap();
            let count = transcript.items.len();
            transcript.clear();
            transcript.items.shrink_to_fit();
            count
        };
        if released >= 64 {
            crate::memory::trim();
        }
        let _ = fs::remove_dir(folder(&self.data_dir, &chat.id));
        let _ = self.changed.send(Change::Chats(chat.owner.clone()));
        self.refresh();
        let _ = self.lifecycle.send(Lifecycle::Ended(Box::new(chat)));
    }

    fn settle(&self, entry: &Entry, transcript: &Transcript) {
        let status = if !transcript.requests.is_empty() { Status::Waiting }
            else if transcript.reported == Status::Done && !transcript.delegations.is_empty() { Status::Working }
            else { transcript.reported };
        let mut chat = entry.chat.lock().unwrap();
        if chat.dormant { return; }
        let changed = chat.status != status;
        if !changed && status == Status::Done && transcript.turns == 0 && chat.attention_why.is_some() { return; }
        let since = if changed { now() } else { chat.status_since };
        let (why, failed) = transcript.attention_reason(status, &chat, &self.usage, since);
        if !changed {
            if (chat.attention_why.as_ref(), chat.attention_failed) != (why.as_ref(), failed) {
                (chat.attention_why, chat.attention_failed) = (why, failed);
                self.save(entry, chat);
                self.refresh();
            }
            return;
        }
        (chat.attention_why, chat.attention_failed) = (why, failed);
        chat.status = status;
        chat.status_since = since;
        if status == Status::Done {
            chat.activity = None;
            let _ = self.changed.send(Change::Activity(chat.id.clone(), None));
        }
        let id = chat.id.clone();
        if status == Status::Done {
            chat.viewed_since_done = self.shown(&id);
        }
        let calls = status != Status::Working && chat.parent.is_none() && !chat.closing && !(status == Status::Done && chat.background);
        if calls { chat.called = Some((status, since)); }
        let called = calls.then(|| Box::new(chat.clone()));
        self.save(entry, chat);
        let _ = self.changed.send(Change::Status(id.clone(), status, since));
        let _ = self.lifecycle.send(Lifecycle::Status(id.clone(), status));
        if let Some(chat) = called { self.announce(chat); }
        self.refresh();
    }

    fn resolve(&self, transcript: &mut Transcript, chat_id: &str, request_id: &str) -> bool {
        let pending = transcript.requests.len();
        transcript.requests.retain(|request| request.id() != request_id);
        if transcript.requests.len() == pending {
            return false;
        }
        transcript.questions.remove(request_id);
        transcript.websites.remove(request_id);
        transcript.seq += 1;
        let (chat_id, seq, request_id) = (chat_id.to_owned(), transcript.seq, request_id.to_owned());
        let _ = self.changed.send(Change::Resolved { chat_id, seq, request_id });
        true
    }

    fn retitle(&self, entry: &Entry, text: &str, replace: bool) {
        let title: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(SESSION_TITLE).collect();
        let mut chat = entry.chat.lock().unwrap();
        if title.is_empty() || chat.title.as_ref().is_some_and(|old| !replace || *old == title) { return; }
        chat.title = Some(title);
        let owner = chat.owner.clone();
        self.save(entry, chat);
        let _ = self.changed.send(Change::Chats(owner));
    }

    /// Writes the Chat's record once its lock is released, in the order its changes were made.
    fn save(&self, entry: &Entry, chat: MutexGuard<'_, Chat>) {
        if entry.successor.get().is_some() { return; }
        let record = chat.clone();
        let _writing = entry.writing.lock().unwrap();
        drop(chat);
        if let Err(error) = write_record(&self.data_dir, &record) {
            eprintln!("cannot save chat {}: {error}", record.id);
        }
    }

    pub fn item(&self, id: &str, index: usize) -> Option<(u64, Item)> {
        let entry = self.get(id)?;
        if entry.chat.lock().unwrap().dormant { return None; }
        let transcript = entry.transcript.lock().unwrap();
        Some((transcript.seq, transcript.full_item(index)?))
    }

    pub fn brief_item(&self, id: &str, index: usize) -> Option<Item> {
        let entry = self.get(id)?;
        let transcript = entry.transcript.lock().unwrap();
        transcript.brief_item(index)
    }

    /// The latest page of a transcript, reaching back to at least `from`, with an outline of what comes before it.
    pub fn attach_serialized(&self, id: &str, from: usize) -> Option<(Page, Vec<Request>)> {
        let entry = self.get(id)?;
        let transcript = entry.transcript.lock().unwrap();
        let end = transcript.items.len();
        let start = transcript.page_start(end, from, LATEST_PAGE);
        let json = transcript.serialize_page("chat.items", id, start..end, true, &|_| false);
        Some((Page { start, seq: transcript.seq, json }, transcript.requests.clone()))
    }

    /// The page before `end`, with the items the Device has `expanded` in full.
    pub fn earlier_serialized(&self, id: &str, end: usize, expanded: impl Fn(usize) -> bool) -> Option<Page> {
        let entry = self.get(id)?;
        let transcript = entry.transcript.lock().unwrap();
        if end > transcript.items.len() {
            return None;
        }
        let start = transcript.page_start(end, end, EARLIER_PAGE);
        let json = transcript.serialize_page("chat.earlier", id, start..end, false, &expanded);
        Some(Page { start, seq: transcript.seq, json })
    }

    pub fn cut_off(&self, id: &str) -> Option<String> {
        let entry = self.get(id)?;
        let transcript = entry.transcript.lock().unwrap();
        let chat = entry.chat.lock().unwrap();
        Self::limited_turn(&transcript, &chat)
    }

    fn limited_turn(transcript: &Transcript, chat: &Chat) -> Option<String> {
        if transcript.reported != Status::Done || chat.status != Status::Done || !transcript.requests.is_empty()
            || !matches!(transcript.items.last(), Some(Item::Notice { notice: Notice::Limit, .. }))
        {
            return None;
        }
        let users: Vec<_> = transcript.items.iter().filter(|item| matches!(item, Item::User { .. })).collect();
        Some(Base64::encode_string(&Sha256::digest(serde_json::to_vec(&users).ok()?)))
    }

    pub fn continue_cut_off(&self, id: &str, turn: &str, decide: impl FnOnce() -> bool) -> bool {
        let Some(entry) = self.get(id) else { return false };
        let mut transcript = entry.transcript.lock().unwrap();
        let chat = entry.chat.lock().unwrap();
        if chat.dormant || Self::limited_turn(&transcript, &chat).as_deref() != Some(turn) || !decide() {
            return false;
        }
        transcript.recoverable = false;
        transcript.reported = Status::Working;
        entry.driver().send("continue", &[]);
        true
    }

    pub fn retry_interrupted(&self, id: &str, decide: impl FnOnce() -> bool) -> bool {
        let Some(entry) = self.get(id) else { return false };
        let mut transcript = entry.transcript.lock().unwrap();
        let chat = entry.chat.lock().unwrap();
        if chat.dormant || !transcript.recoverable || transcript.reported != Status::Done || chat.status != Status::Done || !transcript.requests.is_empty()
            || !matches!(transcript.items.last(), Some(Item::Notice { notice: Notice::Interrupted, .. }))
            || !decide()
        {
            return false;
        }
        transcript.recoverable = false;
        transcript.reported = Status::Working;
        entry.driver().retry();
        true
    }

    pub fn capabilities(&self, id: &str) -> Option<Capabilities> {
        Some(self.get(id)?.capabilities.lock().unwrap().clone())
    }

    pub fn prepare_handoff(self: &Arc<Self>, id: &str, focus: &str) -> io::Result<(Chat, oneshot::Receiver<io::Result<String>>)> {
        let entry = self.get(id).ok_or_else(|| io::Error::other("The source Chat is no longer open."))?;
        let transcript = entry.transcript.lock().unwrap();
        let chat = entry.chat.lock().unwrap();
        if chat.closing || chat.ended.is_some() || chat.gone {
            return Err(io::Error::other("The source Chat is no longer available."));
        }
        if !Self::asks(&chat, &transcript) {
            return Err(io::Error::other("Send a message before preparing a handoff."));
        }
        let (cancel, cancelled) = oneshot::channel();
        let run = {
            let mut handoff = entry.handoff.lock().unwrap();
            if handoff.cancel.is_some() {
                return Err(io::Error::other("A Handoff is already in progress."));
            }
            let run = handoff.retire();
            handoff.cancel = Some(cancel);
            run
        };
        let source = chat.clone();
        let mut question = templates::HANDOFF.opening(&self.data_dir);
        if !focus.trim().is_empty() { question.push_str(&format!("\n\nFocus: {}", focus.trim())); }
        let input = self.side_input(&entry, &source, &transcript, question, Vec::new());
        drop(chat);
        drop(transcript);
        let (reply, result) = oneshot::channel();
        let chats = Arc::clone(self);
        let original = source.clone();
        tokio::spawn(async move {
            let outcome = chats.run_side_question(&entry, &original, input, None, cancelled).await;
            let mut handoff = entry.handoff.lock().unwrap();
            let result = if handoff.run != run {
                Err(io::Error::new(io::ErrorKind::Interrupted, "Handoff cancelled."))
            } else {
                handoff.retire();
                match outcome {
                    SideOutcome::Answered { text, synthetic: false } if !text.trim().is_empty() => Ok(text),
                    SideOutcome::Failed(error) => Err(io::Error::other(error)),
                    SideOutcome::Answered { text, synthetic: true } if !text.trim().is_empty() => Err(io::Error::other(text)),
                    SideOutcome::ToolStopped(_) => Err(io::Error::other(side_run::NO_TOOLS)),
                    SideOutcome::Cancelled => Err(io::Error::new(io::ErrorKind::Interrupted, "Handoff cancelled.")),
                    _ => Err(io::Error::other("The Agent did not finish a handoff.")),
                }
            };
            let _ = reply.send(result);
        });
        Ok((source, result))
    }

    pub fn cancel_handoff(&self, id: &str) {
        if let Some(entry) = self.get(id) { entry.handoff.lock().unwrap().retire(); }
    }

    pub fn render_error(&self, id: &str, render: Render, message: &str, projects: &[Project], artifacts: &crate::artifacts::serve::ArtifactServer) {
        let Some(entry) = self.get(id) else { return };
        let changed = match &render {
            Render::Artifact { artifact } => {
                let chat = entry.chat.lock().unwrap();
                if chat.location_error.is_some() { return; }
                let Owner::Project(project) = chat.owner.clone() else { return };
                drop(chat);
                let Some(project) = projects.iter().find(|open| open.id == project) else { return };
                // A page that may reach the internet can pass off fetched text as its error.
                if artifacts.allowed(&project.id, artifact) { return; }
                crate::artifacts::modified(Path::new(&project.path), artifact)
            }
            Render::Card { .. } => None,
        };
        let transcript = entry.transcript.lock().unwrap();
        let mut chat = entry.chat.lock().unwrap();
        if chat.pending_render_errors.len() >= 5 { return; }
        let (render, title) = match render {
            Render::Card { index } => match transcript.full_item(index) {
                Some(Item::Html { title, html, elided: false }) => {
                    let digest = Base64::encode_string(&Sha256::digest(serde_json::to_vec(&(title.as_str(), html.as_str())).unwrap()));
                    (ReportedRender::Card { index, digest: Some(digest) }, title)
                }
                _ => return,
            },
            Render::Artifact { artifact } => match changed {
                Some(modified) => (ReportedRender::Artifact { artifact: artifact.clone(), modified }, artifact),
                None => return,
            },
        };
        if chat.reported_renders.contains(&render) { return; }
        // A record from before card digests cannot distinguish two cards at the same index.
        if let ReportedRender::Card { index, .. } = render
            && chat.reported_renders.remove(&ReportedRender::Card { index, digest: None })
        {
            chat.reported_renders.insert(render);
            self.save(&entry, chat);
            return;
        }
        let message = message.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect();
        chat.reported_renders.insert(render);
        chat.pending_render_errors.push(RenderError { title, message });
        self.save(&entry, chat);
    }

    /// Sends `text` now, or with `queue` holds it until the running turn ends.
    /// A Dormant Chat holds it until its Agent has started.
    pub fn send(self: &Arc<Self>, id: &str, text: &str, queue: bool, images: &[Image]) {
        self.send_message(id, text, queue, images, true);
    }

    pub fn send_opening(self: &Arc<Self>, id: &str, text: &str) {
        self.send_message(id, text, false, &[], false);
    }

    /// Whether a running Agent has nothing under way or waiting that a further message would have to follow.
    pub fn takes_turn(&self, id: &str) -> bool {
        self.get(id).is_some_and(|entry| Self::free(&entry, &entry.transcript.lock().unwrap()))
    }

    fn free(entry: &Entry, transcript: &Transcript) -> bool {
        let chat = entry.chat.lock().unwrap();
        !chat.dormant && !chat.closing && chat.location_error.is_none() && chat.status == Status::Done && !transcript.starting && transcript.reported == Status::Done
            && transcript.requests.is_empty() && chat.queued.is_empty() && chat.unread.is_empty()
    }

    /// Sends `text` only if that starts a turn at once where `seen` found the Chat, leaving the user's draft alone.
    pub fn send_turn(&self, seen: &Chat, text: &str) -> bool {
        let Some(entry) = self.get(&seen.id) else { return false };
        let mut transcript = entry.transcript.lock().unwrap();
        if !Self::free(&entry, &transcript) { return false; }
        {
            let chat = entry.chat.lock().unwrap();
            if chat.owner != seen.owner || chat.cwd != seen.cwd || self.adrift(&chat) { return false; }
        }
        self.send_prompt(&entry, &mut transcript, text, &[], false);
        true
    }

    /// Starts a Dormant Chat's Agent without a message, and waits until it runs or can't.
    pub async fn rouse(self: &Arc<Self>, id: &str) -> io::Result<()> {
        let entry = self.get(id).ok_or_else(|| io::Error::other("The Chat is no longer open."))?;
        self.wake_to_fork(&entry, None).await.map(|_| ())
    }

    /// Why a Chat's latest turn ended before its Agent was done, if it did.
    pub fn cut_short(&self, id: &str) -> Option<String> {
        let entry = self.get(id)?;
        let transcript = entry.transcript.lock().unwrap();
        transcript.items.iter().rev().take_while(|item| !matches!(item, Item::User { .. })).find_map(|item| match item {
            Item::Notice { notice: Notice::Interrupted, .. } => Some("It was stopped before it finished.".to_owned()),
            Item::Notice { notice: Notice::Limit, .. } => Some("It reached a usage limit.".to_owned()),
            Item::Notice { notice: Notice::Error, text } => Some(text.clone()),
            _ => None,
        })
    }

    fn send_message(self: &Arc<Self>, id: &str, text: &str, queue: bool, images: &[Image], relay_errors: bool) {
        if !Image::all_valid(images) || (text.trim().is_empty() && images.is_empty()) { return; }
        let Some(entry) = self.get(id) else { return };
        let mut transcript = entry.transcript.lock().unwrap();
        let mut chat = entry.chat.lock().unwrap();
        if chat.dormant && (chat.location_error.is_some() || chat.ended.is_some() || chat.gone || chat.closing) { return; }
        if chat.dormant {
            chat.draft = None;
            while chat.queued_images.len() < chat.queued.len() { chat.queued_images.push(Vec::new()); }
            chat.queued.push(text.to_owned());
            chat.queued_images.push(images.to_vec());
            let adrift = self.adrift(&chat);
            self.queued(&entry, chat);
            if !adrift && Self::begin(&entry, &mut transcript) {
                drop(transcript);
                self.wake(entry);
            }
            return;
        }
        if chat.draft.take().is_some() | !std::mem::take(&mut chat.draft_images).is_empty() {
            let owner = chat.owner.clone();
            self.save(&entry, chat);
            let _ = self.changed.send(Change::Chats(owner));
            chat = entry.chat.lock().unwrap();
        }
        if chat.location_error.is_some() || queue && chat.status != Status::Done || self.adrift(&chat) {
            while chat.queued_images.len() < chat.queued.len() { chat.queued_images.push(Vec::new()); }
            chat.queued.push(text.to_owned());
            chat.queued_images.push(images.to_vec());
            self.queued(&entry, chat);
        } else {
            drop(chat);
            self.send_prompt(&entry, &mut transcript, text, images, relay_errors);
        }
    }

    fn send_prompt(&self, entry: &Arc<Entry>, transcript: &mut Transcript, text: &str, images: &[Image], relay_errors: bool) {
        let mut chat = entry.chat.lock().unwrap();
        let shown = templates::sent(text).unwrap_or(text);
        chat.unread.push(Unread { text: shown.to_owned(), images: images.len(), delivered: false });
        let _ = self.changed.send(Change::Unread(chat.id.clone(), chat.unread.clone()));
        chat.create_epic = text.strip_prefix("/create-epic")
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace)).then_some(transcript.items.len());
        let continuation = chat.continuation.take();
        let errors = if relay_errors { std::mem::take(&mut chat.pending_render_errors) } else { Vec::new() };
        let (owner, cwd) = (chat.owner.clone(), chat.cwd.clone());
        let turn = crate::snapshots::Turn { chat: chat.id.clone(), title: chat.title.clone().unwrap_or_else(|| chat.rig.clone()), turn: Some(transcript.items.len()), session: chat.session_key() };
        let expanded = templates::expand(text, &self.data_dir);
        let expanded = match continuation {
            Some(path) => std::borrow::Cow::Owned(templates::continued(&path, &expanded)),
            None => expanded,
        };
        let prompt = if errors.is_empty() { expanded } else {
            let reports: Vec<_> = errors.iter().map(|error| (&error.title, &error.message)).collect();
            std::borrow::Cow::Owned(templates::render_errors(&expanded, &reports))
        };
        let prompt = match crate::assistants::identity::taught(&self.data_dir, &mut chat, &prompt) {
            Some(prompt) => std::borrow::Cow::Owned(prompt),
            None => prompt,
        };
        self.save(entry, chat);
        if transcript.reported == Status::Done { transcript.settled = Some(transcript.items.len()); }
        transcript.reported = Status::Working;
        transcript.recoverable = false;
        let before = match owner {
            Owner::Project(project) => Some((project, cwd, turn)),
            _ => None,
        };
        if before.is_none() && entry.prompts.get().is_none() {
            entry.deliver(&prompt, images);
            return;
        }
        let prompts = entry.prompts.get_or_init(|| self.prompts(entry));
        let _ = prompts.send(Prompt { before, text: prompt.into_owned(), images: images.to_vec() });
    }

    /// Hands a Chat's prompts to its Agent in order, each once its "before" Snapshot is recorded off the async workers.
    fn prompts(&self, entry: &Arc<Entry>) -> UnboundedSender<Prompt> {
        let (sender, mut prompts) = mpsc::unbounded_channel::<Prompt>();
        let (entry, snapshots) = (Arc::downgrade(entry), Arc::clone(&self.snapshots));
        tokio::spawn(async move {
            while let Some(Prompt { before, text, images }) = prompts.recv().await {
                if let Some((project, cwd, turn)) = before {
                    let snapshots = Arc::clone(&snapshots);
                    let _ = tokio::task::spawn_blocking(move || snapshots.before(&project, &cwd, turn)).await;
                }
                let Some(entry) = entry.upgrade() else { break };
                entry.deliver(&text, &images);
            }
        });
        sender
    }

    /// Drops up to `count` of the messages delivered to the Agent, oldest first.
    fn read(&self, entry: &Entry, count: usize) {
        let mut chat = entry.chat.lock().unwrap();
        let read = chat.unread.iter().take(count).take_while(|unread| unread.delivered).count();
        if read == 0 { return; }
        chat.unread.drain(..read);
        let _ = self.changed.send(Change::Unread(chat.id.clone(), chat.unread.clone()));
    }

    pub fn shell(&self, id: &str, command: &str) {
        if command.trim().is_empty() { return; }
        if let Some(entry) = self.get(id) && { let chat = entry.chat.lock().unwrap(); chat.location_error.is_none() && !self.adrift(&chat) } { entry.driver().shell(command.trim(), self.config.borrow().shell.clone()); }
    }

    /// Stops the running turn and drops what was queued behind it.
    pub fn interrupt(&self, id: &str) {
        let Some(entry) = self.get(id) else { return };
        let mut transcript = entry.transcript.lock().unwrap();
        transcript.recoverable = false;
        let pending: Vec<_> = transcript.questions.keys().cloned().collect();
        for request in pending { self.resolve(&mut transcript, id, &request); }
        let mut chat = entry.chat.lock().unwrap();
        chat.create_epic = None;
        if chat.queued.is_empty() {
            self.save(&entry, chat);
        } else {
            chat.queued.clear();
            chat.queued_images.clear();
            self.queued(&entry, chat);
        }
        for run in transcript.delegations.values_mut() { run.cancelled = true; }
        entry.driver().interrupt();
        drop(transcript);
        for child in self.children(id) { self.close(&child); }
    }

    pub fn unqueue(&self, id: &str, index: usize, revision: u64) -> Option<(String, Vec<Image>)> {
        let entry = self.get(id)?;
        let mut chat = entry.chat.lock().unwrap();
        if chat.queue_revision != revision || index >= chat.queued.len() { return None; }
        let text = chat.queued.remove(index);
        let images = if index < chat.queued_images.len() { chat.queued_images.remove(index) } else { Vec::new() };
        self.queued(&entry, chat);
        Some((text, images))
    }

    fn queued(&self, entry: &Entry, mut chat: MutexGuard<'_, Chat>) {
        chat.queue_revision += 1;
        let change = Change::Queued(chat.id.clone(), chat.queued.clone(), chat.queue_revision);
        self.save(entry, chat);
        let _ = self.changed.send(change);
    }

    fn asks(chat: &Chat, transcript: &Transcript) -> bool {
        chat.location_error.is_none() && !chat.closing && chat.ended.is_none() && !chat.gone && transcript.items.iter().any(|item| matches!(item, Item::User { .. }))
    }

    /// Offers Side questions once the Chat takes them, and withdraws them and Forks once it can't resume.
    fn reoffer(&self, entry: &Entry, transcript: &Transcript) {
        let (id, asks, ended) = {
            let chat = entry.chat.lock().unwrap();
            (chat.id.clone(), Self::asks(&chat, transcript), chat.ended.is_some() || chat.gone)
        };
        let mut capabilities = entry.capabilities.lock().unwrap();
        let forks = capabilities.forks && !ended;
        if capabilities.side_questions == asks && capabilities.forks == forks { return; }
        (capabilities.side_questions, capabilities.forks) = (asks, forks);
        let _ = self.changed.send(Change::Capabilities(id, capabilities.clone()));
    }

    /// Asks `question` beside Main, unless the Chat doesn't take Side questions or one is already pending.
    pub fn ask_side_question(self: &Arc<Self>, id: &str, question: &str) {
        let question = question.trim();
        if question.is_empty() { return; }
        let Some(entry) = self.get(id) else { return };
        let transcript = entry.transcript.lock().unwrap();
        let mut chat = entry.chat.lock().unwrap();
        if !Self::asks(&chat, &transcript) || chat.side_questions.iter().any(|side| side.state == SideState::Asking) { return; }
        let source = chat.clone();
        let history = chat.side_questions.iter().filter(|side| side.state == SideState::Answered).cloned().collect();
        let input = self.side_input(&entry, &source, &transcript, question.to_owned(), history);
        chat.side_questions.push(SideQuestion { question: question.to_owned(), state: SideState::Asking, answer: None, notice: None, error: None, copy: input.strategy == Strategy::Snapshot });
        let (cancel, cancelled) = oneshot::channel();
        let run = {
            let mut side = entry.side.lock().unwrap();
            let run = side.retire();
            side.cancel = Some(cancel);
            run
        };
        drop(transcript);
        self.side_questions_changed(&entry, chat);
        let chats = Arc::clone(self);
        tokio::spawn(async move {
            let outcome = chats.run_side_question(&entry, &source, input, Some(run), cancelled).await;
            chats.side_settled(&entry, run, outcome);
        });
    }

    fn side_input(&self, entry: &Entry, source: &Chat, transcript: &Transcript, question: String, history: Vec<SideQuestion>) -> side_run::Input {
        let strategy = Strategy::of(source, transcript);
        let (conversation, checkpoint) = match strategy {
            Strategy::Native | Strategy::EphemeralFork => (None, None),
            Strategy::Snapshot => (Some(self.side_context(source, transcript)), None),
            Strategy::DisposableFork => match transcript.running_turn().filter(|_| !source.dormant) {
                Some(start) => {
                    let (reply, answer) = oneshot::channel();
                    entry.driver().checkpoint(start, reply);
                    (Some(side_run::running(source.agent, &transcript.full_slice(start), &self.data_dir)), Some(answer))
                }
                None => (None, None),
            },
        };
        side_run::Input { strategy, question, history, conversation, checkpoint }
    }

    async fn run_side_question(&self, entry: &Entry, source: &Chat, input: side_run::Input, run: Option<u64>, mut cancelled: oneshot::Receiver<()>) -> SideOutcome {
        if source.dormant && let Err(error) = self.check_launch(source).await {
            if let Some(reason) = unresumable(&error) { self.unresumable(entry, reason); }
            return SideOutcome::Failed(error.to_string());
        }
        let side_run::Input { strategy, question, history, conversation, checkpoint } = input;
        match strategy {
            Strategy::DisposableFork => {
                let prompt = side_run::prompt(&self.data_dir, conversation.as_deref().unwrap_or_default(), &history, &question);
                return self.forked_side_question(entry, source, checkpoint, &prompt, &mut cancelled).await;
            }
            Strategy::EphemeralFork => {
                // An uncut Codex fork retains completed items from the running turn.
                let prompt = side_run::prompt(&self.data_dir, "", &history, &question);
                let outcome = self.codex_side_question(entry, source, &prompt, &mut cancelled).await;
                if !matches!(outcome, SideOutcome::Unsupported) { return outcome; }
                if run.is_some_and(|run| !self.side_copy(entry, run)) { return SideOutcome::Cancelled; }
            }
            Strategy::Native | Strategy::Snapshot => {}
        }
        let answer = async {
            if strategy == Strategy::Native {
                let (progress, mut progressed) = mpsc::unbounded_channel();
                let (outcome, mut answered) = oneshot::channel();
                let (_cancel, cancel) = oneshot::channel();
                entry.driver().side_question(SideAsk { question: question.clone(), history: history.clone(), progress, outcome, cancel });
                let outcome = loop {
                    tokio::select! {
                        Some(progress) = progressed.recv() => if let Some(run) = run { self.side_progress(entry, run, progress); },
                        outcome = &mut answered => break outcome.unwrap_or_else(|_| SideOutcome::Failed("The Agent stopped before answering.".to_owned())),
                    }
                };
                if !matches!(outcome, SideOutcome::Unsupported) { return outcome; }
                if run.is_some_and(|run| !self.side_copy(entry, run)) { return SideOutcome::Cancelled; }
            }
            let conversation = conversation.unwrap_or_else(|| self.side_context(source, &entry.transcript.lock().unwrap()));
            self.snapshot_side_question(entry, source, &history, &question, &conversation).await
        };
        tokio::select! {
            biased;
            _ = &mut cancelled => SideOutcome::Cancelled,
            outcome = answer => outcome,
        }
    }

    fn side_copy(&self, entry: &Entry, run: u64) -> bool {
        let mut chat = entry.chat.lock().unwrap();
        {
            let mut side = entry.side.lock().unwrap();
            if side.run != run { return false; }
            side.progress = None;
        }
        if let Some(asking) = chat.side_questions.last_mut() { asking.copy = true; }
        self.side_questions_changed(entry, chat);
        true
    }

    async fn forked_side_question(&self, entry: &Entry, chat: &Chat, checkpoint: Option<oneshot::Receiver<Option<String>>>, prompt: &str, cancel: &mut oneshot::Receiver<()>) -> SideOutcome {
        let result = async {
            let before = match checkpoint {
                Some(answer) => Some(tokio::select! {
                    _ = &mut *cancel => return Ok(SideOutcome::Cancelled),
                    checkpoint = answer => checkpoint.ok().flatten().ok_or_else(|| io::Error::other("The running turn has no checkpoint yet. Try again in a moment."))?,
                }),
                None => None,
            };
            let mut prepared = None;
            let env = self.side_env(entry, chat, &mut prepared).await?;
            let sessions = self.sessions.get().and_then(std::sync::Weak::upgrade);
            let guard = match &sessions { Some(sessions) => Some(sessions.side_fork().await), None => None };
            if !matches!(cancel.try_recv(), Err(oneshot::error::TryRecvError::Empty)) { return Ok(SideOutcome::Cancelled); }
            let source = chat.agent_session.as_deref().ok_or_else(|| io::Error::other("The Chat has no conversation to fork yet."))?;
            let id = match chat.agent {
                Agent::Copilot => copilot::fork(&chat.cwd, env, source, before.as_deref()).await?,
                Agent::Opencode => opencode::fork(&self.data_dir, env, source, before.as_deref()).await?,
                _ => unreachable!(),
            };
            if id == source { return Err(io::Error::other("The Agent did not create a separate Session.")); }
            let recorded = {
                let mut record = entry.chat.lock().unwrap();
                let _writing = entry.writing.lock().unwrap();
                record.side_runs.push(id.clone());
                if entry.forgotten.load(Ordering::Relaxed) { record.closing = true; }
                write_record(&self.data_dir, &record)
            };
            let excluded = match &sessions { Some(sessions) => sessions.exclude_side_run(chat, &id).await, None => Ok(()) };
            drop(guard);
            let outcome = async {
                recorded?;
                excluded?;
                if !matches!(cancel.try_recv(), Err(oneshot::error::TryRecvError::Empty)) { return Ok(SideOutcome::Cancelled); }
                let fork = Chat { agent_session: Some(id.clone()), ..chat.clone() };
                match chat.agent {
                    Agent::Copilot => copilot::side_question(&self.data_dir, &fork, env, prompt, cancel).await,
                    Agent::Opencode => opencode::side_question(&self.data_dir, &fork, env, prompt, cancel).await,
                    _ => unreachable!(),
                }
            }.await;
            match self.delete_side_run(chat, env, &id).await {
                Ok(()) => {
                    if let Some(sessions) = &sessions { sessions.side_run_deleted(chat, &id).await; }
                    let mut record = entry.chat.lock().unwrap();
                    let _writing = entry.writing.lock().unwrap();
                    record.side_runs.retain(|run| run != &id);
                    if record.closing && record.side_runs.is_empty() && entry.forgotten.load(Ordering::Relaxed) {
                        let _ = fs::remove_file(record_path(&self.data_dir, &record.id));
                    } else { write_record(&self.data_dir, &record)?; }
                },
                Err(error) => eprintln!("cannot delete Side question Session {id}: {error}"),
            }
            outcome
        }.await;
        result.unwrap_or_else(|error: io::Error| SideOutcome::Failed(error.to_string()))
    }

    async fn delete_side_run(&self, chat: &Chat, env: &BTreeMap<String, String>, id: &str) -> io::Result<()> {
        if chat.agent_session.as_deref() == Some(id) { return Err(io::Error::other("Cannot delete the source Session.")); }
        match chat.agent {
            Agent::Copilot => copilot::delete(if chat.cwd.is_dir() { &chat.cwd } else { &self.data_dir }, env, id).await,
            Agent::Opencode => opencode::delete(&self.data_dir, env, id).await,
            _ => Err(io::Error::other("This Agent has no disposable Side question Sessions")),
        }
    }

    async fn codex_side_question(&self, entry: &Entry, chat: &Chat, prompt: &str, cancel: &mut oneshot::Receiver<()>) -> SideOutcome {
        let mut prepared = None;
        match self.side_env(entry, chat, &mut prepared).await {
            Ok(env) => codex::side_question(&self.data_dir, chat, env, prompt, cancel).await,
            Err(error) => SideOutcome::Failed(error.to_string()),
        }
    }

    /// The environment a side run uses: the live Agent's, or for a Dormant Chat one prepared as resuming it would.
    async fn side_env<'a>(&self, entry: &'a Entry, chat: &Chat, prepared: &'a mut Option<crate::storage::Session>) -> io::Result<&'a BTreeMap<String, String>> {
        if let Some(storage) = entry.storage.get() { return Ok(&storage.env); }
        let mut env = self.config.borrow().rigs.iter().find(|rig| rig.name == chat.rig).map(|rig| rig.env.clone()).unwrap_or_default();
        sessions::apply_store(chat.agent, &chat.session_store, &mut env);
        let storage = crate::storage::Storage::new(&self.data_dir).prepare(&chat.id, &chat.cwd, &env).await?;
        Ok(&prepared.insert(storage).env)
    }

    fn side_context(&self, chat: &Chat, transcript: &Transcript) -> String {
        side_run::context(chat, transcript, &self.data_dir)
    }

    async fn snapshot_side_question(&self, entry: &Entry, chat: &Chat, history: &[SideQuestion], question: &str, conversation: &str) -> SideOutcome {
        let prompt = side_run::prompt(&self.data_dir, conversation, history, question);
        let mut prepared = None;
        let env = match self.side_env(entry, chat, &mut prepared).await {
            Ok(env) => env,
            Err(error) => return SideOutcome::Failed(error.to_string()),
        };
        match crate::rigs::ask_agent(&self.data_dir, &chat.cwd, chat.agent, env, &chat.settings.chosen, &prompt).await {
            Ok(text) => side_run::answered(text),
            Err(error) => SideOutcome::Failed(error.to_string()),
        }
    }

    pub fn cancel_side_question(&self, id: &str) {
        let Some(entry) = self.get(id) else { return };
        let mut chat = entry.chat.lock().unwrap();
        let Some(asking) = chat.side_questions.iter_mut().find(|side| side.state == SideState::Asking) else { return };
        asking.state = SideState::Cancelled;
        entry.side.lock().unwrap().retire();
        self.side_questions_changed(&entry, chat);
    }

    /// Discards the Chat's Side questions, cancelling any still pending.
    pub fn dismiss_side_questions(&self, id: &str) {
        let Some(entry) = self.get(id) else { return };
        let mut chat = entry.chat.lock().unwrap();
        entry.side.lock().unwrap().retire();
        if chat.side_questions.is_empty() { return; }
        chat.side_questions.clear();
        self.side_questions_changed(&entry, chat);
    }

    pub fn side_questions(&self, id: &str) -> Option<(Vec<SideQuestion>, Option<SideProgress>)> {
        let entry = self.get(id)?;
        let chat = entry.chat.lock().unwrap();
        let progress = entry.side.lock().unwrap().progress;
        Some((chat.side_questions.clone(), progress))
    }

    fn side_progress(&self, entry: &Entry, run: u64, progress: SideProgress) {
        let chat = entry.chat.lock().unwrap();
        {
            let mut side = entry.side.lock().unwrap();
            if side.run != run || side.progress == Some(progress) { return; }
            side.progress = Some(progress);
        }
        let _ = self.changed.send(Change::SideQuestions { chat_id: chat.id.clone(), thread: chat.side_questions.clone(), progress: Some(progress) });
    }

    fn side_settled(&self, entry: &Arc<Entry>, run: u64, outcome: SideOutcome) {
        if !self.chats.lock().unwrap().iter().any(|other| Arc::ptr_eq(other, entry)) { return; }
        let mut chat = entry.chat.lock().unwrap();
        {
            let mut side = entry.side.lock().unwrap();
            if side.run != run { return; }
            side.retire();
        }
        let Some(asking) = chat.side_questions.iter_mut().rfind(|side| side.state == SideState::Asking) else { return };
        match outcome {
            SideOutcome::Answered { text, synthetic: false } => (asking.state, asking.answer) = (SideState::Answered, Some(text)),
            SideOutcome::Answered { text, synthetic: true } => (asking.state, asking.notice) = (SideState::Answered, Some(text)),
            SideOutcome::ToolStopped(text) => {
                asking.state = SideState::Answered;
                asking.answer = (!text.is_empty()).then_some(text);
                asking.notice = Some(side_run::NO_TOOLS.to_owned());
            }
            SideOutcome::Failed(error) => (asking.state, asking.error) = (SideState::Failed, Some(error)),
            SideOutcome::Cancelled => asking.state = SideState::Cancelled,
            SideOutcome::Unsupported => (asking.state, asking.error) = (SideState::Failed, Some("This Agent can't answer Side questions yet.".to_owned())),
        }
        self.side_questions_changed(entry, chat);
    }

    fn side_questions_changed(&self, entry: &Entry, chat: MutexGuard<'_, Chat>) {
        let progress = entry.side.lock().unwrap().progress;
        let change = Change::SideQuestions { chat_id: chat.id.clone(), thread: chat.side_questions.clone(), progress };
        self.save(entry, chat);
        let _ = self.changed.send(change);
    }

    pub fn answer(&self, id: &str, request_id: &str, answer: Answer) {
        if !matches!(answer, Answer::Deny { .. }) && self.get(id).is_some_and(|entry| self.adrift(&entry.chat.lock().unwrap())) { return; }
        if let Some((child, request)) = request_id.split_once('/')
            && self.get(child).is_some_and(|entry| entry.chat.lock().unwrap().parent.as_deref() == Some(id))
        {
            self.answer(child, request, answer);
            return;
        }
        let Some(entry) = self.get(id) else { return };
        let mut transcript = entry.transcript.lock().unwrap();
        let Some(request) = transcript.requests.iter().find(|request| request.id() == request_id) else { return };
        match (&answer, &request.kind) {
            (Answer::Rules(_), RequestKind::Command { allow_rules: Some(false), .. }) => return,
            (Answer::Rules(rules), RequestKind::Command { words, session_prefixes, .. }) => {
                if rules.len() != words.len() || rules.iter().any(|rule| rule.scope != rules[0].scope) || rules.iter().zip(words).any(|(rule, words)| {
                    rule.prefix.is_empty() || !words.starts_with(&rule.prefix)
                        || (!session_prefixes && rule.scope == Scope::Chat && rule.prefix != *words)
                }) { return; }
            }
            (Answer::Rules(_), _) => return,
            (Answer::Responses { responses, images }, RequestKind::Question { questions, .. })
                if transcript.questions.contains_key(request_id) && Image::all_valid(images) && questions::valid_responses(questions, responses) => {},
            (Answer::Responses { .. }, _) => return,
            (Answer::Redirect { responses, images, .. }, RequestKind::Question { questions, .. })
                if transcript.questions.contains_key(request_id) && Image::all_valid(images) && questions::valid_partial(questions, responses) => {},
            (Answer::Redirect { .. }, _) => return,
            (_, RequestKind::Question { .. }) if transcript.questions.contains_key(request_id)
                && !matches!(answer, Answer::Deny { .. }) => return,
            (Answer::Answers(answers), RequestKind::Question { questions, .. }) if answers.len() == questions.len() => {},
            (Answer::Answers(_), _) => return,
            (Answer::Grant(level), RequestKind::Website { level: needed, .. }) if level >= needed => {},
            (Answer::Grant(_), _) => return,
            _ => {},
        }
        let granted = match (&answer, &request.kind) {
            (Answer::Grant(level), _) | (Answer::Allow, RequestKind::Website { level, .. }) => Ok(*level),
            (Answer::Deny { instead }, _) => Err(instead.clone()),
            _ => Err(None),
        };
        let answered = if let RequestKind::Question { questions, .. } = &request.kind {
            let answers = match &answer {
                Answer::Answers(answers) => answers.clone(),
                Answer::Deny { instead: Some(text) } if !transcript.questions.contains_key(request_id) => vec![vec![text.clone()]; questions.len()],
                _ => vec![Vec::new(); questions.len()],
            };
            let responses = match &answer {
                Answer::Responses { responses, .. } | Answer::Redirect { responses, .. } => responses.clone(),
                _ => HashMap::new(),
            };
            let (cancelled, instruction) = match &answer {
                Answer::Redirect { instead, .. } => (true, Some(instead.clone())),
                Answer::Deny { instead } => (true, instead.clone()),
                _ => (false, None),
            };
            let images = match &answer {
                Answer::Responses { images, .. } | Answer::Redirect { images, .. } => questions::saved(&self.data_dir, images),
                _ => Vec::new(),
            };
            Some(AnsweredQuestions { source: None, after: transcript.items.len(), questions: questions.clone(), answers, responses, cancelled, instruction, images })
        } else { None };
        let pending = transcript.questions.remove(request_id);
        let website = transcript.websites.remove(request_id);
        if self.resolve(&mut transcript, id, request_id) {
            if let Some(answered) = answered {
                let mut chat = entry.chat.lock().unwrap();
                chat.answered_questions.push(answered);
                let owner = chat.owner.clone();
                self.save(&entry, chat);
                let _ = self.changed.send(Change::Chats(owner));
            }
            if let Some(pending) = pending {
                let reply = match answer {
                    Answer::Responses { responses, images } => questions::Reply { answers: responses, cancelled: false, instruction: None, images },
                    Answer::Redirect { responses, instead, images } => questions::Reply { answers: responses, cancelled: true, instruction: Some(instead), images },
                    Answer::Deny { instead } => questions::Reply { answers: HashMap::new(), cancelled: true, instruction: instead, images: Vec::new() },
                    _ => unreachable!(),
                };
                let _ = pending.send(reply);
            } else if let Some(website) = website {
                let _ = website.send(granted);
            } else { entry.driver().answer(request_id, answer); }
            self.settle(&entry, &transcript);
        }
    }

    pub fn run(&self, id: &str, builtin: Builtin) {
        if let Some(entry) = self.get(id) {
            if let Some((key, value)) = builtin.selection() {
                let mut transcript = entry.transcript.lock().unwrap();
                let chat = entry.chat.lock().unwrap();
                if entry.driver.get().is_none() {
                    if !chat.dormant || chat.ended.is_some() || chat.gone || transcript.starting { return; }
                    let mut settings = chat.settings.clone();
                    *settings.get_mut(key) = Some(value.to_owned());
                    settings.mark_pending(key);
                    self.update_settings(&entry, chat, settings, transcript.items.len(), true);
                    return;
                }
                transcript.selections.retain(|(other, _)| *other != key);
                transcript.selections.push((key, value.to_owned()));
            } else if entry.driver.get().is_none() { return; }
            if matches!(builtin, Builtin::Rewind(_) | Builtin::Compact) {
                let chat = entry.chat.lock().unwrap();
                if chat.location_error.is_some() || chat.status != Status::Done { return; }
            }
            if let Builtin::Rewind(rewind) = &builtin {
                let transcript = entry.transcript.lock().unwrap();
                let chat = entry.chat.lock().unwrap();
                if !chat.queued.is_empty() || !entry.capabilities.lock().unwrap().rewinds { return; }
                let Some(Item::User { rewind_from, .. }) = transcript.items.get(rewind.index) else { return };
                if let Some(files) = &rewind.files
                    && (chat.location_error.is_some() || chat.owner != Owner::Project(files.project.clone()) || rewind_from.is_some()) { return; }
                if transcript.reported != Status::Done || transcript.items.iter().any(|item| matches!(item, Item::Shell { status: CommandStatus::Running, .. })) { return; }
                if transcript.items.iter().any(|item| matches!(item, Item::Subagent { status, .. } if *status != Status::Done)) { return; }
            }
            entry.driver().run(builtin);
        }
    }

    fn update_settings(&self, entry: &Entry, mut chat: MutexGuard<'_, Chat>, settings: Settings, after: usize, requested: bool) {
        chat.record_settings(settings, after, requested);
        let change = Change::Settings(chat.id.clone(), chat.settings.clone(), chat.setting_changes.clone());
        self.save(entry, chat);
        let _ = self.changed.send(change);
    }

    pub fn close(&self, id: &str) {
        for child in self.children(id) {
            self.close(&child);
        }
        let Some(entry) = self.get(id) else { return };
        let mut chat = entry.chat.lock().unwrap();
        entry.side.lock().unwrap().retire();
        entry.handoff.lock().unwrap().retire();
        if entry.driver.get().is_none() {
            chat.closing = true;
            drop(chat);
            self.forget(&entry);
            return;
        }
        if !chat.closing {
            chat.closing = true;
            let owner = chat.owner.clone();
            self.save(&entry, chat);
            let _ = self.changed.send(Change::Chats(owner));
            self.refresh();
        }
        entry.driver().close();
    }

    /// Closes a Chat, or forgets the record of one that did not come back when the server restarted.
    /// Either way `Lifecycle::Ended` follows with its last state; false when there is no such Chat.
    pub fn end(&self, id: &str) -> bool {
        if self.get(id).is_some() {
            self.close(id);
            return true;
        }
        let path = record_path(&self.data_dir, id);
        let Ok(mut chat) = read_record(&path) else { return false };
        if chat.side_runs.is_empty() { let _ = fs::remove_file(path); }
        else {
            chat.closing = true;
            if let Err(error) = write_record(&self.data_dir, &chat) { eprintln!("cannot save chat {}: {error}", chat.id); }
        }
        let _ = self.lifecycle.send(Lifecycle::Ended(Box::new(chat)));
        true
    }

    pub fn view(&self, connection: Uuid, browser: Option<String>, chat_ids: Vec<String>) {
        let entries: Vec<_> = chat_ids.iter().filter_map(|id| self.get(id)).collect();
        if chat_ids.is_empty() {
            self.views.lock().unwrap().remove(&connection);
        } else {
            self.views.lock().unwrap().insert(connection, (browser, chat_ids));
        }
        let mut viewed = false;
        for entry in entries {
            let mut chat = entry.chat.lock().unwrap();
            if chat.status == Status::Done && !chat.viewed_since_done {
                chat.viewed_since_done = true;
                self.save(&entry, chat);
                viewed = true;
            }
        }
        if viewed {
            self.refresh();
        }
    }

    fn shown(&self, id: &str) -> bool {
        self.views.lock().unwrap().values().any(|(_, shown)| shown.iter().any(|shown| shown == id))
    }

    fn showing(&self, id: &str) -> HashSet<String> {
        let views = self.views.lock().unwrap();
        let showing = views.values().filter(|(_, shown)| shown.iter().any(|shown| shown == id));
        showing.filter_map(|(browser, _)| browser.clone()).collect()
    }

    /// Changes the Compute jobs a Chat shows, unless it has closed.
    pub(crate) fn compute(&self, id: &str, change: impl FnOnce(&mut Vec<crate::compute::Job>)) {
        let Some(entry) = self.get(id) else { return };
        let mut chat = entry.chat.lock().unwrap();
        change(&mut chat.compute);
        let jobs = chat.compute.clone();
        drop(chat);
        let _ = self.changed.send(Change::Compute(id.to_owned(), jobs));
    }

    fn background(self: &Arc<Self>, entry: &Arc<Entry>, transcript: &Transcript) {
        let running = running(&transcript.items);
        let mut chat = entry.chat.lock().unwrap();
        if chat.running == running {
            return;
        }
        let background = !running.is_empty();
        let changed = chat.background != background;
        (chat.background, chat.running) = (background, running.clone());
        let id = chat.id.clone();
        let finished = changed && chat.status == Status::Done && !background;
        if finished { chat.viewed_since_done |= self.shown(&id); }
        drop(chat);
        let _ = self.changed.send(Change::Background(id, running));
        if !changed {
            return;
        }
        if finished { self.settling.fetch_add(1, Ordering::Relaxed); }
        self.refresh();
        if finished {
            let (chats, entry, turns) = (self.clone(), entry.clone(), transcript.turns);
            tokio::spawn(async move {
                tokio::time::sleep(RESUMING).await;
                chats.alert(&entry, turns);
                chats.settling.fetch_sub(1, Ordering::Relaxed);
                chats.refresh();
            });
        }
    }

    fn alert(&self, entry: &Entry, turns: u64) {
        if entry.transcript.lock().unwrap().turns != turns {
            return;
        }
        let mut chat = entry.chat.lock().unwrap();
        if chat.status != Status::Done || chat.background || chat.parent.is_some() || chat.closing || chat.dormant {
            return;
        }
        chat.called = Some((Status::Done, chat.status_since));
        let called = Box::new(chat.clone());
        self.save(entry, chat);
        self.announce(called);
    }

    fn announce(&self, chat: Box<Chat>) {
        self.attention.call(chat.attention(), self.showing(&chat.id), chat.title.clone());
        let _ = self.lifecycle.send(Lifecycle::Called(chat));
    }

    fn refresh(&self) {
        let items = self.list().iter().filter(|chat| chat.needs_attention()).map(Chat::attention).collect();
        self.attention.publish(Source::Chats, items);
        self.busy.send_if_modified(|current| {
            let busy = self.settling.load(Ordering::Relaxed) > 0 || self.chats.lock().unwrap().iter().any(|entry| {
                let chat = entry.chat.lock().unwrap();
                working(chat.status, chat.background)
            });
            std::mem::replace(current, busy) != busy
        });
    }

    fn get(&self, id: &str) -> Option<Arc<Entry>> {
        let chats = self.chats.lock().unwrap();
        chats.iter().find(|entry| entry.chat.lock().unwrap().id == id).cloned()
    }
}

/// The Agent's Usage windows, read without a model call, or none if they can't be read now.
pub async fn usage(rig: &Rig) -> io::Result<Option<Snapshot>> {
    Ok(Some(match rig.agent {
        Agent::ClaudeCode => Snapshot { readings: claude::usage(&rig.env).await?, ..Snapshot::default() },
        Agent::Codex => codex::usage(&rig.env).await?,
        Agent::Copilot => Snapshot { readings: copilot::usage(&rig.env).await?, ..Snapshot::default() },
        Agent::Antigravity => Snapshot { readings: antigravity::usage(&rig.env).await?, ..Snapshot::default() },
        Agent::Opencode => match opencode::usage(&rig.env).await? {
            Some(readings) => Snapshot { readings, ..Snapshot::default() },
            None => return Ok(None),
        },
    }))
}

impl Chat {
    fn record_settings(&mut self, settings: Settings, after: usize, requested: bool) {
        for key in [Setting::Model, Setting::Effort, Setting::Speed, Setting::Ultracode, Setting::Mode] {
            let pending = settings.pending.contains(&key);
            let to = settings.display_value(key);
            if let Some(index) = self.setting_changes.iter().rposition(|change| change.setting == key && change.pending) {
                let change = &mut self.setting_changes[index];
                if change.from.as_deref() == to {
                    self.setting_changes.remove(index);
                } else {
                    if !pending && self.agent == Agent::Codex { change.after = after; }
                    change.pending = pending;
                    change.to = to.map(str::to_owned);
                }
            } else if requested && self.settings.display_value(key) != to {
                let from = self.settings.display_value(key).map(str::to_owned);
                self.setting_changes.push(SettingChange { after, setting: key, from, to: to.map(str::to_owned), pending });
            }
        }
        self.settings = settings;
    }

    pub(crate) fn for_device(mut self) -> Self {
        self.reported_renders.clear();
        self.pending_render_errors.clear();
        self.unteach();
        self
    }

    /// Drops the record of what its Assistant gave its Session, which may no longer hold it. Tells whether there was any.
    fn unteach(&mut self) -> bool {
        self.taught.take().is_some() | !std::mem::take(&mut self.recalled).is_empty()
    }

    fn new(owner: Owner, cwd: &Path, rig: &Rig, session_store: String, session: Option<&str>) -> io::Result<Self> {
        let created = SystemTime::now().duration_since(UNIX_EPOCH).map_err(io::Error::other)?.as_nanos();
        Ok(Self {
            id: format!("{:016x}", Uuid::new_v4().as_u64_pair().1),
            owner,
            rig: rig.name.clone(),
            agent: rig.agent,
            cwd: cwd.to_owned(),
            location_error: None,
            recovery: None,
            moved: false,
            snapshot_gap: None,
            created,
            agent_session: session.map(str::to_owned),
            agent_version: None,
            session_store,
            title: None,
            resume_at: None,
            plan_resolved: None,
            status: Status::Done,
            status_since: (created / 1_000_000) as u64,
            attention_why: None,
            attention_failed: false,
            closing: false,
            activity: None,
            background: false,
            running: Vec::new(),
            compute: Vec::new(),
            viewed_since_done: true,
            called: None,
            context: None,
            tokens: None,
            settings: Settings { chosen: rig.settings(), pending: Vec::new() },
            queued: Vec::new(),
            queue_revision: 0,
            queued_images: Vec::new(),
            unread: Vec::new(),
            reported_renders: HashSet::new(),
            pending_render_errors: Vec::new(),
            create_epic: None,
            todos: Vec::new(),
            setting_changes: Vec::new(),
            answered_questions: Vec::new(),
            handoff_from: None,
            forked_from: None,
            forking: false,
            dormant: false,
            restore_settings: false,
            rigs: Vec::new(),
            ended: None,
            gone: false,
            continued_from: None,
            continuation: None,
            landing: None,
            taught: None,
            recalled: BTreeMap::new(),
            parent: None,
            duty: None,
            errand: None,
            draft: None,
            draft_images: Vec::new(),
            shell_context: Vec::new(),
            disabled_tools: rig.disabled_tools.clone(),
            side_questions: Vec::new(), side_runs: Vec::new(),
        })
    }

    pub fn session_key(&self) -> Option<sessions::SessionKey> {
        if self.forking { return None; }
        Some(sessions::SessionKey { agent: self.agent, store: self.session_store.clone(), session_id: self.agent_session.clone()? })
    }

    /// What it's waiting on, or why its last turn failed.
    pub fn why(&self) -> Option<String> {
        self.attention_why.as_ref().map(|why| why.code.as_ref().map_or_else(|| why.text.clone(), |code| format!("{} {code}", why.text)))
    }

    pub fn failed(&self) -> bool {
        self.attention_failed
    }

    fn needs_attention(&self) -> bool {
        !self.closing && !self.dormant && match self.status {
            Status::Waiting => true,
            Status::Done => !self.viewed_since_done && !self.background,
            Status::Working => false,
        }
    }

    fn attention(&self) -> Attention {
        Attention {
            project_id: match &self.owner { Owner::Project(id) => Some(id.clone()), _ => None },
            assistant_id: match &self.owner { Owner::Assistant(id) => Some(id.clone()), _ => None },
            tab: Tab::Chat { chat_id: self.id.clone() },
            label: self.rig.clone(),
            status: self.status,
            since: Some(self.status_since),
            why: self.attention_why.clone(),
            failed: self.attention_failed,
        }
    }
}

fn running(items: &[Item]) -> Vec<Running> {
    items.iter().flat_map(|item| match item {
        Item::Command { command, status: CommandStatus::Running, .. } => vec![Running::Command(first_line(command))],
        Item::Subagent { task, name, status, items, .. } => {
            let own = (*status != Status::Done).then(|| Running::Subagent(first_line(if task.is_empty() { name.as_deref().unwrap_or("Subagent") } else { task })));
            own.into_iter().chain(running(items)).collect()
        }
        _ => Vec::new(),
    }).collect()
}

pub(crate) fn short_line(text: &str) -> String {
    let line = text.split(['\r', '\n', '\u{2028}', '\u{2029}']).find(|line| !line.trim().is_empty()).unwrap_or_default().trim();
    if line.chars().count() <= 120 { return line.to_owned(); }
    line.chars().take(119).chain(['…']).collect()
}

pub(crate) fn resets_utc(at: u64, since: u64) -> String {
    let mins = at / 60_000;
    let days = (mins / 1440).saturating_sub(since / 86_400_000);
    let day = if days > 0 { format!(" (+{days}d)") } else { String::new() };
    format!("{:02}:{:02} UTC{day}", mins / 60 % 24, mins % 60)
}

fn plain_line(text: &str) -> String {
    for line in text.split(['\r', '\n', '\u{2028}', '\u{2029}']) {
        let mut line = line.trim();
        if line.starts_with("```") || line.starts_with("~~~") { continue; }
        loop {
            let stripped = line.strip_prefix("[ ] ").or_else(|| line.strip_prefix("[x] ")).or_else(|| line.strip_prefix("[X] "));
            let stripped = stripped.or_else(|| {
                let (marker, rest) = line.split_once(char::is_whitespace)?;
                let heading = marker.len() <= 6 && marker.chars().all(|c| c == '#');
                let numbered = marker.strip_suffix(['.', ')']).is_some_and(|number| !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()));
                (heading || numbered || matches!(marker, ">" | "*" | "-" | "+")).then_some(rest)
            });
            let Some(stripped) = stripped else { break };
            line = stripped.trim_start();
        }
        if let Some(cells) = line.strip_prefix('|').and_then(|line| line.strip_suffix('|')) { line = cells.trim(); }
        let line = if let Some(link) = line.strip_prefix("![").or_else(|| line.strip_prefix('['))
            && let Some((label, rest)) = link.split_once("](")
            && let Some((_, after)) = rest.split_once(')')
        {
            format!("{label}{after}")
        } else { line.to_owned() };
        let line = plain_inline(&line);
        let line = line.trim();
        if !line.is_empty() { return short_line(&line); }
    }
    String::new()
}

fn plain_inline(mut line: &str) -> String {
    let mut text = String::new();
    while let Some(c) = line.chars().next() {
        if c == '`' {
            let ticks = line.bytes().take_while(|&byte| byte == b'`').count();
            let delimiter = &line[..ticks];
            if let Some((code, after)) = line[ticks..].split_once(delimiter) {
                text.push_str(code);
                line = after;
                continue;
            }
        }
        if text.chars().next_back().is_none_or(|c| !c.is_alphanumeric() && c != '_')
            && let Some((inner, after)) = ["**", "__", "~~", "*", "_"].into_iter().find_map(|marker| {
                let rest = line.strip_prefix(marker)?;
                let (inner, after) = rest.split_once(marker)?;
                (!inner.is_empty() && !inner.starts_with(char::is_whitespace) && !inner.ends_with(char::is_whitespace)
                    && !after.starts_with(|c: char| c.is_alphanumeric() || c == '_')
                    && !after.strip_prefix('.').is_some_and(|rest| rest.starts_with(char::is_alphanumeric)))
                    .then_some((inner, after))
            })
        {
            text.push_str(&plain_inline(inner));
            line = after;
            continue;
        }
        text.push(c);
        line = &line[c.len_utf8()..];
    }
    text
}

fn first_line(text: &str) -> String {
    let text = text.trim();
    let mut line: String = text.lines().next().unwrap_or_default().chars().take(200).collect();
    if line.len() < text.len() { line.push('…'); }
    line
}

/// A conversation's messages and Activity summaries as Markdown, for the Chat that continues it to read.
fn context(title: &str, agent: Agent, items: &[Item], data_dir: &Path) -> String {
    render_context(title, agent, items, data_dir, None)
}

fn render_context(title: &str, agent: Agent, items: &[Item], data_dir: &Path, budget: Option<usize>) -> String {
    let heading = format!("# {title}\n");
    match budget {
        Some(budget) => { let rest = budget.saturating_sub(heading.chars().count()); heading + &render_newest(agent, items, data_dir, rest).0 }
        None => heading + &render_items(agent, items, data_dir, false),
    }
}

/// `items` rendered with tool output, keeping the newest turns within `budget` characters, and the index of the first kept.
fn render_newest(agent: Agent, items: &[Item], data_dir: &Path, budget: usize) -> (String, usize) {
    let mut remaining = budget;
    let mut turns = Vec::new();
    let mut end = items.len();
    while end > 0 && remaining > 0 {
        let start = items[..end].iter().rposition(|item| matches!(item, Item::User { .. })).unwrap_or(0);
        let turn = render_items(agent, &items[start..end], data_dir, true);
        let size = turn.chars().count();
        if size > remaining {
            if turns.is_empty() {
                turns.push(turn.chars().skip(size - remaining).collect());
                end = start;
            }
            break;
        }
        remaining -= size;
        turns.push(turn);
        end = start;
    }
    turns.reverse();
    (turns.concat(), end)
}

fn render_items(agent: Agent, items: &[Item], data_dir: &Path, tool_output: bool) -> String {
    let (agent, media) = (Rig::starter(agent).name, data_dir.join("media"));
    let located = |url: &str| url.strip_prefix("/api/media/").map_or_else(|| url.to_owned(), |asset| media.join(asset).display().to_string());
    let mut markdown = String::new();
    let (mut speaker, mut listing) = (None, false);
    for item in items {
        let (user, lines) = match item {
            Item::User { text, images, image_urls, .. } => {
                let mut block = text.clone();
                for url in image_urls { block.push_str(&format!("\n\nImage: {}", located(url))); }
                let unavailable = images.saturating_sub(image_urls.len());
                if unavailable > 0 { block.push_str(&format!("\n\n({unavailable} image{} unavailable)", if unavailable == 1 { "" } else { "s" })); }
                (true, vec![block.trim_start().to_owned()])
            }
            Item::Text { text, .. } => (false, vec![text.clone()]),
            Item::Tools { calls } => (false, calls.iter().map(|call| format!("- {} {}", call.name, call.detail).trim_end().to_owned()).collect()),
            Item::Edit { path, added, write: true, .. } => (false, vec![format!("- Wrote {path} (+{added})")]),
            Item::Edit { path, added, removed, .. } => (false, vec![format!("- Edited {path} (+{added} −{removed})")]),
            Item::Canvas { canvas, added, removed, .. } => (false, vec![format!("- Edited canvas {canvas} (+{added} −{removed})")]),
            Item::Command { command, output, .. } | Item::Shell { command, output, .. } => {
                let mut line = format!("- Ran `{}`", command.trim().replace('\n', " "));
                if tool_output && !output.trim().is_empty() {
                    let output = output.trim();
                    let mut chars = output.chars();
                    let trimmed: String = chars.by_ref().take(SIDE_TOOL_OUTPUT_CHARS).collect();
                    line.push_str(&format!("\n  {trimmed}"));
                    if chars.next().is_some() { line.push('…'); }
                }
                (false, vec![line])
            },
            Item::Media { title, asset } => (false, vec![format!("- Showed {title}: {}", media.join(asset).display())]),
            Item::Html { title, .. } => (false, vec![format!("- Rendered {title}")]),
            Item::Automation { message, .. } => (false, vec![format!("- Proposed an Automation: {message}")]),
            Item::Draft { title, .. } => (false, vec![format!("- Drafted a Chat for review: {title}")]),
            Item::Linked { title, .. } => (false, vec![format!("- Started or queued a Linked Chat: {title}")]),
            Item::Copy { .. } => (false, vec!["- Offered a task to keep outside this Temporary Thread".to_owned()]),
            Item::Memory { .. } => (false, vec!["- Showed one of Home's memories".to_owned()]),
            Item::Identity { .. } => (false, vec!["- Proposed a change to Home's identity".to_owned()]),
            Item::Integration { name, .. } => (false, vec![format!("- Showed an integration for Home: {name}")]),
            Item::Subagent { task, name, .. } => (false, vec![format!("- Subagent: {}", if task.is_empty() { name.as_deref().unwrap_or("Subagent") } else { task })]),
            Item::Notice { text, .. } => (false, vec![format!("- {text}")]),
            Item::Thinking { .. } => continue,
        };
        if lines.is_empty() { continue; }
        let list = !matches!(item, Item::User { .. } | Item::Text { .. });
        if speaker != Some(user) {
            markdown.push_str(&format!("\n## {}\n\n", if user { "User" } else { agent.as_str() }));
            speaker = Some(user);
        } else {
            markdown.push_str(if list && listing { "\n" } else { "\n\n" });
        }
        markdown.push_str(&lines.join("\n"));
        listing = list;
    }
    markdown.push('\n');
    markdown
}

/// Directories an Agent reads beyond its working directory without asking: its Chat's scratch and the media store,
/// which hold a messages-as-context Fork's context file and the images it names.
fn readable(data_dir: &Path, env: &BTreeMap<String, String>) -> Vec<PathBuf> {
    let media = data_dir.join("media");
    let _ = fs::create_dir_all(&media);
    env.get("STAMPEDE_SCRATCH").map(PathBuf::from).into_iter().chain([media]).collect()
}

/// Reads a bare Project id, as older records store it, as Project-owned.
pub(crate) fn stored_owner<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Owner, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Stored { Owner(Owner), Project(String) }
    Ok(match Stored::deserialize(deserializer)? {
        Stored::Owner(owner) => owner,
        Stored::Project(id) => Owner::Project(id),
    })
}

/// Where each Chat's own folder lies, outside any Project, for its Agent to write to.
pub(crate) fn folders(data_dir: &Path) -> PathBuf {
    std::path::absolute(data_dir).unwrap_or_else(|_| data_dir.to_owned()).join("canvases")
}

pub(crate) fn folder(data_dir: &Path, id: &str) -> PathBuf {
    folders(data_dir).join(id)
}

/// Skips reports of renders this build doesn't record, such as a Canvas version's, rather than failing to load the Chat.
fn known_renders<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<HashSet<ReportedRender>, D::Error> {
    Ok(Vec::<serde_json::Value>::deserialize(deserializer)?.into_iter().filter_map(|render| serde_json::from_value(render).ok()).collect())
}

/// The scratch folder a Drawer Chat started in.
fn drawer_dir(data_dir: &Path, id: &str) -> PathBuf {
    data_dir.join("drawer").join(id)
}

fn record_path(data_dir: &Path, id: &str) -> PathBuf {
    data_dir.join("chats").join(format!("{id}.json"))
}

fn read_record(path: &Path) -> io::Result<Chat> {
    let mut chat: Chat = serde_json::from_slice(&fs::read(path)?)?;
    if chat.status_since == 0 { chat.status_since = (chat.created / 1_000_000) as u64; }
    Ok(chat)
}

fn write_record(data_dir: &Path, chat: &Chat) -> io::Result<()> {
    let path = record_path(data_dir, &chat.id);
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_vec(chat)?)?;
    fs::rename(tmp, path)
}

fn agent_words(command: &str) -> Vec<Vec<String>> {
    if cfg!(windows) { vec![vec![command.to_owned()]] } else { words(command) }
}

fn words(command: &str) -> Vec<Vec<String>> {
    let mut parts = vec![Vec::new()];
    let mut word: Option<String> = None;
    let mut chars = command.chars().peekable();
    while let Some(char) = chars.next() {
        match char {
            '\'' => {
                let word = word.get_or_insert_default();
                word.extend(chars.by_ref().take_while(|&char| char != '\''));
            }
            '"' => {
                let word = word.get_or_insert_default();
                while let Some(char) = chars.next() {
                    match char {
                        '"' => break,
                        '\\' if matches!(chars.peek(), Some('"' | '\\' | '$' | '`')) => word.extend(chars.next()),
                        char => word.push(char),
                    }
                }
            }
            '\\' => match chars.next() {
                Some('\n') | None => {}
                Some(char) => word.get_or_insert_default().push(char),
            },
            // `2>&1` and `&>` redirect rather than separate.
            '&' if word.as_ref().is_some_and(|word| word.ends_with(['>', '<'])) || chars.peek() == Some(&'>') => {
                word.get_or_insert_default().push(char);
            }
            ';' | '&' | '|' | '\n' => {
                parts.last_mut().unwrap().extend(word.take());
                while chars.next_if(|char| matches!(char, '&' | '|')).is_some() {}
                if !parts.last().unwrap().is_empty() {
                    parts.push(Vec::new());
                }
            }
            char if char.is_whitespace() => parts.last_mut().unwrap().extend(word.take()),
            char => word.get_or_insert_default().push(char),
        }
    }
    parts.last_mut().unwrap().extend(word);
    parts.retain(|part| !part.is_empty());
    parts
}

fn diff(old: &str, new: &str) -> String {
    let removed = old.lines().map(|line| format!("-{line}\n"));
    let added = new.lines().map(|line| format!("+{line}\n"));
    removed.chain(added).collect()
}

fn epoch_ms(time: &str) -> Option<u64> {
    let time: toml::value::Datetime = time.parse().ok()?;
    let (date, clock) = (time.date?, time.time?);
    let offset = match time.offset? {
        toml::value::Offset::Z => 0,
        toml::value::Offset::Custom { minutes } => i64::from(minutes),
    };
    let (month, day) = (i64::from(date.month), i64::from(date.day));
    let year = i64::from(date.year) - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let of_era = year - era * 400;
    let of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let days = era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468;
    let minutes = (days * 24 + i64::from(clock.hour)) * 60 + i64::from(clock.minute) - offset;
    let seconds = minutes * 60 + i64::from(clock.second.unwrap_or(0));
    u64::try_from(seconds * 1000 + i64::from(clock.nanosecond.unwrap_or(0) / 1_000_000)).ok()
}

#[cfg(all(test, unix))]
mod startup_tests {
    use super::*;

    pub(super) fn chat(cwd: &Path, agent: Agent) -> Chat {
        Chat::new(Owner::Project("p".to_owned()), cwd, &Rig::starter(agent), String::new(), None).unwrap()
    }

    pub(super) async fn send_early(driver: &impl Driver, events: &mut UnboundedReceiver<Event>) {
        driver.send("Hi", &[]);
        let (mut user, mut starting) = (false, false);
        while !user || !starting {
            match events.recv().await.expect("Agent stopped before acknowledging the prompt") {
                Event::Item(_, Item::User { text, .. }) if text == "Hi" => user = true,
                Event::Activity(Some(label)) if label == "Starting…" => starting = true,
                _ => {}
            }
        }
    }

    pub(super) async fn interrupt_startup<D: Driver>(opening: impl Future<Output = io::Result<(D, UnboundedReceiver<Event>)>>) {
        tokio::time::timeout(Duration::from_secs(2), async {
            let (driver, mut events) = opening.await.unwrap();
            send_early(&driver, &mut events).await;
            driver.interrupt();
            let mut interrupted = false;
            loop {
                match events.recv().await.expect("Agent stopped before completing the interrupt") {
                    Event::Item(_, Item::Notice { notice: Notice::Interrupted, .. }) => interrupted = true,
                    Event::Status(Status::Done) => break,
                    _ => {}
                }
            }
            assert!(interrupted);
            driver.close();
            while events.recv().await.is_some() {}
        }).await.expect("startup blocked sending, interrupting or closing");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::Window;

    #[test]
    fn attention_summary_strips_markdown_but_preserves_literal_text() {
        for (message, expected) in [
            ("-12% latency change", "-12% latency change"),
            ("+1 for this", "+1 for this"),
            ("~/src is clean", "~/src is clean"),
            ("#include <x>", "#include <x>"),
            ("_id uses __typename", "_id uses __typename"),
            ("__init__.py", "__init__.py"),
            ("Updated `__init__.py`", "Updated __init__.py"),
            ("## **Result**\nMore details", "Result"),
            ("- [x] Finished", "Finished"),
        ] {
            assert_eq!(plain_line(message), expected);
        }
    }

    #[test]
    fn limit_summary_uses_the_exhausted_window_and_transition_day() {
        let mut chat = Chat::new(Owner::Project("project".to_owned()), Path::new("."), &Rig::starter(Agent::ClaudeCode), String::new(), None).unwrap();
        chat.status_since = 86_100_000;
        let since = 86_700_000;
        let usage = Usage::default();
        usage.record(vec![
            Reading::new(chat.agent, Window::FiveHour, 1.0, Some(97_200_000)),
            Reading::new(chat.agent, Window::Weekly, 0.91, Some(345_600_000)),
        ]);
        let mut transcript = Transcript { delegations: HashMap::new(), recoverable: false, seq: 0, items: vec![Item::Notice { notice: Notice::Limit, text: "Usage limit".to_owned() }], spill: spill::Spill::default(), requests: Vec::new(), reported: Status::Done, turns: 1, questions: HashMap::new(), websites: HashMap::new(), starting: false, selections: Vec::new(), settled: None };
        let summary = |transcript: &Transcript| transcript.attention_reason(Status::Done, &chat, &usage, since).0.unwrap().text;
        assert_eq!(summary(&transcript), "Usage limit reached · resets 03:00 UTC");
        transcript.items[0] = Item::Notice { notice: Notice::Limit, text: "Usage limit · resets 04:00 UTC".to_owned() };
        assert_eq!(summary(&transcript), "Usage limit reached · resets 04:00 UTC");
    }

    #[test]
    fn a_chat_that_reported_a_canvas_version_still_loads() {
        let mut record = serde_json::to_value(Chat::new(Owner::Project("project".to_owned()), Path::new("."), &Rig::starter(Agent::ClaudeCode), String::new(), None).unwrap()).unwrap();
        record["reportedRenders"] = serde_json::json!([{ "canvas": "chat/page.html", "version": 2 }, { "index": 3, "digest": "card" }]);
        let chat: Chat = serde_json::from_value(record).unwrap();
        assert_eq!(chat.reported_renders, HashSet::from([ReportedRender::Card { index: 3, digest: Some("card".to_owned()) }]));
    }

    #[test]
    fn prompt_reuse_removes_report_and_continuation_wrappers() {
        for (text, template, typed) in [
            ("/render-errors /grill Fix this.", "render-errors", "/grill Fix this."),
            ("/render-errors /continued Fix this.", "render-errors", "Fix this."),
            ("/continued", "continued", ""),
            ("/grill Fix this.", "grill", "/grill Fix this."),
        ] {
            assert_eq!(templates::typed(text, Some(template)), typed);
        }
    }
}
