use std::{collections::{BTreeMap, HashSet}, convert::Infallible, sync::Mutex};

use axum::{extract::{Path, State}, response::sse::{Event, KeepAlive, Sse}};
use futures_util::{Stream, stream};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::{broadcast, watch};

use crate::chats::Status;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attention {
    /// None for a Chat in the Drawer or an Assistant's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assistant_id: Option<String>,
    #[serde(flatten)]
    pub tab: Tab,
    pub label: String,
    pub status: Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<Why>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub failed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Why {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Tab {
    Chat {
        #[serde(rename = "chatId")]
        chat_id: String,
    },
    Epic {
        epic: String,
    },
    Terminal {
        #[serde(rename = "terminalId")]
        terminal_id: String,
    },
    Automation {
        #[serde(rename = "automationId")]
        automation_id: String,
        occurrence: i64,
    },
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    Chats,
    Epics,
    Automations,
}

#[derive(Clone)]
pub struct Call {
    pub item: Attention,
    pub except: HashSet<String>,
    pub title: Option<String>,
}

pub struct Feed {
    sources: Mutex<BTreeMap<Source, Vec<Attention>>>,
    items: watch::Sender<Vec<Attention>>,
    calls: broadcast::Sender<Call>,
}

impl Default for Feed {
    fn default() -> Self {
        Self { sources: Mutex::default(), items: watch::Sender::default(), calls: broadcast::Sender::new(64) }
    }
}

impl Feed {
    pub fn subscribe(&self) -> watch::Receiver<Vec<Attention>> {
        self.items.subscribe()
    }

    pub fn items(&self) -> Vec<Attention> {
        self.items.borrow().clone()
    }

    pub fn calls(&self) -> broadcast::Receiver<Call> {
        self.calls.subscribe()
    }

    pub fn publish(&self, source: Source, items: Vec<Attention>) {
        let mut sources = self.sources.lock().unwrap();
        sources.insert(source, items);
        let items = sources.values().flatten().cloned().collect();
        self.items.send_if_modified(|current| {
            let changed = *current != items;
            *current = items;
            changed
        });
    }

    pub fn call(&self, item: Attention, except: HashSet<String>, title: Option<String>) {
        let _ = self.calls.send(Call { item, except, title });
    }
}

pub async fn calls(State(state): State<crate::AppState>, Path(browser_id): Path<String>) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let calls = stream::unfold((state.attention.calls(), browser_id), |(mut calls, browser_id)| async move {
        loop {
            match calls.recv().await {
                Ok(Call { item, except, title }) => {
                    let event = Event::default().json_data(json!({ "item": item, "title": title, "showing": except.contains(&browser_id) })).unwrap();
                    return Some((Ok(event), (calls, browser_id)));
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    });
    Sse::new(calls).keep_alive(KeepAlive::default())
}
