use serde::Deserialize;
use serde_json::{Value, json};

use super::{Chat, scoped::{project, reply}};
use crate::{AppState, assistants::scope::Scope};

pub const TOOL: &str = "search_project";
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

pub async fn call(state: &AppState, chat: Chat, arguments: Value) -> Value {
    let Ok(args) = serde_json::from_value::<Arguments>(arguments) else {
        return reply("Provide a query and an optional nonnegative integer limit.", true);
    };
    let id = project(&chat).unwrap_or_default();
    let root = match Scope::of(&state.automations.conversations, &chat).await.and_then(|scope| scope.root(&state.automations.conversations, id)) {
        Ok(root) => root,
        Err(reason) => return reply(reason, true),
    };
    let limit = args.limit.unwrap_or(DEFAULT_LIMIT).min(MAX_LIMIT) as usize;
    match state.search_index.search(id, &root, &args.query, limit).await {
        Ok(hits) => {
            let files: Vec<_> = hits.into_iter().map(|hit| json!({ "path": hit.path, "snippet": hit.snippet })).collect();
            reply(Value::Array(files), false)
        }
        Err(error) => reply(format!("Project search failed: {error}"), true),
    }
}
