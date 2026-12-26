//! Integrations: the skills, scripts and MCP servers an Assistant gains, each only as the exact revision the user approved for it.

use std::{fs, io::{self, Read, Write}, path::{Path, PathBuf}, process::Command, sync::Arc};

use axum::{Json, extract::{Path as Param, Query, State}, http::StatusCode};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, Transaction, params, types::Type};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use super::{Assistants, TEMPORARY, new_id, now, private_dir, runtimes::{Requirement, Runtime}, servers::{self, Address}};
use crate::{AppState, automations::Dependent, chats::{self, Chat, Item, tool_reply}, files::{self, Failure}, holder::Owner, mcp_client};

pub const TOOL: &str = "assistant_integrations";
pub const CLAUDE_TOOL: &str = "mcp__stampede_chat__assistant_integrations";
/// Uses a tool of an approved MCP server. A separate tool, so ordinary Chats are never offered it.
pub const USE: &str = "use_integration";
const NAME_CHARS: usize = 80;
const DESCRIPTION_CHARS: usize = 500;
const DETAIL_CHARS: usize = 300;
const DETAILS: usize = 12;
const CONTENT_BYTES: usize = 64 * 1024;
const ARGUMENTS: usize = 64;
const ARGUMENT_BYTES: usize = 4096;
const URL_BYTES: usize = 2048;
const CREDENTIAL: &str = "^[A-Za-z][A-Za-z0-9_-]{0,63}$";

pub const DELEGATED: &str = "Integrations are unavailable in delegated chats. Return your result to the calling agent.";
const HOME_ONLY: &str = "Only Home can look at or change its integrations. From here you can only propose a new one.";
const NO_HOME: &str = "Home isn't set up on this Host. The user can set it up from the Drawer.";
pub(super) const UNKNOWN: &str = "Home has no integration with that id.";
pub(super) const DISABLED: &str = "The user turned that integration off, so it can't be used until they turn it on again.";
pub(super) const CHANGED: &str = "This proposal changed since you reviewed it. Review it again.";
pub(super) const ALTERED: &str = "The stored file no longer matches what was reviewed, so Stampede won't use it. Ask for a new version.";

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
#[value(rename_all = "lowercase")]
pub enum Interpreter {
    Sh,
    Bash,
    Python,
    Node,
    PowerShell,
}

impl Interpreter {
    pub(super) fn extension(self) -> &'static str {
        match self {
            Self::Sh | Self::Bash => "sh",
            Self::Python => "py",
            Self::Node => "mjs",
            Self::PowerShell => "ps1",
        }
    }

    /// What the program that runs it may be called, best first.
    pub(super) fn names(self) -> &'static [&'static str] {
        match self {
            Self::Sh => &["sh"],
            Self::Bash => &["bash"],
            Self::Python if cfg!(windows) => &["python", "py"],
            Self::Python => &["python3", "python"],
            Self::Node => &["node"],
            Self::PowerShell => &["pwsh", "powershell"],
        }
    }

    /// The program that runs it, if this Host has one.
    pub(super) fn program(self) -> Option<PathBuf> {
        self.names().iter().find_map(|name| program(name))
    }

    /// What `RunScriptArgs` calls it.
    pub(super) fn argument(self) -> String {
        clap::ValueEnum::to_possible_value(&self).expect("a named interpreter").get_name().to_owned()
    }

    /// Its own copy of a checked file, so changing the stored one now can't change what runs.
    pub(super) fn copy(self, folder: &Path, content: &[u8]) -> io::Result<tempfile::TempPath> {
        // Interpreters look for imports beside the script.
        let mut copy = tempfile::Builder::new().prefix("stampede-script-").suffix(&format!(".{}", self.extension())).tempfile_in(folder)?;
        copy.write_all(content)?;
        Ok(copy.into_temp_path())
    }

    /// What the program takes before the file it runs.
    pub(super) fn flags(self) -> &'static [&'static str] {
        match self {
            Self::PowerShell => &["-NoLogo", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File"],
            _ => &[],
        }
    }
}

/// Where this Host has a program, given its name or path.
pub(super) fn program(name: &str) -> Option<PathBuf> {
    #[cfg(unix)]
    return crate::install::find_program(name, None);
    #[cfg(windows)]
    Some(crate::programs::resolve(name, None)).filter(|program| program.is_file())
}

/// Where a program is within one folder.
pub(super) fn program_in(name: &str, folder: &Path) -> Option<PathBuf> {
    let folder = folder.to_str()?;
    #[cfg(unix)]
    return crate::install::find_program(name, Some(folder));
    #[cfg(windows)]
    Some(crate::programs::resolve(name, Some(folder))).filter(|program| program.is_absolute() && program.is_file())
}

/// What a revision is, which decides how it may be used. A new kind is a new variant with its own review.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub(super) enum Material {
    /// Instructions the Assistant may read.
    Skill,
    /// A program only the user can run.
    Script { interpreter: Interpreter },
    /// An MCP server whose tools the Assistant may use once the user turns each on.
    Server {
        /// Runs the stored file, which is the server itself. Without one, that file is the server's `Address`.
        #[serde(skip_serializing_if = "Option::is_none")]
        interpreter: Option<Interpreter>,
        /// The names of the secrets it can't work without.
        credentials: Vec<String>,
        /// The programs a local one can't start without, besides the one that runs it unless named.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        requires: Vec<Requirement>,
    },
}

impl Material {
    pub(super) fn kind(&self) -> &'static str {
        match self {
            Self::Skill => "skill",
            Self::Script { .. } => "script",
            Self::Server { .. } => "server",
        }
    }

    fn file(&self) -> String {
        match self {
            Self::Skill => "SKILL.md".to_owned(),
            Self::Server { interpreter: None, .. } => "server.json".to_owned(),
            Self::Server { interpreter: Some(interpreter), .. } => format!("server.{}", interpreter.extension()),
            Self::Script { interpreter } => format!("script.{}", interpreter.extension()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Status {
    Proposed,
    /// One revision is approved, though a later one may wait for review.
    Installed,
    Declined,
    Removed,
}

/// What the proposing Agent claims, which Stampede shows but can't verify.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Claims {
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    dependencies: Vec<String>,
    access: Vec<String>,
    risks: Vec<String>,
}

/// The Chat a revision came from, by the Host's own record of it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Origin {
    chat_id: String,
    title: String,
    /// Absent for one of the Assistant's own Threads and for a Drawer Chat.
    #[serde(skip_serializing_if = "Option::is_none")]
    project: Option<String>,
    own: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Revision {
    pub(super) revision: i64,
    pub(super) name: String,
    pub(super) description: String,
    #[serde(flatten)]
    pub(super) material: Material,
    pub(super) digest: String,
    claims: Claims,
    origin: Origin,
    created_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    decided_at: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Integration {
    pub(super) id: String,
    pub(super) assistant: String,
    status: Status,
    /// The latest revision, whatever became of it.
    revision: i64,
    /// The revision in use.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) active: Option<Revision>,
    /// The revision waiting for the user's decision.
    #[serde(skip_serializing_if = "Option::is_none")]
    pending: Option<Revision>,
    /// The revision the one in use replaced, kept until that one works.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) previous: Option<Revision>,
    /// The removed revision whose secrets the user kept.
    #[serde(skip_serializing_if = "Option::is_none")]
    kept: Option<Revision>,
    /// Whether the user turned it off, so nothing uses, starts or contacts it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) disabled: bool,
    updated_at: i64,
}

/// An integration with the exact text of its revisions, for the user alone.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Review {
    #[serde(flatten)]
    integration: Integration,
    /// Absent once a stored file no longer matches what was submitted.
    #[serde(skip_serializing_if = "Option::is_none")]
    active_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pending_text: Option<String>,
    /// What the waiting revision changes in the one in use.
    #[serde(skip_serializing_if = "Option::is_none")]
    diff: Option<String>,
    /// The program on this Host that would run each revision of a script or local server.
    #[serde(skip_serializing_if = "Option::is_none")]
    active_program: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pending_program: Option<PathBuf>,
    /// The programs the waiting server says it needs.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pending_runtimes: Vec<Runtime>,
    /// How far the MCP server in use gets, and what it offers.
    #[serde(skip_serializing_if = "Option::is_none")]
    server: Option<servers::Condition>,
    /// Which Rigs the skill or server in use works on.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    rigs: Vec<servers::RigUse>,
    /// The unfinished Automations that would call it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    dependents: Vec<Dependent>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    kind: String,
    name: String,
    description: String,
    content: Option<String>,
    interpreter: Option<Interpreter>,
    program: Option<String>,
    #[serde(default)]
    arguments: Vec<String>,
    url: Option<String>,
    #[serde(default)]
    credentials: Vec<String>,
    #[serde(default)]
    requires: Vec<Requirement>,
    source: Option<String>,
    version: Option<String>,
    #[serde(default)]
    dependencies: Vec<String>,
    #[serde(default)]
    access: Vec<String>,
    #[serde(default)]
    risks: Vec<String>,
    integration: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Ask {
    Propose(Proposal),
    List {},
    Read { integration: String, tool: Option<String> },
    Offer { integration: String },
}

pub fn tool() -> Value {
    let text = |description: &str, limit: usize| json!({ "type": "string", "minLength": 1, "maxLength": limit, "description": description });
    let list = |description: &str| json!({ "type": "array", "maxItems": DETAILS, "items": { "type": "string", "minLength": 1, "maxLength": DETAIL_CHARS }, "description": description });
    json!({
        "name": TOOL,
        "description": crate::templates::tools::ASSISTANT_INTEGRATIONS,
        "inputSchema": {
            "type": "object", "properties": {
                "action": { "type": "string", "enum": ["propose", "list", "read", "offer"] },
                "kind": { "type": "string", "enum": ["skill", "script", "server"], "description": "`skill`: Markdown instructions. `script`: one executable file. `server`: an MCP server, given as a `url`, as a `program` with `arguments`, or as `content` you wrote with its `interpreter`." },
                "name": text("A short name.", NAME_CHARS),
                "description": text("What it does and when to use it, in one or two sentences.", DESCRIPTION_CHARS),
                "content": { "type": "string", "minLength": 1, "maxLength": CONTENT_BYTES, "description": "The complete text, up to 64 KiB with LF line endings. Never include a secret." },
                "interpreter": { "type": "string", "enum": ["sh", "bash", "python", "node", "powershell"], "description": "For `content` that is a program: what runs it. Node runs it as an ES module." },
                "program": text("For a server already on this Host: its program, as a name on PATH or an absolute path.", DETAIL_CHARS),
                "arguments": { "type": "array", "maxItems": ARGUMENTS, "items": { "type": "string", "maxLength": ARGUMENT_BYTES }, "description": "The program's arguments, with absolute paths and exact package versions. Never include a secret." },
                "url": text("For a remote server: its Streamable HTTP endpoint. Never include a secret.", URL_BYTES),
                "credentials": { "type": "array", "maxItems": DETAILS, "items": { "type": "string", "pattern": CREDENTIAL }, "description": "The names, never the values, of the secrets a server can't work without: the environment variables a local one reads, or the headers a remote one expects, such as Authorization (sent as a bearer token) or X-API-Key. The user enters them in the receiving Assistant’s Integrations." },
                "requires": { "type": "array", "maxItems": DETAILS, "items": {
                    "type": "object", "properties": {
                        "program": text("Its name on PATH, such as uv, node or python3.", 64),
                        "version": text("The versions that will do, such as >=3.10. Leave it out if any will.", 64),
                        "install": { "description": "How to install it if it's missing. Leave it out for uv, which Stampede can set up itself.", "oneOf": [
                            { "type": "object", "properties": { "interpreter": { "type": "string", "enum": ["sh", "bash", "python", "node", "powershell"] }, "content": { "type": "string", "minLength": 1, "maxLength": CONTENT_BYTES, "description": "A script that installs an exact version for this user alone, without administrator rights. It runs in the folder where Stampede looks for the program besides PATH, so leave the program or a link to it there." } }, "required": ["interpreter", "content"], "additionalProperties": false },
                            { "type": "object", "properties": { "command": { "type": "string", "minLength": 1, "maxLength": CONTENT_BYTES, "description": "A shell command for the user to run themselves in a Terminal: anything that needs administrator rights, a sign-in or a choice." } }, "required": ["command"], "additionalProperties": false },
                        ] },
                    }, "required": ["program"], "additionalProperties": false,
                }, "description": "The programs a local server can't start without, including the one that starts it if its version matters. Stampede uses what the Host has, and asks the user before installing anything." },
                "source": text("Where the content came from, such as a URL, unless you wrote it here.", DETAIL_CHARS),
                "version": text("The exact version or commit at that source.", DETAIL_CHARS),
                "dependencies": list("Anything else it needs, such as packages it downloads. Programs belong in `requires`."),
                "access": list("Every file, service, device and privilege it uses."),
                "risks": list("What could go wrong, and what can't be undone."),
                "integration": text("In an Assistant, the id to act on. With `propose`, submits a new version of it.", 64),
                "tool": text("With `read` of a server: the one tool to describe in full.", 128),
            }, "required": ["action"], "additionalProperties": false,
        },
        "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": false },
    })
}

pub fn refusal(chat: &Chat) -> Option<&'static str> {
    if chat.parent.is_some() {
        Some(DELEGATED)
    } else if chat.duty.is_some() {
        Some("An Epic's Chats can't propose integrations.")
    } else {
        None
    }
}

pub fn use_tool() -> Value {
    json!({
        "name": USE,
        "description": crate::templates::tools::USE_INTEGRATION,
        "inputSchema": {
            "type": "object", "properties": {
                "integration": { "type": "string", "minLength": 1, "maxLength": 64, "description": "The MCP server's id from assistant_integrations." },
                "tool": { "type": "string", "minLength": 1, "maxLength": 128 },
                "arguments": { "type": "object", "description": "What the tool's own schema asks for." },
            }, "required": ["integration", "tool"], "additionalProperties": false,
        },
        "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": false },
    })
}

pub fn use_refusal(chat: &Chat) -> Option<&'static str> {
    if matches!(chat.owner, Owner::Assistant(_)) { refusal(chat) } else { Some("Only Home can use its integrations.") }
}

/// Characters that could make a reviewer see something other than what would be used.
pub(crate) fn deceptive(ch: char) -> bool {
    ch.is_control() && !matches!(ch, '\n' | '\t')
        || matches!(ch, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{feff}' | '\u{ffa0}' | '\u{e0000}'..='\u{e007f}')
}

fn line(what: &str, text: String, limit: usize) -> Result<String, String> {
    if text.chars().any(|ch| deceptive(ch) && !ch.is_whitespace()) { return Err(format!("The {what} contains hidden or direction-changing characters. Remove them.")); }
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() || text.chars().count() > limit { return Err(format!("Provide a {what} of 1–{limit} characters.")); }
    Ok(text)
}

struct Draft {
    name: String,
    description: String,
    material: Material,
    claims: Claims,
    content: String,
}

impl Proposal {
    /// Checks a proposal without running or contacting anything in it.
    fn check(self) -> Result<Draft, String> {
        let server = self.kind == "server";
        if !server && (self.url.is_some() || self.program.is_some() || !self.arguments.is_empty() || !self.credentials.is_empty() || !self.requires.is_empty()) {
            return Err("Only a server takes a `url`, `program`, `arguments`, `credentials` or `requires`.".to_owned());
        }
        let credential = |name: &String| name.len() <= 64 && name.starts_with(|ch: char| ch.is_ascii_alphabetic()) && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'));
        if self.credentials.len() > DETAILS || !self.credentials.iter().all(credential) { return Err("Name each of the `credentials`, such as API_TOKEN. Never include its value.".to_owned()); }
        if let Some(name) = self.credentials.iter().find(|name| mcp_client::reserved(name)) { return Err(format!("{name} already means something else to a server. Name the secret it really reads.")); }
        let repeated = |index: usize, name: &String| self.credentials[..index].iter().any(|other| other.eq_ignore_ascii_case(name));
        if self.credentials.iter().enumerate().any(|(index, name)| repeated(index, name)) { return Err("Name each of the `credentials` once.".to_owned()); }
        if self.url.is_some() && !self.requires.is_empty() { return Err("A remote server needs no programs on this Host.".to_owned()); }
        if self.requires.len() > DETAILS { return Err(format!("List at most {DETAILS} programs it `requires`.")); }
        for (index, requirement) in self.requires.iter().enumerate() {
            requirement.check(|text| !text.trim().is_empty() && text.len() <= CONTENT_BYTES && !text.chars().any(deceptive))?;
            if self.requires[..index].iter().any(|other| other.same(requirement)) { return Err("List each program it `requires` once.".to_owned()); }
        }
        let material = match (self.kind.as_str(), self.interpreter) {
            ("skill", None) => Material::Skill,
            ("skill", Some(_)) => return Err("A skill is instructions, so it has no `interpreter`. Propose a script to run something.".to_owned()),
            ("script", Some(interpreter)) => Material::Script { interpreter },
            ("script", None) => return Err("Provide the script's `interpreter`.".to_owned()),
            ("server", interpreter) => Material::Server { interpreter, credentials: self.credentials, requires: self.requires },
            _ => return Err("Provide a `kind`: skill, script or server.".to_owned()),
        };
        let mut content = match (self.content, self.program, self.url) {
            (content, None, None) if !server || self.interpreter.is_some() && self.arguments.is_empty() => content.unwrap_or_default(),
            (None, Some(program), None) if self.interpreter.is_none() => address(Address::local(program, self.arguments)?),
            (None, None, Some(url)) if self.interpreter.is_none() && self.arguments.is_empty() => address(Address::remote(&url)?),
            _ => return Err("Provide one of a server's `url`, its `program` with any `arguments`, or its `content` with an `interpreter`.".to_owned()),
        };
        let details = |what: &str, details: Vec<String>| {
            if details.len() > DETAILS { return Err(format!("List at most {DETAILS} {what}.")); }
            details.into_iter().map(|detail| line(what, detail, DETAIL_CHARS)).collect::<Result<Vec<_>, _>>()
        };
        if content.trim().is_empty() || content.len() > CONTENT_BYTES { return Err("Provide the complete `content`, up to 64 KiB.".to_owned()); }
        if content.chars().any(deceptive) {
            return Err("The content contains carriage returns, or hidden or direction-changing characters, that a reviewer couldn't see. Use LF line endings and escape the rest.".to_owned());
        }
        if !content.ends_with('\n') { content.push('\n'); }
        Ok(Draft {
            name: line("name", self.name, NAME_CHARS)?,
            description: line("description", self.description, DESCRIPTION_CHARS)?,
            material,
            claims: Claims {
                source: self.source.map(|source| line("source", source, DETAIL_CHARS)).transpose()?,
                version: self.version.map(|version| line("version", version, DETAIL_CHARS)).transpose()?,
                dependencies: details("dependencies", self.dependencies)?,
                access: details("access", self.access)?,
                risks: details("risks", self.risks)?,
            },
            content,
        })
    }
}

fn address(address: Address) -> String {
    serde_json::to_string_pretty(&address).expect("serialize an address")
}

/// Reads a stored file, or nothing unless it is still exactly what `digest` names.
fn matching(path: &Path, digest: &str) -> Option<Vec<u8>> {
    if !fs::symlink_metadata(path).ok()?.is_file() { return None; }
    let mut bytes = Vec::new();
    fs::File::open(path).ok()?.take(CONTENT_BYTES as u64 + 2).read_to_end(&mut bytes).ok()?;
    (files::hash(&bytes) == digest).then_some(bytes)
}

fn store(path: &Path, content: &str) -> io::Result<()> {
    private_dir(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    file.write_all(content.as_bytes())?;
    file.sync_all()
}

pub(super) fn stored<T: DeserializeOwned>(row: &Row, column: &str) -> rusqlite::Result<T> {
    serde_json::from_str(&row.get::<_, String>(column)?).map_err(|error| rusqlite::Error::FromSqlConversionFailure(0, Type::Text, Box::new(error)))
}

pub(super) fn text(value: &impl Serialize) -> String {
    serde_json::to_string(value).expect("serialize an integration")
}

fn revision(db: &Connection, id: &str, number: Option<i64>) -> rusqlite::Result<Option<Revision>> {
    let Some(number) = number else { return Ok(None) };
    db.query_row("SELECT * FROM integration_revisions WHERE integration = ? AND revision = ?", params![id, number], |row| Ok(Revision {
        revision: row.get("revision")?, name: row.get("name")?, description: row.get("description")?, material: stored(row, "material")?,
        digest: row.get("digest")?, claims: stored(row, "claims")?,
        origin: Origin { chat_id: row.get("chat")?, title: row.get("chat_title")?, project: row.get("project")?, own: row.get("own")? },
        created_at: row.get("created")?, decided_at: row.get("decided")?,
    })).optional()
}

/// An Assistant's integrations matching `condition`.
fn select(db: &Connection, assistant: &str, condition: &str, value: Option<&str>) -> rusqlite::Result<Vec<Integration>> {
    let mut query = db.prepare(&format!("SELECT * FROM integrations WHERE assistant = ?1 AND (?2 IS NULL OR id = ?2) AND {condition} ORDER BY created, id"))?;
    let rows = query.query_map(params![assistant, value], |row| {
        let id: String = row.get("id")?;
        Ok(Integration {
            assistant: row.get("assistant")?, status: stored(row, "status")?, revision: row.get("revision")?,
            active: revision(db, &id, row.get("active")?)?, pending: revision(db, &id, row.get("pending")?)?,
            previous: revision(db, &id, row.get("previous")?)?, kept: revision(db, &id, row.get("kept")?)?, disabled: row.get("disabled")?, updated_at: row.get("updated")?, id,
        })
    })?;
    rows.collect()
}

pub(super) fn find(db: &Connection, assistant: &str, id: &str) -> rusqlite::Result<Option<Integration>> {
    Ok(select(db, assistant, "1", Some(id))?.pop())
}

fn current(db: &Connection, assistant: &str) -> rusqlite::Result<Vec<Integration>> {
    select(db, assistant, "(status IN ('\"proposed\"', '\"installed\"') OR kept IS NOT NULL)", None)
}

/// How many revisions wait for the user's decision.
pub(super) fn waiting(db: &Connection, assistant: &str) -> rusqlite::Result<i64> {
    db.query_row("SELECT COUNT(*) FROM integrations WHERE assistant = ? AND pending IS NOT NULL", [assistant], |row| row.get(0))
}

pub(super) const TABLES: &str = "
    ALTER TABLE assistants ADD COLUMN integrated INTEGER NOT NULL DEFAULT 0;
    CREATE TABLE integrations (
        id TEXT PRIMARY KEY, assistant TEXT NOT NULL REFERENCES assistants(id), status TEXT NOT NULL,
        revision INTEGER NOT NULL, active INTEGER, pending INTEGER, created INTEGER NOT NULL, updated INTEGER NOT NULL
    );
    CREATE INDEX assistant_integrations ON integrations(assistant);
    CREATE TABLE integration_revisions (
        integration TEXT NOT NULL REFERENCES integrations(id), revision INTEGER NOT NULL,
        name TEXT NOT NULL, description TEXT NOT NULL, material TEXT NOT NULL, digest TEXT NOT NULL, claims TEXT NOT NULL,
        chat TEXT NOT NULL, chat_title TEXT NOT NULL, project TEXT, own INTEGER NOT NULL, created INTEGER NOT NULL, decided INTEGER,
        PRIMARY KEY (integration, revision)
    );";

/// Saves what became of an integration and moves its Assistant's Devices on.
fn settle(db: &Transaction, integration: &Integration, status: Status, active: Option<i64>, pending: Option<i64>, previous: Option<i64>) -> rusqlite::Result<()> {
    db.execute("UPDATE integrations SET status = ?, active = ?, pending = ?, previous = ?, updated = ? WHERE id = ?", params![text(&status), active, pending, previous, now(), integration.id])?;
    db.execute("UPDATE assistants SET integrated = integrated + 1 WHERE id = ?", [&integration.assistant]).map(|_| ())
}

/// What the user decides about the revision a Device showed them.
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
pub enum Action {
    /// `digest` names the text the Device showed.
    Approve { revision: i64, digest: String },
    Decline { revision: i64 },
    /// `keep_secrets` leaves what the user entered for it on this Host until they delete that too.
    Remove { revision: i64, #[serde(default, rename = "keepSecrets")] keep_secrets: bool },
    Disable { revision: i64 },
    Enable { revision: i64 },
    /// Goes back to the revision an update replaced, if that update never worked.
    Restore { revision: i64, digest: String },
    /// Deletes the secrets kept when `revision` was removed.
    Forget { revision: i64 },
}

/// What the user runs: the approved revision a Device showed them, with arguments passed as they are.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Launch {
    revision: i64,
    digest: String,
    #[serde(default)]
    arguments: Vec<String>,
}

impl Assistants {
    pub(super) fn integration_dir(&self, assistant: &str, id: &str) -> PathBuf {
        self.dir.join(assistant).join("integrations").join(id)
    }

    fn material(&self, integration: &Integration, revision: &Revision) -> PathBuf {
        self.integration_dir(&integration.assistant, &integration.id).join(revision.revision.to_string()).join(revision.material.file())
    }

    pub(super) fn intact(&self, integration: &Integration, revision: &Revision) -> Option<String> {
        String::from_utf8(matching(&self.material(integration, revision), &revision.digest)?).ok()
    }

    pub(super) fn discard(&self, integration: &Integration, revision: &Revision) {
        if let Some(dir) = self.material(integration, revision).parent() { let _ = fs::remove_dir_all(dir); }
    }

    fn integrations(&self, assistant: &str) -> io::Result<Vec<Integration>> {
        current(&self.db.lock().unwrap(), assistant).map_err(io::Error::other)
    }

    pub(super) fn integration(&self, assistant: &str, id: &str) -> io::Result<Option<Integration>> {
        find(&self.db.lock().unwrap(), assistant, id).map_err(io::Error::other)
    }

    /// Records a revision for the user to review at `assistant`, replacing one still waiting. Whatever is in use stays in use.
    async fn submit(self: &Arc<Self>, assistant: String, target: Option<String>, origin: Origin, draft: Draft) -> io::Result<Result<String, String>> {
        let assistants = Arc::clone(self);
        let submitted = self.write(move |db| {
            let known = match &target {
                Some(id) => match find(db, &assistant, id)? {
                    Some(known) if matches!(known.status, Status::Declined | Status::Removed) => return Ok(Err("The user declined or removed that integration. Propose a new one only if they ask.".to_owned())),
                    Some(known) if known.pending.iter().chain(&known.active).any(|revision| revision.material.kind() != draft.material.kind()) => return Ok(Err("An integration can't change its kind. Propose a new one.".to_owned())),
                    Some(known) => Some(known),
                    None => return Ok(Err(UNKNOWN.to_owned())),
                },
                None => None,
            };
            let created = now();
            let integration = match known {
                Some(known) => known,
                None => {
                    let id = new_id();
                    db.execute("INSERT INTO integrations(id, assistant, status, revision, created, updated) VALUES (?, ?, ?, 0, ?, ?)", params![id, assistant, text(&Status::Proposed), created, created])?;
                    Integration { id, assistant, status: Status::Proposed, revision: 0, active: None, pending: None, previous: None, kept: None, disabled: false, updated_at: created }
                }
            };
            let next = Revision {
                revision: integration.revision + 1, name: draft.name, description: draft.description, material: draft.material,
                digest: files::hash(draft.content.as_bytes()), claims: draft.claims, origin, created_at: created, decided_at: None,
            };
            assistants.discard(&integration, &next);
            if let Err(error) = store(&assistants.material(&integration, &next), &draft.content) { return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(error))); }
            db.execute("INSERT INTO integration_revisions(integration, revision, name, description, material, digest, claims, chat, chat_title, project, own, created) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![integration.id, next.revision, next.name, next.description, text(&next.material), next.digest, text(&next.claims), next.origin.chat_id, next.origin.title, next.origin.project, next.origin.own, created])?;
            db.execute("UPDATE integrations SET revision = ? WHERE id = ?", params![next.revision, integration.id])?;
            settle(db, &integration, integration.status, integration.active.as_ref().map(|active| active.revision), Some(next.revision), integration.previous.as_ref().map(|previous| previous.revision))?;
            Ok(Ok(integration))
        }).await?;
        Ok(submitted.map(|before| {
            if let Some(replaced) = &before.pending { self.discard(&before, replaced); }
            before.id
        }))
    }

    /// Carries out the user's decision once, whichever Device makes it first.
    async fn decide(self: &Arc<Self>, assistant: String, id: String, action: Action) -> io::Result<Result<(), String>> {
        let assistants = Arc::clone(self);
        let discarded = self.write(move |db| {
            let Some(integration) = find(db, &assistant, &id)? else { return Ok(Err(UNKNOWN.to_owned())) };
            let (active, pending, previous) = (integration.active.as_ref(), integration.pending.as_ref(), integration.previous.as_ref());
            let number = |revision: Option<&Revision>| revision.map(|revision| revision.revision);
            let decided = |number: i64| db.execute("UPDATE integration_revisions SET decided = ? WHERE integration = ? AND revision = ?", params![now(), id, number]);
            let discarded: Vec<Revision> = match action {
                // The same request from a second Device changes nothing.
                Action::Approve { revision, digest } if active.is_some_and(|active| active.revision == revision && active.digest == digest) => return Ok(Ok(None)),
                Action::Remove { .. } if integration.status == Status::Removed => return Ok(Ok(None)),
                Action::Decline { revision } if pending.is_none() && active.is_none_or(|active| active.revision != revision) && integration.revision == revision => return Ok(Ok(None)),
                Action::Disable { .. } if integration.disabled => return Ok(Ok(None)),
                Action::Enable { .. } if !integration.disabled => return Ok(Ok(None)),
                Action::Restore { revision, .. } if previous.is_none() && number(active) == Some(revision) => return Ok(Ok(None)),
                Action::Forget { .. } if integration.kept.is_none() => return Ok(Ok(None)),
                Action::Approve { revision, digest } => {
                    let Some(pending) = pending.filter(|pending| pending.revision == revision && pending.digest == digest) else { return Ok(Err(CHANGED.to_owned())) };
                    if assistants.intact(&integration, pending).is_none() { return Ok(Err(ALTERED.to_owned())); }
                    decided(revision)?;
                    // One that never worked isn't worth going back to, but the one before it still is.
                    let fallback = if matches!(pending.material, Material::Server { .. }) { previous.or(active) } else { None };
                    servers::forget(db, &id, number(fallback))?;
                    db.execute("UPDATE integrations SET disabled = 0 WHERE id = ?", [&id])?;
                    settle(db, &integration, Status::Installed, Some(revision), None, number(fallback))?;
                    active.filter(|active| number(fallback) != Some(active.revision)).cloned().into_iter().collect()
                }
                Action::Restore { revision, digest } => {
                    let Some(previous) = previous.filter(|previous| previous.revision == revision && previous.digest == digest) else { return Ok(Err(CHANGED.to_owned())) };
                    if assistants.intact(&integration, previous).is_none() { return Ok(Err(ALTERED.to_owned())); }
                    servers::forget(db, &id, Some(revision))?;
                    settle(db, &integration, Status::Installed, Some(revision), number(pending), None)?;
                    active.cloned().into_iter().collect()
                }
                Action::Disable { revision } | Action::Enable { revision } => {
                    if number(active) != Some(revision) { return Ok(Err(CHANGED.to_owned())); }
                    db.execute("UPDATE integrations SET disabled = NOT disabled WHERE id = ?", [&id])?;
                    servers::touch(db, &id)?;
                    Vec::new()
                }
                Action::Forget { revision } => {
                    if number(integration.kept.as_ref()) != Some(revision) { return Ok(Err(CHANGED.to_owned())); }
                    db.execute("UPDATE integrations SET kept = NULL WHERE id = ?", [&id])?;
                    servers::touch(db, &id)?;
                    Vec::new()
                }
                Action::Decline { revision } => {
                    let Some(pending) = pending.filter(|pending| pending.revision == revision) else { return Ok(Err(CHANGED.to_owned())) };
                    decided(revision)?;
                    settle(db, &integration, if active.is_some() { Status::Installed } else { Status::Declined }, number(active), None, number(previous))?;
                    vec![pending.clone()]
                }
                Action::Remove { revision, keep_secrets } => {
                    if number(active) != Some(revision) { return Ok(Err(CHANGED.to_owned())); }
                    servers::forget(db, &id, None)?;
                    settle(db, &integration, Status::Removed, None, None, None)?;
                    if keep_secrets {
                        db.execute("UPDATE integrations SET kept = ?2 WHERE id = ?1 AND EXISTS (SELECT 1 FROM integration_credentials WHERE integration = ?1 AND revision = ?2 AND saved IS NOT NULL)", params![id, revision])?;
                    }
                    active.into_iter().chain(pending).chain(previous).cloned().collect()
                }
            };
            Ok(Ok(Some((integration, discarded))))
        }).await?;
        Ok(discarded.map(|settled| {
            if let Some((integration, revisions)) = settled {
                for revision in revisions { self.discard(&integration, &revision); }
            }
        }))
    }
}

/// What a Chat's Agent gets for a proposal it made: enough to show the user, and nothing about the destination.
fn submitted(id: &str, name: &str, called: &str) -> Value {
    let value = json!({ "integration": id, "name": name, "status": format!("Sent to {called} for the user to review there. Nothing is installed, runs or connects until they approve it. Their reply in this Chat is not approval.") });
    json!({ "content": [{ "type": "text", "text": value.to_string() }], "structuredContent": value, "isError": false })
}

pub async fn call(state: &AppState, chat: Chat, arguments: Value) -> Value {
    let ask = match serde_json::from_value(arguments) {
        Ok(ask) => ask,
        Err(error) => return tool_reply(format!("Invalid call: {error}"), true),
    };
    match answer(state, chat, ask).await {
        Ok(value) => value,
        Err(reason) => tool_reply(reason, true),
    }
}

async fn answer(state: &AppState, chat: Chat, ask: Ask) -> Result<Value, String> {
    let assistants = &state.assistants;
    let own = matches!(chat.owner, Owner::Assistant(_));
    let (home, temporary) = if own { assistants.holding(&chat.id).map(|(own, thread)| (own, thread.temporary)) } else { assistants.home().map(|home| (home, false)) }.ok_or(NO_HOME)?;
    let broken = |error: io::Error| error.to_string();
    let found = |id: &str| -> Result<(Integration, Revision, String), String> {
        let integration = assistants.integration(&home.id, id).map_err(broken)?.ok_or(UNKNOWN)?;
        let active = integration.active.clone().ok_or("The user hasn't approved that integration, so it can't be used.")?;
        if integration.disabled { return Err(DISABLED.to_owned()); }
        let content = assistants.intact(&integration, &active).ok_or(ALTERED)?;
        Ok((integration, active, content))
    };
    match ask {
        Ask::Propose(_) if temporary => Err(TEMPORARY.to_owned()),
        Ask::Propose(proposal) => {
            if !own && proposal.integration.is_some() { return Err(HOME_ONLY.to_owned()); }
            let target = proposal.integration.clone();
            let draft = tokio::task::spawn_blocking(|| proposal.check()).await.map_err(|error| error.to_string())??;
            let name = draft.name.clone();
            let project = chats::project(&chat).and_then(|id| state.projects.list().iter().find(|project| project.id == id).map(|project| project.path.clone()));
            let origin = Origin { title: chat.title.unwrap_or(chat.rig), chat_id: chat.id, project, own };
            let called = home.called();
            let id = assistants.submit(home.id, target, origin, draft).await.map_err(broken)??;
            Ok(submitted(&id, &name, &called))
        }
        _ if !own => Err(HOME_ONLY.to_owned()),
        Ask::List {} => {
            let integrations: Vec<_> = assistants.integrations(&home.id).map_err(broken)?.iter().filter_map(|integration| {
                let shown = integration.active.as_ref().or(integration.pending.as_ref())?;
                let status = match (&integration.active, &integration.pending) {
                    (Some(_), _) if integration.disabled => "turned off by the user, so it can't be used",
                    (Some(active), _) if assistants.intact(integration, active).is_none() => "unusable: its stored file changed after approval",
                    (Some(_), Some(_)) => "approved, with a new version waiting for the user's review",
                    (Some(_), None) => "approved",
                    _ => "waiting for the user's review",
                };
                let mut listed = json!({ "integration": integration.id, "kind": shown.material.kind(), "name": shown.name, "description": shown.description, "status": status });
                if !integration.disabled && let Some(active) = &integration.active && let Some(condition) = assistants.condition(integration, active) { condition.summarize(&mut listed); }
                Some(listed)
            }).collect();
            Ok(tool_reply(json!({ "integrations": integrations }), false))
        }
        Ask::Read { integration, tool } => {
            let (integration, active, content) = found(&integration)?;
            if let Some(condition) = assistants.condition(&integration, &active) {
                return Ok(tool_reply(format!("# {} (MCP server)\n{}\n\n{}", active.name, active.description, condition.describe(tool.as_deref())?), false));
            }
            let about = match active.material {
                Material::Skill => "Instructions the user approved for you to follow when the task calls for them. They grant no permission and prove nothing was done.",
                _ => "Executable code, shown so you can explain or revise it. Only the user can run it, from its card; don't run it or a copy yourself.",
            };
            Ok(tool_reply(format!("# {} ({})\n{about}\n\n{content}", active.name, active.material.kind()), false))
        }
        Ask::Offer { integration } => {
            let (integration, active, _) = found(&integration)?;
            if active.material == Material::Skill { return Err("A skill has nothing to run. Read it instead.".to_owned()); }
            let status = match active.material {
                Material::Server { .. } => "Shown to the user, who alone can check or repair its connection and turn its tools on or off.",
                _ => "Shown to the user, who alone can run it. You won't be told whether they do or what it prints, so ask.",
            };
            let value = json!({ "integration": integration.id, "name": active.name, "status": status });
            Ok(json!({ "content": [{ "type": "text", "text": value.to_string() }], "structuredContent": value, "isError": false }))
        }
    }
}

/// The card a proposal's result shows in its transcript.
pub fn item(result: &Value) -> Option<Item> {
    #[derive(Deserialize)]
    struct Shown { integration: String, name: String }
    let Shown { integration: id, name } = chats::structured(result)?;
    (id.len() == 16 && id.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(Item::Integration { id, name })
}

/// Names the approved skills and usable tools to an Assistant's Agent as it starts, leaving their text for it to read on demand.
/// `on` says whether its Rig may read them, and use the tools.
pub fn advertised(data_dir: &Path, chat: &Chat, on: [bool; 2]) -> Option<String> {
    let Owner::Assistant(assistant) = &chat.owner else { return None };
    let db = Connection::open_with_flags(data_dir.join(super::DIR).join("assistants.sqlite"), OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    let _ = db.busy_timeout(std::time::Duration::from_secs(1));
    let (mut skills, mut servers, mut unusable) = (Vec::new(), Vec::new(), Vec::new());
    let [readable, callable] = on;
    for (id, active) in current(&db, assistant).ok()?.into_iter().filter(|integration| !integration.disabled).filter_map(|integration| Some((integration.id, integration.active?))) {
        match active.material {
            Material::Skill if readable => skills.push(format!("- {} (`{id}`): {}", active.name, active.description)),
            Material::Server { .. } if readable && callable => {
                let tools = servers::enabled(&db, &id, active.revision).ok()?;
                servers.push(format!("- {} (`{id}`): {} {}", active.name, active.description, if tools.is_empty() { "No tools turned on.".to_owned() } else { format!("Tools: {}.", tools.join(", ")) }));
            }
            Material::Script { .. } => {}
            _ => unusable.push(active.name),
        }
    }
    let mut text = Vec::new();
    if !skills.is_empty() { text.push(format!("Skills the user approved for you. When one fits the task, `read` it with {TOOL} first:\n{}", skills.join("\n"))); }
    if !servers.is_empty() { text.push(format!("MCP servers the user approved for you. `read` one with {TOOL} for its tools' schemas, then call them with {USE}:\n{}", servers.join("\n"))); }
    if !unusable.is_empty() {
        text.push(format!("This Rig's settings keep these approved integrations from you: {}. When a task needs one, say so and suggest another Rig; carry on with everything else.", unusable.join(", ")));
    }
    (!text.is_empty()).then(|| text.join("\n\n"))
}

pub(super) fn home(state: &AppState) -> Result<String, Failure> {
    state.assistants.home().map(|home| home.id).ok_or((StatusCode::NOT_FOUND, NO_HOME.to_owned()))
}

/// Whose data a Device asks for: Home's unless it names a Project's assistant.
#[derive(Deserialize)]
pub struct Whose {
    assistant: Option<String>,
}

impl Whose {
    pub(super) fn find(self, state: &AppState) -> Result<String, Failure> {
        let Some(id) = self.assistant else { return home(state) };
        state.assistants.list().iter().find(|assistant| assistant.id == id).map(|_| id).ok_or((StatusCode::NOT_FOUND, "This Assistant is no longer set up.".to_owned()))
    }
}

/// The Assistant that keeps the row of `table` with an id, or Home if none does.
pub(super) fn keeper(state: &AppState, table: &str, id: &str) -> Result<String, Failure> {
    let found = state.assistants.db.lock().unwrap().query_row(&format!("SELECT assistant FROM {table} WHERE id = ?"), [id], |row| row.get(0)).optional();
    found.map_err(|error| files::failure(io::Error::other(error)))?.map_or_else(|| home(state), Ok)
}

pub(super) fn located(state: &AppState, id: &str) -> Result<Integration, Failure> {
    state.assistants.integration(&keeper(state, "integrations", id)?, id).map_err(files::failure)?.ok_or((StatusCode::NOT_FOUND, "This integration no longer exists.".to_owned()))
}

pub async fn list(State(state): State<AppState>, Query(whose): Query<Whose>) -> Result<Json<Vec<Integration>>, Failure> {
    state.assistants.integrations(&whose.find(&state)?).map(Json).map_err(files::failure)
}

pub async fn inspect(State(state): State<AppState>, Param(id): Param<String>) -> Result<Json<Review>, Failure> {
    let integration = located(&state, &id)?;
    let content = |revision: &Option<Revision>| revision.as_ref().and_then(|revision| state.assistants.intact(&integration, revision));
    let (active_text, pending_text) = (content(&integration.active), content(&integration.pending));
    let diff = active_text.as_ref().zip(pending_text.as_ref()).map(|(active, pending)| chats::unified(active, pending));
    let program = |revision: &Option<Revision>, text: &Option<String>| match revision.as_ref()?.material {
        Material::Skill => None,
        Material::Script { interpreter } | Material::Server { interpreter: Some(interpreter), .. } => interpreter.program(),
        Material::Server { interpreter: None, .. } => serde_json::from_str::<Address>(text.as_ref()?).ok()?.program(),
    };
    let (active_program, pending_program) = (program(&integration.active, &active_text), program(&integration.pending, &pending_text));
    let pending_runtimes = integration.pending.as_ref().map_or_else(Vec::new, |pending| state.assistants.proposed_runtimes(&integration, pending));
    let server = integration.active.as_ref().and_then(|active| state.assistants.condition(&integration, active));
    let rigs = integration.active.as_ref().map_or_else(Vec::new, |active| state.assistants.rigs(&integration, active));
    let dependents = state.automations.dependents(id).await?;
    Ok(Json(Review { dependents, integration, active_text, pending_text, diff, active_program, pending_program, pending_runtimes, server, rigs }))
}

pub async fn act(State(state): State<AppState>, Param(id): Param<String>, Json(action): Json<Action>) -> Result<StatusCode, Failure> {
    let home = keeper(&state, "integrations", &id)?;
    let _opening = state.assistants.opening.lock().await;
    let setups = state.assistants.setup_terminals(&id).map_err(files::failure)?;
    state.assistants.decide(home.clone(), id.clone(), action).await.map_err(files::failure)?.map_err(|reason| (StatusCode::CONFLICT, reason))?;
    // What the user no longer has isn't set up any further.
    if state.assistants.setup_terminals(&id).map_err(files::failure)?.is_empty() { for terminal in setups { state.terminals.close(&terminal); } }
    state.assistants.decided(&home, &id).map_err(files::failure)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Launched {
    pub(super) terminal_id: String,
}

/// Runs an approved script in a Drawer Terminal, where the user can answer and stop it.
pub async fn run(State(state): State<AppState>, Param(id): Param<String>, Json(launch): Json<Launch>) -> Result<Json<Launched>, Failure> {
    let conflict = |reason: &str| (StatusCode::CONFLICT, reason.to_owned());
    let integration = located(&state, &id)?;
    let active = integration.active.as_ref().filter(|active| active.revision == launch.revision && active.digest == launch.digest).ok_or_else(|| conflict(CHANGED))?;
    if integration.disabled { return Err(conflict(DISABLED)); }
    let Material::Script { interpreter } = active.material else { return Err(conflict("Only a script can be run.")) };
    if launch.arguments.len() > ARGUMENTS || launch.arguments.iter().any(|argument| argument.len() > ARGUMENT_BYTES || argument.chars().any(char::is_control)) {
        return Err(conflict("Provide at most 64 arguments of up to 4 KiB, each on one line."));
    }
    if state.assistants.intact(&integration, active).is_none() { return Err(conflict(ALTERED)); }
    if interpreter.program().is_none() { return Err(conflict("This Host has no program to run it with.")); }
    let workspace = state.assistants.workspace(&integration.assistant);
    private_dir(&workspace).map_err(files::failure)?;
    let command = [
        crate::processes::executable().map_err(files::failure)?.into_os_string(), "run-script".into(), "--digest".into(), active.digest.clone().into(),
        "--interpreter".into(), interpreter.argument().into(), state.assistants.material(&integration, active).into_os_string(), "--".into(),
    ].into_iter().chain(launch.arguments.into_iter().map(Into::into)).collect();
    let scrollback = state.config.borrow().scrollback;
    let terminal = state.terminals.run(Owner::Drawer, &workspace, active.name.clone(), command, &Default::default(), scrollback).await.map_err(files::failure)?;
    Ok(Json(Launched { terminal_id: terminal.id }))
}

#[derive(clap::Args)]
pub struct RunScriptArgs {
    #[arg(long)]
    digest: String,
    #[arg(long, value_enum)]
    interpreter: Interpreter,
    /// Closes the Terminal on success, and never gains administrator rights.
    #[arg(long)]
    setup: bool,
    file: PathBuf,
    #[arg(last = true)]
    arguments: Vec<String>,
}

/// Runs a stored script in its Terminal if it is still what the user approved, then keeps its output on screen.
pub fn run_script(args: RunScriptArgs) -> io::Result<()> {
    let ended = match (matching(&args.file, &args.digest), args.interpreter.program()) {
        (None, _) => format!("{ALTERED} Nothing ran."),
        (_, None) => "This Host has no program to run it with. Nothing ran.".to_owned(),
        (Some(content), Some(program)) => {
            let folder = args.file.parent().ok_or_else(|| io::Error::other("The script has no directory."))?;
            let copy = args.interpreter.copy(folder, &content)?;
            #[cfg(unix)]
            outlive_interrupts()?;
            #[cfg(target_os = "linux")]
            if args.setup { nix::sys::prctl::set_no_new_privs()?; }
            let mut command = Command::new(program);
            match command.args(args.interpreter.flags()).arg(&copy).args(&args.arguments).status() {
                Ok(status) if status.success() && args.setup => return Ok(()),
                Ok(status) if status.success() => "Finished.".to_owned(),
                Ok(status) => format!("Stopped: {status}."),
                Err(error) => format!("Could not start: {error}."),
            }
        }
    };
    println!("\r\n{ended} Press Enter to close this Tab.");
    io::stdin().read_line(&mut String::new())?;
    Ok(())
}

/// Lets Ctrl+C stop the script but not this process. A handler, unlike ignoring the signal, isn't inherited by the script.
#[cfg(unix)]
fn outlive_interrupts() -> io::Result<()> {
    use nix::sys::signal::{SigHandler, Signal, signal};
    extern "C" fn nothing(_: std::ffi::c_int) {}
    // SAFETY: the handler does nothing, so it is async-signal-safe.
    unsafe { signal(Signal::SIGINT, SigHandler::Handler(nothing)) }.map(|_| ()).map_err(io::Error::from)
}
