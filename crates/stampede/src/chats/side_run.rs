use std::path::Path;

use super::{Chat, Item, SideOutcome, SideQuestion, Strategy, Transcript, SIDE_CONTEXT_CHARS, render_context, render_newest};
use crate::{config::Agent, templates};
use tokio::sync::oneshot;

pub(super) struct Input {
    pub strategy: Strategy,
    pub question: String,
    pub history: Vec<SideQuestion>,
    pub conversation: Option<String>,
    pub checkpoint: Option<oneshot::Receiver<Option<String>>>,
}

pub(super) fn context(chat: &Chat, transcript: &Transcript, data_dir: &Path) -> String {
    let items = transcript.full_items();
    render_context(chat.title.as_deref().unwrap_or("Conversation"), chat.agent, &items, data_dir, Some(SIDE_CONTEXT_CHARS))
}

/// The running turn's items, which a fork cut before them lacks, keeping the newest within the budget.
pub(super) fn running(agent: Agent, items: &[Item], data_dir: &Path) -> String {
    render_newest(agent, items, data_dir, SIDE_CONTEXT_CHARS).0
}

pub(super) fn prompt(data_dir: &Path, conversation: &str, history: &[SideQuestion], question: &str) -> String {
    let mut prompt = format!("{}\n\n{conversation}", templates::SIDE_QUESTION.opening(data_dir));
    for side in history {
        let response = side.answer.as_deref().or(side.notice.as_deref()).unwrap_or_default();
        prompt.push_str(&format!("\nSide question: {}\nResponse: {response}\n", side.question));
        if side.answer.is_some() && let Some(notice) = &side.notice { prompt.push_str(&format!("{notice}\n")); }
    }
    prompt.push_str(&format!("\nSide question: {question}"));
    prompt
}

pub(super) const NO_TOOLS: &str = "Side questions can't use tools. Ask in the main conversation to check.";

pub(super) fn answered(text: String) -> SideOutcome {
    if text.is_empty() {
        SideOutcome::Failed("The Agent ended without an answer.".to_owned())
    } else {
        SideOutcome::Answered { text, synthetic: false }
    }
}

pub(super) fn tool_stopped(text: String) -> SideOutcome {
    SideOutcome::ToolStopped(text)
}
