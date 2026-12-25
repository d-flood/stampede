use std::{collections::HashSet, fs, io, path::{Path, PathBuf}, sync::{Arc, Mutex}, time::{SystemTime, UNIX_EPOCH}};

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Serialize;
use tokio::sync::{broadcast::error::RecvError, watch};
use uuid::Uuid;

use crate::{chats::{Chat, Chats, Lifecycle, sessions::{SessionKey, Sessions}}, config::{Agent, Config, Rig}, holder::Owner};

pub const DIR: &str = "assistants";
const HOME: &str = "home";
const DEFAULT_THREAD: &str = "General";
const TITLE_CHARS: usize = 80;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Assistant {
    pub id: String,
    pub scope: String,
    pub default_rig: String,
    pub revision: i64,
    pub threads: Vec<Thread>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Thread {
    pub id: String,
    pub title: String,
    pub default: bool,
    /// The Chat holding the Thread's conversation, once a Device has opened it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
}

pub struct Assistants {
    dir: PathBuf,
    db: Arc<Mutex<Connection>>,
    changed: watch::Sender<Arc<Vec<Assistant>>>,
    /// Holds off a second Chat for a Thread, and a Rig change, while one is opening.
    opening: tokio::sync::Mutex<()>,
    config: watch::Receiver<Arc<Config>>,
    chats: Arc<Chats>,
    sessions: Arc<Sessions>,
}

impl Assistants {
    pub async fn load(data_dir: &Path, config: watch::Receiver<Arc<Config>>, chats: Arc<Chats>, sessions: Arc<Sessions>) -> io::Result<Arc<Self>> {
        let dir = data_dir.join(DIR);
        private_dir(&dir)?;
        let db = connect(&dir.join("assistants.sqlite")).map_err(io::Error::other)?;
        let listed = read(&db).map_err(io::Error::other)?;
        let assistants = Arc::new(Self { dir, db: Arc::new(Mutex::new(db)), changed: watch::Sender::new(Arc::new(listed)), opening: Default::default(), config, chats, sessions });
        let lifecycle = assistants.chats.lifecycle();
        assistants.reconcile().await?;
        assistants.follow(lifecycle);
        Ok(assistants)
    }

    pub fn subscribe(&self) -> watch::Receiver<Arc<Vec<Assistant>>> {
        self.changed.subscribe()
    }

    pub fn list(&self) -> Arc<Vec<Assistant>> {
        self.changed.borrow().clone()
    }

    /// The Assistant whose Thread this is.
    pub fn owner(&self, thread_id: &str) -> Option<String> {
        self.thread(thread_id).map(|(assistant, _)| assistant.id)
    }

    fn thread(&self, thread_id: &str) -> Option<(Assistant, Thread)> {
        self.list().iter().find_map(|assistant| {
            let thread = assistant.threads.iter().find(|thread| thread.id == thread_id)?;
            Some((assistant.clone(), thread.clone()))
        })
    }

    /// The Thread that holds a Session, if any.
    pub fn thread_of(&self, key: &SessionKey) -> Option<String> {
        self.db.lock().unwrap().query_row("SELECT thread FROM sessions WHERE agent = ? AND store = ? AND session_id = ?",
            params![key.agent.name(), key.store, key.session_id], |row| row.get(0)).optional().unwrap_or_else(|error| { eprintln!("cannot read Threads: {error}"); None })
    }

    /// Creates the Host's Home on `rig` with its default Thread. The first Device to choose decides for the rest.
    pub async fn enable(&self, rig: &str) -> io::Result<()> {
        let rig = self.rig(rig)?.name;
        let id = new_id();
        private_dir(&self.workspace(&id))?;
        let (assistant, now) = (id.clone(), now());
        let created = self.write(move |db| {
            let created = db.execute("INSERT INTO assistants(id, scope, default_rig, created) VALUES (?, ?, ?, ?) ON CONFLICT(scope) DO NOTHING", params![assistant, HOME, rig, now])? > 0;
            if created {
                db.execute("INSERT INTO threads(id, assistant, title, is_default, created) VALUES (?, ?, ?, 1, ?)", params![new_id(), assistant, DEFAULT_THREAD, now])?;
            }
            Ok(created)
        }).await?;
        if !created { let _ = fs::remove_dir_all(self.dir.join(id)); }
        Ok(())
    }

    /// Changes the Rig new Threads start on, along with those that haven't started.
    pub async fn choose_rig(&self, id: &str, rig: &str, revision: i64) -> io::Result<()> {
        let _opening = self.opening.lock().await;
        let rig = self.rig(rig)?;
        let (assistant, name) = (id.to_owned(), rig.name.clone());
        let changed = self.write(move |db| {
            Ok(db.execute("UPDATE assistants SET default_rig = ?, revision = revision + 1 WHERE id = ? AND revision = ?", params![name, assistant, revision])? > 0)
        }).await?;
        if !changed { return Err(io::Error::other("Another Device already changed this Rig.")); }
        for chat in self.chats.owned(&Owner::Assistant(id.to_owned())) { self.chats.refit(&chat.id, &rig).await?; }
        Ok(())
    }

    pub async fn rename_rig(&self, original: String, name: String) -> io::Result<()> {
        self.write(move |db| db.execute("UPDATE assistants SET default_rig = ?, revision = revision + 1 WHERE default_rig = ?", [name, original]).map(|_| ())).await
    }

    pub async fn create_thread(&self, assistant: &str, title: &str) -> io::Result<String> {
        let title: String = title.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(TITLE_CHARS).collect();
        if title.is_empty() { return Err(io::Error::other("Name the Thread.")); }
        if !self.list().iter().any(|other| other.id == assistant) { return Err(io::Error::other("This Assistant is no longer set up.")); }
        let (id, assistant) = (new_id(), assistant.to_owned());
        let thread = id.clone();
        self.write(move |db| db.execute("INSERT INTO threads(id, assistant, title, created) VALUES (?, ?, ?, ?)", params![thread, assistant, title, now()]).map(|_| ())).await?;
        Ok(id)
    }

    /// Gives a Thread's Chat, reopening its latest Session or starting afresh, either way without starting its Agent.
    pub async fn open(&self, thread_id: &str) -> io::Result<Chat> {
        let _opening = self.opening.lock().await;
        let (assistant, thread) = self.thread(thread_id).ok_or_else(|| io::Error::other("That Thread no longer exists."))?;
        if let Some(id) = &thread.chat_id {
            if let Some(chat) = self.chats.session_chat(id) { return Ok(chat); }
            self.chats.end(id);
        }
        let owner = Owner::Assistant(assistant.id.clone());
        let chat = match self.latest_session(thread_id)? {
            Some(key) => self.sessions.open(key, owner, None, Arc::clone(&self.chats)).await?,
            None => {
                let rig = self.rig(&assistant.default_rig)?;
                let workspace = self.workspace(&assistant.id);
                private_dir(&workspace)?;
                self.chats.create_dormant(owner, &workspace, &rig).await?
            }
        };
        self.bind(thread_id, &chat.id).await?;
        Ok(chat)
    }

    fn rig(&self, name: &str) -> io::Result<Rig> {
        self.config.borrow().rigs.iter().find(|rig| rig.name == name).cloned()
            .ok_or_else(|| io::Error::other(format!("The Rig {name} is no longer configured. Choose another Rig.")))
    }

    fn workspace(&self, assistant: &str) -> PathBuf {
        self.dir.join(assistant).join("workspace")
    }

    fn latest_session(&self, thread: &str) -> io::Result<Option<SessionKey>> {
        let latest: Option<(String, String, String)> = self.db.lock().unwrap()
            .query_row("SELECT agent, store, session_id FROM sessions WHERE thread = ? ORDER BY position DESC LIMIT 1", [thread], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .optional().map_err(io::Error::other)?;
        Ok(latest.and_then(|(agent, store, session_id)| {
            Some(SessionKey { agent: Agent::ALL.into_iter().find(|other| other.name() == agent)?, store, session_id })
        }))
    }

    async fn bind(&self, thread: &str, chat: &str) -> io::Result<()> {
        let (thread, chat) = (thread.to_owned(), chat.to_owned());
        self.write(move |db| db.execute("UPDATE threads SET chat = ? WHERE id = ?", [chat, thread]).map(|_| ())).await
    }

    /// Appends the Session a Thread's Chat is on to those the Thread has held.
    async fn link(&self, chat: &Chat) -> io::Result<()> {
        let Some(key) = chat.session_key() else { return Ok(()) };
        let id = chat.id.clone();
        self.write(move |db| {
            db.execute("
                INSERT INTO sessions(thread, position, agent, store, session_id)
                SELECT id, (SELECT COALESCE(MAX(position), 0) + 1 FROM sessions WHERE thread = threads.id), ?1, ?2, ?3 FROM threads WHERE chat = ?4
                ON CONFLICT(agent, store, session_id) DO UPDATE SET thread = excluded.thread, position = excluded.position",
                params![key.agent.name(), key.store, key.session_id, id]).map(|_| ())
        }).await
    }

    /// Links the Sessions of restored Chats, and ends any Chat no Thread claims.
    async fn reconcile(&self) -> io::Result<()> {
        let assistants = self.list();
        let bound: HashSet<&str> = assistants.iter().flat_map(|assistant| &assistant.threads).filter_map(|thread| thread.chat_id.as_deref()).collect();
        for chat in self.chats.list().into_iter().filter(|chat| matches!(chat.owner, Owner::Assistant(_))) {
            if bound.contains(chat.id.as_str()) { self.link(&chat).await?; } else { self.chats.end(&chat.id); }
        }
        Ok(())
    }

    fn follow(self: &Arc<Self>, mut lifecycle: tokio::sync::broadcast::Receiver<Lifecycle>) {
        let assistants = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                let linked = match lifecycle.recv().await {
                    Ok(Lifecycle::Session(id, _)) => match assistants.chats.session_chat(&id) {
                        Some(chat) if matches!(chat.owner, Owner::Assistant(_)) => assistants.link(&chat).await,
                        _ => Ok(()),
                    },
                    Ok(_) => Ok(()),
                    Err(RecvError::Lagged(_)) => {
                        let _opening = assistants.opening.lock().await;
                        assistants.reconcile().await
                    }
                    Err(RecvError::Closed) => break,
                };
                if let Err(error) = linked { eprintln!("cannot record a Thread's Session: {error}"); }
            }
        });
    }

    /// Commits `change`, then tells every Device.
    async fn write<T: Send + 'static>(&self, change: impl FnOnce(&Transaction) -> rusqlite::Result<T> + Send + 'static) -> io::Result<T> {
        let (db, changed) = (Arc::clone(&self.db), self.changed.clone());
        tokio::task::spawn_blocking(move || {
            let mut db = db.lock().unwrap();
            let transaction = db.transaction()?;
            let result = change(&transaction)?;
            transaction.commit()?;
            let listed = read(&db)?;
            changed.send_if_modified(|current| {
                let differs = **current != listed;
                if differs { *current = Arc::new(listed); }
                differs
            });
            Ok(result)
        }).await.map_err(io::Error::other)?.map_err(|error: rusqlite::Error| io::Error::other(error))
    }
}

fn connect(path: &Path) -> rusqlite::Result<Connection> {
    let mut db = Connection::open(path)?;
    db.pragma_update(None, "journal_mode", "WAL")?;
    db.pragma_update(None, "foreign_keys", "ON")?;
    db.busy_timeout(std::time::Duration::from_secs(5))?;
    let version: i32 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 0 {
        let transaction = db.transaction()?;
        transaction.execute_batch("
            CREATE TABLE assistants (
                id TEXT PRIMARY KEY, scope TEXT NOT NULL UNIQUE, default_rig TEXT NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1, revision INTEGER NOT NULL DEFAULT 1, created INTEGER NOT NULL
            );
            CREATE TABLE threads (
                id TEXT PRIMARY KEY, assistant TEXT NOT NULL REFERENCES assistants(id), title TEXT NOT NULL,
                is_default INTEGER NOT NULL DEFAULT 0, temporary INTEGER NOT NULL DEFAULT 0, target_project TEXT,
                chat TEXT UNIQUE, created INTEGER NOT NULL
            );
            CREATE UNIQUE INDEX default_thread ON threads(assistant) WHERE is_default = 1;
            CREATE TABLE sessions (
                thread TEXT NOT NULL REFERENCES threads(id), position INTEGER NOT NULL,
                agent TEXT NOT NULL, store TEXT NOT NULL, session_id TEXT NOT NULL,
                PRIMARY KEY (thread, position), UNIQUE (agent, store, session_id)
            );
            PRAGMA user_version = 1;")?;
        transaction.commit()?;
    }
    Ok(db)
}

fn read(db: &Connection) -> rusqlite::Result<Vec<Assistant>> {
    let mut assistants = db.prepare("SELECT id, scope, default_rig, revision FROM assistants WHERE enabled = 1 ORDER BY created")?;
    let mut threads = db.prepare("SELECT id, title, is_default, chat FROM threads WHERE assistant = ? AND temporary = 0 ORDER BY is_default DESC, created, rowid")?;
    let assistants = assistants.query_map([], |row| Ok(Assistant { id: row.get(0)?, scope: row.get(1)?, default_rig: row.get(2)?, revision: row.get(3)?, threads: Vec::new() }))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    assistants.into_iter().map(|assistant| {
        let threads = threads.query_map([&assistant.id], |row| Ok(Thread { id: row.get(0)?, title: row.get(1)?, default: row.get(2)?, chat_id: row.get(3)? }))?.collect::<rusqlite::Result<_>>()?;
        Ok(Assistant { threads, ..assistant })
    }).collect()
}

pub(crate) fn private_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

pub(crate) fn new_id() -> String {
    format!("{:016x}", Uuid::new_v4().as_u64_pair().1)
}

pub(crate) fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_millis() as i64)
}
