use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use axum::{Json, extract::State, http::StatusCode};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::broadcast::error::RecvError;

use crate::{
    AppState,
    chats::{Chats, Lifecycle},
    files::Failure,
    holder,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Read,
    Act,
}

/// Whom a grant belongs to: every Chat of a Project, or one Drawer Chat.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Owner {
    Project(String),
    Chat(String),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Grant {
    owner: Owner,
    website: String,
    level: Level,
    /// The Project's folder when granted, to name it in Settings after it closes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    path: Option<String>,
}

/// What each Browse tool can do to the website it is used on. A tool missing here acts.
const TOOLS: &[(&str, Level)] = &[
    ("navigate", Level::Read),
    ("snapshot", Level::Read),
    ("screenshot", Level::Read),
    ("screenshot_diff", Level::Read),
    ("pdf", Level::Read),
    ("scroll", Level::Read),
    ("wait_for", Level::Read),
    ("tabs", Level::Read),
    ("console", Level::Read),
    ("network", Level::Read),
    ("recording", Level::Read),
    ("status", Level::Read),
    ("click", Level::Act),
    ("fill", Level::Act),
    ("type", Level::Act),
    ("press", Level::Act),
    ("select", Level::Act),
    ("hover", Level::Act),
    ("drag", Level::Act),
    ("upload", Level::Act),
    ("dialog", Level::Act),
    ("eval", Level::Act),
    ("execute", Level::Act),
    ("webmcp", Level::Act),
    ("emulate", Level::Act),
    ("handoff", Level::Act),
    ("demonstrate", Level::Act),
    ("settings", Level::Act),
];

pub fn level(tool: &str) -> Level {
    TOOLS.iter().find(|(name, _)| *name == tool).map_or(Level::Act, |(_, level)| *level)
}

/// Where a call reaches: a website by its host and the URL there, a blank page, or a page that is not a website.
#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    Website(String, Url),
    Blank,
    Elsewhere,
}

/// Reads a URL the way Browse does: a bare host gets `https://` and `:3000` means `http://localhost:3000`.
pub fn target(raw: &str) -> Target {
    let raw = raw.trim();
    let raw = raw.strip_prefix("view-source:").unwrap_or(raw);
    if raw.is_empty() || raw == "about:blank" {
        return Target::Blank;
    }
    let parsed = match Url::parse(raw) {
        Ok(url) if matches!(url.scheme(), "http" | "https") => Some(url),
        Ok(url) if matches!(url.scheme(), "about" | "data" | "blob" | "file" | "javascript" | "mailto" | "tel" | "chrome" | "chrome-extension" | "edge") => {
            return Target::Elsewhere;
        }
        _ if raw.starts_with(':') => Url::parse(&format!("http://localhost{raw}")).ok(),
        _ => Url::parse(&format!("https://{raw}")).ok(),
    };
    let Some(url) = parsed else { return Target::Elsewhere };
    match url.host_str().map(|host| host.trim_end_matches('.').to_lowercase()) {
        Some(host) if !host.is_empty() => {
            let website = host.strip_prefix("www.").filter(|rest| rest.contains('.')).unwrap_or(&host).to_owned();
            Target::Website(website, url)
        }
        _ => Target::Elsewhere,
    }
}

/// Whether a grant for `website` covers `host`, comparing whole labels.
pub fn covers(website: &str, host: &str) -> bool {
    host == website || host.strip_suffix(website).is_some_and(|rest| rest.ends_with('.'))
}

pub struct Grants {
    file: PathBuf,
    grants: Mutex<Vec<Grant>>,
}

impl Grants {
    pub fn load(data_dir: &Path) -> Self {
        let file = data_dir.join("website-access.json");
        let grants = fs::read(&file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        Self { file, grants: Mutex::new(grants) }
    }

    /// The highest level `owner` holds for `host`.
    pub fn level(&self, owner: &Owner, host: &str) -> Option<Level> {
        let grants = self.grants.lock().unwrap();
        grants.iter().filter(|grant| grant.owner == *owner && covers(&grant.website, host)).map(|grant| grant.level).max()
    }

    pub fn grant(&self, owner: Owner, website: &str, level: Level, path: Option<String>) {
        self.change(|grants| {
            match grants.iter_mut().find(|grant| grant.owner == owner && grant.website == website) {
                Some(grant) => grant.level = grant.level.max(level),
                None => grants.push(Grant { owner, website: website.to_owned(), level, path }),
            }
            true
        });
    }

    /// Changes the level of an existing grant, or revokes it.
    fn set(&self, owner: &Owner, website: &str, level: Option<Level>) -> bool {
        self.change(|grants| {
            let Some(index) = grants.iter().position(|grant| grant.owner == *owner && grant.website == website) else { return false };
            match level {
                Some(level) => grants[index].level = level,
                None => drop(grants.remove(index)),
            }
            true
        })
    }

    /// Each website a Drawer Chat holds, and at what level.
    pub fn held(&self, chat_id: &str) -> Vec<(String, Level)> {
        let owner = Owner::Chat(chat_id.to_owned());
        self.grants.lock().unwrap().iter().filter(|grant| grant.owner == owner).map(|grant| (grant.website.clone(), grant.level)).collect()
    }

    fn forget(&self, chat_id: &str) {
        self.change(|grants| {
            let before = grants.len();
            grants.retain(|grant| grant.owner != Owner::Chat(chat_id.to_owned()));
            grants.len() != before
        });
    }

    fn change(&self, modify: impl FnOnce(&mut Vec<Grant>) -> bool) -> bool {
        let mut grants = self.grants.lock().unwrap();
        let changed = modify(&mut grants);
        if changed && let Err(error) = save(&self.file, &grants) {
            eprintln!("cannot save {}: {error}", self.file.display());
        }
        changed
    }

    /// Deletes the grants of a Chat outside Projects when it closes, unless it has reopened by then.
    pub fn follow(self: &Arc<Self>, chats: &Arc<Chats>) {
        let mut lifecycle = chats.lifecycle();
        let (grants, chats) = (Arc::clone(self), Arc::clone(chats));
        tokio::spawn(async move {
            loop {
                match lifecycle.recv().await {
                    Ok(Lifecycle::Ended(chat)) if !matches!(chat.owner, holder::Owner::Project(_)) && chats.session_chat(&chat.id).is_none() => grants.forget(&chat.id),
                    Ok(_) | Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => break,
                }
            }
        });
    }
}

fn save(file: &Path, grants: &[Grant]) -> io::Result<()> {
    let temporary = file.with_extension("json.tmp");
    fs::write(&temporary, serde_json::to_vec_pretty(grants)?)?;
    fs::rename(temporary, file)
}

#[derive(Serialize)]
pub struct Listed {
    owner: Owner,
    /// The Assistant whose Thread its Chat holds.
    #[serde(skip_serializing_if = "Option::is_none")]
    assistant: Option<String>,
    name: String,
    website: String,
    level: Level,
}

pub async fn list(State(state): State<AppState>) -> Json<Vec<Listed>> {
    let projects = state.projects.list();
    let grants = state.stampede_browser.grants.grants.lock().unwrap().clone();
    let mut listed: Vec<Listed> = grants
        .into_iter()
        .map(|grant| {
            let name = match &grant.owner {
                Owner::Project(id) => {
                    let path = projects.iter().find(|project| project.id == *id).map(|project| project.path.clone()).or(grant.path);
                    path.as_deref().and_then(|path| Path::new(path).file_name()).map_or_else(|| "A closed Project".to_owned(), |name| name.to_string_lossy().into_owned())
                }
                Owner::Chat(id) => state.chats.title(id).unwrap_or_else(|| "Drawer Chat".to_owned()),
            };
            let assistant = match &grant.owner {
                Owner::Chat(id) => state.chats.session_chat(id).and_then(|chat| match chat.owner {
                    holder::Owner::Assistant(id) => Some(id),
                    _ => None,
                }),
                Owner::Project(_) => None,
            };
            Listed { owner: grant.owner, assistant, name, website: grant.website, level: grant.level }
        })
        .collect();
    listed.sort_by(|a, b| (matches!(a.owner, Owner::Chat(_)), &a.name, &a.website).cmp(&(matches!(b.owner, Owner::Chat(_)), &b.name, &b.website)));
    Json(listed)
}

#[derive(Deserialize)]
pub struct Change {
    owner: Owner,
    website: String,
    level: Option<Level>,
}

pub async fn change(State(state): State<AppState>, Json(change): Json<Change>) -> Result<StatusCode, Failure> {
    if state.stampede_browser.grants.set(&change.owner, &change.website, change.level) {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err((StatusCode::NOT_FOUND, "That website is no longer allowed.".to_owned()))
    }
}

/// The tab a call names, as Browse's `tabs` list identifies it.
pub fn shows(tab: &Value, listed: &Value) -> bool {
    match tab {
        Value::Number(_) => listed["tab"] == *tab,
        Value::String(id) => listed["id"].as_str() == Some(id) || listed["tab"].as_u64().is_some_and(|tab| tab.to_string() == *id),
        _ => false,
    }
}
