use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};

use super::{Item, scoped};
use crate::{config::Agent, templates};

pub const SERVER: &str = "stampede_chat";
pub const TOOL: &str = "render_html";
pub const CLAUDE_TOOL: &str = "mcp__stampede_chat__render_html";
const LIMIT: usize = 256 * 1024;

#[derive(clap::Args)]
pub struct ChatToolsArgs {
    #[arg(long, value_name = "DIR", default_value_os_t = crate::data_dir())]
    pub data_dir: PathBuf,
    #[arg(long)]
    pub chat_id: Option<String>,
}

pub fn config(data_dir: &Path, chat_id: &str) -> Value {
    json!({
        "command": crate::program_path(),
        "args": ["chat-tools", "--data-dir", std::path::absolute(data_dir).expect("cannot locate data directory"), "--chat-id", chat_id],
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Snippet {
    title: String,
    html: String,
}

pub fn item(arguments: &Value) -> Option<Item> {
    let snippet: Snippet = serde_json::from_value(arguments.clone()).ok()?;
    if snippet.title.trim().is_empty() || snippet.title.chars().count() > 200
        || snippet.html.trim().is_empty() || snippet.html.len() > LIMIT
    {
        return None;
    }
    Some(Item::Html { elided: false, title: snippet.title, html: snippet.html })
}

fn record(args: &ChatToolsArgs) -> Option<super::Chat> {
    args.chat_id.as_deref().and_then(|id| super::read_record(&super::record_path(&args.data_dir, id)).ok())
}

const TOGGLEABLE: [&str; 8] = [
    super::questions::TOOL, super::terminal_tools::STAGE, super::terminal_tools::READ, crate::compute::TOOL, TOOL, crate::media::TOOL, crate::pr_reviews::TOOL, crate::stampede_browser::TOOL,
];

fn off(disabled: &[String], name: &str) -> bool {
    let id = if super::delegation::TOOLS.contains(&name) {
        super::delegation::TOOL
    } else if name.starts_with(crate::stampede_browser::PREFIX) {
        crate::stampede_browser::TOOL
    } else {
        name
    };
    (id == super::delegation::TOOL || TOGGLEABLE.contains(&id) || scoped::find(id).is_some()) && disabled.iter().any(|tool| tool == id)
}

pub fn instructions(data_dir: &Path, chat: Option<&super::Chat>) -> String {
    guidance(chat, Some(data_dir))
}

pub(super) fn routing(chat: &super::Chat) -> String {
    guidance(Some(chat), None)
}

fn guidance(chat: Option<&super::Chat>, data_dir: Option<&Path>) -> String {
    if let Some(errand) = chat.and_then(|chat| chat.errand.as_ref()) { return if errand.alone { templates::CONSOLIDATION } else { templates::ERRAND }.to_owned(); }
    let disabled = chat.map_or(&[][..], |chat| chat.disabled_tools.as_slice());
    let browser_on = !off(disabled, crate::stampede_browser::TOOL) && data_dir.is_some_and(crate::stampede_browser::ready);
    let enabled = |line: &&str| {
        if !browser_on && line.contains(crate::stampede_browser::PREFIX) { return false; }
        if line.contains("mcp__stampede_chat__epic") { return chat.is_some_and(|chat| chat.duty.is_some()); }
        let Some(chat) = chat else { return true };
        !line.split(|c: char| !c.is_alphanumeric() && c != '_')
            .any(|word| word != crate::stampede_browser::TOOL && unavailable(chat, word).is_some())
    };
    let project = chat.is_some_and(|chat| matches!(chat.owner, crate::holder::Owner::Project(_)));
    // Codex truncates the first line before tool discovery. Keep setup details in MCP only.
    let mut summary = Vec::new();
    let mut body = Vec::new();
    let mut details = Vec::new();
    let provider = match chat.map(|chat| chat.agent) {
        Some(Agent::Codex) => Some(templates::CODEX),
        Some(Agent::ClaudeCode) => Some(templates::CLAUDE),
        Some(Agent::Antigravity) => Some(templates::ANTIGRAVITY),
        _ => None,
    };
    for template in [provider, project.then_some(templates::ARTIFACTS), Some(templates::STAMPEDE)].into_iter().flatten() {
        let mut parts = template.splitn(3, "\n\n");
        summary.extend(parts.next().unwrap().lines().filter(enabled));
        body.push(parts.next().unwrap());
        details.extend(parts.next());
    }
    if data_dir.is_some() {
        body.extend(details);
        if let Some(chat) = chat && !crate::git::in_repository(&chat.cwd) {
            body.push(templates::WORK);
        }
    }
    let body = body.join("\n\n").lines().filter(enabled).collect::<Vec<_>>().join("\n");
    let mut text = format!("{}\n\n{body}", summary.join(" "));
    if let Some(approved) = data_dir.zip(chat).filter(|(_, chat)| chat.parent.is_none()).and_then(|(data_dir, chat)| {
        use crate::assistants::integrations;
        integrations::advertised(data_dir, chat, [integrations::TOOL, integrations::USE].map(|tool| !off(&chat.disabled_tools, tool)))
    }) {
        text.push_str(&format!("\n\n{approved}"));
    }
    if let Some(sentence) = data_dir.and_then(templates::data_dir_sentence) {
        text.push_str(&format!("\n\n{sentence}"));
    }
    text
}

const OFF: &str = "This tool is turned off for this Rig.";
const DELEGATED: &str = "Delegation tools are unavailable in delegated chats. Return your result to the calling agent.";
const NO_PROJECT: &str = "This Chat has no Project to review pull requests in.";
const NO_REPOSITORY: &str = "Compute runs commands only for Chats in a repository Project.";

/// Why `chat` may not call `name` at all, if it may not.
fn unavailable(chat: &super::Chat, name: &str) -> Option<&'static str> {
    let project = matches!(chat.owner, crate::holder::Owner::Project(_));
    if off(&chat.disabled_tools, name) {
        Some(OFF)
    } else if let Some(errand) = &chat.errand {
        if errand.alone { Some(super::errand::NOTHING) } else { (name != super::errand::TOOL).then_some(super::errand::ONLY) }
    } else if chat.parent.is_some() && super::delegation::TOOLS.contains(&name) {
        Some(DELEGATED)
    } else if name == crate::cli::TOOL && chat.duty.is_none() {
        Some(crate::cli::NO_RUN)
    } else if name == crate::pr_reviews::TOOL && !project {
        Some(NO_PROJECT)
    } else if chat.parent.is_some() && name == crate::compute::TOOL {
        Some(crate::compute::DELEGATED)
    } else if name == crate::compute::TOOL && (!project || !crate::git::in_repository(&chat.cwd)) {
        Some(NO_REPOSITORY)
    } else {
        scoped::find(name).and_then(|tool| (tool.refusal)(chat))
    }
}

/// The tools `chat` may not call, in catalog order.
pub fn denied(chat: &super::Chat) -> Vec<&'static str> {
    super::delegation::TOOLS.into_iter().chain(TOGGLEABLE).chain(scoped::SCOPED.map(|tool| tool.name)).chain([crate::cli::TOOL]).filter(|name| unavailable(chat, name).is_some()).collect()
}

pub(super) fn location_error(chat: &super::Chat, name: &str) -> Option<String> {
    if matches!(name, super::delegation::TOOL | super::terminal_tools::STAGE | crate::compute::TOOL | crate::pr_reviews::TOOL)
        || scoped::find(name).is_some() || name.starts_with(crate::stampede_browser::PREFIX) { chat.location_error.clone() } else { None }
}

/// Why `chat` may not make this call, if it may not.
pub fn refusal(chat: &super::Chat, name: &str, arguments: &Value) -> Option<String> {
    if let Some(reason) = unavailable(chat, name) { return Some(reason.to_owned()); }
    if let Some(error) = location_error(chat, name) { return Some(error); }
    if chat.errand.is_some() && arguments["action"] == "draft" { return Some(super::errand::ONLY.to_owned()); }
    let duty = chat.duty.filter(|_| name == crate::cli::TOOL)?;
    let action = arguments["action"].as_str().unwrap_or_default();
    (!crate::cli::actions(duty).contains(&action)).then(|| format!("`{action}` is not an action of this Chat"))
}

/// Every Stampede chat tool but `epic`, whose actions depend on the Chat.
pub fn tools() -> Vec<Value> {
    let mut tools = vec![super::delegation::list_tool(), super::delegation::tool(), super::delegation::read_tool(), super::delegation::wait_tool(), super::questions::tool(), super::terminal_tools::stage_tool(), super::terminal_tools::read_tool(), crate::compute::tool()];
    tools.extend(scoped::SCOPED.iter().map(|tool| (tool.tool)()));
    tools.extend([json!({
        "name": TOOL,
        "description": crate::templates::tools::RENDER_HTML,
        "inputSchema": {
            "type": "object",
            "properties": {
                "title": { "type": "string", "minLength": 1, "maxLength": 200 },
                "html": { "type": "string", "minLength": 1, "maxLength": LIMIT },
            },
            "required": ["title", "html"],
            "additionalProperties": false,
        },
        "annotations": { "readOnlyHint": true, "destructiveHint": false, "openWorldHint": false },
    }), json!({
        "name": crate::media::TOOL,
        "description": crate::templates::tools::RENDER_MEDIA,
        "inputSchema": {
            "type": "object",
            "properties": {
                "title": { "type": "string", "minLength": 1, "maxLength": 200 },
                "path": { "type": "string", "minLength": 1 },
            },
            "required": ["title", "path"],
            "additionalProperties": false,
        },
        "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": false },
    }), crate::pr_reviews::tool()]);
    tools
}

/// The value a successful tool result carries, which some Agents pass on only as text.
pub fn structured<T: serde::de::DeserializeOwned>(result: &Value) -> Option<T> {
    if result["isError"] == true || result["is_error"] == true { return None; }
    serde_json::from_value(result["structuredContent"].clone()).ok().or_else(|| {
        let content = &result["content"];
        if let Some(text) = content.as_str() { return serde_json::from_str(text).ok(); }
        content.as_array()?.iter().filter(|block| block["type"] == "text")
            .find_map(|block| serde_json::from_str(block["text"].as_str()?).ok())
    })
}

/// What a finished call to one of Stampede's tools shows in the transcript, read from its result.
pub fn shown(tool: &str, result: &Value) -> Option<Item> {
    match tool {
        crate::media::TOOL => crate::media::item(result),
        crate::automations::TOOL => crate::automations::item(result),
        crate::assistants::home::TOOL => crate::assistants::drafts::item(result),
        crate::assistants::linked::TOOL => crate::assistants::linked::item(result),
        crate::assistants::memory::TOOL => crate::assistants::memory::item(result),
        crate::assistants::integrations::TOOL => crate::assistants::integrations::item(result),
        _ => None,
    }
}

/// Answers a `render_html` call, which the Agent's transcript then shows.
pub fn rendered(arguments: &Value) -> Value {
    let valid = item(arguments).is_some();
    json!({
        "content": [{ "type": "text", "text": if valid { "Rendered HTML in the chat." } else { "Provide a title (1–200 characters) and nonempty HTML (up to 256 KiB), with no other arguments." } }],
        "isError": !valid,
    })
}

fn reply(request: &Value, args: &ChatToolsArgs) -> Option<Value> {
    let data_dir = &args.data_dir;
    let id = request.get("id")?;
    let name = request["params"]["name"].as_str().unwrap_or_default();
    let result = match request["method"].as_str() {
        Some("initialize") => json!({
            "protocolVersion": "2025-11-25",
            "capabilities": { "tools": {} },
            "serverInfo": { "name": SERVER, "version": env!("CARGO_PKG_VERSION") },
            "instructions": instructions(data_dir, record(args).as_ref()),
        }),
        Some("ping") => json!({}),
        Some("tools/list") => {
            let chat = record(args);
            let mut tools = if chat.as_ref().is_some_and(|chat| chat.errand.is_some()) { vec![crate::assistants::home::reader()] } else { tools() };
            if let Some(chat) = &chat {
                tools.retain(|tool| unavailable(chat, tool["name"].as_str().unwrap_or_default()).is_none());
            }
            if let Some(tool) = tools.iter_mut().find(|tool| tool["name"] == crate::compute::TOOL) && let Some(described) = super::delegation::compute_tool(args) {
                *tool = described;
            }
            if !chat.as_ref().is_some_and(|chat| chat.errand.is_some() || off(&chat.disabled_tools, crate::stampede_browser::TOOL)) {
                tools.extend(super::delegation::browser_tools(data_dir));
            }
            tools.extend(chat.and_then(|chat| chat.duty).map(crate::cli::tool));
            json!({ "tools": tools })
        }
        // The Host has to learn of whatever a Chat on an errand asks for, even what it may not have.
        Some("tools/call") if record(args).is_some_and(|chat| chat.errand.is_some()) => super::delegation::call(args, request["params"].clone()),
        Some("tools/call") if let Some(reason) = record(args).and_then(|chat| refusal(&chat, name, &request["params"]["arguments"])) => {
            json!({ "content": [{ "type": "text", "text": reason }], "isError": true })
        }
        Some("tools/call") if super::delegation::TOOLS.contains(&name) || matches!(name, super::questions::TOOL | super::terminal_tools::STAGE | super::terminal_tools::READ | crate::compute::TOOL)
            || scoped::find(name).is_some() || name.starts_with(crate::stampede_browser::PREFIX) => {
            super::delegation::call(args, request["params"].clone())
        }
        Some("tools/call") if name == TOOL => rendered(&request["params"]["arguments"]),
        Some("tools/call") if name == crate::cli::TOOL => {
            crate::cli::call(data_dir, args.chat_id.as_deref(), request["params"]["arguments"].clone())
        }
        Some("tools/call") if name == crate::pr_reviews::TOOL => {
            crate::cli::review(data_dir, record(args), request["params"]["arguments"].clone())
        }
        Some("tools/call") if name == crate::media::TOOL => {
            crate::media::call(data_dir, &request["params"]["arguments"])
        }
        _ => return Some(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "Method not found" } })),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

pub fn serve(args: ChatToolsArgs) -> io::Result<()> {
    let mut output = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let line = line?;
        let response = match serde_json::from_str::<Value>(&line) {
            Ok(request) => reply(&request, &args),
            Err(_) => Some(json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "Parse error" } })),
        };
        drop(line);
        if let Some(response) = response {
            serde_json::to_writer(&mut output, &response)?;
            writeln!(output)?;
            output.flush()?;
        }
        crate::memory::trim();
    }
    Ok(())
}
