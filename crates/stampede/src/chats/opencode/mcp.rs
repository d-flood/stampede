//! Stampede's chat tools on one loopback MCP route that every OpenCode daemon shares, each call answered for the Chat
//! whose Session made it.

use std::{io, path::Path, sync::{Arc, LazyLock}, time::Duration};

use axum::{
    Json,
    body::Bytes,
    extract::State,
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use tokio::{sync::{oneshot, watch}, time::timeout};

use super::pool::{self, Daemon};
use crate::assistants::home;
use crate::chats::{delegation, errand::Errand, html, questions, scoped, terminal_tools};

const PATH: &str = "/mcp/opencode";
const SESSION: &str = "ai.opencode/sessionID";
const READY: Duration = Duration::from_secs(10);
/// A delegated task or a question to the user can take hours.
const EXECUTION: u64 = 24 * 60 * 60 * 1000;

static PORT: LazyLock<watch::Sender<Option<u16>>> = LazyLock::new(|| watch::Sender::new(None));

/// Lets OpenCode dial the route, now that Stampede accepts connections on `port`.
pub(crate) fn listening(port: u16) {
    PORT.send_replace(Some(port));
}

/// Gives the Location of `directory` on `daemon` Stampede's MCP server, unless it's already connected there on
/// Stampede's current port.
pub(super) async fn register(daemon: &Daemon, directory: &Path, errand: Option<&Errand>) -> io::Result<()> {
    if errand.is_some_and(|errand| errand.alone) { return Ok(()); }
    let mut ready = PORT.subscribe();
    // OpenCode dials the route before answering the PUT, which would hang until Stampede serves.
    let port = match timeout(READY, ready.wait_for(Option::is_some)).await {
        Ok(Ok(port)) => port.unwrap_or_default(),
        _ => return Err(io::Error::new(io::ErrorKind::TimedOut, "Stampede isn't accepting connections yet")),
    };
    let directory = directory.to_string_lossy();
    let location = [("location[directory]", directory.as_ref())];
    let mut registered = daemon.registered.lock().await;
    // An earlier Stampede on another port left OpenCode dialing a route nobody serves.
    if registered.get(directory.as_ref()) == Some(&port) {
        let servers = daemon.call(Method::GET, "/api/mcp", &location, None).await?;
        let connected = servers["data"].as_array().into_iter().flatten().any(|server| server["name"] == html::SERVER && server["status"]["status"] == "connected");
        if connected { return Ok(()); }
    }
    let mut config = json!({ "config": {
        "type": "remote",
        "url": format!("http://127.0.0.1:{port}{PATH}"),
        "headers": { "Authorization": format!("Bearer {}", daemon.mcp_token) },
        "oauth": false,
        "codemode": false,
        "protocol": "legacy",
        "timeout": { "execution": EXECUTION },
    } });
    if errand.is_some() { config["config"]["headers"]["X-Stampede-Errand"] = json!("1"); }
    daemon.call(Method::PUT, &format!("/api/experimental/mcp/{}", html::SERVER), &location, Some(config)).await?;
    registered.insert(directory.into_owned(), port);
    daemon.persist(&registered)
}

fn error(message: impl ToString) -> Value {
    json!({ "content": [{ "type": "text", "text": message.to_string() }], "isError": true })
}

/// Answers OpenCode's MCP requests statelessly, so a daemon that outlived an earlier Stampede carries on without reconnecting.
pub(crate) async fn serve(State(state): State<crate::AppState>, method: Method, headers: HeaderMap, body: Bytes) -> Response {
    let host = PORT.borrow().map(|port| format!("127.0.0.1:{port}"));
    let loopback = host.is_some_and(|host| headers.get(header::HOST).is_some_and(|asked| asked.as_bytes() == host.as_bytes()));
    if !loopback || headers.contains_key("x-forwarded-for") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let token = headers.get(header::AUTHORIZATION).and_then(|value| value.to_str().ok()).and_then(|value| value.strip_prefix("Bearer "));
    let Some(daemon) = token.and_then(pool::by_token) else {
        return (StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, "Bearer")]).into_response();
    };
    if method != Method::POST {
        return (StatusCode::METHOD_NOT_ALLOWED, [(header::ALLOW, "POST")]).into_response();
    }
    let Ok(request) = serde_json::from_slice::<Value>(&body) else {
        return (StatusCode::BAD_REQUEST, Json(json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "Parse error" } }))).into_response();
    };
    let (Some(id), Some(method)) = (request.get("id").cloned(), request["method"].as_str()) else {
        return StatusCode::ACCEPTED.into_response();
    };
    let result = match method {
        "initialize" => json!({
            "protocolVersion": "2025-11-25",
            "capabilities": { "tools": {} },
            "serverInfo": { "name": html::SERVER, "version": env!("CARGO_PKG_VERSION") },
        }),
        "ping" => json!({}),
        "tools/list" if headers.contains_key("x-stampede-errand") => json!({ "tools": [home::reader()] }),
        "tools/list" => {
            let mut tools = html::tools();
            tools.extend(state.stampede_browser.tools().await);
            tools.push(crate::cli::unified());
            json!({ "tools": tools })
        }
        "tools/call" => call(state, daemon, request["params"].clone()).await,
        _ => return Json(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "Method not found" } })).into_response(),
    };
    Json(json!({ "jsonrpc": "2.0", "id": id, "result": result })).into_response()
}

async fn call(state: crate::AppState, daemon: Arc<Daemon>, params: Value) -> Value {
    let session = params["_meta"][SESSION].as_str().filter(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'));
    let owner = match session {
        Some(session) => daemon.owner(session).await,
        None => None,
    };
    let Some(entry) = owner.and_then(|chat| state.chats.get(&chat)) else {
        return error("This OpenCode Session belongs to no open Stampede Chat.");
    };
    let chat = entry.chat.lock().unwrap().clone();
    if chat.side_runs.iter().any(|id| session == Some(id.as_str())) { return error(super::super::side_run::NO_TOOLS); }
    let name = params["name"].as_str().unwrap_or_default().to_owned();
    let arguments = params["arguments"].clone();
    if let Some(reason) = state.chats.overstepped(&chat.id, &name, &arguments).or_else(|| html::refusal(&chat, &name, &arguments)) {
        return error(reason);
    }
    if chat.agent_session.as_deref() != session && scoped::find(&name).is_some() && name != super::super::project_search::TOOL {
        return error("This tool is unavailable in delegated chats. Return your result to the calling agent.");
    }
    // Dropping the request drops `_hangup`, which stops a call still running.
    let (_hangup, hung_up) = oneshot::channel::<()>();
    let answered = tokio::spawn(async move {
        match name.as_str() {
            html::TOOL => html::rendered(&arguments),
            crate::media::TOOL => {
                let data_dir = state.chats.data_dir.clone();
                tokio::task::spawn_blocking(move || crate::media::call(&data_dir, &arguments)).await.unwrap_or_else(|cause| error(cause))
            }
            crate::cli::TOOL | crate::pr_reviews::TOOL => crate::cli::act(&state, &chat, &name, arguments).await,
            delegation::LIST | delegation::TOOL | delegation::READ | delegation::WAIT | questions::TOOL | terminal_tools::STAGE | terminal_tools::READ | crate::compute::TOOL => {
                let disconnected = async { let _ = hung_up.await; };
                delegation::dispatch(&state, Some(chat.id), &name, arguments, disconnected).await
            }
            tool if tool.starts_with(crate::stampede_browser::PREFIX) => {
                let disconnected = async { let _ = hung_up.await; };
                state.stampede_browser.call(&state.chats, Some(&chat.id), &name, arguments, disconnected).await
            }
            _ => match scoped::find(&name) {
                Some(tool) => tool.answer(&state, Some(&chat.id), arguments).await,
                None => error(format!("Stampede has no tool {name}.")),
            },
        }
    });
    answered.await.unwrap_or_else(|_| error("Stampede stopped before this call finished."))
}
