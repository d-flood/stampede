use serde::Deserialize;
use serde_json::{Value, json};

use crate::{AppState, holder::Owner};

pub const TOOL: &str = "search_project";
pub const CLAUDE_TOOL: &str = "mcp__stampede_chat__search_project";
const DEFAULT_LIMIT: u64 = 20;
const MAX_LIMIT: u64 = 100;

pub fn tool() -> Value {
    json!({
        "name": TOOL,
        "description": crate::templates::tools::SEARCH_PROJECT,
        "inputSchema": {
            "type": "object",
            "properties": {
                "query": { "type": "string" },
                "limit": { "type": "integer", "minimum": 0, "default": DEFAULT_LIMIT, "description": "Maximum files to return, capped at 100." },
            },
            "required": ["query"],
            "additionalProperties": false,
        },
        "annotations": { "readOnlyHint": true, "destructiveHint": false, "openWorldHint": false },
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    query: String,
    limit: Option<u64>,
}

pub async fn call(state: &AppState, chat_id: Option<&str>, arguments: Value) -> Value {
    let reply = |text: String, error: bool| json!({ "content": [{ "type": "text", "text": text }], "isError": error });
    let Some(entry) = chat_id.and_then(|id| state.chats.get(id)) else {
        return reply("Project search requires an open Stampede Chat.".into(), true);
    };
    let Owner::Project(id) = entry.chat.lock().unwrap().owner.clone() else {
        return reply("This Chat has no Project to search.".into(), false);
    };
    let Ok(args) = serde_json::from_value::<Arguments>(arguments) else {
        return reply("Provide a query and an optional nonnegative integer limit.".into(), true);
    };
    let root = match crate::files::root(state, &id) {
        Ok(root) => root,
        Err((_, message)) => return reply(message, true),
    };
    let limit = args.limit.unwrap_or(DEFAULT_LIMIT).min(MAX_LIMIT) as usize;
    match state.search_index.search(&id, &root, &args.query, limit).await {
        Ok(hits) => {
            let files: Vec<_> = hits.into_iter().map(|hit| json!({ "path": hit.path, "snippet": hit.snippet })).collect();
            reply(Value::Array(files).to_string(), false)
        }
        Err(error) => reply(format!("Project search failed: {error}"), true),
    }
}
