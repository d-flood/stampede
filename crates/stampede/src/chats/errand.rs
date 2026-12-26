//! A Chat Stampede starts for one answer. It may look across Projects at most and do nothing else, whatever its Agent is told or asks for.

use std::{io, path::Path, sync::Arc};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::broadcast::error::RecvError;

use super::{Chat, Chats, Entry, Item, Outcome, RequestKind, Seed, Status, ToolKind, delegation, html};
use crate::{assistants::home, config::{Agent, Rig}, holder::Owner};

pub const TOOL: &str = home::TOOL;
pub const ONLY: &str = "This Chat may only read with `home_projects`. The user approved nothing else.";

pub const NOTHING: &str = "This Chat may only answer. The user approved no tools for it.";

/// What such a Chat may read: its Assistant's Projects as they were at `revision`, or only one of them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Errand {
    pub revision: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// It reads nothing but its prompt, for a memory consolidation.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub alone: bool,
}

/// How one ended.
pub enum Ended {
    Answered(String),
    Failed(String),
    /// Its Agent wanted what the user never approved, in words that follow “it wanted to”.
    Overstepped(String),
}

/// Why a Rig can't be held to an errand, if it can't.
pub fn unfit(rig: &Rig) -> Option<String> {
    let disabled = || rig.disabled_tools.iter().any(|tool| tool == TOOL).then(|| format!("Looking across Projects is turned off for {}. Turn it on or choose another Rig.", rig.name));
    unconfined(rig, "run a read-only analysis").or_else(disabled)
}

/// Why a Rig can't be kept from acting while it does `work`, if it can't.
pub fn unconfined(rig: &Rig, work: &str) -> Option<String> {
    (rig.agent == Agent::Antigravity).then(|| format!("{} can't be kept from using its own tools, so it can't {work}. Choose another Rig.", rig.name))
}

/// Ends an errand's Chat however its work ends.
pub struct Closing {
    pub chats: Arc<Chats>,
    pub id: String,
}

impl Drop for Closing {
    fn drop(&mut self) {
        self.chats.end(&self.id);
    }
}

impl Chats {
    pub async fn start_errand(self: &Arc<Self>, owner: Owner, cwd: &Path, rig: &Rig, parent: &str, errand: Errand) -> io::Result<Chat> {
        let rig = Rig { mode: rig.agent.modes().first().map(|mode| (*mode).to_owned()), ..rig.clone() };
        self.start_ready(owner, cwd, &rig, Seed { errand: Some(errand), ..Seed::default() }, Some(parent.to_owned())).await
    }

    /// Sends an errand's only prompt and waits for its answer, or for the first sign that it wants more than it may have.
    pub async fn answer_errand(self: &Arc<Self>, id: &str, prompt: &str) -> Ended {
        let stopped = || Ended::Failed("Its Chat closed before it finished.".to_owned());
        let Some(entry) = self.get(id) else { return stopped() };
        let (mut changes, mut overstep) = (self.subscribe(), entry.overstep.subscribe());
        self.send(id, prompt, false, &[]);
        loop {
            if let Some(wanted) = overstep.borrow_and_update().clone().or_else(|| wanted(&entry)) { return Ended::Overstepped(wanted); }
            if let Some(ended) = ended(&entry) { return ended; }
            loop {
                tokio::select! {
                    changed = overstep.changed() => if changed.is_err() { return stopped() } else { break },
                    changed = changes.recv() => {
                        if self.get(id).is_none() { return stopped(); }
                        match changed {
                            Ok(change) if !delegation::concerns(&change, id) => {}
                            Err(RecvError::Closed) => return stopped(),
                            _ => break,
                        }
                    }
                }
            }
        }
    }

    /// Why a Chat on an errand may not make a call, which ends its errand. Other Chats are for their own rules.
    pub(super) fn overstepped(&self, id: &str, name: &str, arguments: &Value) -> Option<String> {
        let entry = self.get(id)?;
        let reason = {
            let chat = entry.chat.lock().unwrap();
            chat.errand.as_ref()?;
            html::refusal(&chat, name, arguments)?
        };
        entry.overstep.send_replace(Some(format!("use {}", if name == TOOL && arguments["action"] == "draft" { "a Chat draft" } else { name })));
        Some(reason)
    }
}

fn ended(entry: &Entry) -> Option<Ended> {
    let transcript = entry.transcript.lock().unwrap();
    let begun = transcript.items.iter().any(|item| matches!(item, Item::User { .. } | Item::Notice { notice: super::Notice::Error, .. }));
    if !begun || transcript.reported != Status::Done { return None; }
    let (outcome, text) = delegation::concluded(&transcript.full_items());
    Some(match outcome {
        Outcome::Completed if text.trim().is_empty() => Ended::Failed("Its Agent ended without writing a report.".to_owned()),
        Outcome::Completed => Ended::Answered(text),
        _ => Ended::Failed(text),
    })
}

/// What an Agent asked the user for, or did with a tool of its own.
fn wanted(entry: &Entry) -> Option<String> {
    let transcript = entry.transcript.lock().unwrap();
    let asked = transcript.requests.first().map(|request| match &request.kind {
        RequestKind::Command { .. } => "run a command".to_owned(),
        RequestKind::Edit { .. } => "edit a file".to_owned(),
        RequestKind::Question { .. } => "ask you a question".to_owned(),
        RequestKind::Plan { .. } => "carry out a plan".to_owned(),
        RequestKind::Website { website, .. } => format!("use {website}"),
        RequestKind::Other { .. } => "get a permission".to_owned(),
    });
    asked.or_else(|| transcript.items.iter().find_map(|item| match item {
        Item::Command { .. } => Some("run a command".to_owned()),
        Item::Edit { .. } | Item::Canvas { .. } => Some("edit a file".to_owned()),
        Item::Subagent { .. } => Some("start a Subagent".to_owned()),
        Item::Tools { calls } => calls.iter().find(|call| matches!(call.kind, ToolKind::Fetch | ToolKind::Web | ToolKind::Swarm)).map(|call| format!("use {}", call.name)),
        _ => None,
    }))
}
