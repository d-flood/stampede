use std::{collections::HashSet, fs, io, path::{Path, PathBuf}, sync::{Arc, Mutex, OnceLock}, time::{SystemTime, UNIX_EPOCH}};

use rusqlite::{Connection, OptionalExtension, Row, Transaction, params, types::Type};
use serde::Serialize;
use tokio::sync::{broadcast::error::RecvError, watch};
use uuid::Uuid;

use crate::{chats::{self, AnsweredQuestions, Chat, Chats, Item, Lifecycle, sessions::{Proof, SessionKey, Sessions}}, config::{Agent, Config, Rig}, holder::Owner, terminals::Terminals};

pub mod briefing;
pub mod calls;
pub mod consolidation;
pub mod continuity;
mod coordination;
pub mod copies;
pub mod credentials;
pub mod directions;
pub mod drafts;
pub mod home;
pub mod host_programs;
pub mod identity;
pub mod integrations;
pub mod linked;
mod learning;
pub mod meaning;
pub mod memory;
mod recall;
pub mod retire;
pub mod runtimes;
pub mod scope;
pub mod servers;
pub mod summaries;

use coordination::Roster;
use directions::Rule;
use linked::Linked;
use summaries::Summary;
use scope::{Copied, Excluded};

pub const DIR: &str = "assistants";
const HOME: &str = "home";
const WORKSPACE: &str = "workspace";
const TEMPORARIES: &str = "temporary";
const DEFAULT_THREAD: &str = "General";
const TITLE_CHARS: usize = 80;
/// Why a Temporary Thread may not reach what lasts beyond it.
pub(crate) const TEMPORARY: &str = "This is a Temporary Thread, so it can't look back at earlier work or memories, and all it can offer to keep is a reminder of the user's or a new Linked Chat. The user can ask in an ordinary Thread instead.";
const BUSY: &str = "This Thread is still working or has queued messages. Wait for it to finish, or stop it first.";

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Assistant {
    pub id: String,
    pub scope: String,
    pub default_rig: String,
    pub revision: i64,
    pub threads: Vec<Thread>,
    /// The Projects the user keeps from it.
    pub excluded: Vec<Excluded>,
    /// Moves on with every change to `excluded`, so whatever was read before one can be told apart.
    pub scope_revision: i64,
    /// Moves on with every change to a Chat draft.
    pub drafted: i64,
    /// Moves on with every change to its integrations.
    pub integrated: i64,
    /// How many integration proposals wait for the user's decision.
    pub proposals: i64,
    /// Moves on with every change to what it is or knows.
    pub taught: i64,
    /// How many proposed changes to what it is wait for the user's decision.
    pub identity_proposals: i64,
    /// Moves on with whatever its memory consolidation does or waits for.
    pub consolidated: i64,
    /// How many changes to its memories that consolidation suggested wait for the user's decision.
    pub suggestions: i64,
    /// The revision of the user's consent to consolidation, while it stands.
    #[serde(skip)]
    pub consent: Option<i64>,
    /// How many of its Linked Chats may be at work at once.
    pub linked_limit: usize,
    /// The model the user turned on recall by meaning with.
    #[serde(skip)]
    pub meaning: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Thread {
    pub id: String,
    pub title: String,
    pub default: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rig: Option<String>,
    #[serde(skip)]
    fresh: bool,
    #[serde(skip)]
    reviewed: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub continuity_problem: Option<String>,
    /// It neither draws on nor adds to what the Assistant remembers, from its creation on.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub temporary: bool,
    /// The Chat holding the Thread's conversation, once a Device has opened it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
    /// Every Session it has held, oldest first.
    pub sessions: Vec<Link>,
    /// How its Chat's Session begins, until the Agent gives that an identity to list it by.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub began: Option<Began>,
    /// The excluded Projects whose material its messages may still hold.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub copied: Vec<Copied>,
    /// The Project Chats it started or queued, oldest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub linked: Vec<Linked>,
    /// The summaries it owes the user once some of those settle.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub summaries: Vec<Summary>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Link {
    pub key: SessionKey,
    /// Absent for a Thread's first Session and for one its Agent began itself, as when the user clears the conversation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub began: Option<Began>,
}

/// What the user chose to carry into a Thread's next Session.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Began {
    Clean,
    Handoff,
}

impl Began {
    fn name(self) -> &'static str {
        match self {
            Began::Clean => "clean",
            Began::Handoff => "handoff",
        }
    }

    fn named(name: Option<String>) -> Option<Self> {
        [Began::Clean, Began::Handoff].into_iter().find(|began| name.as_deref() == Some(began.name()))
    }
}

pub struct Assistants {
    dir: PathBuf,
    db: Arc<Mutex<Connection>>,
    changed: watch::Sender<Arc<Roster>>,
    /// Holds off a second Chat for a Thread, and a Rig change, while one is opening.
    opening: tokio::sync::Mutex<()>,
    /// Lets one caller at a time decide which queued Linked Chats start.
    admitting: tokio::sync::Mutex<()>,
    /// Orders what the user and an Assistant send Linked Chats, so neither slips past a change of who directs one.
    directing: tokio::sync::Mutex<()>,
    /// Whether an Automation still stands as it was approved.
    rules: OnceLock<Box<dyn Fn(&Rule) -> bool + Send + Sync>>,
    config: watch::Receiver<Arc<Config>>,
    chats: Arc<Chats>,
    sessions: Arc<Sessions>,
    terminals: Arc<Terminals>,
    servers: servers::Servers,
    meaning: meaning::Meaning,
}

impl Assistants {
    pub async fn load(data_dir: &Path, config: watch::Receiver<Arc<Config>>, chats: Arc<Chats>, sessions: Arc<Sessions>, terminals: Arc<Terminals>) -> io::Result<Arc<Self>> {
        let dir = data_dir.join(DIR);
        private_dir(&dir)?;
        // Sessions are matched to Home by their canonical directory.
        #[cfg(windows)]
        let dir = crate::paths::canonicalize(dir)?;
        let db = connect(&dir.join("assistants.sqlite")).map_err(io::Error::other)?;
        let listed = read(&db).map_err(io::Error::other)?;
        let assistants = Arc::new(Self { dir, db: Arc::new(Mutex::new(db)), changed: watch::Sender::new(Arc::new(listed)), opening: Default::default(), admitting: Default::default(), directing: Default::default(), rules: OnceLock::new(), config, chats, sessions, terminals, servers: Default::default(), meaning: Default::default() });
        let lifecycle = assistants.chats.lifecycle();
        assistants.reconcile().await?;
        assistants.follow(lifecycle);
        assistants.follow_linked().await?;
        assistants.follow_meaning();
        assistants.resume_setups()?;
        for assistant in assistants.list().iter() { assistants.mirror(&assistant.id).await; }
        let sweeper = Arc::clone(&assistants);
        tokio::spawn(async move { sweeper.sweep().await });
        Ok(assistants)
    }

    /// Lets Automations send Linked Chats messages, each only while `stands` says its rule does.
    pub fn follow_rules(self: &Arc<Self>, stands: impl Fn(&Rule) -> bool + Send + Sync + 'static) {
        let _ = self.rules.set(Box::new(stands));
        let assistants = Arc::clone(self);
        tokio::spawn(async move { assistants.admit_or_log().await });
    }

    pub fn subscribe(&self) -> watch::Receiver<Arc<Roster>> {
        self.changed.subscribe()
    }

    pub fn list(&self) -> Arc<Vec<Assistant>> {
        Arc::clone(&self.changed.borrow().assistants)
    }

    pub fn roster(&self) -> Arc<Roster> {
        self.changed.borrow().clone()
    }

    /// The Assistant whose Thread this is.
    pub fn owner(&self, thread_id: &str) -> Option<String> {
        self.thread(thread_id).map(|(assistant, _)| assistant.id)
    }

    pub fn home(&self) -> Option<Assistant> {
        self.list().first().cloned()
    }

    fn host(&self) -> &str {
        self.sessions.host()
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The Thread whose conversation a Chat holds, and its Assistant.
    pub fn holding(&self, chat_id: &str) -> Option<(Assistant, Thread)> {
        self.having(|thread| thread.chat_id.as_deref() == Some(chat_id))
    }

    pub fn thread(&self, thread_id: &str) -> Option<(Assistant, Thread)> {
        self.having(|thread| thread.id == thread_id)
    }

    fn having(&self, is: impl Fn(&Thread) -> bool) -> Option<(Assistant, Thread)> {
        self.list().iter().find_map(|assistant| {
            let thread = assistant.threads.iter().find(|thread| is(thread))?;
            Some((assistant.clone(), thread.clone()))
        })
    }

    /// The Thread that holds a Session, if any.
    pub fn thread_of(&self, key: &SessionKey) -> Option<String> {
        self.db.lock().unwrap().query_row("SELECT s.thread FROM sessions s JOIN threads t ON t.id = s.thread WHERE s.agent = ? AND s.store = ? AND s.session_id = ? AND t.removed IS NULL",
            params![key.agent.name(), key.store, key.session_id], |row| row.get(0)).optional().unwrap_or_else(|error| { eprintln!("cannot read Threads: {error}"); None })
    }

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

    /// Changes General’s Rig and the default for new Threads.
    pub async fn choose_rig(&self, id: &str, rig: &str, revision: i64) -> io::Result<()> {
        let _opening = self.opening.lock().await;
        let rig = self.rig(rig)?;
        let (assistant, name) = (id.to_owned(), rig.name.clone());
        let changed = self.write(move |db| {
            Ok(db.execute("UPDATE assistants SET default_rig = ?, revision = revision + 1 WHERE id = ? AND revision = ?", params![name, assistant, revision])? > 0)
        }).await?;
        if !changed { return Err(io::Error::other("Another Device already changed this Rig.")); }
        if let Some(chat) = self.home().and_then(|home| home.threads.into_iter().find(|thread| thread.default)?.chat_id) {
            self.chats.refit(&chat, &rig).await?;
        }
        Ok(())
    }

    pub async fn rename_rig(&self, original: String, name: String) -> io::Result<()> {
        self.write(move |db| {
            db.execute("UPDATE OR REPLACE integration_uses SET rig = ? WHERE rig = ?", [&name, &original])?;
            db.execute("UPDATE linked_chats SET rig = ? WHERE rig = ?", [&name, &original])?;
            db.execute("UPDATE threads SET rig = ? WHERE rig = ?", [&name, &original])?;
            consolidation::rename_rig(db, &original, &name)?;
            db.execute("UPDATE assistants SET default_rig = ?, revision = revision + 1 WHERE default_rig = ?", [name, original]).map(|_| ())
        }).await
    }

    pub async fn create_thread(&self, assistant: &str, title: &str, rig: Option<&str>, temporary: bool) -> io::Result<String> {
        let title: String = title.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(TITLE_CHARS).collect();
        if title.is_empty() { return Err(io::Error::other("Name the Thread.")); }
        let home = self.home().filter(|home| home.id == assistant).ok_or_else(|| io::Error::other("Home is no longer set up."))?;
        let rig = self.rig(rig.unwrap_or(&home.default_rig))?.name;
        let (id, assistant) = (new_id(), assistant.to_owned());
        let thread = id.clone();
        self.write(move |db| db.execute("INSERT INTO threads(id, assistant, title, rig, temporary, created) VALUES (?, ?, ?, ?, ?, ?)", params![thread, assistant, title, rig, temporary, now()]).map(|_| ())).await?;
        Ok(id)
    }

    /// Gives a Thread's Chat, reopening its latest Session or starting afresh, either way without starting its Agent.
    pub async fn open(&self, thread_id: &str) -> io::Result<Chat> {
        let _opening = self.opening.lock().await;
        let (assistant, thread) = self.thread(thread_id).ok_or_else(|| io::Error::other(self.missing(thread_id)))?;
        if let Some(id) = &thread.chat_id {
            if let Some(chat) = self.chats.session_chat(id) { return Ok(chat); }
            self.chats.end(id);
        }
        let owner = Owner::Assistant(assistant.id.clone());
        let workspace = self.directory(&assistant.id, &thread);
        private_dir(&workspace)?;
        let chat = match thread.sessions.last().filter(|_| !thread.fresh) {
            Some(link) => match self.sessions.open(link.key.clone(), owner.clone(), None, Arc::clone(&self.chats)).await {
                Ok(chat) => chat,
                Err(error) if thread.default && matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::Unsupported) => {
                    let chat = self.chats.create_dormant(owner, &workspace, &self.rig(&assistant.default_rig)?).await?;
                    let items = self.sessions.stored(&link.key, false).await.unwrap_or_default();
                    if let Err(error) = self.recover_general(&thread.id, &chat.id, items).await {
                        self.chats.end(&chat.id);
                        return Err(error);
                    }
                    return Ok(chat);
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(io::Error::other("Its last Session’s history is gone, so that Session can’t resume.")),
                Err(error) => return Err(error),
            },
            None => self.chats.create_dormant(owner, &workspace, &self.rig(thread.rig.as_ref().unwrap_or(&assistant.default_rig))?).await?,
        };
        self.bind(thread_id, &chat, None).await?;
        Ok(chat)
    }

    /// Replaces a Thread's Chat with one on `rig` in a new Session, which gets `handoff` as its first message and nothing else of the Thread.
    /// The Thread keeps the Chat it has, named by `from`, unless the new one starts.
    pub async fn renew(&self, thread_id: &str, from: Option<&str>, rig: &str, handoff: Option<&str>, revision: Option<i64>) -> io::Result<()> {
        let _opening = self.opening.lock().await;
        let (assistant, thread) = self.thread(thread_id).ok_or_else(|| io::Error::other(self.missing(thread_id)))?;
        if thread.default {
            if revision != Some(assistant.revision) { return Err(io::Error::other("General’s default Rig changed. Review it, then try again.")); }
            if handoff.is_some() { return Err(io::Error::other("Start General with a clean Session.")); }
        }
        if thread.chat_id.as_deref() != from { return Err(io::Error::other("This Thread changed on another Device. Review it, then try again.")); }
        if handoff.is_some_and(|text| text.trim().is_empty()) { return Err(io::Error::other("Write the Handoff first.")); }
        let rig = self.rig(rig)?;
        if from.is_some_and(|id| !self.chats.idle(id)) { return Err(io::Error::other(BUSY)); }
        let workspace = self.directory(&assistant.id, &thread);
        private_dir(&workspace)?;
        let owner = Owner::Assistant(assistant.id);
        let chat = if thread.default {
            self.chats.create_dormant(owner, &workspace, &rig).await?
        } else {
            self.chats.create_ready(owner, &workspace, &rig).await?
        };
        let replaced = async {
            if let Some(id) = from {
                self.link_open(id).await?;
                if !self.chats.close_idle(id) { return Err(io::Error::other(BUSY)); }
            }
            self.bind(thread_id, &chat, Some(if handoff.is_some() { Began::Handoff } else { Began::Clean })).await
        }.await;
        if let Err(error) = replaced {
            self.chats.end(&chat.id);
            return Err(error);
        }
        if let Some(text) = handoff { self.chats.send(&chat.id, text, false, &[]); }
        Ok(())
    }

    /// Stops a Thread's Chat. The Thread keeps its Sessions, and opening it again resumes the last.
    pub async fn close(&self, chat_id: &str) -> io::Result<()> {
        let linked = self.link_open(chat_id).await;
        self.chats.close(chat_id);
        linked
    }

    /// The page of an earlier Session of a Thread that ends at `before`, or its latest, and where that page starts.
    pub async fn earlier(&self, thread_id: &str, key: &SessionKey, before: Option<usize>) -> io::Result<(usize, Vec<Item>, Vec<AnsweredQuestions>)> {
        let (_, thread) = self.thread(thread_id).ok_or_else(|| io::Error::other(self.missing(thread_id)))?;
        if !thread.sessions.iter().any(|link| link.key == *key) { return Err(io::Error::other("That Session isn't one of this Thread's.")); }
        let (items, answered) = self.sessions.history(key).await?;
        let (start, items) = tokio::task::spawn_blocking(move || chats::session_page(items, before)).await.map_err(io::Error::other)?;
        Ok((start, items, answered))
    }

    pub fn rig(&self, name: &str) -> io::Result<Rig> {
        self.config.borrow().rigs.iter().find(|rig| rig.name == name).cloned()
            .ok_or_else(|| io::Error::other(format!("The Rig {name} is no longer configured. Choose another Rig.")))
    }

    fn workspace(&self, assistant: &str) -> PathBuf {
        self.dir.join(assistant).join(WORKSPACE)
    }

    /// Where a Thread's Agents work. A Temporary Thread has its own place, as some Agents keep notes on each directory they work in.
    fn directory(&self, assistant: &str, thread: &Thread) -> PathBuf {
        if thread.temporary { self.dir.join(assistant).join(TEMPORARIES).join(&thread.id) } else { self.workspace(assistant) }
    }

    // OpenCode shares tool registrations within a directory.
    pub fn errand_directory(&self, assistant: &str, errand: &chats::errand::Errand) -> io::Result<PathBuf> {
        let directory = self.dir.join(assistant).join(TEMPORARIES).join(if errand.alone { "consolidation" } else { "automations" });
        private_dir(&directory)?;
        Ok(directory)
    }

    async fn bind(&self, thread: &str, chat: &Chat, began: Option<Began>) -> io::Result<()> {
        let (thread, rig, chat) = (thread.to_owned(), chat.rig.clone(), chat.id.clone());
        self.write(move |db| {
            if let Some(began) = began {
                // A Handoff can repeat what the Session that wrote it was supplied.
                if began == Began::Handoff {
                    db.execute("INSERT OR IGNORE INTO evidence(thread, epoch, project, path) SELECT e.thread, t.epoch + 1, e.project, e.path FROM evidence e JOIN threads t ON t.id = e.thread AND t.epoch = e.epoch WHERE t.id = ?", [&thread])?;
                }
                db.execute("UPDATE assistants SET default_rig = ?, revision = revision + 1 WHERE id = (SELECT assistant FROM threads WHERE id = ? AND is_default)", [&rig, &thread])?;
                db.execute("UPDATE threads SET epoch = epoch + 1, reviewed = NULL, continuity_problem = NULL WHERE id = ?", [&thread])?;
            } else {
                db.execute("UPDATE threads SET epoch = COALESCE((SELECT epoch FROM sessions WHERE thread = ?1 ORDER BY position DESC LIMIT 1), epoch) WHERE id = ?1 AND NOT is_default", [&thread])?;
            }
            db.execute("UPDATE threads SET chat = ?, began = COALESCE(?, CASE WHEN is_default THEN began END), rig = CASE WHEN NOT is_default THEN ? END WHERE id = ?", params![chat, began.map(Began::name), rig, thread]).map(|_| ())
        }).await
    }

    /// Puts the Session a Thread's Chat is on last among those the Thread has held.
    async fn link(&self, chat: &Chat) -> io::Result<()> {
        let Some(key) = chat.session_key() else { return Ok(()) };
        // Some Agents name a Session at launch, yet keep nothing to reopen until its first message.
        if self.chats.unused(&chat.id) { return Ok(()); }
        let held = |thread: &Thread| thread.chat_id.as_ref() == Some(&chat.id) && thread.sessions.last().is_some_and(|last| last.key == key);
        if self.list().iter().flat_map(|assistant| &assistant.threads).any(held) { return Ok(()); }
        let id = chat.id.clone();
        self.write(move |db| {
            let thread: Option<(String, Option<String>)> = db.query_row("SELECT id, began FROM threads WHERE chat = ?", [&id], |row| Ok((row.get(0)?, row.get(1)?))).optional()?;
            let Some((thread, began)) = thread else { return Ok(()) };
            if links(db, &thread)?.last().is_some_and(|last| last.key == key) { return Ok(()); }
            db.execute("
                INSERT INTO sessions(thread, position, agent, store, session_id, began, epoch)
                VALUES (?1, (SELECT COALESCE(MAX(position), 0) + 1 FROM sessions WHERE thread = ?1), ?2, ?3, ?4, ?5, (SELECT epoch FROM threads WHERE id = ?1))
                ON CONFLICT(agent, store, session_id) DO UPDATE SET thread = excluded.thread, position = excluded.position, began = excluded.began, epoch = excluded.epoch",
                params![thread, key.agent.name(), key.store, key.session_id, began])?;
            db.execute("UPDATE threads SET began = NULL, continuity_problem = NULL WHERE id = ?", [thread]).map(|_| ())
        }).await
    }

    async fn link_open(&self, chat_id: &str) -> io::Result<()> {
        match self.chats.session_chat(chat_id) {
            Some(chat) if matches!(chat.owner, Owner::Assistant(_)) => self.link(&chat).await,
            _ => Ok(()),
        }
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
                    Ok(Lifecycle::Session(id, _) | Lifecycle::Status(id, _)) => match assistants.link_open(&id).await {
                        Ok(()) => assistants.follow_source(&id).await,
                        failed => failed,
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
        tokio::task::spawn_blocking(move || commit(&db, &changed, change)).await.map_err(io::Error::other)?.map_err(|error: rusqlite::Error| io::Error::other(error))
    }
}

fn commit<T, E: From<rusqlite::Error>>(db: &Mutex<Connection>, changed: &watch::Sender<Arc<Roster>>, change: impl FnOnce(&Transaction) -> Result<T, E>) -> Result<T, E> {
    let mut db = db.lock().unwrap();
    let transaction = db.transaction()?;
    let result = change(&transaction)?;
    transaction.commit()?;
    publish(&db, changed)?;
    Ok(result)
}

fn publish(db: &Connection, changed: &watch::Sender<Arc<Roster>>) -> rusqlite::Result<()> {
    let listed = read(db)?;
    changed.send_if_modified(|current| {
        let differs = **current != listed;
        if differs { *current = Arc::new(listed); }
        differs
    });
    Ok(())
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
                is_default INTEGER NOT NULL DEFAULT 0, temporary INTEGER NOT NULL DEFAULT 0,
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
    if version < 2 {
        let transaction = db.transaction()?;
        transaction.execute_batch("
            ALTER TABLE threads ADD COLUMN began TEXT;
            ALTER TABLE sessions ADD COLUMN began TEXT;
            PRAGMA user_version = 2;")?;
        transaction.commit()?;
    }
    if version < 3 {
        let transaction = db.transaction()?;
        // A Thread's `epoch` counts the Sessions the user started in it, and `evidence` what each was supplied.
        transaction.execute_batch("
            ALTER TABLE assistants ADD COLUMN scope_revision INTEGER NOT NULL DEFAULT 0;
            ALTER TABLE assistants ADD COLUMN drafted INTEGER NOT NULL DEFAULT 0;
            ALTER TABLE threads ADD COLUMN epoch INTEGER NOT NULL DEFAULT 0;
            CREATE TABLE exclusions (
                assistant TEXT NOT NULL REFERENCES assistants(id), project TEXT NOT NULL, path TEXT NOT NULL,
                PRIMARY KEY (assistant, project)
            );
            CREATE TABLE evidence (
                thread TEXT NOT NULL REFERENCES threads(id), epoch INTEGER NOT NULL, project TEXT NOT NULL, path TEXT NOT NULL,
                PRIMARY KEY (thread, epoch, project, path)
            ) WITHOUT ROWID;
            CREATE TABLE sources (id TEXT PRIMARY KEY, chat TEXT, agent TEXT, store TEXT, session_id TEXT);
            CREATE INDEX unnamed_sources ON sources(chat) WHERE session_id IS NULL;
            CREATE TABLE drafts (
                id TEXT PRIMARY KEY, thread TEXT NOT NULL REFERENCES threads(id), project TEXT NOT NULL, path TEXT NOT NULL,
                title TEXT NOT NULL, text TEXT NOT NULL, status TEXT NOT NULL, chat TEXT, created INTEGER NOT NULL
            );
            PRAGMA user_version = 3;")?;
        transaction.commit()?;
    }
    if version < 4 {
        let transaction = db.transaction()?;
        transaction.execute_batch(integrations::TABLES)?;
        transaction.pragma_update(None, "user_version", 4)?;
        transaction.commit()?;
    }
    if version < 5 {
        let transaction = db.transaction()?;
        transaction.execute_batch(servers::TABLES)?;
        transaction.pragma_update(None, "user_version", 5)?;
        transaction.commit()?;
    }
    if version < 6 {
        let transaction = db.transaction()?;
        transaction.execute_batch(runtimes::TABLES)?;
        transaction.execute_batch(credentials::TABLES)?;
        transaction.pragma_update(None, "user_version", 6)?;
        transaction.commit()?;
    }
    if version < 7 {
        let transaction = db.transaction()?;
        transaction.execute_batch(memory::TABLES)?;
        transaction.execute_batch(identity::TABLES)?;
        transaction.pragma_update(None, "user_version", 7)?;
        transaction.commit()?;
    }
    if version < 8 {
        let transaction = db.transaction()?;
        transaction.execute_batch("ALTER TABLE sessions ADD COLUMN epoch INTEGER;")?;
        transaction.execute_batch(memory::PROVENANCE)?;
        transaction.pragma_update(None, "user_version", 8)?;
        transaction.commit()?;
    }
    if version < 9 {
        let transaction = db.transaction()?;
        transaction.execute_batch(servers::PREVIOUS)?;
        transaction.pragma_update(None, "user_version", 9)?;
        transaction.commit()?;
    }
    if version < 10 {
        let transaction = db.transaction()?;
        transaction.execute_batch("ALTER TABLE assistants ADD COLUMN meaning TEXT;")?;
        transaction.pragma_update(None, "user_version", 10)?;
        transaction.commit()?;
    }
    if version < 11 {
        let transaction = db.transaction()?;
        transaction.execute_batch("ALTER TABLE drafts ADD COLUMN proof TEXT;")?;
        transaction.pragma_update(None, "user_version", 11)?;
        transaction.commit()?;
    }
    if version < 12 {
        let transaction = db.transaction()?;
        transaction.execute_batch(linked::TABLES)?;
        transaction.pragma_update(None, "user_version", 12)?;
        transaction.commit()?;
    }
    if version < 13 {
        let transaction = db.transaction()?;
        transaction.execute_batch(consolidation::TABLES)?;
        transaction.pragma_update(None, "user_version", 13)?;
        transaction.commit()?;
    }
    if version < 14 {
        let transaction = db.transaction()?;
        transaction.execute_batch(directions::TABLES)?;
        transaction.execute_batch(summaries::TABLES)?;
        transaction.pragma_update(None, "user_version", 14)?;
        transaction.commit()?;
    }
    if version < 15 {
        let transaction = db.transaction()?;
        transaction.execute_batch(retire::TABLES)?;
        transaction.pragma_update(None, "user_version", 15)?;
        transaction.commit()?;
    }
    if version < 16 {
        let transaction = db.transaction()?;
        transaction.execute_batch("ALTER TABLE integration_revisions ADD COLUMN credential_generation INTEGER NOT NULL DEFAULT 1;")?;
        transaction.pragma_update(None, "user_version", 16)?;
        transaction.commit()?;
    }
    if version < 17 {
        let transaction = db.transaction()?;
        transaction.execute_batch("ALTER TABLE forgotten_evidence ADD COLUMN automatic_only INTEGER NOT NULL DEFAULT 0;")?;
        transaction.pragma_update(None, "user_version", 17)?;
        transaction.commit()?;
    }
    if version < 18 {
        let transaction = db.transaction()?;
        transaction.execute_batch("
            ALTER TABLE exclusions ADD COLUMN repository TEXT;
            CREATE TABLE excluded_worktrees (
                assistant TEXT NOT NULL, source TEXT NOT NULL, project TEXT NOT NULL, path TEXT NOT NULL,
                PRIMARY KEY (assistant, source, project),
                FOREIGN KEY (assistant, source) REFERENCES exclusions(assistant, project) ON DELETE CASCADE
            );
            CREATE VIEW excluded_roots AS
                SELECT assistant, project AS source, project, path FROM exclusions
                UNION ALL SELECT assistant, source, project, path FROM excluded_worktrees;
            PRAGMA user_version = 18;")?;
        transaction.commit()?;
    }
    if version < 19 {
        db.pragma_update(None, "foreign_keys", "OFF")?;
        let transaction = db.transaction()?;
        transaction.execute_batch(coordination::TABLES)?;
        transaction.pragma_update(None, "user_version", 19)?;
        transaction.commit()?;
        db.pragma_update(None, "foreign_keys", "ON")?;
    }
    if version < 20 {
        let transaction = db.transaction()?;
        transaction.execute_batch("
            ALTER TABLE threads ADD COLUMN rig TEXT;
            ALTER TABLE threads ADD COLUMN reviewed TEXT;
            ALTER TABLE threads ADD COLUMN continuity_problem TEXT;
            UPDATE threads SET rig = (SELECT default_rig FROM assistants WHERE id = assistant) WHERE NOT is_default;
            CREATE TABLE continuity (
                thread TEXT NOT NULL REFERENCES threads(id), epoch INTEGER NOT NULL, summary TEXT NOT NULL, created INTEGER NOT NULL,
                PRIMARY KEY (thread, epoch)
            );
            PRAGMA user_version = 20;")?;
        transaction.commit()?;
    }
    Ok(db)
}

fn links(db: &Connection, thread: &str) -> rusqlite::Result<Vec<Link>> {
    let mut links = db.prepare_cached("SELECT agent, store, session_id, began FROM sessions WHERE thread = ? ORDER BY position")?;
    let rows = links.query_map([thread], |row| Ok(session(row)?.zip(Some(Began::named(row.get(3)?))).map(|(key, began)| Link { key, began })))?;
    rows.filter_map(Result::transpose).collect()
}

/// The Session a row's first three columns name, unless this Stampede doesn't know its Agent.
fn session(row: &Row) -> rusqlite::Result<Option<SessionKey>> {
    let agent: String = row.get(0)?;
    let agent = Agent::ALL.into_iter().find(|other| other.name() == agent);
    agent.map(|agent| Ok(SessionKey { agent, store: row.get(1)?, session_id: row.get(2)? })).transpose()
}

fn stored_proof(row: &Row, column: usize) -> rusqlite::Result<Option<Proof>> {
    row.get::<_, Option<String>>(column)?.map(|text| serde_json::from_str(&text)).transpose()
        .map_err(|error| rusqlite::Error::FromSqlConversionFailure(column, Type::Text, Box::new(error)))
}

fn proof_text(proof: &Proof) -> String {
    serde_json::to_string(proof).expect("a proof serializes to JSON")
}

fn read(db: &Connection) -> rusqlite::Result<Roster> {
    let mut assistants = db.prepare("SELECT id, scope, default_rig, revision, scope_revision, drafted, integrated, taught, meaning, consolidated FROM assistants WHERE enabled = 1 AND scope = 'home'")?;
    let mut threads = db.prepare("SELECT id, title, is_default, chat, began, temporary, rig,
        is_default AND epoch > COALESCE((SELECT s.epoch FROM sessions s WHERE s.thread = t.id ORDER BY s.position DESC LIMIT 1), 0), reviewed, continuity_problem
        FROM threads t WHERE assistant = ? AND removed IS NULL ORDER BY is_default DESC, created, rowid")?;
    let assistants = assistants.query_map([], |row| Ok(Assistant { id: row.get(0)?, scope: row.get(1)?, default_rig: row.get(2)?, revision: row.get(3)?, scope_revision: row.get(4)?, drafted: row.get(5)?, integrated: row.get(6)?, taught: row.get(7)?, meaning: row.get(8)?, consolidated: row.get(9)?, proposals: 0, identity_proposals: 0, suggestions: 0, consent: None, linked_limit: linked::LIMIT, threads: Vec::new(), excluded: Vec::new() }))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let assistants = assistants.into_iter().map(|assistant| {
        let excluded = scope::excluded(db, &assistant.id)?;
        let threads = threads.query_map([&assistant.id], |row| {
            let id: String = row.get(0)?;
            Ok(Thread { sessions: links(db, &id)?, copied: scope::copied(db, &id, &excluded)?, linked: linked::of(db, &id)?, summaries: summaries::of(db, &id)?, id, title: row.get(1)?, default: row.get(2)?, chat_id: row.get(3)?, began: Began::named(row.get(4)?), temporary: row.get(5)?, rig: row.get(6)?, fresh: row.get(7)?, reviewed: row.get(8)?, continuity_problem: row.get(9)? })
        })?.collect::<rusqlite::Result<_>>()?;
        Ok(Assistant { threads, excluded, proposals: integrations::waiting(db, &assistant.id)?, identity_proposals: identity::waiting(db, &assistant.id)?, suggestions: consolidation::suggested(db, &assistant.id)?, consent: consolidation::consent(db, &assistant.id)?, ..assistant })
    }).collect::<rusqlite::Result<_>>()?;
    Ok(Roster { assistants: Arc::new(assistants), project_links: coordination::projects(db)? })
}

/// Every directory an Assistant's Agents work in.
pub fn workspaces(data_dir: &Path) -> impl Iterator<Item = PathBuf> {
    let children = |dir: PathBuf| fs::read_dir(dir).into_iter().flatten().filter_map(|entry| Some(entry.ok()?.path()));
    children(data_dir.join(DIR)).flat_map(move |assistant| children(assistant.join(TEMPORARIES)).chain([assistant.join(WORKSPACE)]))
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

/// Whether a text from outside could be one of `new_id`'s.
pub(crate) fn is_id(text: &str) -> bool {
    text.len() == 16 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(crate) fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_millis() as i64)
}
