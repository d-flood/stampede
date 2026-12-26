//! What an Assistant has learned: facts the user can inspect and change, each with the conversation it came from.
//! They are its knowledge, not an index of its Sessions, so nothing here can be rebuilt from history.

use std::{collections::HashMap, fmt, io, sync::Arc};

use axum::{Json, extract::{Path as Param, Query, State}, http::{StatusCode, header}, response::IntoResponse};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Assistants, Began, TEMPORARY, Thread, briefing, identity::{self, Document, Role}, integrations::{Whose, deceptive, keeper}, is_id, learning, meaning::{self, Reason}, new_id, now, recall::{self, Given}, scope::{self, Scope, Source}};
use crate::{AppState, chats::{self, Chat, Item, sessions::Known, tool_reply}, files::{self, Failure}, holder::Owner};

pub const TOOL: &str = "home_memory";
pub const CLAUDE_TOOL: &str = "mcp__stampede_chat__home_memory";
/// How many characters of facts an Assistant brings to every Thread. The rest wait in long-term memory.
const CORE_CHARS: usize = 4000;
/// What a fact counts for at least, as each also carries its id into the prompt.
const LEAST_CHARS: usize = 40;
const FACT_CHARS: usize = 500;
const LISTED: usize = 40;
/// How many similar facts a save points out, as one of them may be what it should have corrected.
const RELATED: usize = 3;
const HEADER: &str = "# Core memory";

const STALE: &str = "This memory changed since you saw it. Look at what it says now, then try again.";
const GONE: &str = "This memory was already forgotten or undone.";
const FULL: &str = "Pinned memories would no longer fit in core memory. Unpin or shorten one first.";
const TWIN: &str = "Another memory already says that.";
const MOVED: &str = "Memory changed since you reviewed this. Review it again.";
const FORGOTTEN: &str = "The user had Home forget or undo what it kept from that message, so nothing more is kept from it. If they want it back, ask them to say so.";
const SUPERSEDED: &str = "The user has since corrected what Home kept from that message, so nothing more is kept from it. What you know now comes first.";
const KEPT: &str = "The user told you that or confirmed it, so you can't replace it with something you picked up. Ask them, and use `remember` if they agree.";
const UNSAID: &str = "The user didn't write that in this conversation. Give their exact words as `quote`, not something they quoted or another source.";
const HOLDS_EXCLUDED: &str = "This Session read a Project the user has since excluded, so nothing from it is kept. The user can start a new Session in this Thread first.";

pub(super) const TABLES: &str = "
    ALTER TABLE assistants ADD COLUMN taught INTEGER NOT NULL DEFAULT 0;
    CREATE TABLE facts (
        id TEXT PRIMARY KEY, assistant TEXT NOT NULL REFERENCES assistants(id), project TEXT, path TEXT,
        status TEXT NOT NULL DEFAULT 'active', revision INTEGER NOT NULL DEFAULT 1, pinned INTEGER NOT NULL DEFAULT 0, created INTEGER NOT NULL
    );
    CREATE INDEX assistant_facts ON facts(assistant, status);
    CREATE TABLE fact_contents (
        fact TEXT NOT NULL REFERENCES facts(id), revision INTEGER NOT NULL, content TEXT NOT NULL, category TEXT NOT NULL,
        importance INTEGER NOT NULL, origin TEXT NOT NULL, created INTEGER NOT NULL, superseded INTEGER,
        PRIMARY KEY (fact, revision)
    );
    CREATE TABLE fact_evidence (
        fact TEXT NOT NULL REFERENCES facts(id), revision INTEGER NOT NULL, source TEXT NOT NULL REFERENCES sources(id),
        message TEXT NOT NULL, label TEXT NOT NULL, created INTEGER NOT NULL,
        PRIMARY KEY (fact, source, message)
    );
    CREATE TABLE forgotten_evidence (
        assistant TEXT NOT NULL REFERENCES assistants(id), source TEXT NOT NULL REFERENCES sources(id), message TEXT NOT NULL, created INTEGER NOT NULL,
        PRIMARY KEY (assistant, source, message)
    ) WITHOUT ROWID;";

/// Lets each revision of a fact cite the same message, and names the Session of the Thread it was learned in.
pub(super) const PROVENANCE: &str = "
    CREATE TABLE cited (
        fact TEXT NOT NULL REFERENCES facts(id), revision INTEGER NOT NULL, source TEXT NOT NULL REFERENCES sources(id),
        message TEXT NOT NULL, label TEXT NOT NULL, created INTEGER NOT NULL, thread TEXT, epoch INTEGER,
        PRIMARY KEY (fact, revision, source, message)
    );
    INSERT INTO cited SELECT fact, revision, source, message, label, created, NULL, NULL FROM fact_evidence ORDER BY rowid;
    DROP TABLE fact_evidence;
    ALTER TABLE cited RENAME TO fact_evidence;
    CREATE INDEX evidence_message ON fact_evidence(message);";

/// The rest of a query for the evidence `e` of what facts of the Assistant `?1` said before a correction that it doesn't support.
pub(super) const CORRECTED: &str = "fact_evidence e JOIN facts f ON f.id = e.fact JOIN fact_contents c ON c.fact = f.id AND c.superseded IS NULL
    WHERE f.assistant = ?1 AND f.status = 'active' AND e.revision < c.revision
        AND NOT EXISTS (SELECT 1 FROM fact_evidence n WHERE n.fact = e.fact AND n.message = e.message AND n.revision >= c.revision)";

/// Why a change was refused, which undoes the whole transaction it was part of.
#[derive(Debug)]
struct Refused(String);

impl fmt::Display for Refused {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result { formatter.write_str(&self.0) }
}

impl std::error::Error for Refused {}

pub(super) fn refuse<T>(reason: impl Into<String>) -> rusqlite::Result<T> {
    Err(rusqlite::Error::ToSqlConversionFailure(Box::new(Refused(reason.into()))))
}

fn refusal(error: &io::Error) -> Option<String> {
    refused(error.get_ref()?.downcast_ref()?).map(str::to_owned)
}

pub(super) fn refused(error: &rusqlite::Error) -> Option<&str> {
    match error {
        rusqlite::Error::ToSqlConversionFailure(inner) => inner.downcast_ref::<Refused>().map(|refused| refused.0.as_str()),
        _ => None,
    }
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Category {
    Preference,
    Person,
    Project,
    #[default]
    Fact,
}

impl Category {
    fn name(self) -> &'static str {
        match self {
            Self::Preference => "preference",
            Self::Person => "person",
            Self::Project => "project",
            Self::Fact => "fact",
        }
    }
}

/// How sure an Assistant can be of a fact, least first.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Origin {
    /// It worked the fact out, which the user hasn't confirmed.
    Inferred,
    /// The user said so in passing.
    Stated,
    /// The user asked for it to be kept, wrote it or confirmed it.
    Explicit,
}

impl Origin {
    fn name(self) -> &'static str {
        match self {
            Self::Inferred => "inferred",
            Self::Stated => "stated",
            Self::Explicit => "explicit",
        }
    }

    fn named(name: &str) -> Self {
        [Self::Stated, Self::Explicit].into_iter().find(|origin| origin.name() == name).unwrap_or(Self::Inferred)
    }
}

/// Names a message by its text.
pub(super) fn named(message: &str) -> String {
    files::hash(message.as_bytes())[..16].to_owned()
}

/// Where the user said something, by the Host's own record of the Chat.
pub(super) struct Evidence {
    pub(super) source: Source,
    /// Names the user's message by its text, which stays the same however its Session is replayed or indexed. Empty if there was none.
    pub(super) message: String,
    pub(super) label: String,
    pub(super) thread: String,
    /// Which of the Thread's Sessions, or the one it is on without it.
    pub(super) epoch: Option<i64>,
}

impl Evidence {
    pub(super) fn of(state: &AppState, chat: &Chat, thread: &Thread) -> Self {
        Self {
            source: chat.session_key().map_or_else(|| Source::Chat(chat.id.clone()), Source::Session),
            message: state.chats.asked(&chat.id).map(|text| named(&text)).unwrap_or_default(),
            label: thread.title.clone(),
            thread: thread.id.clone(),
            epoch: None,
        }
    }

    /// The latest message in which the user wrote `quote`, and its text. A Handoff only repeats an earlier Session, so it is none.
    fn quoting(state: &AppState, chat: &Chat, thread: &Thread, quote: &str) -> Option<(Self, String)> {
        let handoff = thread.began.or_else(|| thread.sessions.last()?.began) == Some(Began::Handoff);
        let message = state.chats.said(&chat.id, usize::from(handoff), |message| learning::wrote(message, quote))?;
        Some((Self { message: named(&message), ..Self::of(state, chat, thread) }, message))
    }
}

#[derive(Serialize)]
pub(super) struct Heard {
    pub(super) id: String,
    pub(super) label: String,
    at: i64,
    /// The user removed the Thread it was heard in.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    gone: bool,
}

/// What a memory said until a correction.
#[derive(Serialize)]
struct Earlier {
    content: String,
    until: i64,
}

/// The Project a fact is about.
#[derive(Serialize)]
struct About {
    id: String,
    path: String,
    /// The user excluded it, so the Assistant doesn't get the fact.
    excluded: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Fact {
    pub(super) id: String,
    pub(super) revision: i64,
    pub(super) content: String,
    category: String,
    pub(super) importance: i64,
    pub(super) origin: Origin,
    pub(super) pinned: bool,
    /// The Assistant doesn't get it, as the user excluded the Project it is about or one its Session had read when it was inferred.
    pub(super) withheld: bool,
    /// Whether it is among those every Thread gets.
    pub(super) core: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    project: Option<About>,
    created_at: i64,
    pub(super) updated_at: i64,
    pub(super) sources: Vec<Heard>,
    earlier: Vec<Earlier>,
}

impl Fact {
    fn check_project(&self, project: Option<&Known>) -> rusqlite::Result<()> {
        if let Some(project) = project && !self.project.as_ref().is_some_and(|about| about.id == project.owner() && about.path == project.path) {
            return refuse("A correction can't change a memory's Project. Save a separate memory for that Project.");
        }
        Ok(())
    }

    fn size(&self) -> usize {
        self.content.chars().count().max(LEAST_CHARS)
    }

    pub(super) fn says(&self, content: &str) -> bool {
        self.content.to_lowercase() == content.to_lowercase()
    }

    /// Whether a correction did away with exactly that text.
    pub(super) fn said(&self, content: &str) -> bool {
        self.earlier.iter().any(|earlier| earlier.content.to_lowercase() == content.to_lowercase())
    }
}

/// Every fact in use: pins first, then the most important, then the newest. Core memory is those that fit, in that order, but no guesses.
pub(super) fn facts(db: &Connection, assistant: &str) -> rusqlite::Result<Vec<Fact>> {
    let mut query = db.prepare_cached(&format!("
        SELECT f.id, f.revision, f.pinned, f.project, f.path, f.created, c.content, c.category, c.importance, c.origin, c.created,
            EXISTS (SELECT 1 FROM excluded_roots e WHERE e.assistant = f.assistant AND {}),
            c.origin = 'inferred' AND EXISTS (
                SELECT 1 FROM fact_evidence w JOIN evidence s ON s.thread = w.thread AND s.epoch = w.epoch JOIN excluded_roots e ON e.assistant = f.assistant AND {}
                WHERE w.fact = f.id AND w.revision >= c.revision)
        FROM facts f JOIN fact_contents c ON c.fact = f.id AND c.superseded IS NULL
        WHERE f.assistant = ?1 AND f.status = 'active' ORDER BY f.pinned DESC, c.importance DESC, c.created DESC, f.rowid DESC", scope::within("f", "e.project", "e.path", "?2"), scope::within("s", "e.project", "e.path", "?2")))?;
    let mut sources = db.prepare_cached("SELECT source, label, MAX(created), EXISTS (SELECT 1 FROM threads WHERE id = thread AND removed IS NOT NULL) FROM fact_evidence WHERE fact = ? GROUP BY source, message ORDER BY MAX(created) DESC, MAX(rowid) DESC")?;
    let mut earlier = db.prepare_cached("SELECT content, superseded FROM fact_contents WHERE fact = ? AND superseded IS NOT NULL ORDER BY revision DESC")?;
    let mut left = CORE_CHARS;
    query.query_map(params![assistant, std::path::MAIN_SEPARATOR_STR], |row| {
        let id: String = row.get(0)?;
        let project = row.get::<_, Option<String>>(3)?.zip(row.get(4)?);
        let excluded: bool = row.get(11)?;
        Ok(Fact {
            sources: sources.query_map([&id], |row| Ok(Heard { id: row.get(0)?, label: row.get(1)?, at: row.get(2)?, gone: row.get(3)? }))?.collect::<rusqlite::Result<_>>()?,
            earlier: earlier.query_map([&id], |row| Ok(Earlier { content: row.get(0)?, until: row.get(1)? }))?.collect::<rusqlite::Result<_>>()?,
            id, revision: row.get(1)?, pinned: row.get(2)?, core: false, withheld: excluded || row.get(12)?, project: project.map(|(id, path)| About { id, path, excluded }),
            created_at: row.get(5)?, content: row.get(6)?, category: row.get(7)?, importance: row.get(8)?, origin: Origin::named(&row.get::<_, String>(9)?), updated_at: row.get(10)?,
        })
    })?.map(|fact| fact.map(|mut fact| {
        fact.core = !fact.withheld && fact.origin != Origin::Inferred && fact.size() <= left;
        if fact.core { left -= fact.size(); }
        fact
    })).collect()
}

/// `MEMORY.md`: core memory, with ids that tell an edited line from a new one.
pub(super) fn render(facts: &[Fact]) -> String {
    let lines = facts.iter().filter(|fact| fact.core).map(|fact| format!("- {} <!-- {} -->\n", fact.content, fact.id));
    format!("{HEADER}\n\n{}", lines.collect::<String>())
}

/// The facts of a `MEMORY.md`, each with its id if it names one.
fn parse(text: &str) -> Vec<(Option<String>, String)> {
    text.lines().map(str::trim).filter(|line| !line.is_empty() && *line != HEADER).filter_map(|line| {
        let (line, id) = match line.rsplit_once("<!--").and_then(|(line, id)| Some((line, id.strip_suffix("-->")?.trim()))) {
            Some((line, id)) if is_id(id) => (line, Some(id.to_owned())),
            _ => (line, None),
        };
        let content = squash(line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")).unwrap_or(line));
        (!content.is_empty()).then_some((id, content))
    }).collect()
}

pub(super) fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn checked(text: &str) -> Result<String, String> {
    if text.chars().any(|ch| deceptive(ch) && !ch.is_whitespace()) { return Err("A memory can't contain hidden or direction-changing characters.".to_owned()); }
    let text = squash(text);
    if let Some(reason) = learning::barred(&text) { return Err(reason.to_owned()); }
    match text.chars().count() {
        0 => Err("A memory needs some text.".to_owned()),
        // The comment markers would end the id that follows it in MEMORY.md.
        _ if text.contains("<!--") || text.contains("-->") => Err("A memory can't contain a Markdown comment.".to_owned()),
        1..=FACT_CHARS => Ok(text),
        _ => Err(format!("A memory holds up to {FACT_CHARS} characters. Shorten “{}…”.", text.chars().take(40).collect::<String>())),
    }
}

fn check(text: &str) -> rusqlite::Result<String> {
    checked(text).or_else(refuse)
}

pub(super) struct Note {
    pub(super) content: String,
    pub(super) category: Category,
    pub(super) importance: i64,
    pub(super) project: Option<Known>,
    pub(super) origin: Origin,
}

fn witness(db: &Transaction, fact: &str, revision: i64, evidence: Option<&Evidence>) -> rusqlite::Result<()> {
    let Some(Evidence { source, message, label, thread, epoch }) = evidence else { return Ok(()) };
    let source = scope::keep(db, source)?;
    db.execute("INSERT OR IGNORE INTO fact_evidence(fact, revision, source, message, label, created, thread, epoch) SELECT ?, ?, ?, ?, ?, ?, id, ifnull(?, epoch) FROM threads WHERE id = ?", params![fact, revision, source, message, label, now(), epoch, thread]).map(|_| ())
}

fn write(db: &Transaction, fact: &str, revision: i64, content: &str, category: &str, importance: i64, origin: Origin) -> rusqlite::Result<()> {
    db.execute("INSERT INTO fact_contents(fact, revision, content, category, importance, origin, created) VALUES (?, ?, ?, ?, ?, ?, ?)", params![fact, revision, content, category, importance, origin.name(), now()]).map(|_| ())
}

/// Records that a fact is surer than it was, which gives it a new revision.
fn vouch(db: &Transaction, fact: &Fact, origin: Origin) -> rusqlite::Result<i64> {
    db.execute("UPDATE fact_contents SET origin = ? WHERE fact = ? AND superseded IS NULL", params![origin.name(), fact.id])?;
    advance(db, fact)
}

/// Refuses evidence the user has already dealt with by forgetting or correcting what it led to, however it comes up again.
pub(super) fn fresh(db: &Transaction, assistant: &str, evidence: &Evidence, explicit: bool) -> rusqlite::Result<()> {
    if evidence.message.is_empty() { return Ok(()); }
    let spent = |rest: &str| db.query_row(&format!("SELECT EXISTS (SELECT 1 FROM {rest} AND e.message = ?2)"), [assistant, &evidence.message], |row| row.get::<_, bool>(0));
    let forgotten = if explicit { "forgotten_evidence e WHERE e.assistant = ?1 AND NOT e.automatic_only" } else { "forgotten_evidence e WHERE e.assistant = ?1" };
    if spent(forgotten)? { return refuse(FORGOTTEN); }
    if spent(CORRECTED)? { return refuse(SUPERSEDED); }
    Ok(())
}

/// Saves a fact, and gives its id and revision. One already known only gains the evidence, and gives no revision to undo.
fn remember(db: &Transaction, assistant: &str, note: Note, evidence: Option<&Evidence>) -> rusqlite::Result<(String, Option<i64>)> {
    if let Some(known) = facts(db, assistant)?.into_iter().find(|fact| fact.says(&note.content)) {
        known.check_project(note.project.as_ref())?;
        let revision = if note.origin > known.origin { vouch(db, &known, note.origin)? } else { known.revision };
        witness(db, &known.id, revision, evidence)?;
        return Ok((known.id, None));
    }
    let id = new_id();
    let (project, path) = note.project.map(|project| (project.owner().to_owned(), project.path)).unzip();
    db.execute("INSERT INTO facts(id, assistant, project, path, created) VALUES (?, ?, ?, ?, ?)", params![id, assistant, project, path, now()])?;
    write(db, &id, 1, &note.content, note.category.name(), note.importance, note.origin)?;
    witness(db, &id, 1, evidence)?;
    Ok((id, Some(1)))
}

/// Saves what the user said in passing or a guess from it, neither of which outranks what they asked for.
pub(super) fn learn(db: &Transaction, assistant: &str, note: Note, replaced: Option<(String, i64)>, evidence: &Evidence) -> rusqlite::Result<(String, Option<i64>)> {
    if (replaced.is_none() || note.origin == Origin::Inferred) && facts(db, assistant)?.iter().any(|fact| fact.said(&note.content)) {
        return refuse(SUPERSEDED);
    }
    let Some((id, revision)) = replaced else { return remember(db, assistant, note, Some(evidence)) };
    if seen(db, assistant, &id, revision)?.origin > note.origin { return refuse(KEPT); }
    let next = correct(db, assistant, &id, revision, &note.content, note.origin, Some(evidence))?;
    Ok((id, (next != revision).then_some(next)))
}

/// A fact in use, unless it changed since whoever asks saw `revision` of it.
fn seen(db: &Transaction, assistant: &str, id: &str, revision: i64) -> rusqlite::Result<Fact> {
    let Some(fact) = facts(db, assistant)?.into_iter().find(|fact| fact.id == id) else { return refuse(GONE) };
    if fact.revision != revision { return refuse(STALE); }
    Ok(fact)
}

fn advance(db: &Transaction, fact: &Fact) -> rusqlite::Result<i64> {
    db.execute("UPDATE facts SET revision = ? WHERE id = ?", params![fact.revision + 1, fact.id])?;
    Ok(fact.revision + 1)
}

/// Keeps pins within core memory, which nothing else may push them out of.
fn fits(db: &Transaction, assistant: &str) -> rusqlite::Result<()> {
    if facts(db, assistant)?.iter().filter(|fact| fact.pinned).map(Fact::size).sum::<usize>() > CORE_CHARS { return refuse(FULL); }
    Ok(())
}

/// Puts new text in place of what a fact says, which stays on record as superseded.
pub(super) fn correct(db: &Transaction, assistant: &str, id: &str, revision: i64, content: &str, origin: Origin, evidence: Option<&Evidence>) -> rusqlite::Result<i64> {
    let fact = seen(db, assistant, id, revision)?;
    if fact.content == content && origin <= fact.origin { return Ok(revision); }
    if facts(db, assistant)?.iter().any(|other| other.id != id && other.says(content)) { return refuse(TWIN); }
    let next = advance(db, &fact)?;
    db.execute("UPDATE fact_contents SET superseded = ? WHERE fact = ? AND superseded IS NULL", params![now(), id])?;
    write(db, id, next, content, &fact.category, fact.importance, origin)?;
    witness(db, id, next, evidence)?;
    db.execute("DELETE FROM suggestions WHERE fact = ?", [id])?;
    if fact.pinned && content.chars().count() > fact.size() { fits(db, assistant)?; }
    Ok(next)
}

fn pin(db: &Transaction, assistant: &str, id: &str, revision: i64, pinned: bool) -> rusqlite::Result<()> {
    let fact = seen(db, assistant, id, revision)?;
    if fact.pinned == pinned { return Ok(()); }
    if pinned { vouch(db, &fact, Origin::Explicit)?; } else { advance(db, &fact)?; }
    db.execute("UPDATE facts SET pinned = ? WHERE id = ?", params![pinned, id])?;
    if pinned { fits(db, assistant)?; }
    Ok(())
}

fn confirm(db: &Transaction, assistant: &str, id: &str, revision: i64) -> rusqlite::Result<()> {
    vouch(db, &seen(db, assistant, id, revision)?, Origin::Explicit)?;
    Ok(())
}

/// Keeps the evidence of a fact, from `revision` on, out of anything learned later.
fn suppress(db: &Transaction, assistant: &str, id: &str, revision: i64, automatic_only: bool) -> rusqlite::Result<()> {
    db.execute("INSERT INTO forgotten_evidence(assistant, source, message, created, automatic_only)
        SELECT ?, source, message, ?, ? FROM fact_evidence WHERE fact = ? AND revision >= ?
        ON CONFLICT DO UPDATE SET automatic_only = MIN(automatic_only, excluded.automatic_only)", params![assistant, now(), automatic_only, id, revision])?;
    db.execute("DELETE FROM suggestions WHERE assistant = ?1 AND message IN (SELECT message FROM forgotten_evidence WHERE assistant = ?1)", [assistant]).map(|_| ())
}

/// Let the user repeat an explicit save without letting the Assistant repeat it on its own.
fn undo(db: &Transaction, assistant: &str, id: &str, revision: i64) -> rusqlite::Result<()> {
    let fact = seen(db, assistant, id, revision)?;
    let written = db.query_row("SELECT revision FROM fact_contents WHERE fact = ? AND superseded IS NULL", [id], |row| row.get::<_, i64>(0))?;
    if written != revision { return refuse(STALE); }
    suppress(db, assistant, id, revision, fact.origin == Origin::Explicit)?;
    let Some(before) = fact.earlier.first() else { return erase(db, id, "undone") };
    if facts(db, assistant)?.iter().any(|other| other.id != id && other.says(&before.content)) { return refuse(TWIN); }
    let next = advance(db, &fact)?;
    db.execute("DELETE FROM fact_evidence WHERE fact = ? AND revision = ?", params![id, revision])?;
    db.execute("DELETE FROM fact_contents WHERE fact = ? AND revision = ?", params![id, revision])?;
    let restored: i64 = db.query_row("SELECT MAX(revision) FROM fact_contents WHERE fact = ?", [id], |row| row.get(0))?;
    db.execute("UPDATE fact_contents SET superseded = NULL, revision = ? WHERE fact = ? AND revision = ?", params![next, id, restored])?;
    db.execute("UPDATE OR REPLACE fact_evidence SET revision = ? WHERE fact = ? AND revision >= ?", params![next, id, restored])?;
    if fact.pinned && before.content.chars().count() > fact.size() { fits(db, assistant)?; }
    Ok(())
}

/// Drops all a fact said, leaving a record of what became of it.
fn erase(db: &Transaction, id: &str, status: &str) -> rusqlite::Result<()> {
    db.execute("DELETE FROM suggestions WHERE fact = ?", [id])?;
    db.execute("DELETE FROM fact_evidence WHERE fact = ?", [id])?;
    db.execute("DELETE FROM fact_contents WHERE fact = ?", [id])?;
    db.execute("UPDATE facts SET status = ?, revision = revision + 1, pinned = 0, project = NULL, path = NULL WHERE id = ?", params![status, id]).map(|_| ())
}

/// Drops a fact and keeps what it was learned from out of anything learned without being asked. The conversations stay in History.
fn forget(db: &Transaction, assistant: &str, id: &str, revision: i64) -> rusqlite::Result<()> {
    seen(db, assistant, id, revision)?;
    suppress(db, assistant, id, 0, false)?;
    erase(db, id, "forgotten")
}

/// What an edit of `MEMORY.md` outside Stampede would change.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Change {
    Add { text: String },
    /// `now` is what a Device made of the same memory meanwhile.
    Correct { id: String, from: String, text: String, #[serde(skip_serializing_if = "Option::is_none")] now: Option<String> },
    Forget { id: String, from: String, #[serde(skip_serializing_if = "Option::is_none")] now: Option<String> },
}

#[derive(Serialize)]
struct Outside {
    digest: String,
    /// Absent if the file can't be read as text.
    #[serde(skip_serializing_if = "Option::is_none")]
    changes: Option<Vec<Change>>,
}

/// Compares an edited `MEMORY.md` with the one Stampede last wrote, so what changed only in Stampede since isn't mistaken for an edit.
fn changes(facts: &[Fact], written: &str, text: &str) -> Vec<Change> {
    let known: HashMap<&str, &Fact> = facts.iter().map(|fact| (fact.id.as_str(), fact)).collect();
    let mut base: Vec<(String, String)> = parse(written).into_iter().filter_map(|(id, content)| Some((id?, content))).collect();
    let mut changes = Vec::new();
    for (id, text) in parse(text) {
        let was = id.and_then(|id| base.iter().position(|(other, _)| *other == id)).map(|index| base.remove(index));
        match was {
            Some((_, from)) if from == text => {}
            Some((id, from)) if known.contains_key(id.as_str()) => {
                let now = known[id.as_str()].content.clone();
                if now != text { changes.push(Change::Correct { id, now: (now != from).then_some(now), from, text }); }
            }
            _ if facts.iter().any(|fact| fact.says(&text)) => {}
            _ => changes.push(Change::Add { text }),
        }
    }
    changes.extend(base.into_iter().filter_map(|(id, from)| {
        let now = known.get(id.as_str())?.content.clone();
        Some(Change::Forget { id, now: (now != from).then_some(now), from })
    }));
    changes
}

/// All the user can see and change of what an Assistant is and knows.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    /// The Assistant's `taught` this was read at.
    taught: i64,
    documents: Vec<Document>,
    facts: Vec<Fact>,
    /// How many characters core memory holds, and may hold.
    used: usize,
    limit: usize,
    fact_limit: usize,
    /// Where `MEMORY.md` is.
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    outside: Option<Outside>,
}

impl Assistants {
    /// Commits a change to what an Assistant is or knows, or refuses all of it with a reason for whoever asked.
    pub(super) async fn teach<T: Send + 'static>(self: &Arc<Self>, assistant: &str, change: impl FnOnce(&Transaction, &str) -> rusqlite::Result<T> + Send + 'static) -> io::Result<Result<T, String>> {
        let id = assistant.to_owned();
        let taught = self.write(move |db| {
            let taught = change(db, &id)?;
            db.execute("UPDATE assistants SET taught = taught + 1 WHERE id = ?", [id])?;
            Ok(taught)
        }).await;
        match taught {
            Ok(taught) => {
                self.mirror(assistant).await;
                Ok(Ok(taught))
            }
            Err(error) => refusal(&error).map_or(Err(error), |reason| Ok(Err(reason))),
        }
    }

    fn view(&self, assistant: &str) -> io::Result<View> {
        let db = self.db.lock().unwrap();
        let mut outside = self.sync(&db, assistant)?;
        let read = || -> rusqlite::Result<View> {
            let facts = facts(&db, assistant)?;
            let edited = match outside.remove(identity::MEMORY) {
                Some(found) => {
                    let written = identity::written(&db, assistant, identity::MEMORY)?.unwrap_or_default();
                    Some(Outside { digest: found.digest(), changes: found.text().map(|text| changes(&facts, &written, text)) })
                }
                None => None,
            };
            Ok(View {
                taught: taught(&db, assistant)?,
                documents: identity::documents(&db, &self.identity_dir(assistant), assistant, outside)?,
                used: facts.iter().filter(|fact| fact.core).map(Fact::size).sum(),
                limit: CORE_CHARS, fact_limit: FACT_CHARS, facts,
                path: self.identity_dir(assistant).join(identity::MEMORY).display().to_string(),
                outside: edited,
            })
        };
        read().map_err(io::Error::other)
    }
}

fn taught(db: &Connection, assistant: &str) -> rusqlite::Result<i64> {
    db.query_row("SELECT taught FROM assistants WHERE id = ?", [assistant], |row| row.get(0))
}

pub fn tool() -> Value {
    let text = |description: &str| json!({ "type": "string", "minLength": 1, "description": description });
    json!({
        "name": TOOL,
        "description": crate::templates::tools::HOME_MEMORY,
        "inputSchema": {
            "type": "object", "properties": {
                "action": { "type": "string", "enum": ["remember", "learn", "search", "undo", "list", "show", "propose"] },
                "text": { "type": "string", "minLength": 1, "maxLength": FACT_CHARS, "description": "For `remember` and `learn`: one fact that makes sense on its own, in a sentence. Never a secret." },
                "category": { "type": "string", "enum": ["preference", "person", "project", "fact"] },
                "basis": { "type": "string", "enum": ["stated", "inferred"], "description": "For `learn`: `stated` if the user said exactly that of themselves or their work, `inferred` if you worked it out." },
                "quote": text("For `learn`: the user's exact words it rests on, from a message they typed in this conversation."),
                "query": text("For `search`: words to look for."),
                "in": { "type": "string", "enum": ["memories", "threads", "projects"], "description": "For `search`: `memories`, unless given, or the messages of your earlier Threads, or from Home what the assistants of Projects know." },
                "importance": { "type": "integer", "minimum": 1, "maximum": 3, "description": "For `remember` and `learn`: 3 if it matters in most conversations, 1 if it rarely does. Otherwise leave it out." },
                "project": text("For `remember` and `learn`: the id from `home_projects` of the one Project the fact is about."),
                "memory": text("The id to act on. With `remember` or `learn`, corrects that memory."),
                "revision": { "type": "integer", "minimum": 1, "description": "The revision you saw of `memory`. Required to correct or undo it." },
                "offset": { "type": "integer", "minimum": 0, "description": "For `list` and `search`: how many to skip." },
                "file": { "type": "string", "enum": ["SOUL.md", "USER.md", "AGENTS.md"], "description": "For `propose`: SOUL.md is your personality, USER.md the user's preferences, AGENTS.md your operating instructions." },
                "content": { "type": "string", "maxLength": identity::CHARS, "description": "For `propose`: the file's complete new text." },
                "reason": { "type": "string", "minLength": 1, "maxLength": identity::REASON_CHARS, "description": "For `propose`: why, in a sentence." },
            }, "required": ["action"], "additionalProperties": false,
        },
        "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": false },
    })
}

pub fn refusal_of(chat: &Chat) -> Option<&'static str> {
    (chat.parent.is_some() || !matches!(chat.owner, Owner::Assistant(_))).then_some("Only Home can use its memory.")
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Ask {
    Remember { text: String, #[serde(default)] category: Category, importance: Option<i64>, project: Option<String>, memory: Option<String>, revision: Option<i64> },
    Learn { text: String, basis: Basis, quote: String, #[serde(default)] category: Category, importance: Option<i64>, project: Option<String>, memory: Option<String>, revision: Option<i64> },
    Search { query: String, #[serde(default, rename = "in")] place: Place, #[serde(default)] offset: usize },
    Undo { memory: String, revision: i64 },
    List { #[serde(default)] offset: usize },
    Show { memory: String },
    Propose { file: String, content: String, reason: String },
}

#[derive(Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Basis {
    Stated,
    Inferred,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Place {
    #[default]
    Memories,
    Threads,
    Projects,
}

pub async fn call(state: &AppState, chat: Chat, arguments: Value) -> Value {
    let ask = match serde_json::from_value(arguments) {
        Ok(ask) => ask,
        Err(error) => return tool_reply(format!("Invalid call: {error}"), true),
    };
    answer(state, chat, ask).await.unwrap_or_else(|reason| tool_reply(reason, true))
}

fn shown(value: Value) -> Value {
    json!({ "content": [{ "type": "text", "text": value.to_string() }], "structuredContent": value, "isError": false })
}

async fn answer(state: &AppState, chat: Chat, ask: Ask) -> Result<Value, String> {
    let assistants = &state.assistants;
    let (home, thread) = assistants.holding(&chat.id).ok_or(scope::UNHELD)?;
    if thread.temporary { return Err(TEMPORARY.to_owned()); }
    let broken = |error: io::Error| error.to_string();
    let usable = || -> Result<Vec<Fact>, String> {
        Ok(facts(&assistants.db.lock().unwrap(), &home.id).map_err(|error| error.to_string())?.into_iter().filter(|fact| !fact.withheld).collect())
    };
    let alike = |facts: &[&Fact], text: &str| meaning::alike(assistants.dir(), home.meaning.as_deref(), facts, text, Reason::Search);
    match ask {
        Ask::Remember { .. } | Ask::Learn { .. } => {
            let (text, learned, category, importance, project, memory, revision) = match ask {
                Ask::Remember { text, category, importance, project, memory, revision } => (text, None, category, importance, project, memory, revision),
                Ask::Learn { text, basis, quote, category, importance, project, memory, revision } => (text, Some((basis, quote)), category, importance, project, memory, revision),
                _ => unreachable!("only these save a fact"),
            };
            let content = checked(&text)?;
            if thread.copied.iter().any(|copied| copied.current) { return Err(HOLDS_EXCLUDED.to_owned()); }
            let (evidence, origin) = match learned {
                None => (Evidence::of(state, &chat, &thread), Origin::Explicit),
                Some((basis, quote)) => {
                    let (evidence, message) = Evidence::quoting(state, &chat, &thread, &quote).ok_or(UNSAID)?;
                    (evidence, if basis == Basis::Stated && learning::rests(&content, &message) { Origin::Stated } else { Origin::Inferred })
                }
            };
            let importance = importance.unwrap_or(2);
            if !(1..=3).contains(&importance) { return Err("Provide an `importance` from 1 to 3.".to_owned()); }
            let scope = Scope::of(&state.automations.conversations, &chat).await?;
            let project = project.map(|id| scope.project(&state.automations.conversations, &id).cloned()).transpose()?;
            let corrected = match (memory, revision) {
                (Some(id), Some(revision)) if usable()?.iter().any(|fact| fact.id == id) => Some((id, revision)),
                (Some(_), Some(_)) => return Err(GONE.to_owned()),
                (Some(_), None) => return Err("Provide the `revision` you saw of that memory.".to_owned()),
                (None, _) => None,
            };
            let asked = (thread.id, home.scope_revision);
            let said = content.clone();
            let (id, revision) = assistants.teach(&home.id, move |db, assistant| {
                if !scope::unchanged(db, &asked.0, asked.1)? { return refuse("The user changed which Projects you may read meanwhile. Try again."); }
                fresh(db, assistant, &evidence, origin == Origin::Explicit)?;
                let note = Note { content, category, importance, project, origin };
                if let Some((id, revision)) = &corrected && note.project.is_some() {
                    seen(db, assistant, id, *revision)?.check_project(note.project.as_ref())?;
                }
                match corrected {
                    _ if origin != Origin::Explicit => learn(db, assistant, note, corrected, &evidence),
                    Some((id, revision)) => correct(db, assistant, &id, revision, &note.content, origin, Some(&evidence)).map(|next| (id, (next != revision).then_some(next))),
                    None => remember(db, assistant, note, Some(&evidence)),
                }
            }).await.map_err(broken)??;
            let Some(revision) = revision else { return Ok(shown(json!({ "memory": id, "status": "You already knew that." }))) };
            let status = if origin == Origin::Inferred { "Kept as a guess until the user confirms it, and shown to them. Say so whenever you rely on it." } else { "Saved, and shown to the user, who can correct, undo or forget it." };
            let known = usable()?;
            let others: Vec<_> = known.iter().filter(|fact| fact.id != id).collect();
            let related: Vec<_> = recall::ranked(&others, &said, &alike(&others, &said)).map_err(|error| error.to_string())?.iter().take(RELATED).map(|(fact, _)| Given::of(fact)).collect();
            let mut value = json!({ "memory": id, "revision": revision, "status": status });
            if !related.is_empty() { value["related"] = json!(related); }
            Ok(shown(value))
        }
        Ask::Search { query, place: Place::Memories, offset } => {
            let known = usable()?;
            let known: Vec<_> = known.iter().collect();
            let found = recall::ranked(&known, &query, &alike(&known, &query)).map_err(|error| error.to_string())?;
            let listed: Vec<_> = found.iter().skip(offset).take(recall::PAGE).map(|(fact, _)| Given::of(fact)).collect();
            Ok(tool_reply(json!({ "more": found.len().saturating_sub(offset + listed.len()), "memories": listed }), false))
        }
        Ask::Search { query, place: Place::Threads, offset } => {
            let scope = Scope::of(&state.automations.conversations, &chat).await?;
            recall::threads(state, &scope, &home.id, chat.session_key(), &query, offset).await.map(|text| tool_reply(text, false))
        }
        Ask::Search { place: Place::Projects, .. } if !home.is_home() => Err("Only Home can look at what other assistants know.".to_owned()),
        Ask::Search { query, place: Place::Projects, offset } => {
            let scope = Scope::of(&state.automations.conversations, &chat).await?;
            let mut known = Vec::new();
            for (other, family, path) in assistants.list().iter().filter_map(|other| Some((other, other.family()?, other.project.as_ref()?))) {
                let (mut kin, _) = state.sessions.kin(family).await.map_err(broken)?;
                kin.push(Known { id: crate::projects::id(path), path: path.clone(), parent: None });
                if kin.iter().any(|project| home.excludes(project)) { continue; }
                let facts = facts(&assistants.db.lock().unwrap(), &other.id).map_err(|error| error.to_string())?;
                known.extend(facts.into_iter().filter(|fact| !fact.withheld).map(|fact| (fact, crate::projects::id(path), path.clone())));
            }
            let found = recall::ranked(&known.iter().map(|(fact, ..)| fact).collect::<Vec<_>>(), &query, &HashMap::new()).map_err(|error| error.to_string())?;
            let page: Vec<_> = found.iter().skip(offset).take(recall::PAGE).filter_map(|(fact, _)| known.iter().find(|(known, ..)| known.id == fact.id)).collect();
            let supplied = scope::Supplied { material: page.iter().map(|(_, project, path)| (project.clone(), path.into())).collect(), ..Default::default() };
            let listed: Vec<_> = page.iter().map(|(fact, _, path)| json!({ "project": path, "text": fact.content, "guess": fact.origin == Origin::Inferred, "since": briefing::local(fact.updated_at) })).collect();
            if !assistants.supply(&scope, supplied).await.map_err(broken)? { return Err(super::home::CHANGED.to_owned()); }
            Ok(tool_reply(json!({ "more": found.len().saturating_sub(offset + listed.len()), "memories": listed }), false))
        }
        Ask::Undo { memory, revision } => {
            assistants.teach(&home.id, move |db, assistant| undo(db, assistant, &memory, revision)).await.map_err(broken)??;
            Ok(tool_reply("Undone.", false))
        }
        Ask::List { offset } => {
            let facts = usable()?;
            let listed: Vec<_> = facts.iter().skip(offset).take(LISTED).map(|fact| json!({
                "memory": fact.id, "revision": fact.revision, "text": fact.content, "category": fact.category, "pinned": fact.pinned, "guess": fact.origin == Origin::Inferred,
                "kept": if fact.core { "core" } else { "long-term" }, "project": fact.project.as_ref().map(|project| &project.path), "since": briefing::local(fact.updated_at),
            })).collect();
            let more = facts.len().saturating_sub(offset + listed.len());
            Ok(tool_reply(json!({ "memories": listed, "more": more }), false))
        }
        Ask::Show { memory } => {
            if !usable()?.iter().any(|fact| fact.id == memory) { return Err(GONE.to_owned()); }
            Ok(shown(json!({ "memory": memory, "status": "Shown to the user, who alone can pin or forget it." })))
        }
        Ask::Propose { file, content, reason } => {
            let evidence = Evidence::of(state, &chat, &thread);
            let role = Role::of(&file).ok_or("Name SOUL.md, USER.md or AGENTS.md. Use `remember` for facts.")?;
            let id = assistants.propose_identity(&home.id, role, content, reason, evidence).await.map_err(broken)??;
            Ok(shown(json!({ "identity": id, "status": "Waiting for the user's review. Nothing changes until they approve it there; their reply in this Chat is not approval." })))
        }
    }
}

/// The card a result shows in its transcript. It holds no text, as the user may forget it.
pub fn item(result: &Value) -> Option<Item> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Shown { Memory { memory: String, revision: Option<i64> }, Identity { identity: String } }
    match chats::structured(result)? {
        Shown::Memory { memory, revision } if is_id(&memory) => Some(Item::Memory { id: memory, revision }),
        Shown::Identity { identity } if is_id(&identity) => Some(Item::Identity { id: identity }),
        _ => None,
    }
}

pub(super) fn settled<T>(outcome: io::Result<Result<T, String>>) -> Result<T, Failure> {
    outcome.map_err(files::failure)?.map_err(|reason| (StatusCode::CONFLICT, reason))
}

async fn viewed(state: AppState, home: String) -> Result<View, Failure> {
    tokio::task::spawn_blocking(move || state.assistants.view(&home)).await.map_err(io::Error::other).flatten().map_err(files::failure)
}

pub async fn inspect(State(state): State<AppState>, Query(whose): Query<Whose>) -> Result<Json<View>, Failure> {
    let home = whose.find(&state)?;
    state.assistants.look_at_meaning();
    viewed(state, home).await.map(Json)
}

/// What became of one fact, with the fact itself while it is in use.
#[derive(Serialize)]
pub struct Standing {
    assistant: String,
    status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    fact: Option<Fact>,
}

pub async fn find(State(state): State<AppState>, Param(id): Param<String>) -> Result<Json<Standing>, Failure> {
    let home = keeper(&state, "facts", &id)?;
    let broken = |error| files::failure(io::Error::other(error));
    let db = state.assistants.db.lock().unwrap();
    let status = db.query_row("SELECT status FROM facts WHERE assistant = ? AND id = ?", params![home, id], |row| row.get(0)).optional().map_err(broken)?;
    let status = status.ok_or((StatusCode::NOT_FOUND, "This memory no longer exists.".to_owned()))?;
    let fact = facts(&db, &home).map_err(broken)?.into_iter().find(|fact| fact.id == id);
    Ok(Json(Standing { assistant: home, status, fact }))
}

/// What the user does to the revision of a fact a Device showed them.
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
pub enum Action {
    Correct { revision: i64, content: String },
    Pin { revision: i64, pinned: bool },
    /// Makes a guess something the user vouches for.
    Confirm { revision: i64 },
    Undo { revision: i64 },
    Forget { revision: i64 },
}

pub async fn act(State(state): State<AppState>, Param(id): Param<String>, Json(action): Json<Action>) -> Result<StatusCode, Failure> {
    let home = keeper(&state, "facts", &id)?;
    settled(state.assistants.teach(&home, move |db, assistant| match action {
        Action::Correct { revision, content } => correct(db, assistant, &id, revision, &check(&content)?, Origin::Explicit, None).map(|_| ()),
        Action::Confirm { revision } => confirm(db, assistant, &id, revision),
        Action::Pin { revision, pinned } => pin(db, assistant, &id, revision, pinned),
        Action::Undo { revision } => undo(db, assistant, &id, revision),
        Action::Forget { revision } => forget(db, assistant, &id, revision),
    }).await)?;
    Ok(StatusCode::NO_CONTENT)
}

/// The user's decision on an edit of `MEMORY.md` outside Stampede, as they reviewed it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    digest: String,
    taught: i64,
    /// Takes the edit over, or else puts Stampede's own version back.
    adopt: bool,
}

pub async fn reconcile(State(state): State<AppState>, Query(whose): Query<Whose>, Json(decision): Json<Decision>) -> Result<StatusCode, Failure> {
    let home = whose.find(&state)?;
    let dir = state.assistants.identity_dir(&home);
    settled(state.assistants.teach(&home, move |db, assistant| {
        let known = facts(db, assistant)?;
        let found = identity::outside(db, &dir, assistant, identity::MEMORY, &render(&known))?;
        let Some(found) = found.filter(|found| found.digest() == decision.digest) else { return refuse(MOVED) };
        if taught(db, assistant)? != decision.taught { return refuse(MOVED); }
        if decision.adopt {
            let Some(text) = found.text() else { return refuse("This file isn't text Stampede can read.") };
            let revision = |id: &str| known.iter().find(|fact| fact.id == id).map_or(0, |fact| fact.revision);
            let written = identity::written(db, assistant, identity::MEMORY)?.unwrap_or_default();
            let mut changes = changes(&known, &written, text);
            // Dropped facts make room for the pins that others lengthen.
            changes.sort_by_key(|change| !matches!(change, Change::Forget { .. }));
            for change in changes {
                match change {
                    Change::Forget { id, .. } => forget(db, assistant, &id, revision(&id))?,
                    Change::Correct { id, text, .. } => { correct(db, assistant, &id, revision(&id), &check(&text)?, Origin::Explicit, None)?; }
                    Change::Add { text } => { remember(db, assistant, Note { content: check(&text)?, category: Category::default(), importance: 2, project: None, origin: Origin::Explicit }, None)?; }
                }
            }
        }
        identity::settle(db, &dir, assistant, identity::MEMORY, &found)
    }).await)?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn export(State(state): State<AppState>, Query(whose): Query<Whose>) -> Result<impl IntoResponse, Failure> {
    let home = whose.find(&state)?;
    let project = state.assistants.list().iter().find(|assistant| assistant.id == home).and_then(|assistant| assistant.project.clone());
    let name = project.as_deref().map_or("Home", briefing::name).to_owned();
    let view = viewed(state, home).await?;
    let mut text = format!("# {name}\n\nExported {}.\n", briefing::local(now()));
    for document in &view.documents {
        text.push_str(&format!("\n## {} ({})\n\n{}\n", document.role.title(), document.role.file(), if document.content.is_empty() { "Nothing yet." } else { &document.content }));
    }
    for (title, core) in [("Core memory", true), ("Long-term memory", false)] {
        text.push_str(&format!("\n## {title}\n\n"));
        let listed: Vec<_> = view.facts.iter().filter(|fact| fact.core == core).collect();
        if listed.is_empty() { text.push_str("Nothing yet.\n"); }
        for fact in listed {
            let mut about = vec![fact.category.clone()];
            if fact.pinned { about.push("pinned".to_owned()); }
            if fact.origin == Origin::Inferred { about.push("a guess".to_owned()); }
            if let Some(project) = &fact.project { about.push(format!("about {}", project.path)); }
            about.push(format!("saved {}", briefing::local(fact.updated_at)));
            about.extend(fact.sources.iter().map(|source| format!("from “{}” on {}", source.label, briefing::local(source.at))));
            text.push_str(&format!("- {}\n  ({})\n", fact.content, about.join("; ")));
        }
    }
    Ok(([(header::CONTENT_TYPE, "text/markdown; charset=utf-8"), (header::CONTENT_DISPOSITION, "attachment; filename=\"home-memory.md\"")], text))
}
