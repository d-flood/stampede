//! What Stampede may supply to a Chat's Agent from the Projects this Host knows.

use std::{io, path::{Path, PathBuf}};

use axum::{Json, extract::{Path as Param, State}, http::StatusCode};
use rusqlite::{Connection, Transaction, params};
use serde::{Deserialize, Serialize};

use super::{Assistant, Assistants, coordination::{Origin, Starter}};
use crate::{AppState, automations::delivery::Conversations, chats::{Chat, errand::Errand, sessions::{Admitted, Known, SessionKey}}, files::{self, Failure}, holder::Owner, paths};

pub const EXCLUDED: &str = "The user excluded this Project from Home.";
pub(super) const UNHELD: &str = "This Chat holds none of an Assistant's Threads.";
const UNKNOWN: &str = "This Host knows no Project with that id.";

/// Who is asking, from the Host's own record of the Chat and never from what the call claims.
#[derive(Clone)]
enum Caller {
    Project,
    Chat(Starter),
    Thread { id: String, revision: i64, temporary: bool },
    /// A Chat an Automation started, for the Assistant it belongs to.
    Errand { assistant: String, revision: i64 },
}

/// The Projects a caller may be supplied from: for a Project's Chat its own, and for Home every Project the user hasn't excluded.
#[derive(Clone)]
pub struct Scope {
    caller: Caller,
    pub projects: Vec<Known>,
    /// Whether the Drawer's Chats are in it too.
    pub drawer: bool,
    /// The roots of the Projects the user excluded, which other Projects may contain.
    barred: Vec<PathBuf>,
    /// How many Projects the user excluded.
    pub excluded: usize,
}

impl Scope {
    pub async fn of(host: &Conversations, chat: &Chat) -> Result<Self, String> {
        match &chat.owner {
            Owner::Project(id) => {
                let own = host.sessions.opened().borrow().iter().find(|project| project.id == *id).map(|project| Known {
                    id: project.id.clone(), path: project.path.clone(), parent: project.worktree.as_ref().map(|worktree| worktree.parent.clone()),
                });
                Ok(Self { caller: Caller::Project, projects: vec![own.ok_or("This Chat's Project is not open.")?], drawer: false, barred: Vec::new(), excluded: 0 })
            }
            Owner::Assistant(id) if let Some(errand) = &chat.errand => Self::errand(host, id, errand).await,
            Owner::Assistant(_) if chat.parent.is_none() => {
                let (assistant, thread) = host.assistants.holding(&chat.id).ok_or(UNHELD)?;
                let caller = Caller::Thread { id: thread.id.clone(), revision: assistant.scope_revision, temporary: thread.temporary };
                Self::whole(host, &assistant, caller).await
            }
            _ => Err("This Chat may not look at Projects.".to_owned()),
        }
    }

    pub(super) async fn coordination(host: &Conversations, chat: &Chat) -> Result<Self, String> {
        let scope = Self::of(host, chat).await?;
        if !matches!(scope.caller, Caller::Project) { return Ok(scope); }
        let root = root(&scope.projects[0])?;
        let proof = host.sessions.prove(&root).await.map_err(|error| error.to_string())?;
        let starter = host.assistants.roster().origin(chat, proof.family())?;
        Self::family(&host.assistants, starter).await
    }

    pub(super) async fn family(assistants: &Assistants, starter: Starter) -> Result<Self, String> {
        let mut projects = assistants.sessions.known().await.map_err(|error| error.to_string())?;
        let family = starter.family.clone();
        let projects = tokio::task::spawn_blocking(move || {
            projects.retain(|project| project.in_family(&family));
            projects
        }).await.map_err(|error| error.to_string())?;
        if let Some(chat) = assistants.chats.session_chat(&starter.chat_id) {
            if let Some(problem) = chat.location_error { return Err(problem); }
            if !matches!(chat.owner, Owner::Project(id) if projects.iter().any(|known| known.id == id)) {
                return Err("The Chat that started this work has moved outside its repository.".to_owned());
            }
        }
        Ok(Self { caller: Caller::Chat(starter), projects, drawer: false, barred: Vec::new(), excluded: 0 })
    }

    pub(super) fn origin(&self) -> Result<Origin, String> {
        match &self.caller {
            Caller::Thread { id, revision, .. } => Ok(Origin::Thread(id.clone(), *revision)),
            Caller::Chat(starter) => Ok(Origin::Chat(starter.clone())),
            _ => Err(UNHELD.to_owned()),
        }
    }

    /// Every Project the user hasn't excluded, along with the Drawer.
    async fn whole(host: &Conversations, assistant: &Assistant, caller: Caller) -> Result<Self, String> {
        let projects = host.sessions.known().await.map_err(|error| error.to_string())?;
        let mut barred: Vec<_> = assistant.excluded.iter().flat_map(Excluded::roots).collect();
        for project in &projects {
            if assistant.excludes(project) { barred.push(PathBuf::from(&project.path)); }
        }
        Ok(Self { caller, projects, drawer: true, excluded: assistant.excluded.len(), barred }.protect(host))
    }

    fn protect(mut self, host: &Conversations) -> Self {
        let private = host.assistants.dir();
        self.barred.push(paths::canonicalize(private).unwrap_or_else(|_| private.to_owned()));
        self.barred.sort();
        self.barred.dedup();
        self.projects.retain(|project| !self.barred.iter().any(|root| Path::new(&project.path).starts_with(root)));
        self
    }

    /// What an Automation's Chat may read, which ends with any change to what its Assistant may.
    pub async fn errand(host: &Conversations, assistant: &str, errand: &Errand) -> Result<Self, String> {
        let assistant = host.assistants.list().iter().find(|other| other.id == assistant && other.scope_revision == errand.revision).cloned().ok_or(super::home::CHANGED)?;
        let caller = Caller::Errand { assistant: assistant.id.clone(), revision: errand.revision };
        let mut scope = Self::whole(host, &assistant, caller).await?;
        if let Some(project) = &errand.project { scope.narrow(host, project)?; }
        Ok(scope)
    }

    pub fn project(&self, host: &Conversations, id: &str) -> Result<&Known, String> {
        self.projects.iter().find(|project| project.id == id).ok_or_else(|| {
            let excluded = self.asker().and_then(|(thread, _)| host.assistants.thread(thread))
                .is_some_and(|(assistant, _)| assistant.excluded.iter().any(|project| project.id == id));
            if excluded { EXCLUDED } else { UNKNOWN }.to_owned()
        })
    }

    /// Limits the scope to one Project and its worktrees.
    pub fn narrow(&mut self, host: &Conversations, id: &str) -> Result<(), String> {
        let owner = self.project(host, id)?.owner().to_owned();
        self.projects.retain(|project| project.owner() == owner);
        self.drawer = false;
        Ok(())
    }

    /// A Project's directory, once it proves to still be the local one the Host opened.
    pub fn root(&self, host: &Conversations, id: &str) -> Result<PathBuf, String> {
        root(self.project(host, id)?)
    }

    /// A path within a Project, unless it leads outside or into an excluded Project.
    pub fn resolve(&self, root: &Path, relative: &str) -> Result<PathBuf, String> {
        let path = files::resolve(root, relative).map_err(|(_, message)| message)?;
        if self.bars(&path) { return Err(if self.excluded > 0 { EXCLUDED } else { UNKNOWN }.to_owned()); }
        Ok(path)
    }

    pub fn bars(&self, path: &Path) -> bool {
        self.barred.iter().any(|barred| path.starts_with(barred))
    }

    /// The excluded Projects inside `root`, relative to it.
    pub fn barred_in<'a>(&'a self, root: &'a Path) -> impl Iterator<Item = &'a Path> {
        self.barred.iter().filter_map(move |barred| barred.strip_prefix(root).ok())
    }

    /// Which catalogued Sessions the caller may see. An Assistant's own are left out, as they repeat what it was supplied.
    pub fn admitted(&self) -> Admitted {
        Admitted {
            projects: self.projects.iter().map(|project| project.owner().to_owned()).collect(),
            drawer: self.drawer,
            barred: self.barred.clone(),
        }
    }

    /// The Thread that is asking and the exclusions it asked under, which whatever records what it gets must check again.
    pub fn asker(&self) -> Option<(&str, i64)> {
        match &self.caller {
            Caller::Thread { id, revision, .. } => Some((id, *revision)),
            Caller::Project | Caller::Chat(_) | Caller::Errand { .. } => None,
        }
    }

    /// Whether a Temporary Thread is asking.
    pub fn temporary(&self) -> bool {
        matches!(self.caller, Caller::Thread { temporary: true, .. })
    }
}

/// Refuses a directory that is gone, not local, or now leads somewhere the Host never opened.
pub fn root(project: &Known) -> Result<PathBuf, String> {
    let path = PathBuf::from(&project.path);
    if !paths::local(&path) || !paths::canonicalize(&path).is_ok_and(|found| found == path && found.is_dir()) {
        return Err(format!("{} is no longer a directory on this Host.", project.path));
    }
    Ok(path)
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Excluded {
    pub id: String,
    pub path: String,
    #[serde(skip)]
    repository: Option<String>,
    #[serde(skip)]
    worktrees: Vec<PathBuf>,
}

impl Excluded {
    fn roots(&self) -> impl Iterator<Item = PathBuf> + '_ {
        std::iter::once(PathBuf::from(&self.path)).chain(self.worktrees.iter().cloned())
    }

    /// Whether a Project is this one, a worktree of it, or inside it.
    pub(super) fn covers(&self, project: &Known) -> bool {
        project.id == self.id || project.owner() == self.id || self.roots().any(|root| Path::new(&project.path).starts_with(root))
            || self.repository.as_ref().is_some_and(|repository| project.repository().as_ref() == Some(repository))
    }
}

impl Assistant {
    pub fn excludes(&self, project: &Known) -> bool {
        self.excluded.iter().any(|excluded| excluded.covers(project))
    }
}

/// An excluded Project whose material Stampede supplied to a Thread earlier.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Copied {
    #[serde(flatten)]
    project: Excluded,
    /// Whether the Thread's present Session holds it, not only its earlier ones.
    pub current: bool,
}

/// A conversation Home was pointed to, under an id that outlives its Chat.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// A Chat whose Agent hasn't named its Session.
    Chat(String),
    Session(SessionKey),
}

impl Source {
    pub fn id(&self) -> String {
        let name = match self {
            Self::Chat(id) => format!("chat\0{id}"),
            Self::Session(key) => format!("{}\0{}\0{}", key.agent.name(), key.store, key.session_id),
        };
        files::hash(name.as_bytes())[..16].to_owned()
    }
}

/// What a call is about to give a Thread's Agent.
#[derive(Default)]
pub struct Supplied {
    /// Each Project drawn from, by its owner's id, with the path the material came from.
    pub material: Vec<(String, PathBuf)>,
    pub sources: Vec<Source>,
    /// Earlier Threads quoted from, each with the epoch if known, as what they were supplied comes along.
    pub earlier: Vec<(String, Option<i64>)>,
}

impl Assistants {
    /// Records what a call is about to supply, or refuses if the exclusions changed since it read them.
    /// Changing an exclusion takes the same lock, so it either refuses the call or knows what was supplied.
    pub async fn supply(&self, scope: &Scope, supplied: Supplied) -> io::Result<bool> {
        if let Caller::Errand { assistant, revision } = scope.caller.clone() {
            return self.write(move |db| {
                let holds = db.query_row("SELECT EXISTS (SELECT 1 FROM assistants WHERE id = ? AND enabled = 1 AND scope_revision = ?)", params![assistant, revision], |row| row.get(0))?;
                if holds { for source in supplied.sources { keep(db, &source)?; } }
                Ok(holds)
            }).await;
        }
        let Some((thread, revision)) = scope.asker() else { return Ok(true) };
        let thread = thread.to_owned();
        self.write(move |db| {
            if !unchanged(db, &thread, revision)? { return Ok(false); }
            for (project, path) in supplied.material {
                db.execute("INSERT OR IGNORE INTO evidence(thread, epoch, project, path) SELECT id, epoch, ?, ? FROM threads WHERE id = ?", params![project, path.to_string_lossy(), thread])?;
            }
            for (from, epoch) in supplied.earlier {
                db.execute("INSERT OR IGNORE INTO evidence(thread, epoch, project, path) SELECT t.id, t.epoch, e.project, e.path FROM threads t, evidence e WHERE t.id = ?1 AND e.thread = ?2 AND (?3 IS NULL OR e.epoch = ?3)", params![thread, from, epoch])?;
            }
            for source in supplied.sources {
                keep(db, &source)?;
            }
            Ok(true)
        }).await
    }

    /// Changes whether Home may be supplied from a Project. Excluding it also stops the turns and withdraws the drafts,
    /// waiting follow-ups and unstarted Linked Chats of Threads that hold its material; the Project's own Chats carry on.
    async fn exclude(&self, project: Known, known: Vec<Known>, excluded: bool) -> io::Result<()> {
        let holding = self.write(move |db| {
            let changed = if excluded {
                let repository = project.repository();
                let inserted = db.execute("INSERT OR IGNORE INTO exclusions(assistant, project, path, repository) SELECT id, ?, ?, ? FROM assistants WHERE scope = 'home'", params![project.id, project.path, repository])?;
                if inserted > 0 {
                    for other in known.iter().filter(|other| other.id != project.id && (other.owner() == project.id || repository.is_some() && other.repository() == repository)) {
                        db.execute("INSERT INTO excluded_worktrees SELECT id, ?, ?, ? FROM assistants WHERE scope = 'home'", params![project.id, other.id, other.path])?;
                    }
                }
                inserted
            } else {
                db.execute("DELETE FROM exclusions WHERE project = ?", [&project.id])?
            };
            if changed == 0 { return Ok(Vec::new()); }
            db.execute("UPDATE assistants SET scope_revision = scope_revision + 1, drafted = drafted + 1 WHERE scope = 'home'", [])?;
            if !excluded { return Ok(Vec::new()); }
            let home = "SELECT t.id FROM threads t JOIN assistants a ON a.id = t.assistant WHERE a.scope = 'home'";
            let holds = format!("SELECT e.thread FROM evidence e JOIN threads t ON t.id = e.thread AND t.epoch = e.epoch WHERE t.id IN ({home}) AND {}", from("e"));
            db.execute(&format!("UPDATE drafts AS d SET status = 'withdrawn' WHERE status = 'open' AND thread IN ({home}) AND (thread IN ({holds}) OR {})", from("d")), params![project.id, std::path::MAIN_SEPARATOR_STR])?;
            db.execute(&format!("UPDATE linked_chats AS l SET state = 'withdrawn', problem = NULL WHERE state IN ('queued', 'starting') AND thread IN ({home}) AND (thread IN ({holds}) OR {})", from("l")), params![project.id, std::path::MAIN_SEPARATOR_STR])?;
            db.execute(&format!("UPDATE directions SET state = 'withdrawn', problem = 'the user excluded a Project' WHERE state IN ('asking', 'queued') AND (thread IN ({holds}) OR linked IN (SELECT id FROM linked_chats l WHERE l.thread IN ({home}) AND {}))", from("l")), params![project.id, std::path::MAIN_SEPARATOR_STR])?;
            let mut chats = db.prepare(&format!("SELECT chat FROM threads WHERE chat IS NOT NULL AND id IN ({holds})"))?;
            chats.query_map(params![project.id, std::path::MAIN_SEPARATOR_STR], |row| row.get::<_, String>(0))?.collect()
        }).await?;
        for chat in holding {
            if !self.chats.idle(&chat) { self.chats.interrupt(&chat); }
        }
        Ok(())
    }

    /// Where a source leads now: the open Chat, or else the Session it became.
    pub fn source(&self, id: &str) -> Option<Source> {
        let (chat, agent, store, session_id) = self.db.lock().unwrap().query_row("SELECT chat, agent, store, session_id FROM sources WHERE id = ?", [id],
            |row| Ok((row.get::<_, Option<String>>(0)?, row.get::<_, Option<String>>(1)?, row.get::<_, Option<String>>(2)?, row.get::<_, Option<String>>(3)?))).ok()?;
        let agent = agent.and_then(|agent| crate::config::Agent::ALL.into_iter().find(|other| other.name() == agent));
        match (agent, store, session_id) {
            (Some(agent), Some(store), Some(session_id)) => Some(Source::Session(SessionKey { agent, store, session_id })),
            _ => chat.map(Source::Chat),
        }
    }

    /// Lets a source that named a Chat find its Session once the Chat closes.
    pub(super) async fn follow_source(&self, chat_id: &str) -> io::Result<()> {
        let waiting = self.db.lock().unwrap().query_row("SELECT EXISTS (SELECT 1 FROM sources WHERE chat = ? AND session_id IS NULL)", [chat_id], |row| row.get::<_, bool>(0)).unwrap_or_default();
        let Some(key) = waiting.then(|| self.chats.session_chat(chat_id)?.session_key()).flatten() else { return Ok(()) };
        let chat = chat_id.to_owned();
        self.write(move |db| db.execute("UPDATE sources SET agent = ?, store = ?, session_id = ? WHERE chat = ?", params![key.agent.name(), key.store, key.session_id, chat]).map(|_| ())).await
    }
}

/// Keeps where a source leads under its id, which it returns.
pub(super) fn keep(db: &Transaction, source: &Source) -> rusqlite::Result<String> {
    let id = source.id();
    match source {
        Source::Chat(chat) => db.execute("INSERT OR IGNORE INTO sources(id, chat) VALUES (?, ?)", params![id, chat])?,
        Source::Session(key) => db.execute("INSERT OR IGNORE INTO sources(id, agent, store, session_id) VALUES (?, ?, ?, ?)", params![id, key.agent.name(), key.store, key.session_id])?,
    };
    Ok(id)
}

fn from(row: &str) -> String {
    format!("EXISTS (SELECT 1 FROM excluded_roots x WHERE x.source = ?1 AND {})", within(row, "x.project", "x.path", "?2"))
}

/// Whether a row's `project` or `path` lies in the Project with id `project` rooted at `root`, all but `row` being SQL expressions.
pub(super) fn within(row: &str, project: &str, root: &str, separator: &str) -> String {
    format!("({row}.project = {project} OR {row}.path = {root} OR substr({row}.path, 1, length({root}) + 1) = {root} || {separator})")
}

pub(super) fn unchanged(db: &Transaction, thread: &str, revision: i64) -> rusqlite::Result<bool> {
    db.query_row("SELECT EXISTS (SELECT 1 FROM threads t JOIN assistants a ON a.id = t.assistant WHERE t.id = ? AND t.removed IS NULL AND a.enabled = 1 AND a.scope_revision = ?)", params![thread, revision], |row| row.get(0))
}

pub(super) fn excluded(db: &Connection, assistant: &str) -> rusqlite::Result<Vec<Excluded>> {
    let mut excluded = db.prepare_cached("SELECT project, path, repository FROM exclusions WHERE assistant = ? ORDER BY path")?;
    let mut roots = db.prepare_cached("SELECT path FROM excluded_worktrees WHERE assistant = ? AND source = ? ORDER BY path")?;
    excluded.query_map([assistant], |row| {
        let id: String = row.get(0)?;
        let worktrees = roots.query_map([assistant, &id], |row| row.get::<_, String>(0).map(PathBuf::from))?.collect::<rusqlite::Result<_>>()?;
        Ok(Excluded { id, path: row.get(1)?, repository: row.get(2)?, worktrees })
    })?.collect()
}

pub(super) fn copied(db: &Connection, thread: &str, excluded: &[Excluded]) -> rusqlite::Result<Vec<Copied>> {
    let mut held = db.prepare_cached(&format!("SELECT MAX(e.epoch = t.epoch) FROM evidence e JOIN threads t ON t.id = e.thread WHERE {} AND e.thread = ?3", from("e")))?;
    excluded.iter().filter_map(|project| {
        held.query_row(params![project.id, std::path::MAIN_SEPARATOR_STR, thread], |row| row.get::<_, Option<bool>>(0))
            .map(|current| current.map(|current| Copied { project: project.clone(), current })).transpose()
    }).collect()
}

/// A Project as the user chooses whether Home may read it.
#[derive(Serialize)]
pub struct Choice {
    id: String,
    path: String,
    open: bool,
    excluded: bool,
    /// The excluded Project that contains this one, which decides for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    within: Option<String>,
}

fn home(state: &AppState) -> Result<Assistant, Failure> {
    state.assistants.home().ok_or((StatusCode::NOT_FOUND, "Home isn't set up on this Host.".to_owned()))
}

pub async fn choices(State(state): State<AppState>) -> Result<Json<Vec<Choice>>, Failure> {
    let home = home(&state)?;
    let open = state.projects.list();
    let known = state.sessions.known().await.map_err(files::failure)?;
    let mut choices: Vec<_> = known.into_iter().filter(|project| project.parent.is_none()).filter_map(|project| {
        let excluded = home.excluded.iter().any(|excluded| excluded.id == project.id);
        let open = open.iter().any(|open| open.id == project.id);
        // A Project that no longer exists has nothing left to exclude but its history, which only an open choice needs to show.
        (open || excluded || Path::new(&project.path).is_dir()).then(|| Choice {
            within: home.excluded.iter().find(|excluded| excluded.id != project.id && excluded.covers(&project)).map(|excluded| excluded.path.clone()),
            open, excluded, id: project.id, path: project.path,
        })
    }).collect();
    choices.sort_by(|a, b| b.open.cmp(&a.open).then_with(|| a.path.cmp(&b.path)));
    Ok(Json(choices))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Exclusion {
    excluded: bool,
}

pub async fn choose(State(state): State<AppState>, Param(id): Param<String>, Json(choice): Json<Exclusion>) -> Result<StatusCode, Failure> {
    home(&state)?;
    let known = state.sessions.known().await.map_err(files::failure)?;
    let project = known.iter().find(|project| project.id == id).cloned().ok_or((StatusCode::NOT_FOUND, UNKNOWN.to_owned()))?;
    state.assistants.exclude(project, known, choice.excluded).await.map_err(files::failure)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Finds the conversation behind a source link for the user, whose own reading exclusions never limit.
pub async fn source(State(state): State<AppState>, Param(id): Param<String>) -> Result<Json<serde_json::Value>, Failure> {
    let gone = || (StatusCode::NOT_FOUND, "That conversation is no longer in this Host's history.".to_owned());
    let session = match state.assistants.source(&id).ok_or_else(gone)? {
        Source::Chat(id) => {
            let chat = state.chats.session_chat(&id).filter(|chat| !chat.closing).ok_or_else(gone)?;
            return Ok(Json(serde_json::json!({ "chatId": chat.id })));
        }
        Source::Session(key) => key,
    };
    if let Some(reason) = state.assistants.parted("", Some(&session)) { return Err((StatusCode::NOT_FOUND, reason)); }
    if let Some(chat) = state.chats.driving(&session) { return Ok(Json(serde_json::json!({ "chatId": chat.id }))); }
    let session = state.sessions.listed(&session).await.map_err(files::failure)?.ok_or_else(gone)?;
    Ok(Json(serde_json::json!({ "session": session })))
}
