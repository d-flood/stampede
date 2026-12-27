use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use axum::{
    body::Bytes,
    extract::{
        State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::HeaderMap,
    response::Response,
};
use futures_util::{FutureExt, SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    sync::{Notify, OwnedSemaphorePermit, Semaphore, broadcast::error::RecvError, mpsc, watch},
    task::{AbortHandle, JoinSet},
    time::{Instant, interval_at, timeout},
};
use uuid::Uuid;

use crate::{
    AppState,
    artifacts::serve::ArtifactServer,
    attention::{Attention, Feed},
    chats::{self, Builtin, Chats, sessions::{SessionKey, Sessions}},
    cloud_records::Recovery,
    config::{Agent, Config, Edition, Tool},
    epics::Epics,
    git,
    holder::Owner,
    language_servers::{self, Input, LanguageServers, Server, Switch},
    origin::Origin,
    pr_reviews::PrReviews,
    projects::{self, Projects},
    protocol::Size,
    runs::Runs,
    search,
    terminals::{Attachment, Terminals},
    toolkit,
    usage::{Snapshot, Usage},
};

const OUTPUT: u8 = 1;
const INPUT: u8 = 2;
const QUEUED_BYTES: u32 = 64 << 20;
const QUEUED_OUTPUT: u32 = 1 << 20;
const BATCHED_OUTPUT: usize = 64 << 10;
pub(crate) const PING_EVERY: Duration = Duration::from_secs(20);
pub(crate) const SILENT_FOR: Duration = Duration::from_secs(60);

#[derive(Deserialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
enum Control {
    #[serde(rename = "hello")]
    Hello { device_id: String, browser_id: Option<String> },
    #[serde(rename = "terminal.create")]
    Create { project_id: Option<String>, owner: Option<Owner> },
    #[serde(rename = "terminal.close")]
    Close { terminal_id: String },
    #[serde(rename = "terminal.submit")]
    Submit { terminal_id: String, text: String },
    #[serde(rename = "terminal.attach")]
    Attach { terminal_id: String },
    #[serde(rename = "terminal.resize")]
    Resize { terminal_id: String, cols: u16, rows: u16 },
    #[serde(rename = "terminal.focus")]
    Focus { terminal_id: String },
    #[serde(rename = "terminal.detach")]
    Detach { channel: u32 },
    #[serde(rename = "setup.install")]
    SetupInstall { agent: Agent, #[serde(default)] project_id: Option<String> },
    #[serde(rename = "setup.signin")]
    SetupSignIn { agent: Agent, #[serde(default)] project_id: Option<String> },
    #[serde(rename = "setup.terminal")]
    SetupTerminal { agent: Agent, #[serde(default)] project_id: Option<String> },
    #[serde(rename = "cloud.recovery.acknowledge")]
    AcknowledgeRecovery,
    #[serde(rename = "terminal.notice.acknowledge")]
    AcknowledgeTerminalNotice,
    #[serde(rename = "chat.create")]
    CreateChat { project_id: Option<String>, owner: Option<Owner>, rig: String },
    #[serde(rename = "assistant.enable")]
    EnableAssistant { rig: String },
    #[serde(rename = "assistant.rig")]
    RigAssistant { assistant_id: String, rig: String, revision: i64 },
    #[serde(rename = "thread.create")]
    CreateThread { assistant_id: String, title: String, rig: Option<String>, #[serde(default)] temporary: bool },
    #[serde(rename = "thread.open")]
    OpenThread { thread_id: String },
    #[serde(rename = "thread.renew")]
    RenewThread { thread_id: String, chat_id: Option<String>, rig: String, handoff: Option<String>, revision: Option<i64> },
    #[serde(rename = "thread.earlier")]
    EarlierThread { thread_id: String, key: SessionKey, before: Option<usize> },
    #[serde(rename = "chat.handoff")]
    HandoffChat { chat_id: String, rig: String, #[serde(default)] focus: String },
    #[serde(rename = "chat.handoff.cancel")]
    CancelHandoff { chat_id: String },
    #[serde(rename = "chat.move")]
    MoveChat { chat_id: String, branch: String, move_changes: Option<bool> },
    #[serde(rename = "chat.move.project")]
    MoveChatToProject { chat_id: String, project_id: String },
    #[serde(rename = "chat.restart")]
    RestartChat { chat_id: String },
    #[serde(rename = "chat.fork")]
    ForkChat { chat_id: String, index: Option<usize>, rig: Option<String>, draft: Option<String> },
    #[serde(rename = "chat.rig")]
    RigChat { chat_id: String, rig: String },
    #[serde(rename = "chat.continue")]
    ContinueChat { chat_id: String, rig: String, index: Option<usize>, #[serde(default)] text: String, #[serde(default)] images: Vec<chats::Image> },
    #[serde(rename = "chat.recover")]
    RecoverChat { chat_id: String, token: String, fork: bool },
    #[serde(rename = "chat.open")]
    OpenChat { project_id: Option<String>, owner: Option<Owner>, key: SessionKey, item: Option<usize>, query: Option<String> },
    #[serde(rename = "sessions.list")]
    ListSessions { project_id: String, request_id: Option<String>, limit: Option<usize>, cursor: Option<String> },
    #[serde(rename = "sessions.search")]
    SearchSessions { search_id: String, project_id: String, query: String },
    #[serde(rename = "sessions.dismiss")]
    DismissSession { key: SessionKey },
    #[serde(rename = "sessions.preview")]
    PreviewSession { preview_id: String, key: SessionKey, item: Option<usize> },
    #[serde(rename = "chat.send")]
    SendChat {
        chat_id: String,
        text: String,
        #[serde(default)]
        queue: bool,
        #[serde(default)]
        images: Vec<chats::Image>,
    },
    #[serde(rename = "chat.render.error")]
    RenderError { chat_id: String, message: String, #[serde(flatten)] render: chats::Render },
    #[serde(rename = "chat.interrupt")]
    InterruptChat { chat_id: String },
    #[serde(rename = "chat.sideQuestion")]
    AskSideQuestion { chat_id: String, question: String },
    #[serde(rename = "chat.sideQuestion.cancel")]
    CancelSideQuestion { chat_id: String },
    #[serde(rename = "chat.sideQuestion.dismiss")]
    DismissSideQuestions { chat_id: String },
    #[serde(rename = "chat.unqueue")]
    UnqueueChat { chat_id: String, index: usize, revision: u64 },
    #[serde(rename = "chat.shell")]
    ShellChat { chat_id: String, command: String },
    #[serde(rename = "chat.answer")]
    AnswerChat { chat_id: String, request_id: String, answer: chats::Answer },
    #[serde(rename = "chat.run")]
    RunChat {
        chat_id: String,
        #[serde(flatten)]
        builtin: Builtin,
    },
    #[serde(rename = "chat.close")]
    CloseChat { chat_id: String },
    #[serde(rename = "compute.cancel")]
    CancelCompute { chat_id: String, job_id: String },
    #[serde(rename = "compute.resolve")]
    ResolveCompute { chat_id: String, job_id: String },
    #[serde(rename = "chat.attach")]
    AttachChat { chat_id: String, #[serde(default)] from: usize },
    #[serde(rename = "chat.earlier")]
    EarlierChat { chat_id: String, before: usize },
    #[serde(rename = "chat.detach")]
    DetachChat { chat_id: String },
    #[serde(rename = "chat.expand")]
    ExpandChat { chat_id: String, index: usize },
    #[serde(rename = "ping")]
    Ping {},
    #[serde(rename = "projects.list")]
    ListProjects {},
    #[serde(rename = "project.open")]
    OpenProject { path: String, create: Option<String> },
    #[serde(rename = "project.close")]
    CloseProject { project_id: String },
    #[serde(rename = "project.reorder")]
    ReorderProjects { order: Vec<String> },
    #[serde(rename = "picker.list")]
    ListPicker { request_id: Option<String>, path: Option<String> },
    #[serde(rename = "device.view")]
    View {
        #[serde(default)]
        chat_ids: Vec<String>,
        #[serde(default)]
        epics: Vec<String>,
    },
    #[serde(rename = "search.start")]
    Search(search::Query),
    #[serde(rename = "epics.subscribe")]
    SubscribeEpics { project_id: String },
    #[serde(rename = "pr-reviews.subscribe")]
    SubscribePrReviews { project_id: String },
    #[serde(rename = "ticket.start")]
    StartTicket { project_id: String, epic: String, ticket: u32, rig: String },
    #[serde(rename = "lsp.switch")]
    Switch { project_id: String, on: bool },
    #[serde(rename = "lsp.open")]
    OpenServer { channel: String },
    #[serde(rename = "lsp.close")]
    CloseServer { channel: String },
    #[serde(rename = "lsp")]
    Lsp { channel: String, message: String },
    #[serde(rename = "update.apply")]
    ApplyUpdate {
        version: String,
        ends_terminals: bool,
        #[serde(default)]
        interrupts: Vec<String>,
    },
}

/// Runs `stampede update`, which detaches into a session of its own, so the restart it makes does not end it.
pub(crate) async fn apply_update(version: &str, ends_terminals: bool) {
    let mut update = tokio::process::Command::new(crate::program_path());
    update.args(["update", "--to", version]).stdin(Stdio::null()).stdout(Stdio::null());
    if ends_terminals {
        update.arg("--yes");
    }
    match update.spawn() {
        Ok(mut update) => {
            let _ = update.wait().await;
        }
        Err(error) => eprintln!("cannot start stampede update: {error}"),
    }
}

pub async fn upgrade(State(state): State<AppState>, headers: HeaderMap, upgrade: WebSocketUpgrade) -> Response {
    let local = crate::addresses::loopback(&headers);
    upgrade.on_upgrade(move |socket| connect(socket, state, local))
}

/// How many Device WebSockets are open, for background work that only matters while someone is looking.
#[derive(Clone, Default)]
pub struct Devices(Arc<watch::Sender<usize>>);

impl Devices {
    pub fn subscribe(&self) -> watch::Receiver<usize> {
        self.0.subscribe()
    }

    pub fn connect(&self) -> Connected {
        self.0.send_modify(|count| *count += 1);
        Connected(self.clone())
    }
}

/// Counts one Device as connected until it drops, however its connection ends.
pub struct Connected(Devices);

impl Drop for Connected {
    fn drop(&mut self) {
        self.0.0.send_modify(|count| *count -= 1);
    }
}

/// What a Device has been sent of a Chat's transcript.
struct Attached {
    from: usize,
    /// Where each page starts and the transcript's `seq` when it was read, latest page first.
    pages: Vec<(usize, u64)>,
}

impl Attached {
    /// Whether a change at `seq` is news to the Device. An item before every page isn't: its page will have the change.
    fn lacks(&self, index: usize, seq: u64) -> bool {
        self.pages.iter().find(|(start, _)| *start <= index).is_some_and(|&(_, read)| seq > read)
    }

    fn since(&self, seq: u64) -> bool {
        seq > self.pages[0].1
    }
}

struct Device {
    local: bool,
    id: String,
    browser: Option<String>,
    connection: Uuid,
    terminals: Arc<Terminals>,
    chats: Arc<Chats>,
    sessions: Arc<Sessions>,
    session_requests: HashMap<Option<String>, AbortHandle>,
    session_search: Option<tokio::task::AbortHandle>,
    attached: HashMap<String, Attached>,
    expanded: HashMap<(String, usize), u64>,
    attention: Arc<Feed>,
    usage: Arc<Usage>,
    projects: Arc<Projects>,
    artifact_server: Arc<ArtifactServer>,
    recovery: watch::Receiver<Option<Recovery>>,
    terminal_notice: watch::Receiver<bool>,
    config: watch::Receiver<Arc<Config>>,
    outgoing: Outgoing,
    resyncs: mpsc::UnboundedSender<u32>,
    channels: HashMap<u32, (String, AbortHandle)>,
    next_channel: u32,
    attachments: JoinSet<()>,
    search: Option<(Arc<AtomicBool>, Arc<Notify>)>,
    search_index: Arc<search::Index>,
    languages: Arc<LanguageServers>,
    servers: HashMap<String, Server>,
    epics: Arc<Epics>,
    epic_projects: HashMap<String, PathBuf>,
    pr_reviews: Arc<PrReviews>,
    review_projects: HashMap<String, PathBuf>,
    runs: Arc<Runs>,
    origin: watch::Receiver<Origin>,
    app: AppState,
}

async fn connect(socket: WebSocket, app: AppState, local: bool) {
    let AppState { terminals, chats, sessions, attention, usage, projects, artifact_server, recovery, terminal_notice, mut config, disk, snapshots, search_index, git, languages, epics, pr_reviews, runs, devices, mut origin, toolkit, .. } = app.clone();
    let _connected = devices.connect();
    let (mut sink, mut stream) = socket.split();
    let (outgoing, mut pending) = Outgoing::new();
    let overflowed = Arc::clone(&outgoing.overflowed);
    let mut writer = tokio::spawn(async move {
        while let Some((message, _queued)) = pending.recv().await {
            if !matches!(timeout(SILENT_FOR, sink.send(message)).await, Ok(Ok(()))) {
                break;
            }
        }
    });
    let (resyncs, mut behind) = mpsc::unbounded_channel();
    let mut heartbeat = interval_at(Instant::now() + PING_EVERY, PING_EVERY);
    let mut heard = Instant::now();
    let mut list = projects.subscribe();
    let mut recovered = recovery.subscribe();
    let mut noticed = terminal_notice.subscribe();
    let mut changes = terminals.subscribe();
    let mut titles = terminals.subscribe_titles();
    let mut chat_changes = chats.subscribe();
    let mut assistant_changes = app.assistants.subscribe();
    let mut meaning_changes = app.assistants.subscribe_meaning();
    let mut automation_changes = app.automations.subscribe();
    let mut attention_changes = attention.subscribe();
    let mut usage_changes = usage.subscribe();
    let mut disk = disk.subscribe();
    let mut recorded = snapshots.subscribe();
    let mut git = git.subscribe();
    let mut switches = languages.subscribe();
    let mut epic_changes = epics.subscribe();
    let mut review_changes = pr_reviews.subscribe();
    let mut toolkit_changes = toolkit.subscribe();
    let mut device = Device {
        local,
        id: Uuid::new_v4().to_string(),
        browser: None,
        connection: Uuid::new_v4(),
        terminals,
        chats,
        sessions,
        session_requests: HashMap::new(),
        session_search: None,
        attached: HashMap::new(),
        expanded: HashMap::new(),
        attention,
        usage,
        projects,
        artifact_server,
        recovery: recovered.clone(),
        terminal_notice: noticed.clone(),
        config: config.clone(),
        outgoing,
        resyncs,
        channels: HashMap::new(),
        next_channel: 1,
        attachments: JoinSet::new(),
        search: None,
        search_index,
        languages,
        servers: HashMap::new(),
        epics,
        epic_projects: HashMap::new(),
        pr_reviews,
        review_projects: HashMap::new(),
        runs,
        origin: origin.clone(),
        app,
    };
    let mut edition = config.borrow_and_update().edition;
    origin.mark_unchanged();
    loop {
        tokio::select! {
            message = stream.next() => {
                heard = Instant::now();
                match message {
                    Some(Ok(Message::Text(text))) => {
                        if let Ok(control) = serde_json::from_str(&text) {
                            device.control(control).await;
                        }
                    }
                    Some(Ok(Message::Binary(bytes))) => device.binary(&bytes),
                    Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                    Some(Ok(_)) => {}
                }
            }
            _ = &mut writer => break,
            () = overflowed.notified() => break,
            Some(channel) = behind.recv() => device.resync(channel).await,
            _ = heartbeat.tick() => {
                if heard.elapsed() > SILENT_FOR && device.outgoing.is_empty() {
                    break;
                }
                device.outgoing.queue(0, Message::Ping(Bytes::new()));
            }
            Ok(()) = config.changed() => {
                let next = config.borrow_and_update().edition;
                if next != edition {
                    edition = next;
                    send(&device.outgoing, json!({ "type": "host.changed", "host": device.host_info(next) }));
                    if next.has(Tool::LanguageServers) {
                        device.send_switches();
                    } else {
                        device.stop_servers(|_| true);
                    }
                }
                send(&device.outgoing, json!({ "type": "config.changed" }));
            }
            Ok(()) = list.changed() => {
                let projects = list.borrow_and_update().clone();
                device.projects_changed();
                device.stop_servers(|project_id| !projects.iter().any(|project| project.id == project_id));
                device.epic_projects.retain(|project_id, _| projects.iter().any(|project| project.id == *project_id));
                device.review_projects.retain(|project_id, _| projects.iter().any(|project| project.id == *project_id));
            }
            Ok(()) = recovered.changed() => {
                send(&device.outgoing, json!({ "type": "cloud.recovery", "recovery": &*recovered.borrow_and_update() }));
            }
            Ok(()) = noticed.changed() => {
                send(&device.outgoing, json!({ "type": "terminal.notice", "due": *noticed.borrow_and_update() }));
            }
            changed = changes.recv() => match changed {
                Ok(owner) => device.terminals_changed(&owner),
                Err(RecvError::Lagged(_)) => {
                    for project in device.projects.list().iter() {
                        device.terminals_changed(&Owner::Project(project.id.clone()));
                    }
                    device.terminals_changed(&Owner::Drawer);
                }
                Err(RecvError::Closed) => break,
            },
            title = titles.recv() => match title {
                Ok((terminal_id, label)) => device.retitle(&terminal_id, &label),
                Err(RecvError::Lagged(_)) => {
                    for terminal in device.terminals.list() {
                        device.retitle(&terminal.id, &terminal.label);
                    }
                }
                Err(RecvError::Closed) => break,
            },
            changed = disk.recv() => match changed {
                Ok(changed) => send(&device.outgoing, json!(changed)),
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => break,
            },
            agents = toolkit_changes.recv() => match agents {
                Ok(agents) => send(&device.outgoing, json!({ "type": "toolkit.changed", "agents": agents })),
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => break,
            },
            project_id = recorded.recv() => match project_id {
                Ok(project_id) => send(&device.outgoing, json!({ "type": "snapshots.changed", "projectId": project_id })),
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => break,
            },
            changed = chat_changes.recv() => match changed {
                Ok(chats::Change::Relocated { from, chat }) => {
                    device.projects_changed();
                    send(&device.outgoing, json!({ "type": "chat.relocated", "from": from, "chat": (*chat).clone().for_device() }));
                }
                Ok(chats::Change::Chats(owner)) => device.chats_changed(&owner),
                Ok(chats::Change::Status(chat_id, status, since)) => {
                    send(&device.outgoing, json!({ "type": "chat.status", "chatId": chat_id, "status": status, "since": since }));
                }
                Ok(chats::Change::Background(chat_id, running)) => {
                    send(&device.outgoing, json!({ "type": "chat.background", "chatId": chat_id, "background": !running.is_empty(), "running": running }));
                }
                Ok(chats::Change::Compute(chat_id, jobs)) => {
                    send(&device.outgoing, json!({ "type": "chat.compute", "chatId": chat_id, "jobs": jobs }));
                }
                Ok(chats::Change::Activity(chat_id, activity)) => {
                    send(&device.outgoing, json!({ "type": "chat.activity", "chatId": chat_id, "activity": activity }));
                }
                Ok(chats::Change::Truncated(chat_id)) => {
                    if let Some(from) = device.attached.get(&chat_id).map(|attached| attached.from) {
                        device.attach_chat(chat_id, from);
                    }
                }
                Ok(chats::Change::Queued(chat_id, queued, revision)) => {
                    send(&device.outgoing, json!({ "type": "chat.queued", "chatId": chat_id, "queued": queued, "revision": revision }));
                }
                Ok(chats::Change::Unread(chat_id, unread)) => {
                    send(&device.outgoing, json!({ "type": "chat.unread", "chatId": chat_id, "unread": unread }));
                }
                Ok(chats::Change::SideQuestions { chat_id, thread, progress }) => send(&device.outgoing, side_questions(&chat_id, &thread, progress)),
                Ok(chats::Change::Item { chat_id, seq, index, item, stored }) => {
                    if let Some(attached) = device.attached.get(&chat_id) {
                        match device.expanded.get(&(chat_id.clone(), index)) {
                            None if !attached.lacks(index, seq) => (),
                            Some(&expanded) if seq <= expanded => (),
                            Some(_) => match stored {
                                chats::Stored::InMemory => device.send_chat_item(&chat_id, index, &item),
                                _ => if let Some((_, full)) = device.chats.item(&chat_id, index) {
                                    device.send_chat_item(&chat_id, index, &full);
                                },
                            },
                            None => match stored {
                                chats::Stored::NeedsBrief => if let Some(brief) = device.chats.brief_item(&chat_id, index) {
                                    device.send_chat_item(&chat_id, index, &brief);
                                },
                                chats::Stored::ElidedOnly => device.send_chat_item(&chat_id, index, &item),
                                chats::Stored::InMemory => device.send_chat_item(&chat_id, index, &item.brief()),
                            },
                        }
                    }
                }
                Ok(chats::Change::Appended { chat_id, seq, index, text }) => {
                    if device.attached.get(&chat_id).is_some_and(|attached| attached.lacks(index, seq)) {
                        send(&device.outgoing, json!({ "type": "chat.append", "chatId": chat_id, "index": index, "text": text }));
                    }
                }
                Ok(chats::Change::Request { chat_id, seq, request }) => {
                    if device.attached.get(&chat_id).is_some_and(|attached| attached.since(seq)) {
                        send(&device.outgoing, json!({ "type": "chat.request", "chatId": chat_id, "request": request }));
                    }
                }
                Ok(chats::Change::Resolved { chat_id, seq, request_id }) => {
                    if device.attached.get(&chat_id).is_some_and(|attached| attached.since(seq)) {
                        send(&device.outgoing, json!({ "type": "chat.resolved", "chatId": chat_id, "requestId": request_id }));
                    }
                }
                Ok(chats::Change::Meters { chat_id, context, tokens }) => {
                    let meters = json!({ "type": "chat.meters", "chatId": chat_id, "context": context, "tokens": tokens });
                    send(&device.outgoing, meters);
                }
                Ok(chats::Change::Todos { chat_id, todos }) => {
                    send(&device.outgoing, json!({ "type": "chat.todos", "chatId": chat_id, "todos": todos }));
                }
                Ok(chats::Change::Settings(chat_id, settings, changes)) => {
                    send(&device.outgoing, json!({ "type": "chat.settings", "chatId": chat_id, "settings": settings, "settingChanges": changes }));
                }
                Ok(chats::Change::Capabilities(chat_id, capabilities)) => {
                    if device.attached.contains_key(&chat_id) {
                        let message = json!({ "type": "chat.capabilities", "chatId": chat_id, "capabilities": capabilities });
                        send(&device.outgoing, message);
                    }
                }
                Err(RecvError::Lagged(_)) => {
                    for project in device.projects.list().iter() {
                        device.chats_changed(&Owner::Project(project.id.clone()));
                    }
                    device.chats_changed(&Owner::Drawer);
                    for assistant in device.app.assistants.list().iter() {
                        device.chats_changed(&Owner::Assistant(assistant.id.clone()));
                    }
                    for (chat_id, from) in device.attached.iter().map(|(chat_id, attached)| (chat_id.clone(), attached.from)).collect::<Vec<_>>() {
                        device.attach_chat(chat_id, from);
                    }
                }
                Err(RecvError::Closed) => break,
            },
            Ok(()) = assistant_changes.changed() => {
                let assistants = assistant_changes.borrow_and_update().clone();
                send(&device.outgoing, json!({ "type": "assistants.changed", "assistants": *assistants.assistants, "projectLinks": assistants.project_links, "disabled": device.app.assistants.disabled() }));
            }
            Ok(()) = meaning_changes.changed() => device.meaning_changed(),
            Ok(()) = automation_changes.changed() => {
                let listed = automation_changes.borrow_and_update().clone();
                send(&device.outgoing, json!({ "type": "automations.changed", "listed": *listed }));
            }
            Ok(()) = attention_changes.changed() => {
                let items = attention_changes.borrow_and_update().clone();
                device.attention_changed(&items);
            }
            Ok(()) = usage_changes.changed() => {
                let readings = usage_changes.borrow_and_update().clone();
                device.usage_changed(&readings);
            }
            Ok(()) = origin.changed() => {
                let changed = origin.borrow_and_update().clone();
                send(&device.outgoing, json!(changed));
            }
            changed = git.recv() => match changed {
                Ok(changed) => send(&device.outgoing, json!(changed)),
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => break,
            },
            switch = switches.recv() => match switch {
                Ok(switch) if device.config.borrow().edition.has(Tool::LanguageServers) => device.switched(switch),
                Ok(_) => {}
                Err(RecvError::Lagged(_)) if device.config.borrow().edition.has(Tool::LanguageServers) => device.send_switches(),
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => break,
            },
            changed = epic_changes.recv() => match changed {
                Ok(slug) => device.epic_changed(&slug),
                Err(RecvError::Lagged(_)) => {
                    for (project_id, common_dir) in &device.epic_projects {
                        device.send_epics(project_id, Some(common_dir.as_path()));
                    }
                }
                Err(RecvError::Closed) => break,
            },
            changed = review_changes.recv() => match changed {
                Ok(changed) => device.reviews_changed(|common_dir| *common_dir == changed),
                Err(RecvError::Lagged(_)) => device.reviews_changed(|_| true),
                Err(RecvError::Closed) => break,
            },
        }
    }
    device.chats.view(device.connection, None, Vec::new());
    device.runs.view(device.connection, None, Vec::new());
    device.cancel_search();
    writer.abort();
}

impl Device {
    fn projects_json(&self) -> Vec<Value> {
        self.projects.list().iter().map(|project| json!(project)).collect()
    }

    fn projects_changed(&self) {
        send(&self.outgoing, json!({ "type": "projects.changed", "projects": self.projects_json() }));
    }

    fn host_info(&self, edition: Edition) -> Value {
        #[cfg(windows)]
        let msix = crate::dirs::package_dir().is_some();
        #[cfg(not(windows))]
        let msix = false;
        json!({
            "os": std::env::consts::OS,
            "msix": msix,
            "home": crate::home(),
            "edition": edition,
            "tools": edition.tools(),
            "launchers": edition.launchers(),
            "local": self.local,
        })
    }

    async fn control(&mut self, control: Control) {
        match control {
            Control::Hello { device_id, browser_id } => {
                self.id = device_id;
                self.browser = browser_id;
                let hello = json!({
                    "type": "hello",
                    "version": crate::release::version(),
                    "buildId": env!("STAMPEDE_BUILD_ID"),
                    "released": crate::released(),
                    "bundled": crate::release::bundled(),
                    "host": self.host_info(self.config.borrow().edition),
                    "projects": self.projects_json(),
                    "terminals": self.terminals.list(),
                    "chats": self.chats.list().into_iter().map(chats::Chat::for_device).collect::<Vec<_>>(),
                    "assistants": *self.app.assistants.list(),
                    "projectLinks": self.app.assistants.roster().project_links,
                    "disabledAssistants": self.app.assistants.disabled(),
                    "automations": *self.app.automations.list(),
                    "cloudRecovery": &*self.recovery.borrow(),
                    "terminalNotice": *self.terminal_notice.borrow(),
                });
                send(&self.outgoing, hello);
                self.attention_changed(&self.attention.items());
                self.usage_changed(&self.usage.snapshot());
                self.meaning_changed();
                send(&self.outgoing, json!(*self.origin.borrow()));
                if self.config.borrow().edition.has(Tool::LanguageServers) {
                    self.send_switches();
                }
            }
            Control::Create { project_id, owner } => {
                let projects = self.projects.list();
                let project = match (project_id, owner) {
                    (Some(project_id), None) => {
                        let Some(project) = projects.iter().find(|project| project.id == project_id) else {
                            return eprintln!("cannot create a terminal in {project_id}: not open");
                        };
                        Some(project)
                    }
                    (None, Some(Owner::Drawer)) => None,
                    _ => return eprintln!("terminal.create needs a projectId or owner \"drawer\""),
                };
                let scrollback = self.config.borrow().scrollback;
                match self.terminals.create(project, scrollback, &self.id).await {
                    Ok(terminal) => {
                        send(&self.outgoing, json!({ "type": "terminal.created", "terminal": terminal }))
                    }
                    Err(error) => eprintln!("cannot create a terminal: {error}"),
                }
            }
            Control::AcknowledgeRecovery => {
                if let Err(error) = self.app.recovery.acknowledge() {
                    eprintln!("cannot acknowledge the Cloud Host recovery notice: {error}");
                }
            }
            Control::AcknowledgeTerminalNotice => {
                if let Err(error) = self.app.terminal_notice.acknowledge() {
                    eprintln!("cannot acknowledge the Terminal notice: {error}");
                }
            }
            Control::SetupInstall { agent, project_id } => self.set_up(agent, project_id.as_deref(), toolkit::Step::Install).await,
            Control::SetupSignIn { agent, project_id } => self.set_up(agent, project_id.as_deref(), toolkit::Step::SignIn).await,
            Control::SetupTerminal { agent, project_id } => self.set_up(agent, project_id.as_deref(), toolkit::Step::Terminal).await,
            Control::Close { terminal_id } => self.terminals.close(&terminal_id),
            Control::Submit { terminal_id, text } => {
                if let Err(error) = self.terminals.submit(&terminal_id, &self.id, text) {
                    eprintln!("cannot submit staged command: {error}");
                }
            }
            Control::Attach { terminal_id } => self.attach(terminal_id).await,
            Control::Resize { terminal_id, cols, rows } => {
                self.terminals.resize(&terminal_id, &self.id, Size { cols, rows })
            }
            Control::Focus { terminal_id } => self.terminals.lead(&terminal_id, &self.id),
            Control::Detach { channel } => {
                if let Some((_, attachment)) = self.channels.remove(&channel) {
                    attachment.abort();
                }
            }
            Control::CreateChat { project_id, owner, rig } => {
                let Some(rig) = self.config.borrow().rigs.iter().find(|other| other.name == rig).cloned() else {
                    return eprintln!("cannot launch rig {rig} as a chat: not in the config");
                };
                let project = match (project_id, owner) {
                    (Some(project_id), None) => {
                        let Some(project) = self.projects.list().iter().find(|project| project.id == project_id).cloned() else {
                            return eprintln!("cannot create a chat in {project_id}: not open");
                        };
                        Some(project)
                    }
                    (None, Some(Owner::Drawer)) => None,
                    _ => return eprintln!("chat.create needs a projectId or owner \"drawer\""),
                };
                let chats = Arc::clone(&self.chats);
                let outgoing = self.outgoing.clone();
                tokio::spawn(async move {
                    let created = match project {
                        Some(project) => chats.create(&project, Path::new(&project.path), &rig, None, None).await,
                        None => chats.create_in_drawer(&rig).await,
                    };
                    match created {
                        Ok(chat) => send(&outgoing, json!({ "type": "chat.created", "chat": chat.for_device() })),
                        Err(error) => eprintln!("cannot create a chat: {error}"),
                    }
                });
            }
            Control::EnableAssistant { rig } => {
                let assistants = Arc::clone(&self.app.assistants);
                self.assist(None, async move { assistants.enable(&rig).await.map(|()| None) });
            }
            Control::RigAssistant { assistant_id, rig, revision } => {
                let assistants = Arc::clone(&self.app.assistants);
                self.assist(Some(assistant_id.clone()), async move { assistants.choose_rig(&assistant_id, &rig, revision).await.map(|()| None) });
            }
            Control::CreateThread { assistant_id, title, rig, temporary } => {
                let assistants = Arc::clone(&self.app.assistants);
                self.assist(Some(assistant_id.clone()), async move {
                    let thread_id = assistants.create_thread(&assistant_id, &title, rig.as_deref(), temporary).await?;
                    Ok(Some(json!({ "type": "thread.created", "assistantId": assistant_id, "threadId": thread_id })))
                });
            }
            Control::OpenThread { thread_id } => {
                let assistants = Arc::clone(&self.app.assistants);
                self.assist(assistants.owner(&thread_id), async move { assistants.open(&thread_id).await.map(|_| None) });
            }
            Control::RenewThread { thread_id, chat_id, rig, handoff, revision } => {
                let assistants = Arc::clone(&self.app.assistants);
                let outgoing = self.outgoing.clone();
                tokio::spawn(async move {
                    match assistants.renew(&thread_id, chat_id.as_deref(), &rig, handoff.as_deref(), revision).await {
                        Ok(()) => send(&outgoing, json!({ "type": "thread.renewed", "threadId": thread_id })),
                        Err(error) => send(&outgoing, json!({ "type": "thread.renew.error", "threadId": thread_id, "error": error.to_string() })),
                    }
                });
            }
            Control::EarlierThread { thread_id, key, before } => {
                let assistants = Arc::clone(&self.app.assistants);
                let outgoing = self.outgoing.clone();
                tokio::spawn(async move {
                    match assistants.earlier(&thread_id, &key, before).await {
                        Ok((start, items, answered)) => send(&outgoing, json!({ "type": "thread.earlier", "threadId": thread_id, "key": key, "before": before, "start": start, "items": items, "answered": answered })),
                        Err(error) => send(&outgoing, json!({ "type": "thread.earlier.error", "threadId": thread_id, "key": key, "error": error.to_string() })),
                    }
                });
            }
            Control::HandoffChat { chat_id, rig, focus } => {
                let result = self.config.borrow().rigs.iter().find(|other| other.name == rig).cloned()
                    .ok_or_else(|| std::io::Error::other("The target Rig is no longer configured."))
                    .and_then(|rig| self.chats.prepare_handoff(&chat_id, &focus).map(|(source, result)| (rig, source, result)));
                let (rig, source, result) = match result {
                    Ok(prepared) => prepared,
                    Err(error) => {
                        send(&self.outgoing, json!({ "type": "chat.handoff.error", "chatId": chat_id, "error": error.to_string() }));
                        return;
                    }
                };
                let chats = Arc::clone(&self.chats);
                let projects = Arc::clone(&self.projects);
                let outgoing = self.outgoing.clone();
                tokio::spawn(async move {
                    let result = async {
                        let text = result.await.map_err(|_| std::io::Error::other("The source Chat closed before the handoff finished."))??;
                        let source = chats.session_chat(&source.id).ok_or_else(|| std::io::Error::other("The source Chat closed."))?;
                        if let Some(error) = source.location_error { return Err(std::io::Error::other(error)); }
                        if let Owner::Project(id) = &source.owner && !projects.list().iter().any(|project| project.id == *id) {
                            return Err(std::io::Error::other("The source Project is no longer open."));
                        }
                        // A Thread changes Session only once the user has reviewed the brief.
                        if let Owner::Assistant(_) = source.owner { return Ok(json!({ "type": "chat.handoff.drafted", "chatId": source.id, "text": text })); }
                        chats.create_handoff(&source, &rig, text).await.map(|chat| json!({ "type": "chat.created", "chat": chat.for_device() }))
                    }.await;
                    match result {
                        Ok(message) => send(&outgoing, message),
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(error) => send(&outgoing, json!({ "type": "chat.handoff.error", "chatId": chat_id, "error": error.to_string() })),
                    }
                });
            }
            Control::CancelHandoff { chat_id } => self.chats.cancel_handoff(&chat_id),
            Control::MoveChat { chat_id, .. } | Control::MoveChatToProject { chat_id, .. } if self.app.assistants.awaited(&chat_id) => {
                send(&self.outgoing, json!({ "type": "chat.move.error", "chatId": chat_id, "error": "An Assistant’s message waits for this Chat. Let it go out or discard it before moving the Chat." }));
            }
            Control::MoveChat { chat_id, branch, move_changes } => {
                let runs = Arc::clone(&self.runs);
                let outgoing = self.outgoing.clone();
                tokio::spawn(async move {
                    match runs.move_chat(&chat_id, branch.trim(), move_changes.unwrap_or(true)).await {
                        Ok(chat) => send(&outgoing, json!({ "type": "chat.moved", "chatId": chat_id, "chat": chat.for_device() })),
                        Err(error) => send(&outgoing, json!({ "type": "chat.move.error", "chatId": chat_id, "error": error })),
                    }
                });
            }
            Control::MoveChatToProject { chat_id, project_id } => {
                let runs = Arc::clone(&self.runs);
                let outgoing = self.outgoing.clone();
                tokio::spawn(async move {
                    match runs.move_chat_to_project(&chat_id, &project_id).await {
                        Ok(chat) => send(&outgoing, json!({ "type": "chat.moved", "chatId": chat_id, "chat": chat.for_device() })),
                        Err(error) => send(&outgoing, json!({ "type": "chat.move.error", "chatId": chat_id, "error": error })),
                    }
                });
            }
            Control::RestartChat { chat_id } => {
                let chats = Arc::clone(&self.chats);
                let outgoing = self.outgoing.clone();
                tokio::spawn(async move {
                    if let Err(error) = chats.restart(&chat_id).await {
                        send(&outgoing, json!({ "type": "chat.restart.error", "chatId": chat_id, "error": error.to_string() }));
                    }
                });
            }
            Control::ForkChat { chat_id, index, rig, draft } => {
                let chats = Arc::clone(&self.chats);
                let rigs = self.config.borrow().rigs.clone();
                let outgoing = self.outgoing.clone();
                tokio::spawn(async move {
                    match chats.fork(&chat_id, index, rig.as_deref(), draft, &rigs).await {
                        Ok(chat) => send(&outgoing, json!({ "type": "chat.created", "chat": chat.for_device() })),
                        Err(error) => send(&outgoing, json!({ "type": "chat.fork.error", "chatId": chat_id, "error": error.to_string() })),
                    }
                });
            }
            Control::ContinueChat { chat_id, rig, index, text, images } => {
                let Some(rig) = self.config.borrow().rigs.iter().find(|other| other.name == rig).cloned() else {
                    send(&self.outgoing, json!({ "type": "chat.continue.error", "chatId": chat_id, "error": "That Rig is no longer configured." }));
                    return;
                };
                let chats = Arc::clone(&self.chats);
                let projects = self.projects.list();
                let outgoing = self.outgoing.clone();
                tokio::spawn(async move {
                    match chats.continue_session(&chat_id, &rig, &projects, index, &text, &images).await {
                        Ok(chat) => send(&outgoing, json!({ "type": "chat.created", "chat": chat.for_device(), "opened": true })),
                        Err(error) => send(&outgoing, json!({ "type": "chat.continue.error", "chatId": chat_id, "error": error.to_string() })),
                    }
                });
            }
            Control::RecoverChat { chat_id, token, fork } => {
                let chats = self.chats.clone();
                let outgoing = self.outgoing.clone();
                tokio::spawn(async move {
                    match chats.recover(&chat_id, &token, fork).await {
                        Ok(chat) if fork => send(&outgoing, json!({ "type": "chat.created", "chat": chat.for_device(), "opened": true })),
                        Ok(_) => (),
                        Err(error) => send(&outgoing, json!({ "type": "chat.continue.error", "chatId": chat_id, "error": error.to_string() })),
                    }
                });
            }
            Control::OpenChat { project_id, owner, key, item, query } => {
                let owner = match (project_id, owner) {
                    (Some(project_id), None) => Owner::Project(project_id),
                    (None, Some(Owner::Drawer)) => Owner::Drawer,
                    _ => return eprintln!("chat.open needs a projectId or owner \"drawer\""),
                };
                let sessions = self.sessions.clone();
                let chats = self.chats.clone();
                let outgoing = self.outgoing.clone();
                let assistants = Arc::clone(&self.app.assistants);
                let landing = (item.is_some() || query.is_some()).then_some(chats::Landing { item, query });
                tokio::spawn(async move {
                    let project_id = match &owner { Owner::Project(id) => Some(id.clone()), _ => None };
                    let opened = match assistants.thread_of(&key).filter(|_| owner == Owner::Drawer) {
                        Some(thread) => assistants.open(&thread).await,
                        None => sessions.open(key, owner, landing, chats).await,
                    };
                    match opened {
                        Ok(chat) => send(&outgoing, json!({ "type": "chat.created", "chat": chat.for_device(), "opened": true })),
                        Err(error) => send(&outgoing, json!({ "type": "chat.open.error", "projectId": project_id, "error": error.to_string() })),
                    }
                });
            }
            Control::RigChat { chat_id, rig } => {
                let chats = Arc::clone(&self.chats);
                tokio::spawn(async move {
                    if let Err(error) = chats.choose_rig(&chat_id, &rig).await { eprintln!("cannot switch chat {chat_id} to Rig {rig}: {error}"); }
                });
            }
            Control::ListSessions { project_id, request_id, limit, cursor } => self.list_sessions(project_id, request_id, limit.unwrap_or(30), cursor),
            Control::SearchSessions { search_id, project_id, query } => self.search_sessions(search_id, project_id, query),
            Control::DismissSession { key } => {
                let sessions = self.sessions.clone();
                let chats = self.chats.clone();
                tokio::spawn(async move {
                    if let Err(error) = sessions.dismiss(key, &chats).await { eprintln!("cannot dismiss Session: {error}"); }
                });
            }
            Control::PreviewSession { preview_id, key, item } => {
                let sessions = self.sessions.clone();
                let outgoing = self.outgoing.clone();
                tokio::spawn(async move {
                    let (items, focus) = sessions.preview(key.clone(), item).await.unwrap_or_else(|error| {
                        eprintln!("cannot preview Session: {error}");
                        (Vec::new(), 0)
                    });
                    let items: Vec<_> = items.iter().map(chats::Item::brief).collect();
                    send(&outgoing, json!({ "type": "sessions.preview", "previewId": preview_id, "key": key, "items": items, "focus": focus }));
                });
            }
            Control::SendChat { chat_id, text, queue, images } => {
                self.app.assistants.note(&chat_id, &text, self.app.automations.now());
                let _directing = if text.trim().is_empty() && images.is_empty() { None } else { self.app.assistants.instruct(&chat_id).await };
                self.chats.send(&chat_id, &text, queue, &images);
            }
            Control::RenderError { chat_id, message, render } => self.chats.render_error(&chat_id, render, &message, &self.projects.list(), &self.artifact_server),
            Control::InterruptChat { chat_id } => {
                let _directing = self.app.assistants.halt(&chat_id).await;
                self.chats.interrupt(&chat_id);
            }
            Control::AskSideQuestion { chat_id, question } => self.chats.ask_side_question(&chat_id, &question),
            Control::CancelSideQuestion { chat_id } => self.chats.cancel_side_question(&chat_id),
            Control::DismissSideQuestions { chat_id } => self.chats.dismiss_side_questions(&chat_id),
            Control::UnqueueChat { chat_id, index, revision } => {
                if let Some((text, images)) = self.chats.unqueue(&chat_id, index, revision) {
                    send(&self.outgoing, json!({ "type": "chat.unqueued", "chatId": chat_id, "text": text, "images": images }));
                }
            }
            Control::ShellChat { chat_id, command } => self.chats.shell(&chat_id, &command),
            Control::AnswerChat { chat_id, request_id, answer } => {
                let _directing = if answer.instructs() { self.app.assistants.instruct(&chat_id).await } else { None };
                self.chats.answer(&chat_id, &request_id, answer);
            }
            Control::RunChat { chat_id, builtin } => {
                if matches!(builtin, chats::Builtin::Compact) && self.app.assistants.holding(&chat_id).is_some_and(|(_, thread)| thread.default) { return; }
                let _directing = if matches!(builtin, chats::Builtin::Rewind(_)) { self.app.assistants.instruct(&chat_id).await } else { None };
                self.chats.run(&chat_id, builtin);
            }
            Control::CloseChat { chat_id } => match self.chats.session_chat(&chat_id).map(|chat| chat.owner) {
                Some(Owner::Assistant(id)) => {
                    let assistants = Arc::clone(&self.app.assistants);
                    self.assist(Some(id), async move { assistants.close(&chat_id).await.map(|()| None) });
                }
                _ => self.chats.close(&chat_id),
            },
            Control::CancelCompute { chat_id, job_id } => self.app.compute.cancel(&chat_id, &job_id, "Cancelled by the user."),
            Control::ResolveCompute { chat_id, job_id } => self.app.compute.resolve(&chat_id, &job_id),
            Control::AttachChat { chat_id, from } => self.attach_chat(chat_id, from),
            Control::EarlierChat { chat_id, before } => self.send_earlier(chat_id, before),
            Control::DetachChat { chat_id } => {
                self.attached.remove(&chat_id);
            }
            Control::Ping {} => send(&self.outgoing, json!({ "type": "pong" })),
            Control::ExpandChat { chat_id, index } => {
                if self.attached.contains_key(&chat_id) && let Some((seq, item)) = self.chats.item(&chat_id, index) {
                    self.send_chat_item(&chat_id, index, &item);
                    self.expanded.insert((chat_id, index), seq);
                }
            }
            Control::ListProjects {} => {
                self.projects_changed();
            }
            Control::OpenProject { path, create } => {
                let result = match create {
                    Some(name) => projects::create(&path, &name).and_then(|folder| self.projects.open(&folder)),
                    None => self.projects.open(&path),
                };
                match result {
                    Ok((project_id, added)) => {
                        let generate = added && self.config.borrow().auto_icons && !self.projects.has_icon_choice(&project_id);
                        send(&self.outgoing, json!({ "type": "project.opened", "projectId": project_id, "generateIcon": generate }))
                    }
                    Err(error) => {
                        send(&self.outgoing, json!({ "type": "project.error", "path": path, "error": error }))
                    }
                }
            },
            Control::CloseProject { project_id } => self.runs.close_project(&project_id),
            Control::ReorderProjects { order } => self.projects.reorder(&order),
            Control::ListPicker { request_id, path } => {
                let roots = self.config.borrow().roots.clone();
                let outgoing = self.outgoing.clone();
                tokio::task::spawn_blocking(move || {
                    let picker = projects::picker(&roots, path.as_deref());
                    send(&outgoing, json!({
                        "type": "picker.listed", "requestId": request_id, "directories": picker.directories,
                        "locations": picker.locations, "documents": picker.documents, "desktop": picker.desktop, "error": picker.error,
                    }));
                });
            }
            Control::View { chat_ids, epics } => {
                self.chats.view(self.connection, self.browser.clone(), chat_ids);
                self.runs.view(self.connection, self.browser.clone(), epics);
            }
            Control::Search(query) => self.search(query),
            Control::SubscribeEpics { project_id } => self.subscribe_epics(project_id).await,
            Control::SubscribePrReviews { project_id } => self.subscribe_reviews(project_id).await,
            Control::StartTicket { project_id, epic, ticket, rig } => self.start_ticket(project_id, epic, ticket, rig),
            Control::Switch { .. } | Control::OpenServer { .. } | Control::CloseServer { .. } | Control::Lsp { .. }
                if !self.config.borrow().edition.has(Tool::LanguageServers) => {}
            Control::Switch { project_id, on } => self.languages.switch(&project_id, on),
            Control::OpenServer { channel } => self.open_server(channel),
            Control::CloseServer { channel } => {
                if let Some(server) = self.servers.get(&channel) {
                    server.send(Input::Hidden);
                }
            }
            Control::Lsp { channel, message } => {
                if let Some(server) = self.servers.get(&channel) {
                    server.send(Input::Message(message));
                }
            }
            Control::ApplyUpdate { version, ends_terminals, interrupts } => {
                if self.origin.borrow().applicable(&version, ends_terminals, &interrupts) {
                    toolkit::work::update_stampede(&self.app, version, ends_terminals, interrupts);
                }
            }
        }
    }

    fn open_server(&mut self, channel: String) {
        if let Some(server) = self.servers.get(&channel)
            && server.running()
        {
            return server.send(Input::Shown);
        }
        let Some((project_id, language)) = language_servers::parse(&channel) else { return };
        if !self.languages.is_on(project_id) {
            return;
        }
        let projects = self.projects.list();
        let Some(project) = projects.iter().find(|project| project.id == project_id) else { return };
        if !language_servers::configured(language, Path::new(&project.path)) {
            return;
        }
        let pins = self.config.borrow().language_servers.pins.clone();
        match self.languages.start(&channel, &project.path, pins, self.outgoing.clone()) {
            Some(server) => {
                self.servers.insert(channel, server);
            }
            None => eprintln!("no language server for {channel}"),
        }
    }

    fn stop_servers(&mut self, stop: impl Fn(&str) -> bool) {
        self.servers.retain(|channel, _| {
            let keep = !language_servers::parse(channel).is_some_and(|(project_id, _)| stop(project_id));
            if !keep {
                send(&self.outgoing, json!({ "type": "lsp.state", "channel": channel, "state": "off" }));
            }
            keep
        });
    }

    fn switched(&mut self, switch: Switch) {
        send(&self.outgoing, json!(switch));
        if !switch.on {
            self.stop_servers(|project_id| project_id == switch.project_id);
        }
    }

    fn send_switches(&self) {
        for project in self.projects.list().iter() {
            send(&self.outgoing, json!(Switch { project_id: project.id.clone(), on: self.languages.is_on(&project.id) }));
        }
    }

    fn search(&mut self, query: search::Query) {
        self.cancel_search();
        let cancelled = Arc::new(AtomicBool::new(false));
        let cancel_notify = Arc::new(Notify::new());
        self.search = Some((Arc::clone(&cancelled), Arc::clone(&cancel_notify)));
        let search_id = query.search_id.clone();
        send(&self.outgoing, json!({ "type": "search.started", "searchId": search_id }));
        let projects = self.projects.list();
        let Some(project) = projects.iter().find(|project| project.id == query.project_id) else {
            let error = format!("Project {} is not open", query.project_id);
            let done = json!({ "type": "search.done", "searchId": search_id, "truncated": false, "error": error });
            return send(&self.outgoing, done);
        };
        let root = PathBuf::from(&project.path);
        let outgoing = self.outgoing.clone();
        let index = Arc::clone(&self.search_index);
        tokio::spawn(async move {
            let globs = match search::build_globs(&root, &query.include, &query.exclude) {
                Ok(globs) => globs,
                Err(error) => {
                    if !cancelled.load(Ordering::Relaxed) {
                        send(&outgoing, json!({ "type": "search.done", "searchId": search_id, "truncated": false, "error": error }));
                    }
                    return;
                }
            };
            let mut indexing = if !query.regex {
                index.ensure(&query.project_id, &root)
            } else {
                None
            };
            let grep_root = root.clone();
            let grep_cancelled = Arc::clone(&cancelled);
            let grep_outgoing = outgoing.clone();
            let grep_search_id = search_id.clone();
            let query = Arc::new(query);
            let grep_query = Arc::clone(&query);
            let grep_result = tokio::task::spawn_blocking(move || {
                let found = |file: &str, matches| {
                    let results = json!({ "type": "search.results", "searchId": grep_search_id, "file": file, "matches": matches });
                    send(&grep_outgoing, results);
                };
                search::run(&grep_root, &grep_query, &grep_cancelled, found)
            })
            .await;

            let (mut truncated, mut total) = match grep_result {
                Ok(Ok(outcome)) => outcome,
                Ok(Err(error)) => {
                    if !cancelled.load(Ordering::Relaxed) {
                        send(&outgoing, json!({ "type": "search.done", "searchId": search_id, "truncated": false, "error": error }));
                    }
                    return;
                }
                Err(error) => {
                    if !cancelled.load(Ordering::Relaxed) {
                        send(&outgoing, json!({ "type": "search.done", "searchId": search_id, "truncated": false, "error": error.to_string() }));
                    }
                    return;
                }
            };

            if !query.regex && !truncated && !cancelled.load(Ordering::Relaxed) {
                let mut reported = HashSet::new();
                loop {
                    let index_done = match indexing.as_mut() {
                        Some(progress) => progress.borrow_and_update().done,
                        None => true,
                    };
                    let query_index = Arc::clone(&index);
                    let query_copy = Arc::clone(&query);
                    let hits = tokio::task::spawn_blocking(move || {
                        query_index.query_db(
                            &query_copy.project_id,
                            &search::Options {
                                query: &query_copy.query,
                                kinds: Some(search::extract::DOCUMENT_KINDS),
                                case_sensitive: query_copy.case_sensitive,
                                whole_word: query_copy.whole_word,
                                limit: search::CAP,
                            },
                        )
                    })
                    .await;
                    match hits {
                        Ok(Ok(hits)) => {
                            for hit in hits {
                                if cancelled.load(Ordering::Relaxed) {
                                    break;
                                }
                                if reported.contains(&hit.path) {
                                    continue;
                                }
                                let full = root.join(crate::paths::from_wire(&hit.path));
                                if !search::glob_allows(&globs, &root, &full) || !full.is_file() {
                                    continue;
                                }
                                if total >= search::CAP {
                                    truncated = true;
                                    break;
                                }
                                reported.insert(hit.path.clone());
                                total += 1;
                                let matches = vec![search::Found::document(hit.snippet)];
                                let results = json!({ "type": "search.results", "searchId": search_id, "file": hit.path, "matches": matches });
                                send(&outgoing, results);
                            }
                        }
                        Ok(Err(error)) if index_done => {
                            eprintln!("cannot query Project search index for {}: {error}", query.project_id);
                        }
                        Ok(Err(_)) => {}
                        Err(error) => {
                            eprintln!("Project search query task failed: {error}");
                            break;
                        }
                    }
                    if cancelled.load(Ordering::Relaxed) || truncated || index_done {
                        break;
                    }
                    let Some(progress) = indexing.as_mut() else { break };
                    tokio::select! {
                        _ = cancel_notify.notified() => break,
                        changed = progress.changed() => {
                            if changed.is_err() {
                                break;
                            }
                        }
                    }
                }
            }

            if !cancelled.load(Ordering::Relaxed) {
                send(&outgoing, json!({ "type": "search.done", "searchId": search_id, "truncated": truncated }));
            }
        });
    }

    fn cancel_search(&self) {
        if let Some((cancelled, notify)) = &self.search {
            cancelled.store(true, Ordering::Relaxed);
            notify.notify_waiters();
        }
    }

    async fn attach(&mut self, terminal_id: String) {
        let Attachment { mut size, mut output } = match self.terminals.attach(&terminal_id).await {
            Ok(attachment) => attachment,
            // The holder may exit before the server hears that its Terminal ended.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound || !self.terminals.live(&terminal_id) => return,
            Err(error) => return eprintln!("cannot attach terminal {terminal_id}: {error}"),
        };
        let channel = self.next_channel;
        self.next_channel += 1;
        let Size { cols, rows } = *size.borrow_and_update();
        let attached = json!({
            "type": "terminal.attached",
            "terminalId": terminal_id,
            "channel": channel,
            "cols": cols,
            "rows": rows,
        });
        send(&self.outgoing, attached);
        let (outgoing, resyncs) = (self.outgoing.clone(), self.resyncs.clone());
        let terminal = terminal_id.clone();
        let attachment = self.attachments.spawn(async move {
            let mut drawn = false;
            let behind = loop {
                tokio::select! {
                    bytes = output.next() => {
                        // A holder drops a connection too far behind, but one dropped undrawn would only be dropped again.
                        let Some(bytes) = bytes else { break drawn };
                        drawn = true;
                        let mut frame = Vec::with_capacity(5 + bytes.len());
                        frame.push(OUTPUT);
                        frame.extend_from_slice(&channel.to_be_bytes());
                        frame.extend_from_slice(&bytes);
                        // A flood arrives in small reads, and a message for each costs a Device more than its bytes.
                        while frame.len() < BATCHED_OUTPUT && let Some(Some(more)) = output.next().now_or_never() {
                            frame.extend_from_slice(&more);
                        }
                        if !outgoing.output(frame) {
                            break true;
                        }
                    }
                    Ok(()) = size.changed() => {
                        let Size { cols, rows } = *size.borrow_and_update();
                        let resized = json!({
                            "type": "terminal.resized",
                            "terminalId": terminal_id,
                            "cols": cols,
                            "rows": rows,
                        });
                        send(&outgoing, resized);
                    }
                }
            };
            if behind {
                drop(output);
                outgoing.drained().await;
                let _ = resyncs.send(channel);
            }
        });
        self.channels.insert(channel, (terminal, attachment));
    }

    /// Attaching afresh redraws the Terminal from the holder's screen. The old channel keeps taking input until the
    /// client detaches it, so keys typed before the client sees the new channel still arrive.
    async fn resync(&mut self, channel: u32) {
        if let Some((terminal_id, _)) = self.channels.get(&channel)
            && self.terminals.live(terminal_id)
        {
            self.attach(terminal_id.clone()).await;
        }
    }

    async fn set_up(&self, agent: Agent, project_id: Option<&str>, step: toolkit::Step) {
        let (owner, cwd) = match project_id.and_then(|id| self.projects.list().iter().find(|project| project.id == id).cloned()) {
            Some(project) => (Owner::Project(project.id), PathBuf::from(project.path)),
            None => (Owner::Drawer, crate::home()),
        };
        let config = self.config.borrow().clone();
        match toolkit::open(&self.terminals, owner, &cwd, agent, step, &config).await {
            Ok(terminal) => {
                send(&self.outgoing, json!({ "type": "terminal.created", "terminal": terminal }));
                let (terminals, app) = (Arc::clone(&self.terminals), self.app.clone());
                tokio::spawn(async move {
                    terminals.exited(&terminal.id).await;
                    toolkit::work::report(&app, false).await;
                    crate::usage::refresh_agent(&app.usage, &app.config, agent);
                });
            }
            Err(error) => send(&self.outgoing, json!({
                "type": "terminal.create.error",
                "projectId": project_id,
                "error": format!("Cannot open a Terminal to set up {}: {error}", toolkit::name(agent)),
            })),
        }
    }

    /// Answers this Device alone with the outcome of `action`.
    fn assist(&self, assistant_id: Option<String>, action: impl Future<Output = std::io::Result<Option<Value>>> + Send + 'static) {
        let outgoing = self.outgoing.clone();
        tokio::spawn(async move {
            match action.await {
                Ok(Some(reply)) => send(&outgoing, reply),
                Ok(None) => {}
                Err(error) => send(&outgoing, json!({ "type": "assistant.error", "assistantId": assistant_id, "error": error.to_string() })),
            }
        });
    }

    fn terminals_changed(&self, owner: &Owner) {
        let terminals = self.terminals.owned(owner);
        let changed = match owner {
            Owner::Project(project_id) => json!({
                "type": "terminals.changed",
                "projectId": project_id,
                "terminals": terminals,
            }),
            Owner::Assistant(_) => return,
            Owner::Drawer => json!({
                "type": "terminals.changed",
                "drawer": true,
                "terminals": terminals,
            }),
        };
        send(&self.outgoing, changed);
    }

    fn send_chat_item(&self, chat_id: &str, index: usize, item: &chats::Item) {
        #[derive(Serialize)]
        #[serde(tag = "type", rename = "chat.item", rename_all = "camelCase")]
        struct ChatItem<'a> {
            chat_id: &'a str,
            index: usize,
            item: &'a chats::Item,
        }
        send(&self.outgoing, ChatItem { chat_id, index, item });
    }

    fn attach_chat(&mut self, chat_id: String, from: usize) {
        let Some((page, requests)) = self.chats.attach_serialized(&chat_id, from) else { return };
        self.expanded.retain(|(expanded, _), _| *expanded != chat_id);
        self.outgoing.queue(page.json.len(), Message::Text(page.json.into()));
        for request in requests {
            send(&self.outgoing, json!({ "type": "chat.request", "chatId": chat_id, "request": request }));
        }
        let capabilities = self.chats.capabilities(&chat_id).unwrap_or_default();
        send(&self.outgoing, json!({ "type": "chat.capabilities", "chatId": chat_id, "capabilities": capabilities }));
        let (thread, progress) = self.chats.side_questions(&chat_id).unwrap_or_default();
        send(&self.outgoing, side_questions(&chat_id, &thread, progress));
        self.attached.insert(chat_id, Attached { from, pages: vec![(page.start, page.seq)] });
    }

    fn send_earlier(&mut self, chat_id: String, before: usize) {
        let Some(attached) = self.attached.get_mut(&chat_id) else { return };
        // A request can cross a transcript sent afresh, which starts elsewhere.
        if attached.pages.last().is_none_or(|&(start, _)| start != before) { return }
        let expanded = |index| self.expanded.contains_key(&(chat_id.clone(), index));
        let Some(page) = self.chats.earlier_serialized(&chat_id, before, expanded) else { return };
        self.outgoing.queue(page.json.len(), Message::Text(page.json.into()));
        attached.pages.push((page.start, page.seq));
    }

    fn list_sessions(&mut self, project_id: String, request_id: Option<String>, limit: usize, cursor: Option<String>) {
        // History watches one first page per Device, independently of each Project's recents.
        let watch = request_id.is_none().then(|| project_id.clone());
        let first = cursor.is_none();
        if first {
            if let Some(previous) = self.session_requests.remove(&watch) { previous.abort(); }
            if limit == 0 { return; }
            self.sessions.refresh();
        }
        let sessions = self.sessions.clone();
        let chats = self.chats.clone();
        let outgoing = self.outgoing.clone();
        let mut updated = sessions.subscribe();
        let task = self.attachments.spawn(async move {
            loop {
                updated.mark_unchanged();
                let (listed, next, coverage) = sessions.list(project_id.clone(), chats.clone(), limit, cursor.clone()).await;
                send(&outgoing, json!({ "type": "sessions.listed", "projectId": project_id, "requestId": request_id,
                    "sessions": listed, "next": next, "coverage": coverage }));
                if !first || updated.changed().await.is_err() { break; }
            }
        });
        if first { self.session_requests.insert(watch, task); }
    }

    fn search_sessions(&mut self, search_id: String, project_id: String, query: String) {
        if let Some(search) = self.session_search.take() { search.abort(); }
        let empty = query.trim().is_empty();
        if !empty { self.sessions.refresh(); }
        let sessions = self.sessions.clone();
        let chats = self.chats.clone();
        let outgoing = self.outgoing.clone();
        let mut updated = sessions.subscribe();
        self.session_search = Some(self.attachments.spawn(async move {
            loop {
                updated.mark_unchanged();
                let (results, coverage) = sessions.search(project_id.clone(), query.clone(), chats.clone()).await;
                send(&outgoing, json!({ "type": "sessions.found", "searchId": search_id, "results": results, "coverage": coverage }));
                if empty || updated.changed().await.is_err() { break; }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }));
    }

    fn chats_changed(&self, owner: &Owner) {
        let chats: Vec<_> = self.chats.owned(owner).into_iter().map(chats::Chat::for_device).collect();
        let changed = match owner {
            Owner::Project(project_id) => json!({ "type": "chats.changed", "projectId": project_id, "chats": chats }),
            Owner::Assistant(id) => json!({ "type": "chats.changed", "assistantId": id, "chats": chats }),
            Owner::Drawer => json!({ "type": "chats.changed", "drawer": true, "chats": chats }),
        };
        send(&self.outgoing, changed);
    }

    async fn subscribe_epics(&mut self, project_id: String) {
        let projects = self.projects.list();
        let Some(project) = projects.iter().find(|project| project.id == project_id) else {
            return eprintln!("cannot list the Epics of {project_id}: not open");
        };
        let common_dir = git::common_dir(Path::new(&project.path)).await;
        self.send_epics(&project_id, common_dir.as_deref());
        if let Some(common_dir) = common_dir {
            self.epic_projects.insert(project_id, common_dir);
        }
    }

    async fn subscribe_reviews(&mut self, project_id: String) {
        let projects = self.projects.list();
        let Some(project) = projects.iter().find(|project| project.id == project_id) else {
            return eprintln!("cannot list the PR reviews of {project_id}: not open");
        };
        let common_dir = git::common_dir(Path::new(&project.path)).await;
        let reviews = common_dir.as_deref().map_or_else(Vec::new, |common_dir| self.pr_reviews.list(common_dir));
        send(&self.outgoing, json!({ "type": "pr-reviews.changed", "projectId": project_id, "reviews": reviews }));
        if let Some(common_dir) = common_dir {
            self.review_projects.insert(project_id, common_dir);
        }
    }

    fn reviews_changed(&self, matches: impl Fn(&PathBuf) -> bool) {
        for (project_id, common_dir) in self.review_projects.iter().filter(|(_, common_dir)| matches(common_dir)) {
            let reviews = self.pr_reviews.list(common_dir);
            send(&self.outgoing, json!({ "type": "pr-reviews.changed", "projectId": project_id, "reviews": reviews }));
        }
    }

    fn start_ticket(&self, project_id: String, epic: String, ticket: u32, rig: String) {
        let project = self.projects.list().iter().find(|project| project.id == project_id).cloned();
        let rig = self.config.borrow().rigs.iter().find(|other| other.name == rig).cloned();
        let (runs, outgoing) = (Arc::clone(&self.runs), self.outgoing.clone());
        tokio::spawn(async move {
            let started = match (project, rig) {
                (Some(project), Some(rig)) => runs.start(&epic, ticket, &project, &rig).await,
                (None, _) => Err(format!("Project {project_id} is not open")),
                (_, None) => Err("that Rig is no longer in the config".to_owned()),
            };
            let reply = match started {
                Ok(chat_id) => json!({ "type": "ticket.started", "projectId": project_id, "epic": epic, "ticket": ticket, "chatId": chat_id }),
                Err(error) => json!({ "type": "ticket.error", "projectId": project_id, "epic": epic, "ticket": ticket, "error": error }),
            };
            send(&outgoing, reply);
        });
    }

    fn send_epics(&self, project_id: &str, common_dir: Option<&Path>) {
        let epics = common_dir.map_or_else(Vec::new, |common_dir| self.epics.list(common_dir));
        send(&self.outgoing, json!({ "type": "epics.changed", "projectId": project_id, "epics": epics }));
    }

    fn epic_changed(&self, slug: &str) {
        let Ok(epic) = self.epics.get(slug) else { return };
        for (project_id, common_dir) in &self.epic_projects {
            if *common_dir == epic.project {
                send(&self.outgoing, json!({ "type": "epic.changed", "projectId": project_id, "epic": epic }));
            }
        }
    }

    fn attention_changed(&self, items: &[Attention]) {
        send(&self.outgoing, json!({ "type": "attention.changed", "items": items }));
    }

    fn meaning_changed(&self) {
        send(&self.outgoing, json!({ "type": "meaning.changed", "meaning": self.app.assistants.meaning() }));
    }

    fn usage_changed(&self, snapshot: &Snapshot) {
        send(&self.outgoing, json!({ "type": "usage.changed", "readings": snapshot.readings, "codexResets": snapshot.codex_resets }));
    }

    fn retitle(&self, terminal_id: &str, label: &str) {
        send(&self.outgoing, json!({ "type": "terminal.title", "terminalId": terminal_id, "label": label }));
    }

    fn binary(&self, bytes: &[u8]) {
        let [kind, c0, c1, c2, c3, payload @ ..] = bytes else { return };
        let channel = u32::from_be_bytes([*c0, *c1, *c2, *c3]);
        if *kind == INPUT
            && let Some((terminal_id, _)) = self.channels.get(&channel)
        {
            self.terminals.input(terminal_id, &self.id, payload.to_vec());
        }
    }
}

fn side_questions(chat_id: &str, thread: &[chats::SideQuestion], progress: Option<chats::SideProgress>) -> Value {
    let mut message = json!({ "type": "chat.sideQuestions", "chatId": chat_id, "thread": thread });
    if let Some(progress) = progress { message["progress"] = json!(progress); }
    message
}

/// Each queued message holds its share of a byte budget until it is written, so a Device that stops
/// reading is cut off instead of queued for without end; it reconnects and resyncs.
#[derive(Clone)]
pub(crate) struct Outgoing {
    messages: mpsc::UnboundedSender<(Message, OwnedSemaphorePermit)>,
    queued: Arc<Semaphore>,
    output: Arc<Semaphore>,
    overflowed: Arc<Notify>,
}

impl Outgoing {
    fn new() -> (Self, mpsc::UnboundedReceiver<(Message, OwnedSemaphorePermit)>) {
        let (messages, pending) = mpsc::unbounded_channel();
        let outgoing = Self {
            messages,
            queued: Arc::new(Semaphore::new(QUEUED_BYTES as usize)),
            output: Arc::new(Semaphore::new(QUEUED_OUTPUT as usize)),
            overflowed: Arc::default(),
        };
        (outgoing, pending)
    }

    fn queue(&self, len: usize, message: Message) {
        match Arc::clone(&self.queued).try_acquire_many_owned(share(len, QUEUED_BYTES)) {
            Ok(queued) => {
                let _ = self.messages.send((message, queued));
            }
            Err(_) => self.overflowed.notify_one(),
        }
    }

    fn output(&self, frame: Vec<u8>) -> bool {
        let Ok(queued) = Arc::clone(&self.output).try_acquire_many_owned(share(frame.len(), QUEUED_OUTPUT)) else {
            return false;
        };
        let _ = self.messages.send((Message::Binary(frame.into()), queued));
        true
    }

    async fn drained(&self) {
        let _ = self.output.acquire_many(QUEUED_OUTPUT).await;
    }

    fn is_empty(&self) -> bool {
        self.queued.available_permits() == QUEUED_BYTES as usize && self.output.available_permits() == QUEUED_OUTPUT as usize
    }
}

/// A message larger than half the budget counts as half, so it can still follow smaller ones.
fn share(len: usize, budget: u32) -> u32 {
    u32::try_from(len).map_or(budget / 2, |len| len.min(budget / 2))
}

pub(crate) fn send(outgoing: &Outgoing, message: impl Serialize) {
    let text = serde_json::to_string(&message).unwrap();
    outgoing.queue(text.len(), Message::Text(text.into()));
}
