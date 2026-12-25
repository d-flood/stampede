//! What has happened across the Projects Home may see, joined from open Chats and the Session catalogue.

use std::{collections::{BTreeSet, HashMap}, path::PathBuf, time::Duration};

use base64ct::{Base64UrlUnpadded, Encoding};
use jiff::{Timestamp, civil::{Date, DateTime}, tz::TimeZone};
use serde::{Deserialize, Serialize};

use super::scope::{Scope, Source, Supplied};
use crate::{automations::delivery::Conversations, chats::{Chat, Status, sessions::{Past, Place}, short_line}, config::Agent, holder::Owner};

pub const DAY: i64 = 24 * 60 * 60 * 1000;
pub const CATCHING_UP: Duration = Duration::from_secs(5);

/// A span of activity in milliseconds since the epoch. One the user asked for also bounds what's working or waiting.
#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct Range {
    pub from: i64,
    pub until: i64,
    pub explicit: bool,
}

/// Where the next page of an activity listing begins, within the range the first one fixed.
#[derive(Serialize, Deserialize)]
pub struct Cursor {
    range: Range,
    pub after: Place,
}

pub enum State {
    Waiting(Option<String>),
    Working,
    /// The Agent finished its turn, which says nothing of whether the work is done.
    TurnEnded { failed: bool },
    Closed { resumable: bool },
}

/// One conversation, whether an open Chat, a catalogued Session or both.
pub struct Work {
    place: Place,
    pub source: Source,
    pub title: String,
    pub agent: Agent,
    /// Its top-level Project, or None for the Drawer.
    pub project: Option<String>,
    pub directory: PathBuf,
    pub state: State,
    /// Whether the catalogue holds its latest messages.
    pub complete: bool,
}

pub struct Activity {
    /// What's working or waiting, on the first page only.
    pub active: Vec<Work>,
    pub recent: Vec<Work>,
    pub next: Option<Cursor>,
    /// How many Chats are working or waiting outside an explicit range.
    pub outside: usize,
}

impl Work {
    /// When it last did anything, or since when it works or waits.
    pub fn at(&self) -> i64 {
        self.place.0
    }

    pub fn supply(&self, supplied: &mut Supplied) {
        if let Some(project) = &self.project { supplied.material.push((project.clone(), self.directory.clone())); }
        supplied.sources.push(self.source.clone());
    }
}

impl Range {
    pub fn new(now: i64, since: Option<&str>, until: Option<&str>) -> Result<Self, String> {
        let until = until.map(|text| moment(text, true)).transpose()?;
        let from = since.map(|text| moment(text, false)).transpose()?;
        let range = Self { from: from.unwrap_or(until.unwrap_or(now) - DAY), until: until.unwrap_or(now), explicit: from.is_some() || until.is_some() };
        if range.from > range.until { return Err("`since` must come before `until`.".to_owned()); }
        Ok(range)
    }

    fn holds(&self, at: i64) -> bool {
        (self.from..=self.until).contains(&at)
    }
}

impl Cursor {
    pub fn parse(text: &str) -> Result<Self, String> {
        Base64UrlUnpadded::decode_vec(text).ok().and_then(|json| serde_json::from_slice(&json).ok()).ok_or_else(|| "Unknown cursor.".to_owned())
    }

    fn text(&self) -> String {
        Base64UrlUnpadded::encode_string(&serde_json::to_vec(self).expect("a cursor serializes to JSON"))
    }
}

/// The instant a date or time names in the Host's zone. A date alone covers the whole day.
pub fn moment(text: &str, end: bool) -> Result<i64, String> {
    let zone = TimeZone::system();
    if let Ok(instant) = text.parse::<Timestamp>() { return Ok(instant.as_millisecond()); }
    let instant = if text.len() == 10 && let Ok(date) = text.parse::<Date>() {
        let day = if end { date.tomorrow() } else { Ok(date) };
        day.and_then(|day| zone.to_timestamp(day.at(0, 0, 0, 0))).map(|start| start.as_millisecond() - i64::from(end))
    } else {
        text.parse::<DateTime>().and_then(|time| zone.to_timestamp(time)).map(|time| time.as_millisecond())
    };
    instant.map_err(|_| "Give a date such as 2026-03-09 or a time such as 2026-03-09T09:00.".to_owned())
}

pub fn local(at: i64) -> String {
    Timestamp::from_millisecond(at).map_or_else(|_| at.to_string(), |at| at.to_zoned_datetime(TimeZone::system()).strftime("%Y-%m-%d %H:%M").to_string())
}

/// An open Chat the scope admits, and the top-level Project it belongs to.
fn admitted(scope: &Scope, chat: &Chat) -> Option<Option<String>> {
    if chat.closing || scope.bars(&chat.cwd) { return None; }
    match &chat.owner {
        Owner::Drawer => scope.drawer.then_some(None),
        Owner::Project(id) => scope.projects.iter().find(|project| project.id == *id).map(|project| Some(project.owner().to_owned())),
        Owner::Assistant(_) => None,
    }
}

/// Where a source leads now.
pub enum Located {
    Chat(Option<String>, Box<Chat>),
    Session(Box<Past>),
}

/// Finds a source's open Chat or catalogued Session, if the scope still admits it.
pub async fn locate(host: &Conversations, scope: &Scope, source: &Source) -> std::io::Result<Option<Located>> {
    let chat = match source {
        Source::Chat(id) => host.chats.session_chat(id),
        Source::Session(key) => host.chats.driving(key),
    };
    if let Some(chat) = chat {
        if chat.parent.is_some() { return Ok(None); }
        return Ok(admitted(scope, &chat).map(|project| Located::Chat(project, Box::new(chat))));
    }
    let Source::Session(key) = source else { return Ok(None) };
    Ok(host.sessions.admitted(scope.admitted(host), vec![key.clone()]).await?.pop().map(|past| Located::Session(Box::new(past))))
}

/// Lists each admitted conversation once, `limit` of the recent ones at a time.
pub async fn activity(host: &Conversations, scope: &Scope, range: Range, after: Option<Place>, limit: usize) -> std::io::Result<Activity> {
    let first = after.is_none();
    let live: Vec<_> = host.chats.list().into_iter().filter_map(|chat| Some((admitted(scope, &chat)?, chat))).filter(|(_, chat)| !host.chats.unused(&chat.id)).collect();
    let keys: Vec<_> = live.iter().filter_map(|(_, chat)| chat.session_key()).collect();
    let mut known: HashMap<_, _> = host.sessions.admitted(scope.admitted(host), keys).await?.into_iter().map(|past| (past.key.clone(), past)).collect();

    let (mut active, mut recent, mut outside) = (Vec::new(), Vec::new(), 0);
    for (project, chat) in live {
        let past = chat.session_key().and_then(|key| known.remove(&key));
        let since = chat.status_since as i64;
        let (state, at) = match chat.status {
            Status::Waiting => (State::Waiting(chat.why()), since),
            Status::Working => (State::Working, since),
            // Opening an old Session is no activity of its own.
            Status::Done if chat.dormant => {
                let Some(past) = &past else { continue };
                (State::Closed { resumable: !past.ended }, past.updated_at)
            }
            Status::Done => (State::TurnEnded { failed: chat.failed() }, past.as_ref().map_or(since, |past| past.updated_at.max(since))),
        };
        let source = chat.session_key().map_or_else(|| Source::Chat(chat.id.clone()), Source::Session);
        let work = Work {
            place: match &source { Source::Session(key) => Place::of(at, key), Source::Chat(id) => Place(at, chat.agent.name().to_owned(), String::new(), id.clone()) },
            source, project, agent: chat.agent, directory: chat.cwd, complete: past.is_some_and(|past| past.complete),
            title: chat.title.unwrap_or(chat.rig), state,
        };
        match (matches!(work.state, State::Waiting(_) | State::Working), range.holds(at)) {
            (true, held) if held || !range.explicit => active.push(work),
            (true, _) => outside += 1,
            (false, true) if after.as_ref().is_none_or(|after| work.place < *after) => recent.push(work),
            _ => {}
        }
    }
    let past = host.sessions.active(scope.admitted(host), (range.from, range.until), after, host.chats.session_keys(), limit + 1).await?;
    recent.extend(past.into_iter().map(|past| Work {
        place: Place::of(past.updated_at, &past.key), source: Source::Session(past.key.clone()), title: past.title, agent: past.key.agent,
        project: past.project, directory: past.directory, state: State::Closed { resumable: !past.ended }, complete: past.complete,
    }));
    if !first { active.clear(); }
    active.sort_by(|a, b| b.place.cmp(&a.place));
    recent.sort_by(|a, b| b.place.cmp(&a.place));
    let more = recent.len() > limit;
    recent.truncate(limit);
    let next = recent.last().filter(|_| more).map(|last| Cursor { range, after: last.place.clone() });
    Ok(Activity { active, recent, next, outside })
}

pub async fn briefing(host: &Conversations, scope: &Scope, range: Range, cursor: Option<Cursor>, limit: usize) -> std::io::Result<(String, Supplied)> {
    let (range, after) = cursor.map_or((range, None), |cursor| (cursor.range, Some(cursor.after)));
    let reading = host.sessions.catch_up(CATCHING_UP).await;
    let activity = activity(host, scope, range, after, limit).await?;
    let mut supplied = Supplied::default();
    for work in activity.active.iter().chain(&activity.recent) { work.supply(&mut supplied); }
    let zone = TimeZone::system();
    let mut text = format!("# Activity from {} to {} ({})\n", local(range.from), local(range.until), zone.iana_name().unwrap_or("Host time"));
    if !range.explicit { text.push_str("Includes everything working or waiting now, however old.\n"); }

    let work: Vec<_> = activity.active.iter().chain(&activity.recent).collect();
    text.push_str(&listed(host, scope, &work));
    if work.is_empty() { text.push_str("\nNothing in this range.\n"); }

    let gaps = gaps(host, scope, activity.outside, &reading);
    if !gaps.is_empty() { text.push_str(&format!("\n## Not covered\n{}\n", gaps.iter().map(|gap| format!("- {gap}")).collect::<Vec<_>>().join("\n"))); }
    if let Some(next) = &activity.next { text.push_str(&format!("\nMore remains. Continue with cursor {}\n", next.text())); }
    Ok((text, supplied))
}

/// What waits for the user, then the rest, each a line with a link.
pub fn listed(host: &Conversations, scope: &Scope, work: &[&Work]) -> String {
    let mut text = String::new();
    let (waiting, rest): (Vec<_>, Vec<_>) = work.iter().partition(|work| matches!(work.state, State::Waiting(_)));
    if !waiting.is_empty() { section(&mut text, host, scope, "Needs the user's decision", &waiting); }
    if !rest.is_empty() { section(&mut text, host, scope, "Other activity", &rest); }
    text
}

/// Adds a heading and its work, grouped by Project with the latest first.
fn section(text: &mut String, host: &Conversations, scope: &Scope, heading: &str, work: &[&Work]) {
    text.push_str(&format!("\n## {heading}\n"));
    let mut groups: Vec<(&Option<String>, Vec<&Work>)> = Vec::new();
    for work in work {
        match groups.iter_mut().find(|(project, _)| **project == work.project) {
            Some((_, group)) => group.push(work),
            None => groups.push((&work.project, vec![work])),
        }
    }
    groups.sort_by(|(_, a), (_, b)| b.iter().map(|work| &work.place).max().cmp(&a.iter().map(|work| &work.place).max()));
    for (project, work) in groups {
        text.push_str(&format!("\n### {}\n", project.as_ref().map_or_else(|| "Drawer".to_owned(), |id| described(host, scope, id))));
        for work in work { text.push_str(&line(scope, work)); }
    }
}

/// A Project's name, id and whether it's open.
pub fn described(host: &Conversations, scope: &Scope, id: &str) -> String {
    let Some(project) = scope.projects.iter().find(|project| project.id == id) else { return id.to_owned() };
    let open = host.sessions.opened().borrow().iter().any(|open| open.id == id);
    format!("{} (project {id}, {}, {})", name(&project.path), if open { "open" } else { "closed" }, project.path)
}

pub fn name(path: &str) -> &str {
    path.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or(path)
}

pub fn link(title: &str, source: &Source) -> String {
    linked(title, &source.id())
}

/// A link to the source kept under `id`.
pub fn linked(title: &str, id: &str) -> String {
    let title: String = short_line(title).chars().filter(|ch| !matches!(ch, '[' | ']' | '\\' | '`' | '<' | '>')).collect();
    format!("[{}]({})", if title.trim().is_empty() { "Untitled" } else { title.trim() }, format_args!("/?source={id}"))
}

fn line(scope: &Scope, work: &Work) -> String {
    let at = local(work.place.0);
    let mut notes = vec![match &work.state {
        State::Waiting(Some(why)) => format!("waiting since {at}: {why}"),
        State::Waiting(None) => format!("waiting since {at}"),
        State::Working => format!("working since {at}"),
        State::TurnEnded { failed: true } => format!("stopped with an error {at}"),
        State::TurnEnded { failed: false } => format!("turn ended {at}"),
        State::Closed { .. } => format!("no open Chat, last active {at}"),
    }];
    if matches!(work.state, State::Closed { resumable: false }) { notes.push("its Agent no longer keeps this Session".to_owned()); }
    let project = work.project.as_ref().and_then(|id| scope.projects.iter().find(|project| project.id == *id));
    if let Some(project) = project && !work.directory.starts_with(&project.path) { notes.push(format!("in {}", name(&work.directory.to_string_lossy()))); }
    if project.is_some() && !work.directory.is_dir() { notes.push("its checkout no longer exists".to_owned()); }
    if !work.complete { notes.push("latest messages not indexed yet".to_owned()); }
    format!("- {} · {} · {}\n", link(&work.title, &work.source), work.agent.name(), notes.join(" · "))
}

/// What the listing may be missing, so an answer can say so.
pub fn gaps(host: &Conversations, scope: &Scope, outside: usize, reading: &BTreeSet<Agent>) -> Vec<String> {
    let mut gaps = unread(host, reading);
    if outside > 0 { gaps.push(format!("{} working or waiting now, from outside this range.", chats(outside))); }
    let gone: Vec<_> = scope.projects.iter().filter(|project| project.parent.is_none() && super::scope::root(project).is_err()).map(|project| project.path.as_str()).collect();
    if !gone.is_empty() { gaps.push(format!("These Projects' directories are gone, so only their history remains: {}.", gone.iter().take(5).copied().collect::<Vec<_>>().join(", "))); }
    if scope.excluded > 0 { gaps.push(format!("The user excluded {} from Home.", if scope.excluded == 1 { "1 Project".to_owned() } else { format!("{} Projects", scope.excluded) })); }
    gaps
}

/// The Agents whose history Stampede couldn't read, or is still `reading`.
pub fn unread(host: &Conversations, reading: &BTreeSet<Agent>) -> Vec<String> {
    let names = |agents: &BTreeSet<Agent>| agents.iter().map(|agent| agent.name()).collect::<Vec<_>>().join(", ");
    let stale = host.sessions.stale();
    let reading = reading.difference(&stale).copied().collect::<BTreeSet<_>>();
    let mut gaps = Vec::new();
    if !stale.is_empty() { gaps.push(format!("Some Sessions of {} couldn't be read, so recent ones may be missing.", names(&stale))); }
    if !reading.is_empty() { gaps.push(format!("Stampede is still reading the history of {}.", names(&reading))); }
    gaps
}

fn chats(count: usize) -> String {
    if count == 1 { "1 Chat is".to_owned() } else { format!("{count} Chats are") }
}
