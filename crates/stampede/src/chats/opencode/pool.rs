//! Stampede's own detached `opencode serve` daemons, one per Rig environment, shared by every Chat and request on it.

use std::{
    collections::{BTreeMap, HashMap},
    fs, io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, LazyLock, Mutex, Weak, atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::SeqCst}},
    time::Duration,
};

use futures_util::StreamExt;
use reqwest::{Method, Url, header::CONTENT_TYPE};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::{
    process::{Child, Command},
    sync::{mpsc::{self, UnboundedReceiver, UnboundedSender}, watch},
    time::{Instant, sleep, timeout},
};
use uuid::Uuid;

use crate::config::Agent;

const USER: &str = "opencode";
const IDLE: Duration = Duration::from_secs(600);
const STARTING: Duration = Duration::from_secs(20);
const REQUEST: Duration = Duration::from_secs(30);
const STOPPING: Duration = Duration::from_secs(5);

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    pool_hash: String,
    pid: u32,
    url: String,
    password: String,
    mcp_token: String,
    #[serde(default)]
    mcp_ports: BTreeMap<String, u16>,
    version: String,
}

#[derive(Default)]
struct Slot {
    daemon: tokio::sync::Mutex<Option<Arc<Daemon>>>,
    leases: AtomicUsize,
    /// Changes whenever the Slot is claimed or released, so an idle timer armed earlier stands down.
    epoch: AtomicU64,
}

static SLOTS: LazyLock<Mutex<HashMap<String, Arc<Slot>>>> = LazyLock::new(Mutex::default);
/// Every daemon started or reattached, which the MCP route finds by its token.
static DAEMONS: LazyLock<Mutex<Vec<Weak<Daemon>>>> = LazyLock::new(Mutex::default);
/// OpenCode migrates an empty database under an in-process lock only, so daemons sharing a store start one at a time.
static STORES: LazyLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> = LazyLock::new(Mutex::default);

struct Claim(Arc<Slot>);

impl Drop for Claim {
    fn drop(&mut self) {
        let slot = &self.0;
        if slot.leases.fetch_sub(1, SeqCst) != 1 { return; }
        let epoch = slot.epoch.fetch_add(1, SeqCst) + 1;
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(idle(Arc::clone(slot), epoch));
        }
    }
}

/// Keeps its daemon running: a Chat or request holds one for as long as it uses the daemon.
pub(super) struct Lease {
    pub(super) daemon: Arc<Daemon>,
    _claim: Claim,
}

/// The daemon for `env`, started or reattached if none is running.
pub(super) async fn acquire(data_dir: &Path, env: &BTreeMap<String, String>) -> io::Result<Lease> {
    let shared = shared(env);
    let key = hash(&shared);
    let slot = Arc::clone(SLOTS.lock().unwrap().entry(key.clone()).or_default());
    slot.leases.fetch_add(1, SeqCst);
    slot.epoch.fetch_add(1, SeqCst);
    let claim = Claim(slot);
    let mut held = claim.0.daemon.lock().await;
    let daemon = match held.as_ref().filter(|daemon| !daemon.lost()) {
        Some(daemon) => Arc::clone(daemon),
        None => {
            let daemon = match Daemon::reattach(data_dir, &key).await {
                Some(daemon) => daemon,
                None => Daemon::spawn(data_dir, &key, env, &shared).await?,
            };
            *held = Some(Arc::clone(&daemon));
            daemon
        }
    };
    drop(held);
    Ok(Lease { daemon, _claim: claim })
}

/// The daemon already running for `env`, if any, used without keeping it running.
pub(super) fn running(env: &BTreeMap<String, String>) -> Option<Arc<Daemon>> {
    let slot = SLOTS.lock().unwrap().get(&hash(&shared(env))).cloned()?;
    let daemon = slot.daemon.try_lock().ok()?.clone()?;
    (!daemon.lost()).then_some(daemon)
}

async fn idle(slot: Arc<Slot>, epoch: u64) {
    loop {
        sleep(grace()).await;
        if slot.epoch.load(SeqCst) != epoch { return; }
        let mut held = slot.daemon.lock().await;
        if slot.epoch.load(SeqCst) != epoch || slot.leases.load(SeqCst) > 0 { return; }
        let Some(daemon) = held.clone() else { return };
        if daemon.lost() { *held = None; return; }
        if daemon.busy().await { continue; }
        if slot.epoch.load(SeqCst) != epoch || slot.leases.load(SeqCst) > 0 { return; }
        *held = None;
        // Stops while still holding the Slot, so a waiting acquire can't reattach to the daemon going away.
        daemon.stop().await;
        return;
    }
}

/// Arms the idle timer of each daemon an earlier Stampede left running, unless a Chat or request claims it first.
pub(crate) fn resume(data_dir: &Path) {
    let Ok(entries) = fs::read_dir(data_dir.join("opencode")) else { return };
    for entry in entries.flatten() {
        let Some(key) = entry.file_name().to_str().and_then(|name| name.strip_suffix(".json")).map(str::to_owned) else { continue };
        let slot = Arc::clone(SLOTS.lock().unwrap().entry(key.clone()).or_default());
        // A claim meanwhile changes the epoch, so this timer stands down.
        let epoch = slot.epoch.load(SeqCst);
        let data_dir = data_dir.to_owned();
        tokio::spawn(async move {
            let mut held = slot.daemon.lock().await;
            if held.is_none() { *held = Daemon::reattach(&data_dir, &key).await; }
            drop(held);
            if slot.leases.load(SeqCst) == 0 { idle(slot, epoch).await; }
        });
    }
}

fn grace() -> Duration {
    std::env::var("STAMPEDE_OPENCODE_IDLE_MS").ok().and_then(|ms| ms.parse().ok()).map_or(IDLE, Duration::from_millis)
}

/// The Rig's environment without what differs per Chat, which each Session gets of its own instead.
fn shared(env: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut shared: BTreeMap<String, String> = env.iter()
        .filter(|(name, _)| !crate::storage::ENVIRONMENT.contains(&name.as_str()) && *name != "PATH")
        .map(|(name, value)| (name.clone(), value.clone())).collect();
    // Splitting and joining drops a Windows PATH's quotes, so only differing entries make PATH differ.
    if let Some(path) = env.get("PATH").map(|path| without_stampede(path))
        && std::env::var_os("PATH").is_none_or(|host| !std::env::split_paths(&host).eq(std::env::split_paths(&path)))
    {
        shared.insert("PATH".to_owned(), path);
    }
    shared
}

/// A Chat's PATH leads with Stampede's own directory, which only its Session's shells need.
fn without_stampede(path: &str) -> String {
    let mut parts: Vec<PathBuf> = std::env::split_paths(path).collect();
    if parts.first().is_some_and(|first| Some(first.as_path()) == crate::program_path().parent()) { parts.remove(0); }
    std::env::join_paths(parts).map_or_else(|_| path.to_owned(), |joined| joined.to_string_lossy().into_owned())
}

/// What a Session's tools see of its Chat's own storage and PATH.
pub(super) fn per_session(env: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    crate::storage::ENVIRONMENT.into_iter().chain(["PATH"]).filter_map(|name| Some((name.to_owned(), env.get(name)?.clone()))).collect()
}

fn hash(shared: &BTreeMap<String, String>) -> String {
    Sha256::digest(serde_json::to_vec(shared).unwrap()).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn secret() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

/// The running daemon whose MCP token is `token`, compared in constant time.
pub(super) fn by_token(token: &str) -> Option<Arc<Daemon>> {
    let same = |a: &[u8], b: &[u8]| a.len() == b.len() && a.iter().zip(b).fold(0, |difference, (a, b)| difference | (a ^ b)) == 0;
    let mut daemons = DAEMONS.lock().unwrap();
    daemons.retain(|daemon| daemon.strong_count() > 0);
    daemons.iter().filter_map(Weak::upgrade).filter(|daemon| !daemon.lost())
        .fold(None, |found, daemon| if same(daemon.mcp_token.as_bytes(), token.as_bytes()) { Some(daemon) } else { found })
}

pub(super) struct Daemon {
    url: Url,
    password: String,
    pub(super) pid: u32,
    pub(super) version: String,
    pub(super) mcp_token: String,
    /// Whether an earlier Stampede started the daemon, which may still be running turns it began.
    pub(super) reattached: bool,
    key: String,
    record: PathBuf,
    client: reqwest::Client,
    child: Mutex<Option<Child>>,
    /// Where each subscribed Session's events go, with its Subagent Sessions', by the subscribed Session.
    sessions: Mutex<HashMap<String, (UnboundedSender<Arc<Value>>, String)>>,
    /// The Chat each subscribed Session belongs to.
    owners: Mutex<HashMap<String, String>>,
    /// The Session that started each Subagent Session asked about.
    parents: Mutex<HashMap<String, String>>,
    /// The Stampede port each Project directory's Location has Stampede's MCP server on.
    pub(super) registered: tokio::sync::Mutex<BTreeMap<String, u16>>,
    catalog: watch::Sender<u64>,
    connected: watch::Sender<bool>,
    /// Whether the event stream has connected before, so a later connection may have missed events.
    reconnecting: AtomicBool,
    lost: watch::Sender<bool>,
}

/// One Session's share of its daemon's event stream, which ends if the daemon stops.
pub(super) struct Subscription {
    daemon: Weak<Daemon>,
    session: String,
    pub(super) events: UnboundedReceiver<Arc<Value>>,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let Some(daemon) = self.daemon.upgrade() else { return };
        let mut sessions = daemon.sessions.lock().unwrap();
        let family: Vec<String> = sessions.iter().filter(|(_, (_, main))| *main == self.session).map(|(session, _)| session.clone()).collect();
        let mut owners = daemon.owners.lock().unwrap();
        for session in &family {
            sessions.remove(session);
            owners.remove(session);
        }
        daemon.parents.lock().unwrap().retain(|child, parent| !family.contains(child) && *parent != self.session);
    }
}

impl Daemon {
    fn new(url: Url, password: String, mcp_token: String, key: &str, record: PathBuf) -> io::Result<Self> {
        Ok(Self {
            url, password, pid: 0, version: String::new(), mcp_token, reattached: false, key: key.to_owned(), record,
            client: reqwest::Client::builder().no_proxy().build().map_err(io::Error::other)?,
            child: Mutex::default(), sessions: Mutex::default(), owners: Mutex::default(), parents: Mutex::default(), registered: Default::default(),
            catalog: watch::Sender::new(0), connected: watch::Sender::new(false), reconnecting: Default::default(), lost: watch::Sender::new(false),
        })
    }

    /// Takes over the daemon an earlier Stampede left running for this pool, if it still answers as itself.
    async fn reattach(data_dir: &Path, key: &str) -> Option<Arc<Self>> {
        let path = record_path(data_dir, key);
        let record: Record = serde_json::from_slice(&fs::read(&path).ok()?).ok()?;
        let reattached = async {
            let mut daemon = Self::new(Url::parse(&record.url).ok()?, record.password, record.mcp_token, key, path.clone()).ok()?;
            let info = timeout(Duration::from_secs(2), daemon.call(Method::GET, "/api/info", &[], None)).await.ok()?.ok()?;
            (info["pid"].as_u64() == Some(u64::from(record.pid))).then_some(())?;
            (daemon.pid, daemon.version, daemon.reattached) = (record.pid, record.version, true);
            *daemon.registered.get_mut() = record.mcp_ports;
            Some(daemon.start())
        }.await;
        if reattached.is_none() { let _ = fs::remove_file(&path); }
        reattached
    }

    async fn spawn(data_dir: &Path, key: &str, env: &BTreeMap<String, String>, shared: &BTreeMap<String, String>) -> io::Result<Arc<Self>> {
        let program = super::program(env);
        super::check_version(&program, shared).await?;
        let store = crate::chats::sessions::store(Agent::Opencode, env);
        let gate = Arc::clone(STORES.lock().unwrap().entry(store).or_default());
        let _starting = gate.lock().await;
        let dir = data_dir.join("opencode");
        fs::create_dir_all(&dir)?;
        let log = dir.join(format!("{key}.log"));
        let output = fs::File::create(&log)?;
        let (password, mcp_token) = (secret(), secret());
        let mut command = Command::new(&program);
        command.args(["serve", "--hostname", "127.0.0.1", "--port", "0"]).current_dir(crate::home());
        // A Stampede started from a Chat inherited that Chat's storage, which the daemon may outlive.
        if std::env::var_os("STAMPEDE_SCRATCH").is_some() {
            for name in crate::storage::ENVIRONMENT { command.env_remove(name); }
        }
        command.envs(shared)
            .env("OPENCODE_DISABLE_FILEWATCHER", "1")
            .env("OPENCODE_PASSWORD", &password)
            .stdin(Stdio::null()).stdout(output.try_clone()?).stderr(output);
        detach(&mut command);
        let mut starting = Starting(None);
        let child = starting.0.insert(command.spawn().map_err(super::spawn_error)?);
        let url = listening(&log, child).await?;
        let mut daemon = Self::new(url, password, mcp_token, key, record_path(data_dir, key))?;
        let deadline = Instant::now() + STARTING;
        let info = loop {
            match daemon.call(Method::GET, "/api/info", &[], None).await {
                Ok(info) => break info,
                Err(_) if Instant::now() < deadline => sleep(Duration::from_millis(100)).await,
                Err(error) => return Err(error),
            }
        };
        daemon.pid = info["pid"].as_u64().and_then(|pid| u32::try_from(pid).ok()).or(child.id()).unwrap_or_default();
        daemon.version = info["version"].as_str().unwrap_or_default().to_owned();
        let daemon = daemon.start();
        if let Err(error) = super::supported(&daemon.version) {
            daemon.stop().await;
            return Err(error);
        }
        // Touching the database migrates it before the store's next daemon may start.
        let _ = daemon.call(Method::GET, "/api/session", &[("limit", "1")], None).await;
        if let Err(error) = daemon.persist(&BTreeMap::new()) {
            daemon.stop().await;
            return Err(error);
        }
        *daemon.child.lock().unwrap() = starting.0.take();
        Ok(daemon)
    }

    fn start(self) -> Arc<Self> {
        let daemon = Arc::new(self);
        DAEMONS.lock().unwrap().push(Arc::downgrade(&daemon));
        tokio::spawn(listen(Arc::downgrade(&daemon)));
        daemon
    }

    /// Records the daemon, with the Stampede port each Project directory's Location dials, for a later Stampede to take over.
    pub(super) fn persist(&self, mcp_ports: &BTreeMap<String, u16>) -> io::Result<()> {
        if self.lost() { return Ok(()); }
        let record = Record {
            pool_hash: self.key.clone(), pid: self.pid, url: self.url.as_str().trim_end_matches('/').to_owned(),
            password: self.password.clone(), mcp_token: self.mcp_token.clone(), mcp_ports: mcp_ports.clone(), version: self.version.clone(),
        };
        let temporary = self.record.with_extension("json.tmp");
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        io::Write::write_all(&mut options.open(&temporary)?, &serde_json::to_vec(&record)?)?;
        fs::rename(temporary, &self.record)
    }

    pub(super) async fn call(&self, method: Method, path: &str, query: &[(&str, &str)], body: Option<Value>) -> io::Result<Value> {
        self.call_within(REQUEST, method, path, query, body).await
    }

    /// Like `call`, for a request that waits on a model, such as generating text.
    pub(super) async fn call_within(&self, wait: Duration, method: Method, path: &str, query: &[(&str, &str)], body: Option<Value>) -> io::Result<Value> {
        let mut request = self.request(method, path, query)?.timeout(wait);
        if let Some(body) = body {
            request = request.header(CONTENT_TYPE, "application/json").body(body.to_string());
        }
        let response = request.send().await.map_err(|error| io::Error::other(format!("OpenCode didn't answer: {error}")))?;
        let status = response.status();
        let text = response.text().await.map_err(io::Error::other)?;
        if !status.is_success() {
            let message = serde_json::from_str::<Value>(&text).ok().and_then(|error| error["message"].as_str().map(str::to_owned)).unwrap_or(text);
            let kind = if status == reqwest::StatusCode::NOT_FOUND { io::ErrorKind::NotFound } else { io::ErrorKind::Other };
            return Err(io::Error::new(kind, format!("OpenCode: {message}")));
        }
        if text.trim().is_empty() { Ok(Value::Null) } else { serde_json::from_str(&text).map_err(io::Error::other) }
    }

    /// The durable events OpenCode recorded for `session` after its event numbered `after`, or all of them.
    pub(super) async fn log(&self, session: &str, after: Option<u64>) -> io::Result<Vec<Value>> {
        let after = after.map(|after| after.to_string());
        let query: Vec<(&str, &str)> = after.as_deref().map(|after| ("after", after)).into_iter().chain([("follow", "false")]).collect();
        let response = self.request(Method::GET, &format!("/api/experimental/session/{session}/log"), &query)?.timeout(REQUEST).send().await
            .map_err(|error| io::Error::other(format!("OpenCode didn't answer: {error}")))?;
        if !response.status().is_success() { return Err(io::Error::other(format!("OpenCode: {}", response.status()))); }
        let text = response.text().await.map_err(io::Error::other)?;
        Ok(text.split("\n\n").filter_map(|block| {
            let data: String = block.lines().filter_map(|line| line.strip_prefix("data:")).map(|data| data.strip_prefix(' ').unwrap_or(data)).collect();
            serde_json::from_str::<Value>(&data).ok()
        }).filter(|event| event["type"] != "log.synced").collect())
    }

    fn request(&self, method: Method, path: &str, query: &[(&str, &str)]) -> io::Result<reqwest::RequestBuilder> {
        let mut url = self.url.join(path).map_err(io::Error::other)?;
        if !query.is_empty() { url.query_pairs_mut().extend_pairs(query); }
        Ok(self.client.request(method, url).basic_auth(USER, Some(&self.password)))
    }

    /// Routes the Session's events, and its Subagent Sessions', to the returned Subscription, and their Stampede tool
    /// calls to `chat`.
    pub(super) fn subscribe(self: &Arc<Self>, session: &str, chat: Option<&str>) -> Subscription {
        let (sender, events) = mpsc::unbounded_channel();
        self.sessions.lock().unwrap().insert(session.to_owned(), (sender, session.to_owned()));
        if let Some(chat) = chat { self.owners.lock().unwrap().insert(session.to_owned(), chat.to_owned()); }
        Subscription { daemon: Arc::downgrade(self), session: session.to_owned(), events }
    }

    /// Routes `child`'s events along with those of `parent`, if `parent` is routed and `child` isn't a Chat's own Session,
    /// as a fork may already be.
    pub(super) fn adopt(&self, child: &str, parent: &str) {
        let mut sessions = self.sessions.lock().unwrap();
        if sessions.get(child).is_some_and(|(_, main)| main == child) { return; }
        let Some(route) = sessions.get(parent).cloned() else { return };
        sessions.insert(child.to_owned(), route);
        drop(sessions);
        let owner = self.owners.lock().unwrap().get(parent).cloned();
        if let Some(owner) = owner { self.owners.lock().unwrap().insert(child.to_owned(), owner); }
        self.parents.lock().unwrap().insert(child.to_owned(), parent.to_owned());
    }

    /// Stops routing a Session adopted with its parent, as when it turns out to be a fork rather than a Subagent, keeping
    /// the route of the Chat that has since opened it.
    pub(super) fn forget(&self, child: &str) {
        let mut sessions = self.sessions.lock().unwrap();
        if sessions.get(child).is_some_and(|(_, main)| main != child) {
            sessions.remove(child);
            self.owners.lock().unwrap().remove(child);
        }
        self.parents.lock().unwrap().remove(child);
    }

    /// The Chat whose Session `session` is, or whose Session started it as a Subagent.
    pub(super) async fn owner(&self, session: &str) -> Option<String> {
        let mut session = session.to_owned();
        for _ in 0..16 {
            if let Some(chat) = self.owners.lock().unwrap().get(&session) { return Some(chat.clone()); }
            let known = self.parents.lock().unwrap().get(&session).cloned();
            let parent = match known {
                Some(parent) => parent,
                None => {
                    let info = self.call(Method::GET, &format!("/api/session/{session}"), &[], None).await.ok()?;
                    // A fork names the Session it came from as its parent, but that Session's Chat doesn't own it.
                    if !info["data"]["fork"].is_null() { return None; }
                    let parent = info["data"]["parentID"].as_str()?.to_owned();
                    self.parents.lock().unwrap().insert(session, parent.clone());
                    parent
                }
            };
            session = parent;
        }
        None
    }

    /// Changes whenever OpenCode reports its models, providers or agents changed.
    pub(super) fn catalog(&self) -> watch::Receiver<u64> {
        self.catalog.subscribe()
    }

    pub(super) async fn connected(&self, wait: Duration) {
        let mut connected = self.connected.subscribe();
        let _ = timeout(wait, connected.wait_for(|connected| *connected)).await;
    }

    fn lost(&self) -> bool {
        *self.lost.borrow()
    }

    fn lose(&self) {
        if self.lost.send_replace(true) { return; }
        self.sessions.lock().unwrap().clear();
        let _ = fs::remove_file(&self.record);
    }

    /// Whether the daemon may be running a turn, as it may when it can't say.
    async fn busy(&self) -> bool {
        !self.call(Method::GET, "/api/session/active", &[], None).await
            .is_ok_and(|active| active["data"].as_object().is_some_and(serde_json::Map::is_empty))
    }

    async fn stop(&self) {
        self.lose();
        let child = self.child.lock().unwrap().take();
        terminate(self.pid, child).await;
    }

    fn dispatch(&self, event: Value) {
        match event["type"].as_str() {
            Some("server.connected") => {
                self.connected.send_replace(true);
                // Events published while the stream was down never arrive, so each Chat repairs what it missed.
                if self.reconnecting.swap(true, SeqCst) {
                    let event = Arc::new(event);
                    for (session, (sender, main)) in self.sessions.lock().unwrap().iter() {
                        if session == main { let _ = sender.send(Arc::clone(&event)); }
                    }
                }
                return;
            }
            Some("model.updated" | "provider.updated" | "agent.updated") => self.catalog.send_modify(|generation| *generation += 1),
            Some("session.created") => if let (Some(child), Some(parent)) = (event["data"]["sessionID"].as_str(), event["data"]["parentID"].as_str()) {
                self.adopt(child, parent);
            },
            _ => {}
        }
        if let Some(session) = event["data"]["sessionID"].as_str().or(event["data"]["form"]["sessionID"].as_str())
            && let Some((sender, _)) = self.sessions.lock().unwrap().get(session)
        {
            let _ = sender.send(Arc::new(event));
        }
    }
}

fn record_path(data_dir: &Path, key: &str) -> PathBuf {
    data_dir.join("opencode").join(format!("{key}.json"))
}

/// Kills a daemon that fails or is abandoned while starting.
struct Starting(Option<Child>);

impl Drop for Starting {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 { let _ = child.start_kill(); }
    }
}

/// Reads the daemon's one event stream, reconnecting after a drop until its process is gone.
async fn listen(daemon: Weak<Daemon>) {
    let mut delay = Duration::from_millis(100);
    loop {
        let Some(strong) = daemon.upgrade() else { return };
        if strong.lost() { return; }
        let response = match strong.request(Method::GET, "/api/event", &[]) {
            Ok(request) => request.send().await.ok().filter(|response| response.status().is_success()),
            Err(_) => None,
        };
        drop(strong);
        if let Some(response) = response {
            delay = Duration::from_millis(100);
            let mut stream = response.bytes_stream();
            let mut buffer = Vec::new();
            let mut data = String::new();
            while let Some(Ok(chunk)) = stream.next().await {
                buffer.extend_from_slice(&chunk);
                while let Some(end) = buffer.iter().position(|byte| *byte == b'\n') {
                    let line = String::from_utf8_lossy(&buffer[..end]).trim_end_matches('\r').to_owned();
                    buffer.drain(..=end);
                    if let Some(rest) = line.strip_prefix("data:") {
                        data.push_str(rest.strip_prefix(' ').unwrap_or(rest));
                    } else if line.is_empty() && !data.is_empty() {
                        let Some(strong) = daemon.upgrade() else { return };
                        if let Ok(event) = serde_json::from_str(&std::mem::take(&mut data)) { strong.dispatch(event); }
                    }
                }
            }
        }
        let Some(strong) = daemon.upgrade() else { return };
        strong.connected.send_replace(false);
        if strong.lost() { return; }
        if crate::processes::started(strong.pid).is_none() {
            strong.lose();
            return;
        }
        drop(strong);
        sleep(delay).await;
        delay = (delay * 2).min(Duration::from_secs(5));
    }
}

async fn listening(log: &Path, child: &mut Child) -> io::Result<Url> {
    let deadline = Instant::now() + STARTING;
    loop {
        let text = super::plain(&fs::read_to_string(log).unwrap_or_default());
        let found = text.lines().filter(|line| line.contains("listening on"))
            .find_map(|line| line.split_whitespace().find(|word| word.starts_with("http://")).and_then(|url| Url::parse(url).ok()));
        if let Some(url) = found { return Ok(url); }
        if let Ok(Some(status)) = child.try_wait() {
            let said = text.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or_default().trim().to_owned();
            return Err(io::Error::other(format!("OpenCode stopped while starting ({status}){}", if said.is_empty() { String::new() } else { format!(": {said}") })));
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "OpenCode took too long to start"));
        }
        sleep(Duration::from_millis(50)).await;
    }
}

/// Starts the daemon in a process group of its own, so it outlives Stampede and an interrupt typed at Stampede.
fn detach(command: &mut Command) {
    #[cfg(unix)]
    command.process_group(0);
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW};
        command.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
}

#[cfg(unix)]
async fn terminate(pid: u32, child: Option<Child>) {
    use nix::{sys::signal::{Signal, kill}, unistd::Pid};
    if pid == 0 { return; }
    let _ = kill(Pid::from_raw(pid as i32), Signal::SIGTERM);
    let gone = async {
        match child {
            Some(mut child) => { let _ = child.wait().await; }
            None => while crate::processes::started(pid).is_some() { sleep(Duration::from_millis(50)).await },
        }
    };
    if timeout(STOPPING, gone).await.is_err() { let _ = kill(Pid::from_raw(pid as i32), Signal::SIGKILL); }
}

#[cfg(windows)]
async fn terminate(pid: u32, child: Option<Child>) {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject};
    if pid == 0 { return; }
    let _ = tokio::task::spawn_blocking(move || unsafe {
        let handle = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, 0, pid);
        if handle.is_null() { return; }
        let handle = OwnedHandle::from_raw_handle(handle);
        TerminateProcess(handle.as_raw_handle(), 1);
        WaitForSingleObject(handle.as_raw_handle(), STOPPING.as_millis() as u32);
    }).await;
    if let Some(mut child) = child { let _ = timeout(STOPPING, child.wait()).await; }
}
