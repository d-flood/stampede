//! Chat tools the running Host answers within the scope of the Chat that called them, however the call arrived.

use std::pin::Pin;

use serde_json::{Value, json};

use super::{Chat, html, project_search};
use crate::{AppState, assistants::{home, integrations, linked, memory, servers}, automations, holder::Owner};

type Answer<'a> = Pin<Box<dyn Future<Output = Value> + Send + 'a>>;

pub struct Scoped {
    pub name: &'static str,
    pub tool: fn() -> Value,
    /// Why a Chat may not call it, if it may not.
    pub refusal: fn(&Chat) -> Option<&'static str>,
    /// Answers a Chat the Host has checked.
    call: for<'a> fn(&'a AppState, Chat, Value) -> Answer<'a>,
}

pub const SCOPED: [Scoped; 7] = [
    Scoped {
        name: project_search::TOOL,
        tool: project_search::tool,
        refusal: |chat| project(chat).is_none().then_some("This Chat has no Project to search."),
        call: |state, chat, arguments| Box::pin(project_search::call(state, chat, arguments)),
    },
    Scoped {
        name: automations::TOOL,
        tool: automations::tool,
        refusal: |chat| if chat.parent.is_some() {
            Some("Automations are unavailable in delegated chats. Return your result to the calling agent and let it propose one.")
        } else {
            matches!(chat.owner, Owner::Drawer).then_some("This Chat has no Project for an Automation to belong to.")
        },
        call: |state, chat, arguments| Box::pin(automations::call(state, chat, arguments)),
    },
    Scoped {
        name: home::TOOL,
        tool: home::tool,
        refusal: |chat| (chat.parent.is_some() && chat.errand.is_none() || !matches!(chat.owner, Owner::Assistant(_))).then_some("Only Home can look across Projects."),
        call: |state, chat, arguments| Box::pin(home::call(state, chat, arguments)),
    },
    Scoped {
        name: linked::TOOL,
        tool: linked::tool,
        refusal: |chat| (chat.parent.is_some() || chat.duty.is_some() || matches!(chat.owner, Owner::Drawer)).then_some("Only a Project Chat or a Home Thread can start Linked Chats."),
        call: |state, chat, arguments| Box::pin(linked::call(state, chat, arguments)),
    },
    Scoped {
        name: memory::TOOL,
        tool: memory::tool,
        refusal: memory::refusal_of,
        call: |state, chat, arguments| Box::pin(memory::call(state, chat, arguments)),
    },
    Scoped {
        name: integrations::TOOL,
        tool: integrations::tool,
        refusal: integrations::refusal,
        call: |state, chat, arguments| Box::pin(integrations::call(state, chat, arguments)),
    },
    Scoped {
        name: integrations::USE,
        tool: integrations::use_tool,
        refusal: integrations::use_refusal,
        call: |state, chat, arguments| Box::pin(servers::call(state, chat, arguments)),
    },
];

pub fn project(chat: &Chat) -> Option<&str> {
    match &chat.owner {
        Owner::Project(id) => Some(id),
        _ => None,
    }
}

pub fn find(name: &str) -> Option<&'static Scoped> {
    const { &SCOPED }.iter().find(|tool| tool.name == name)
}

pub fn claude_names() -> impl Iterator<Item = String> {
    SCOPED.iter().map(|tool| format!("mcp__{}__{}", html::SERVER, tool.name))
}

pub fn reply(text: impl ToString, error: bool) -> Value {
    json!({ "content": [{ "type": "text", "text": text.to_string() }], "isError": error })
}

impl Scoped {
    /// Answers a call for the live Chat behind `chat_id`, whose own record decides its scope.
    pub async fn answer(&self, state: &AppState, chat_id: Option<&str>, arguments: Value) -> Value {
        let chat = chat_id.and_then(|id| state.chats.get(id)).map(|entry| entry.chat.lock().unwrap().clone());
        let Some(chat) = chat.filter(|chat| !chat.closing) else {
            return reply("This tool requires an open Stampede Chat.", true);
        };
        if let Some(reason) = html::refusal(&chat, self.name, &arguments) { return reply(reason, true); }
        (self.call)(state, chat, arguments).await
    }
}
