//! One call of one tool of an approved server, made for an Automation with no Agent or Chat involved.

use std::{fmt::Write, path::{Path, PathBuf}, sync::Arc};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{Assistants, credentials::generation, integrations::{self, ALTERED, Integration, Material, Revision, deceptive}, scope, servers::{Address, BUSY, bounded, digest, key, offered}};
use crate::{chats::sessions::{Known, Lost, Proof}, mcp_client::{Endpoint, Fault, Stage, Turn, fault}, paths};

const ARGUMENTS_BYTES: usize = 4 * 1024;
const EVIDENCE_BYTES: usize = 4 * 1024;

/// A program or file as it was when the user reviewed what would run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pinned {
    pub(super) path: PathBuf,
    pub(super) digest: String,
}

impl Pinned {
    pub(super) fn read(path: PathBuf) -> Result<Self, String> {
        let digest = digest(&path).map_err(|error| format!("Cannot read {}: {error}", path.display()))?;
        Ok(Self { path, digest })
    }
}

/// A Project a call or program concerns.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Concern {
    pub(super) id: String,
    path: String,
}

impl Concern {
    pub fn id(&self) -> &str {
        &self.id
    }
}

/// What a call does for the steps after it, and so what its server must show for it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Reads what an Automation's logic decides on.
    Read,
    /// Finds who is signed in.
    Find,
    /// Shows that sign-in a warning.
    Warn,
    SignOut,
}

/// The argument in which Stampede names the sign-in a server found.
pub const LOGIN: &str = "login";

/// What to call, as asked.
pub struct Wanted {
    pub role: Option<Role>,
    pub integration: String,
    pub tool: String,
    pub arguments: Map<String, Value>,
    pub target: Option<String>,
    pub project: Option<String>,
    /// The Thread of a Project's assistant that asks, whose own target the call concerns.
    pub thread: Option<String>,
}

/// An exact call, with all that identifies what would answer it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Call {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    pub integration: String,
    /// What the server was called.
    pub name: String,
    pub revision: i64,
    /// Names the server's code or address.
    digest: String,
    #[serde(default)]
    credential_generation: i64,
    pub tool: String,
    /// Names the tool's own description of itself.
    definition: String,
    /// What runs a local server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    program: Option<Pinned>,
    /// Where a remote one is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    pub arguments: Map<String, Value>,
    /// Which argument names what it acts on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project: Option<Concern>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thread: Option<String>,
    /// Which directories it concerned when the user reviewed it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    checkouts: Vec<Proof>,
}

impl Call {
    pub fn label(&self) -> String {
        match self.target.as_ref().and_then(|name| self.arguments.get(name)) {
            Some(Value::String(target)) => format!("Run {} on {target}", self.tool),
            Some(target) => format!("Run {} on {target}", self.tool),
            None => format!("Run {} with {}", self.tool, self.name),
        }
    }

    /// The Thread whose target it is held to, if any.
    pub fn thread(&self) -> Option<&str> {
        self.thread.as_deref()
    }

    /// The same call, to be bound to what would answer it now.
    pub fn wanted(&self) -> Wanted {
        Wanted { role: self.role, integration: self.integration.clone(), tool: self.tool.clone(), arguments: self.arguments.clone(), target: self.target.clone(), project: self.project.as_ref().filter(|_| self.thread.is_none()).map(|project| project.id.clone()), thread: self.thread.clone() }
    }
}

/// Why a call may not be made.
pub struct Barred {
    pub reason: String,
    /// Whether what the user approved is gone, so only a new approval will do.
    pub stale: bool,
}

pub(super) fn stale(reason: impl Into<String>) -> Barred {
    Barred { reason: reason.into(), stale: true }
}

pub(super) fn held(reason: impl Into<String>) -> Barred {
    Barred { reason: reason.into(), stale: false }
}

pub fn excluded_from_home(project: &Known) -> Barred {
    held(format!("You excluded {} from Home.", Path::new(&project.path).file_name().map_or(project.path.as_str().into(), |name| name.to_string_lossy())))
}

/// What came of a call that was made.
pub enum Answer {
    /// What it said, and the data it gave with that, or all of its text without any.
    Done(String, Value),
    /// The server says it failed.
    Failed(String),
    /// It answered, but showed nothing for it.
    Silent,
    Lost(Fault),
}

/// The only use of a server's connection while one call is made on it.
pub struct Line {
    assistants: Arc<Assistants>,
    integration: Integration,
    active: Revision,
    program: Option<Pinned>,
    credential_generation: i64,
    turn: Turn,
}

/// Whether `text` holds the path itself, or one inside it.
fn names(text: &str, path: &str, target: Option<&str>) -> bool {
    let boundary = |rest: &str| !rest.starts_with(|ch: char| ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.'));
    !path.is_empty() && text.match_indices(path).any(|(at, _)| {
        let inside = target.is_some_and(|root| root != path && Path::new(root).starts_with(path) && text[at..].strip_prefix(root).is_some_and(boundary));
        !inside && boundary(&text[at + path.len()..])
    })
}

/// Every form in which a call's arguments could name a file.
fn texts(value: &Value, found: &mut Vec<String>) {
    match value {
        Value::String(text) => {
            let path = match text.strip_prefix("~/").map(|rest| (rest, crate::dirs::home())) {
                Some((rest, home)) => home.join(rest),
                None => PathBuf::from(text),
            };
            if path.is_absolute() {
                if let Ok(real) = paths::canonicalize(&path) { found.push(real.to_string_lossy().into_owned()); }
                found.push(path.to_string_lossy().into_owned());
            }
            found.push(text.clone());
        }
        Value::Array(values) => values.iter().for_each(|value| texts(value, found)),
        Value::Object(fields) => fields.iter().for_each(|(name, value)| {
            found.push(name.clone());
            texts(value, found);
        }),
        _ => {}
    }
}

/// The known Projects that arguments name, by id or by a path in them, innermost first.
fn named<'a, 'v>(arguments: impl IntoIterator<Item = &'v Value>, known: &'a [Known], target: Option<&str>) -> Vec<&'a Known> {
    let mut found = Vec::new();
    arguments.into_iter().for_each(|value| texts(value, &mut found));
    let mut named: Vec<_> = known.iter().filter(|project| found.iter().any(|text| *text == project.id || names(text, &project.path, target))).collect();
    named.sort_by_key(|project| std::cmp::Reverse(project.path.len()));
    named
}

/// Refuses what concerns a Project the user excluded.
pub(super) fn permitted<'v>(db: &rusqlite::Connection, assistant: &str, project: Option<&Concern>, arguments: impl IntoIterator<Item = &'v Value>, known: &[Known]) -> Result<(), Barred> {
    let excluded = scope::excluded(db, assistant).map_err(|error| held(error.to_string()))?;
    let concern = project.map(|project| known.iter().find(|known| known.id == project.id).cloned().unwrap_or_else(|| Known { id: project.id.clone(), path: project.path.clone(), parent: None }));
    let concerned: Vec<Known> = concern.into_iter().chain(named(arguments, known, None).into_iter().cloned()).collect();
    match concerned.iter().find(|project| excluded.iter().any(|excluded| excluded.covers(project))) {
        Some(project) => Err(excluded_from_home(project)),
        None => Ok(()),
    }
}

/// Refuses what concerns a directory that isn't the one the user reviewed.
pub(super) fn unmoved(checkouts: &[Proof], host: &str) -> Result<(), Barred> {
    checkouts.iter().try_for_each(|proof| match proof.lost(host) {
        Some(Lost::Missing) => Err(held(Lost::Missing.reason(&proof.path))),
        Some(Lost::Replaced) => Err(stale(Lost::Replaced.reason(&proof.path))),
        None => Ok(()),
    })
}

impl Assistants {
    /// The Project something concerns and the directories to hold it to: the target of the Thread that asks, or else the Project it was
    /// said to concern and those its arguments name, innermost first.
    pub async fn concern<'v>(&self, project: Option<String>, thread: Option<&str>, arguments: impl IntoIterator<Item = &'v Value>, known: &[Known]) -> Result<(Option<Concern>, Vec<Proof>), String> {
        let explicit = project.map(|id| known.iter().find(|project| project.id == id).ok_or("This Host knows no Project with that id.")).transpose()?;
        if let Some(id) = thread {
            let (_, thread) = self.thread(id).ok_or_else(|| self.missing(id))?;
            self.steady(&thread)?;
            let held = thread.target.ok_or("This Thread has no target.")?;
            if explicit.into_iter().chain(named(arguments, known, Some(&held.path))).any(|project| project.id != held.project) { return Err("This Thread acts only on its own target. The user can start a Thread in the other checkout.".to_owned()); }
            return Ok((Some(Concern { id: held.project, path: held.path }), vec![held.proof]));
        }
        let mut concerned: Vec<&Known> = explicit.into_iter().chain(named(arguments, known, None)).collect();
        concerned.dedup_by_key(|project| &project.id);
        let mut checkouts = Vec::new();
        for project in &concerned { checkouts.push(self.sessions.prove(Path::new(&project.path)).await.map_err(|error| error.to_string())?); }
        Ok((concerned.first().map(|project| Concern { id: project.id.clone(), path: project.path.clone() }), checkouts))
    }

    /// Finds exactly what would answer a call now, so the user can approve that and nothing else.
    pub async fn pin(self: &Arc<Self>, assistant: &str, wanted: Wanted, known: &[Known]) -> Result<Call, String> {
        let Wanted { role, integration: id, tool, arguments, target, project, thread } = wanted;
        let shown = Value::Object(arguments.clone()).to_string();
        if shown.len() > ARGUMENTS_BYTES { return Err("Those `arguments` are over 4 KiB, too much for the user to review.".to_owned()); }
        let mut found = Vec::new();
        texts(&Value::Object(arguments.clone()), &mut found);
        if found.iter().any(|text| text.chars().any(deceptive)) { return Err("The `arguments` contain hidden or direction-changing characters. Remove them.".to_owned()); }
        if let Some(name) = &target && !arguments.get(name).is_some_and(|value| value.as_str().is_some_and(|text| !text.trim().is_empty()) || value.is_number()) {
            return Err("`target` is the name of the argument that says what the call acts on, and that argument must say it.".to_owned());
        }
        let integration = self.integration(assistant, &id).map_err(|error| error.to_string())?.ok_or(integrations::UNKNOWN)?;
        let active = integration.active.clone().ok_or("The user hasn't approved that integration, so it can't be used.")?;
        let Material::Server { interpreter, .. } = &active.material else { return Err("Only an MCP server has tools to call.".to_owned()) };
        let content = self.intact(&integration, &active).ok_or(ALTERED)?;
        let (definition, credential_generation) = {
            let db = self.db.lock().unwrap();
            let definition = offered(&db, &integration.id, active.revision).map_err(|error| error.to_string())?.into_iter().find(|offered| offered.tool.name == tool && offered.offered).map(|offered| offered.tool)
                .ok_or_else(|| format!("{} offers no tool called {tool}.", active.name))?;
            let generation = generation(&db, &id, &active).map_err(|error| error.to_string())?.ok_or("Enter the server's missing secrets before approving a call.")?;
            (definition, generation)
        };
        match role {
            Some(Role::Read) if !definition.read_only => return Err(format!("{tool} doesn't declare itself read-only, so it can't be an input. Stampede may read an input again after a restart.")),
            Some(Role::Find) if !definition.read_only => return Err(format!("{tool} doesn't declare itself read-only, so Stampede can't use it to check who is signed in.")),
            Some(Role::Find) if !target.as_ref().is_some_and(|name| arguments[name].is_string()) => return Err("`target` must name the argument of `find` that holds the name of who to warn.".to_owned()),
            Some(Role::Warn | Role::SignOut) if arguments.contains_key(LOGIN) => return Err(format!("Leave `{LOGIN}` out of the arguments. Stampede fills it in with the sign-in it finds.")),
            Some(Role::Warn | Role::SignOut) if !definition.schema["required"].as_array().is_some_and(|names| names.iter().any(|name| name == LOGIN)) =>
                return Err(format!("{tool} doesn't require a `{LOGIN}` argument, so it can't be held to one sign-in. Offer the user a warning alone, or to do it themselves.")),
            _ => {}
        }
        let definition = definition.digest;
        let url = match serde_json::from_str(&content) {
            Ok(Address::Http { url }) if interpreter.is_none() => Some(url),
            _ => None,
        };
        let program = if url.is_some() { None } else {
            let (program, _) = self.ready(&integration, &active, &content, None).await.map_err(|fault| fault.reason)?;
            let path = program.ok_or("This Host doesn't have the program that starts it.")?;
            Some(pinned(path).await?)
        };
        let (project, checkouts) = self.concern(project, thread.as_deref(), arguments.values(), known).await?;
        let call = Call { role, integration: id, name: active.name.clone(), revision: active.revision, digest: active.digest.clone(), credential_generation, tool, definition, program, url, arguments, target, project, thread, checkouts };
        self.standing(assistant, &call, known).map_err(|barred| barred.reason)?;
        Ok(call)
    }

    /// Whether everything the user approved of a call is as it was. Its decisions are serialized with those that change any of it.
    pub fn standing(&self, assistant: &str, call: &Call, known: &[Known]) -> Result<(), Barred> {
        unmoved(&call.checkouts, self.host())?;
        let called = self.called(assistant);
        let db = self.db.lock().unwrap();
        let read = |error: rusqlite::Error| held(error.to_string());
        let name = &call.name;
        let removed = || stale(format!("{name} was removed from {called}."));
        let integration = integrations::find(&db, assistant, &call.integration).map_err(read)?.ok_or_else(removed)?;
        let active = integration.active.as_ref().ok_or_else(removed)?;
        if active.revision != call.revision || active.digest != call.digest { return Err(stale(format!("{name} is now revision {}, not the revision {} this was approved for.", active.revision, call.revision))); }
        if generation(&db, &integration.id, active).map_err(read)? != Some(call.credential_generation) { return Err(stale(format!("{name}'s secrets changed since this was approved."))); }
        if self.intact(&integration, active).is_none() { return Err(stale(format!("{name}'s stored file no longer matches what was reviewed."))); }
        let tools = offered(&db, &integration.id, active.revision).map_err(read)?;
        let tool = tools.iter().find(|offered| offered.tool.name == call.tool && offered.offered);
        let Some(tool) = tool else { return Err(stale(format!("{name} no longer offers {}.", call.tool))) };
        if tool.tool.digest != call.definition { return Err(stale(format!("{name} changed what {} does.", call.tool))); }
        if integration.disabled { return Err(held(format!("{name} is turned off."))); }
        if !tool.enabled { return Err(held(format!("{} is turned off for {called}.", call.tool))); }
        permitted(&db, assistant, call.project.as_ref(), call.arguments.values(), known)
    }

    /// Whether what an Automation concerns is as it was, and the user still lets its Assistant act on it.
    pub fn stands(&self, assistant: &str, project: Option<&Concern>, checkouts: &[Proof], known: &[Known]) -> Result<(), Barred> {
        unmoved(checkouts, self.host())?;
        permitted(&self.db.lock().unwrap(), assistant, project, [], known)
    }

    fn called(&self, assistant: &str) -> String {
        self.list().iter().find(|other| other.id == assistant).map_or("Home".to_owned(), super::Assistant::called)
    }

    /// Waits for the server a call is for, without starting or contacting it.
    pub async fn line(self: &Arc<Self>, assistant: &str, call: &Call) -> Result<Line, String> {
        let integration = self.integration(assistant, &call.integration).map_err(|error| error.to_string())?.ok_or_else(|| format!("{} was removed from {}.", call.name, self.called(assistant)))?;
        let active = integration.active.clone().ok_or_else(|| format!("{} was removed from {}.", call.name, self.called(assistant)))?;
        let turn = tokio::time::timeout(BUSY, self.servers.client.turn(&key(&integration.id, active.revision))).await.map_err(|_| format!("{} was busy with another call for too long.", call.name))?;
        Ok(Line { assistants: Arc::clone(self), integration, active, program: call.program.clone(), credential_generation: call.credential_generation, turn })
    }
}

async fn pinned(path: PathBuf) -> Result<Pinned, String> {
    tokio::task::spawn_blocking(move || Pinned::read(path)).await.map_err(|error| error.to_string())?
}

impl Line {
    /// Connects anew, so that what answers is proven to be what the user approved and not merely what was running.
    pub async fn open(&mut self) -> Result<(), Fault> {
        let Self { assistants, integration, active, program: approved, credential_generation, turn } = self;
        let mut swapped = None;
        let endpoint = async {
            let (endpoint, credentials) = assistants.endpoint(integration, active, approved.as_ref()).await?;
            if let Endpoint::Local { program, .. } = &endpoint {
                let found = pinned(program.clone()).await.map_err(|reason| fault(Stage::Installation, reason))?;
                if approved.as_ref() != Some(&found) {
                    let reason = format!("{} changed since this was approved.", found.path.display());
                    swapped = Some(reason.clone());
                    return Err(fault(Stage::Installation, reason));
                }
            }
            assistants.check_active(integration, active)?;
            let current = generation(&assistants.db.lock().unwrap(), &integration.id, active).map_err(|error| fault(Stage::Credentials, error))?;
            if current != Some(*credential_generation) { return Err(fault(Stage::Credentials, "The server's secrets changed.")); }
            Ok((endpoint, credentials))
        };
        let reached = turn.connect(endpoint, true).await;
        // The program is part of this approval alone, so Home may still use the server.
        if let Some(reason) = swapped { return Err(Fault { altered: true, ..fault(Stage::Installation, reason) }); }
        assistants.reached(integration, active, reached).await.map_err(|failed| failed.unwrap_or_else(|| fault(Stage::Connection, "Stampede couldn't save that server's condition.")))
    }

    pub async fn call(&mut self, call: &Call, sign_in: Option<(&str, &str)>) -> Answer {
        let mut arguments = call.arguments.clone();
        let meta = sign_in.map(|(login, receipt)| {
            arguments.insert(LOGIN.to_owned(), login.into());
            serde_json::json!({ "stampede/receipt": receipt })
        });
        match self.turn.call(&call.tool, Value::Object(arguments), meta).await {
            Ok(Err(reason)) => Answer::Failed(cut(&reason, EVIDENCE_BYTES)),
            Ok(Ok(mut result)) => {
                let empty = result["content"].as_array().is_none_or(Vec::is_empty) && result["structuredContent"].is_null();
                let failed = result["isError"] == true;
                if empty && !failed { return Answer::Silent; }
                let evidence = evidence(&bounded(&result));
                if failed { return Answer::Failed(evidence); }
                if evidence.is_empty() { return Answer::Silent; }
                let data = result["structuredContent"].take();
                Answer::Done(evidence, if data.is_null() { said(&result).into() } else { data })
            }
            Err(failed) => {
                if let Err(error) = self.assistants.record(&self.integration, self.active.revision, Some(&failed), None).await { eprintln!("cannot record an MCP server's failure: {error}"); }
                Answer::Lost(failed)
            }
        }
    }
}

/// The start of what something outside Stampede said, safe to show.
pub fn cut(text: &str, bytes: usize) -> String {
    let kept = &text[..text.floor_char_boundary(bytes)];
    let mut shown: String = kept.chars().filter(|ch| !deceptive(*ch)).collect();
    if kept.len() < text.len() { let _ = write!(shown, "\n[Stampede left out the rest.]"); }
    shown.trim().to_owned()
}

fn said(result: &Value) -> String {
    let blocks = result["content"].as_array().map_or(&[][..], Vec::as_slice);
    blocks.iter().filter_map(|block| block["text"].as_str()).collect::<Vec<_>>().join("\n")
}

/// The part of a server's answer worth keeping as proof of what it did.
fn evidence(result: &Value) -> String {
    let blocks = result["content"].as_array().map_or(&[][..], Vec::as_slice);
    cut(&blocks.iter().map(|block| block["text"].as_str().unwrap_or("[An image, which Stampede didn’t keep.]")).collect::<Vec<_>>().join("\n"), EVIDENCE_BYTES)
}
