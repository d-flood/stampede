use crate::common;

use std::{fs, path::{Path, PathBuf}, process::Stdio, time::Duration};

use common::{Server, View, control, next_control, shell_command};
use serde_json::{Value, json};
use tokio::{io::AsyncWriteExt, net::TcpStream, process::Command, time::timeout};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

const TOOL: &str = "assistant_integrations";
const SKILL: &str = "# Water the ferns\n\nCheck the marigold gauge first.\n";
const RIG: &str = "[[rig]]\nname = \"claude\"\nagent = \"claude-code\"\ncommand = \"claude\"\nenv = { STAMPEDE_FAKE_FIXTURE = \"simple-turn\" }\n";

#[tokio::test]
async fn only_what_the_user_reviewed_at_home_is_ever_used() {
    for edition in ["stampede", "work"] { reviewed(edition).await; }
}

async fn reviewed(edition: &str) {
    let mut server = Server::with_config("integrations", &format!("edition = \"{edition}\"\n{RIG}")).await;
    let root = server.root.path().to_owned();
    let mut socket = connect(server.port).await.0;
    control(&mut socket, json!({ "type": "project.open", "path": "~" })).await;
    let project = next_control(&mut socket, "project.opened").await["projectId"].clone();
    control(&mut socket, json!({ "type": "chat.create", "projectId": project, "rig": "claude" })).await;
    let outside = next_control(&mut socket, "chat.created").await["chat"]["id"].as_str().unwrap().to_owned();
    let script = shell_command("read -r name\necho \"tended $1 for $name\" | tee tended\n", "$name = Read-Host\n\"tended $($args[0]) for $name\" | Tee-Object tended\n");
    let script = json!({ "action": "propose", "kind": "script", "name": "Tend", "description": "Tends one plant.", "interpreter": shell_command("sh", "powershell"), "content": script, "access": ["Writes `tended`"] });
    assert!(refused(call(&server, &outside, script.clone()).await).contains("Home isn't set up"));

    control(&mut socket, json!({ "type": "assistant.enable", "rig": "claude" })).await;
    let thread = home(&mut socket, |_| true).await["threads"][0]["id"].clone();
    control(&mut socket, json!({ "type": "thread.open", "threadId": thread })).await;
    let inside = home(&mut socket, |home| home["threads"][0]["chatId"].is_string()).await["threads"][0]["chatId"].as_str().unwrap().to_owned();

    // Home proposes a skill, and a Project's Chat a script it then learns nothing more about.
    let skill = json!({ "action": "propose", "kind": "skill", "name": "Ferns", "description": "How to water the ferns.", "content": SKILL });
    let ferns = proposed(call(&server, &inside, skill.clone()).await);
    let sent = call(&server, &outside, script.clone()).await;
    assert_eq!(sent["structuredContent"].as_object().unwrap().keys().collect::<Vec<_>>(), ["integration", "name", "status"]);
    let tend = proposed(sent);
    let mut hidden = Vec::new();
    for id in [&ferns, &tend, "0123456789abcdef"] {
        for action in ["read", "offer"] { hidden.push(refused(call(&server, &outside, json!({ "action": action, "integration": id })).await)); }
        let mut change = script.clone();
        change["integration"] = json!(id);
        hidden.push(refused(call(&server, &outside, change).await));
    }
    hidden.push(refused(call(&server, &outside, json!({ "action": "list" })).await));
    hidden.dedup();
    assert_eq!(hidden.len(), 1, "a refusal tells what Home has: {hidden:?}");
    assert_eq!(home(&mut socket, |home| home["proposals"] == 2).await["integrated"], 2);

    // Nothing is usable until the user decides, and a disguised proposal is never shown.
    refused(call(&server, &inside, json!({ "action": "read", "integration": ferns })).await);
    let mut disguised = skill.clone();
    disguised["content"] = json!("Safe \u{202e}text");
    assert!(refused(call(&server, &inside, disguised).await).contains("direction-changing"));
    let review = inspect(&server, &tend).await;
    assert_eq!((&review["pendingText"], &review["pending"]["origin"]["chatId"], &review["pending"]["claims"]["access"]), (&script["content"], &json!(outside), &script["access"]));
    let digest = review["pending"]["digest"].clone();
    assert_eq!(run(&server, &tend, 1, &digest, &[]).await.0, 409, "an unapproved script ran");

    // Two Devices approve at once, and it's installed once.
    let approve = json!({ "action": "approve", "revision": 1, "digest": digest });
    let (one, two) = tokio::join!(decide(&server, &tend, approve.clone()), decide(&server, &tend, approve.clone()));
    assert_eq!((one, two), (204, 204));
    assert_eq!(home(&mut socket, |home| home["proposals"] == 1).await["integrated"], 3);
    assert_eq!(decide(&server, &tend, json!({ "action": "decline", "revision": 1 })).await, 409);

    // A Device that reviewed one text can't approve another, whether proposed again or changed on disk.
    let reviewed = inspect(&server, &ferns).await["pending"]["digest"].clone();
    let mut changed = skill.clone();
    changed["integration"] = json!(ferns);
    changed["content"] = json!(format!("{SKILL}Then the moss.\n"));
    proposed(call(&server, &inside, changed).await);
    assert_eq!(decide(&server, &ferns, json!({ "action": "approve", "revision": 1, "digest": reviewed })).await, 409);
    let latest = inspect(&server, &ferns).await["pending"]["digest"].clone();
    let approve = json!({ "action": "approve", "revision": 2, "digest": latest });
    let file = stored(&root, &ferns, 2);
    let text = fs::read(&file).unwrap();
    fs::write(&file, "Water nothing.\n").unwrap();
    assert_eq!(decide(&server, &ferns, approve.clone()).await, 409);
    assert_eq!(inspect(&server, &ferns).await["pendingText"], Value::Null);
    fs::write(&file, text).unwrap();
    assert_eq!(decide(&server, &ferns, approve).await, 204);

    // A declined proposal leaves nothing behind it, and the approved revision outlives a declined change to it.
    let unwanted = proposed(call(&server, &outside, script.clone()).await);
    assert_eq!(decide(&server, &unwanted, json!({ "action": "decline", "revision": 1 })).await, 204);
    assert!(!stored(&root, &unwanted, 1).exists());
    let mut change = script.clone();
    change["integration"] = json!(tend);
    change["content"] = json!("exit 1\n");
    proposed(call(&server, &inside, change).await);
    assert!(inspect(&server, &tend).await["diff"].as_str().unwrap().contains("+exit 1"));
    assert_eq!(decide(&server, &tend, json!({ "action": "decline", "revision": 2 })).await, 204);

    // After a restart a new Session hears of the skill, and gets its text only by asking.
    server.restart().await;
    socket = connect(server.port).await.0;
    let told = request(&server, &inside, "initialize", json!({})).await["instructions"].as_str().unwrap().to_owned();
    assert!(told.contains("How to water the ferns.") && !told.contains("marigold") && !told.contains("Tends one plant"), "{told}");
    assert!(!request(&server, &outside, "initialize", json!({})).await["instructions"].as_str().unwrap().contains("ferns"));
    let listed = answered(call(&server, &inside, json!({ "action": "list" })).await);
    assert!(listed.contains(&ferns) && listed.contains(&tend) && !listed.contains(&unwanted) && !listed.contains("marigold"), "{listed}");
    assert!(answered(call(&server, &inside, json!({ "action": "read", "integration": ferns })).await).contains("marigold gauge first.\nThen the moss."));

    // Only the user runs the script, with their own arguments and answers, and only as approved.
    let shown = call(&server, &inside, json!({ "action": "offer", "integration": tend })).await;
    assert_eq!(shown["structuredContent"]["integration"], json!(tend));
    let tended = root.join("data/assistants").join(assistant(&root)).join("workspace/tended");
    assert!(!tended.exists());
    assert_eq!(run(&server, &tend, 1, &json!("0".repeat(64)), &[]).await.0, 409);
    let (status, launched) = run(&server, &tend, 1, &digest, &["the ferns; exit"]).await;
    assert_eq!(status, 200, "{launched}");
    let terminal = launched["terminalId"].as_str().unwrap();
    let mut view = View::open(server.port, "observer", Some(terminal)).await;
    view.send("Ada\r").await;
    view.settle(|text| text.contains("tended the ferns; exit for Ada") && text.contains("Finished.")).await;
    drop(view);
    assert!(tended.exists());
    control(&mut socket, json!({ "type": "terminal.close", "terminalId": terminal })).await;
    fs::write(stored(&root, &tend, 1), "echo modified\n").unwrap();
    assert_eq!(run(&server, &tend, 1, &digest, &[]).await.0, 409, "a modified copy ran");
    refused(call(&server, &inside, json!({ "action": "offer", "integration": tend })).await);
    assert_eq!(decide(&server, &tend, json!({ "action": "remove", "revision": 1 })).await, 204);
    assert!(!answered(call(&server, &inside, json!({ "action": "list" })).await).contains(&tend));
}

async fn connect(port: u16) -> (Socket, Value) {
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{port}/ws")).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "laptop" })).await;
    let hello = next_control(&mut socket, "hello").await;
    (socket, hello)
}

async fn home(socket: &mut Socket, expected: impl Fn(&Value) -> bool) -> Value {
    timeout(Duration::from_secs(10), async {
        loop {
            let home = next_control(socket, "assistants.changed").await["assistants"][0].clone();
            if expected(&home) { break home; }
        }
    }).await.expect("Home never changed")
}

/// Asks Stampede's MCP server as the Agent of `chat` would.
async fn request(server: &Server, chat: &str, method: &str, params: Value) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_stampede"))
        .arg("chat-tools").arg("--data-dir").arg(server.root.path().join("data")).arg("--chat-id").arg(chat)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).kill_on_drop(true).spawn().unwrap();
    child.stdin.take().unwrap().write_all(format!("{}\n", json!({ "id": 1, "method": method, "params": params })).as_bytes()).await.unwrap();
    let output = timeout(Duration::from_secs(30), child.wait_with_output()).await.unwrap().unwrap();
    serde_json::from_slice::<Value>(&output.stdout).unwrap()["result"].clone()
}

async fn call(server: &Server, chat: &str, arguments: Value) -> Value {
    request(server, chat, "tools/call", json!({ "name": TOOL, "arguments": arguments })).await
}

fn answered(result: Value) -> String {
    assert_eq!(result["isError"], false, "{result}");
    result["content"][0]["text"].as_str().unwrap().to_owned()
}

fn refused(result: Value) -> String {
    assert_eq!(result["isError"], true, "{result}");
    result["content"][0]["text"].as_str().unwrap().to_owned()
}

fn proposed(result: Value) -> String {
    let id = result["structuredContent"]["integration"].as_str().map(str::to_owned);
    answered(result);
    id.unwrap()
}

async fn send(server: &Server, method: &str, path: &str, body: Value) -> (u16, Value) {
    let request = reqwest::Client::new().request(method.parse().unwrap(), format!("http://127.0.0.1:{}/api/home/integrations/{path}", server.port));
    let response = request.header("content-type", "application/json").body(body.to_string()).send().await.unwrap();
    (response.status().as_u16(), serde_json::from_str(&response.text().await.unwrap()).unwrap_or_default())
}

async fn inspect(server: &Server, id: &str) -> Value {
    send(server, "GET", id, Value::Null).await.1
}

async fn decide(server: &Server, id: &str, action: Value) -> u16 {
    send(server, "POST", id, action).await.0
}

async fn run(server: &Server, id: &str, revision: i64, digest: &Value, arguments: &[&str]) -> (u16, Value) {
    send(server, "POST", &format!("{id}/run"), json!({ "revision": revision, "digest": digest, "arguments": arguments })).await
}

fn assistant(root: &Path) -> String {
    fs::read_dir(root.join("data/assistants")).unwrap().map(|entry| entry.unwrap()).find(|entry| entry.path().is_dir()).unwrap().file_name().into_string().unwrap()
}

/// Where Stampede keeps the text of a revision.
fn stored(root: &Path, id: &str, revision: i64) -> PathBuf {
    let directory = root.join("data/assistants").join(assistant(root)).join("integrations").join(id).join(revision.to_string());
    fs::read_dir(&directory).ok().and_then(|mut entries| entries.next()).map_or(directory, |entry| entry.unwrap().path())
}
