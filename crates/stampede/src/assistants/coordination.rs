//! A Project Chat directs its own Linked Chats. Descendants share their root's allowance.

use std::{collections::HashMap, io, sync::Arc};

use rusqlite::{Connection, Transaction, params, types::Type};
use serde::Serialize;

use super::{Assistant, Assistants, linked::{self, Linked}, scope::{self, Scope}, summaries::{self, Summary}};
use crate::chats::{Chat, sessions::SessionKey};

pub(super) const TABLES: &str = "
    CREATE TABLE starters (
        id TEXT PRIMARY KEY, chat TEXT NOT NULL UNIQUE, title TEXT NOT NULL, session TEXT UNIQUE, family TEXT NOT NULL, tree TEXT NOT NULL
    );
    CREATE TABLE links (
        id TEXT PRIMARY KEY, thread TEXT REFERENCES threads(id), project TEXT NOT NULL, path TEXT NOT NULL, proof TEXT NOT NULL,
        title TEXT NOT NULL, opening TEXT NOT NULL, rig TEXT NOT NULL, model TEXT, effort TEXT,
        state TEXT NOT NULL, problem TEXT, chat TEXT, checkout TEXT, direction TEXT NOT NULL DEFAULT 'assistant', created INTEGER NOT NULL,
        authority INTEGER NOT NULL DEFAULT 0, unfinished TEXT, starter TEXT REFERENCES starters(id),
        CHECK ((thread IS NULL) != (starter IS NULL))
    );
    INSERT INTO links SELECT *, NULL FROM linked_chats;
    DROP TABLE linked_chats;
    ALTER TABLE links RENAME TO linked_chats;
    CREATE INDEX linked_origins ON linked_chats(COALESCE(thread, starter));
    CREATE TABLE requests (
        id TEXT PRIMARY KEY, thread TEXT REFERENCES threads(id), request TEXT NOT NULL, state TEXT NOT NULL, problem TEXT, created INTEGER NOT NULL,
        starter TEXT REFERENCES starters(id), CHECK ((thread IS NULL) != (starter IS NULL))
    );
    INSERT INTO requests SELECT *, NULL FROM summaries;
    DROP TABLE summaries;
    ALTER TABLE requests RENAME TO summaries;
    CREATE INDEX open_summaries ON summaries(COALESCE(thread, starter)) WHERE state IN ('waiting', 'sending', 'uncertain');";

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Starter {
    pub id: String,
    pub chat_id: String,
    pub title: String,
    #[serde(skip)]
    pub session: Option<SessionKey>,
    #[serde(skip)]
    pub family: String,
    #[serde(skip)]
    pub tree: String,
}

impl Starter {
    fn holds(&self, chat: &Chat) -> bool {
        self.chat_id == chat.id || self.session.is_some() && self.session == chat.session_key()
    }
}

#[derive(Clone)]
pub(super) enum Origin {
    Thread(String, i64),
    Chat(Starter),
}

impl Origin {
    pub fn id(&self) -> &str {
        match self {
            Self::Thread(id, _) => id,
            Self::Chat(starter) => &starter.id,
        }
    }

    pub fn keys(&self) -> (Option<&str>, Option<&str>) {
        match self {
            Self::Thread(id, _) => (Some(id), None),
            Self::Chat(starter) => (None, Some(&starter.id)),
        }
    }

    pub fn stands(&self, db: &Transaction) -> rusqlite::Result<bool> {
        match self {
            Self::Thread(thread, revision) => scope::unchanged(db, thread, *revision),
            Self::Chat(starter) => db.query_row("SELECT EXISTS (SELECT 1 FROM starters WHERE id = ? AND family = ? AND chat = ?)",
                params![starter.id, starter.family, starter.chat_id], |row| row.get(0)),
        }
    }

    pub fn register(&self, db: &Transaction) -> rusqlite::Result<bool> {
        if let Self::Chat(s) = self {
            scope::keep(db, &scope::Source::Chat(s.id.clone()))?;
            if let Some(key) = &s.session {
                db.execute("UPDATE sources SET agent = ?, store = ?, session_id = ? WHERE chat = ?", params![key.agent.name(), key.store, key.session_id, s.id])?;
            }
            db.execute("INSERT OR IGNORE INTO starters(id, chat, title, session, family, tree) VALUES (?, ?, ?, ?, ?, ?)",
                params![s.id, s.chat_id, s.title, s.session.as_ref().map(key_text), s.family, s.tree])?;
        }
        self.stands(db)
    }
}

fn key_text(key: &SessionKey) -> String {
    serde_json::to_string(key).unwrap()
}

#[derive(PartialEq, Serialize)]
pub struct ProjectLinks {
    #[serde(flatten)]
    pub starter: Starter,
    pub linked: Vec<Linked>,
    pub source: String,
    #[serde(rename = "linkedLimit")]
    pub linked_limit: usize,
    pub summaries: Vec<Summary>,
}

pub(super) fn projects(db: &Connection) -> rusqlite::Result<Vec<ProjectLinks>> {
    db.prepare_cached("SELECT id, chat, title, session, family, tree FROM starters ORDER BY rowid")?.query_map([], |row| {
        let id: String = row.get(0)?;
        let session = row.get::<_, Option<String>>(3)?.map(|text| serde_json::from_str(&text)).transpose()
            .map_err(|error| rusqlite::Error::FromSqlConversionFailure(3, Type::Text, Box::new(error)))?;
        Ok(ProjectLinks {
            source: scope::Source::Chat(id.clone()).id(), linked_limit: linked::LIMIT,
            linked: linked::of(db, &id)?, summaries: summaries::of(db, &id)?,
            starter: Starter { id, chat_id: row.get(1)?, title: row.get(2)?, session, family: row.get(4)?, tree: row.get(5)? },
        })
    })?.collect()
}

#[derive(PartialEq)]
pub struct Roster {
    pub assistants: Arc<Vec<Assistant>>,
    pub project_links: Vec<ProjectLinks>,
}

#[derive(Clone, Copy)]
pub(super) enum Director<'a> {
    Home(&'a Assistant),
    Chat(&'a Starter),
}

impl<'a> Director<'a> {
    pub async fn scope(self, assistants: &Arc<Assistants>) -> Result<Scope, String> {
        match self {
            Self::Home(home) => assistants.whole(home).await,
            Self::Chat(starter) => Scope::family(assistants, starter.clone()).await,
        }
    }

    pub fn tree(self) -> &'a str {
        match self {
            Self::Home(home) => &home.id,
            Self::Chat(starter) => &starter.tree,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Group<'a> {
    pub director: Director<'a>,
    pub id: &'a str,
    pub title: &'a str,
    pub chat: Option<&'a str>,
    pub linked: &'a [Linked],
    pub summaries: &'a [Summary],
}

impl Roster {
    pub(super) fn groups(&self) -> impl Iterator<Item = Group<'_>> {
        let threads = self.assistants.iter().flat_map(|home| home.threads.iter().map(move |thread| Group {
            director: Director::Home(home), id: &thread.id, title: &thread.title, chat: thread.chat_id.as_deref(),
            linked: &thread.linked, summaries: &thread.summaries,
        }));
        threads.chain(self.project_links.iter().map(|p| Group {
            director: Director::Chat(&p.starter), id: &p.starter.id, title: &p.starter.title, chat: Some(&p.starter.chat_id),
            linked: &p.linked, summaries: &p.summaries,
        }))
    }

    pub(super) fn trees(&self) -> HashMap<&str, Vec<Group<'_>>> {
        let mut trees = HashMap::new();
        for group in self.groups() {
            trees.entry(group.director.tree()).or_insert_with(Vec::new).push(group);
        }
        trees
    }

    pub(super) fn links(&self) -> impl Iterator<Item = &Linked> {
        self.groups().flat_map(|group| group.linked)
    }

    pub(super) fn find(&self, id: &str) -> Option<(Director<'_>, &Linked)> {
        self.groups().find_map(|group| Some((group.director, group.linked.iter().find(|linked| linked.id == id)?)))
    }

    fn starter(&self, chat: &Chat) -> Option<&Starter> {
        self.project_links.iter().map(|p| &p.starter).find(|s| s.holds(chat))
    }

    pub(super) fn origin(&self, chat: &Chat, family: String) -> Result<Starter, String> {
        if let Some(starter) = self.starter(chat) {
            if starter.family != family { return Err("This Chat is now in a different repository.".to_owned()); }
            return Ok(starter.clone());
        }
        let parent = self.groups().find(|group| group.linked.iter().any(|linked| linked.holds(chat)));
        let tree = parent.map_or(&*chat.id, |group| group.director.tree()).to_owned();
        Ok(Starter { id: chat.id.clone(), chat_id: chat.id.clone(), family, tree, session: chat.session_key(),
            title: chat.title.clone().unwrap_or_else(|| "Project Chat".to_owned()) })
    }
}

impl Assistants {
    pub(super) async fn trace_starter(&self, chat: &Chat) -> io::Result<()> {
        let roster = self.roster();
        let Some(starter) = roster.starter(chat) else { return Ok(()) };
        let key = chat.session_key().or_else(|| starter.session.clone());
        let title = chat.title.clone().unwrap_or_else(|| starter.title.clone());
        if starter.chat_id == chat.id && starter.session == key && starter.title == title { return Ok(()); }
        let (id, chat) = (starter.id.clone(), chat.id.clone());
        self.write(move |db| db.execute("UPDATE starters SET chat = ?, title = ?, session = ? WHERE id = ?", params![chat, title, key.as_ref().map(key_text), id]).map(|_| ())).await
    }
}
