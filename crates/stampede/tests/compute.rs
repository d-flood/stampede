use crate::common;

use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Stdio, time::Duration};

use common::{Server, control, git, init, next_control};
use serde_json::{Value, json};
use tokio::{io::AsyncWriteExt, net::TcpStream, process::Command, time::{sleep, timeout}};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

const SCRIPT: &str = r#"#!/bin/sh
printf 'cwd=%s\n' "$(basename "$PWD")"
cd "$(dirname "$0")/.."
printf 'args=%s|%s\n' "$1" "$2"
printf 'tracked=%s\n' "$(cat tracked.txt)"
[ -e doomed.txt ] && echo doomed
[ -e secret.env ] && echo secret
[ -e .git ] && echo git
printf 'binary=%s\n' "$(od -An -tx1 added.bin | tr -d ' \n')"
[ -x scripts/check.sh ] && [ ! -x tracked.txt ] && echo modes
mkdir -p out/nested
printf '\377\000%s' "$(cat tracked.txt)" > out/nested/shot.bin
echo overwritten > tracked.txt
rm -f added.bin
echo failing >&2
exit 3
"#;

async fn connect(port: u16) -> Socket {
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{port}/ws")).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "compute" })).await;
    next_control(&mut socket, "hello").await;
    socket
}

async fn chat(socket: &mut Socket, path: &Path) -> String {
    control(socket, json!({ "type": "project.open", "path": path })).await;
    let project = next_control(socket, "project.opened").await["projectId"].clone();
    control(socket, json!({ "type": "chat.create", "projectId": project, "rig": "source" })).await;
    next_control(socket, "chat.created").await["chat"]["id"].as_str().unwrap().to_owned()
}

async fn call(server: &Server, chat: &str, arguments: Value) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_stampede"))
        .arg("chat-tools").arg("--data-dir").arg(server.root.path().join("data")).arg("--chat-id").arg(chat)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).kill_on_drop(true).spawn().unwrap();
    child.stdin.take().unwrap().write_all(format!("{}\n", json!({
        "id": 1, "method": "tools/call", "params": { "name": "run_compute", "arguments": arguments },
    })).as_bytes()).await.unwrap();
    let output = timeout(Duration::from_secs(60), child.wait_with_output()).await.unwrap().unwrap();
    serde_json::from_slice::<Value>(&output.stdout).unwrap()["result"].clone()
}

fn refused(result: &Value, reason: &str) {
    assert_eq!(result["isError"], true, "{result}");
    assert!(result["content"][0]["text"].as_str().unwrap().contains(reason), "{result}");
}

async fn put(server: &Server, path: &str, body: Value) {
    let response = reqwest::Client::new().put(format!("http://127.0.0.1:{}{path}", server.port)).header("content-type", "application/json").body(body.to_string()).send().await.unwrap();
    assert!(response.status().is_success(), "{path}: {}", response.text().await.unwrap());
}

fn status(dir: &Path) -> String {
    let output = std::process::Command::new("git").arg("-C").arg(dir).args(["status", "--porcelain", "--untracked-files=all"]).output().unwrap();
    String::from_utf8(output.stdout).unwrap()
}

fn returned(result: &Value, index: usize) -> &str {
    result["structuredContent"]["outputs"][index]["local"].as_str().unwrap_or_else(|| panic!("{result}"))
}

fn scratch(server: &Server) -> Vec<String> {
    fs::read_dir(server.root.path().join("data/storage/compute")).into_iter().flatten().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect()
}

#[tokio::test]
async fn a_chat_runs_a_script_on_a_private_copy_of_its_dirty_linked_worktree() {
    let mut server = Server::with_env("compute", "[[rig]]\nname = \"source\"\nagent = \"claude-code\"\n", vec![("STAMPEDE_FAKE_FIXTURE", "simple-turn".into())]).await;
    let repo = init(server.root.path(), "repo");
    fs::create_dir(repo.join("scripts")).unwrap();
    fs::write(repo.join("scripts/check.sh"), SCRIPT).unwrap();
    fs::set_permissions(repo.join("scripts/check.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    for (name, text) in [("tracked.txt", "committed\n"), ("doomed.txt", "doomed\n"), (".gitignore", "secret.env\n")] { fs::write(repo.join(name), text).unwrap(); }
    git(&repo, &["add", "."]);
    git(&repo, &["-c", "commit.gpgsign=false", "commit", "-qm", "Fixture"]);
    let ticket = server.root.path().join("ticket");
    git(&repo, &["worktree", "add", "-q", "-b", "ticket", ticket.to_str().unwrap()]);
    let clone = server.root.path().join("clone");
    git(server.root.path(), &["clone", "-q", repo.to_str().unwrap(), clone.to_str().unwrap()]);
    fs::write(ticket.join("tracked.txt"), "staged\n").unwrap();
    git(&ticket, &["add", "tracked.txt"]);
    fs::write(ticket.join("tracked.txt"), "edited\n").unwrap();
    fs::remove_file(ticket.join("doomed.txt")).unwrap();
    fs::write(ticket.join("added.bin"), [0u8, 1, 2, 255, 10]).unwrap();
    fs::write(ticket.join("secret.env"), "TOKEN=1\n").unwrap();
    let before = status(&ticket);

    let mut socket = connect(server.port).await;
    let (main, worktree, other) = (chat(&mut socket, &repo).await, chat(&mut socket, &ticket).await, chat(&mut socket, &clone).await);
    let script = json!({ "command": "./check.sh 'two words' \"it's\"", "cwd": "scripts", "outputs": ["out"] });
    refused(&call(&server, &worktree, script.clone()).await, "Compute is off");
    refused(&call(&server, &worktree, json!({ "command": "true", "outputs": ["../out"] })).await, "relative to the worktree root");
    put(&server, "/api/compute", json!({ "repository": repo.join(".git"), "enabled": true })).await;
    server.restart().await;

    let ran = call(&server, &worktree, script.clone()).await;
    assert_eq!(ran["isError"], false, "{ran}");
    let result = &ran["structuredContent"];
    assert_eq!((&result["state"], &result["exitCode"], &result["destination"], &result["truncated"]),
        (&json!("completed"), &json!(3), &json!("local"), &json!(false)), "{result}");
    assert_eq!(result["outputTail"], "cwd=scripts\nargs=two words|it's\ntracked=edited\nbinary=000102ff0a\nmodes\nfailing\n");
    assert_eq!(fs::read_to_string(result["log"].as_str().unwrap()).unwrap(), result["outputTail"].as_str().unwrap());
    let shot = Path::new(returned(&ran, 0)).join("nested/shot.bin");
    assert!(shot.starts_with(server.root.path().join("data/storage/scratch").canonicalize().unwrap().join(&worktree)), "{ran}");
    assert_eq!(fs::read_to_string(ticket.join("tracked.txt")).unwrap(), "edited\n");
    assert_eq!(status(&ticket), before);

    let ran = call(&server, &main, json!({ "command": "scripts/check.sh 'two words' \"it's\"", "outputs": ["out/"] })).await;
    assert_eq!(ran["structuredContent"]["exitCode"], 3, "{ran}");
    assert!(ran["structuredContent"]["outputTail"].as_str().unwrap().starts_with("cwd=source\nargs=two words|it's\ntracked=committed\ndoomed\n"), "{ran}");
    assert!(fs::read_to_string(ran["structuredContent"]["log"].as_str().unwrap()).unwrap().contains("tracked=committed\n"), "{ran}");
    assert_eq!(fs::read(Path::new(returned(&ran, 0)).join("nested/shot.bin")).unwrap(), b"\xff\x00committed");
    assert_eq!(fs::read(&shot).unwrap(), b"\xff\x00edited");
    assert!(scratch(&server).is_empty());
    refused(&call(&server, &other, script.clone()).await, "Compute is off");
    put(&server, "/api/edition", json!("work")).await;
    refused(&call(&server, &main, script.clone()).await, "Stampede Work");
    put(&server, "/api/edition", json!("stampede")).await;

    std::os::unix::fs::symlink("/etc", ticket.join("escape")).unwrap();
    let escaped = call(&server, &worktree, script.clone()).await;
    assert_eq!(escaped["structuredContent"]["state"], "error", "{escaped}");
    assert!(escaped["structuredContent"]["error"].as_str().unwrap().contains("escape links outside the worktree"), "{escaped}");
    fs::remove_file(ticket.join("escape")).unwrap();
    assert!(scratch(&server).is_empty());

    let outside = server.root.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("sentinel"), "outside\n").unwrap();
    let command = format!("mkdir out && ln -s {0} out/link && ln -s {0} via && yes line | head -n 5000 && echo end", outside.display());
    let linked = call(&server, &worktree, json!({ "command": command, "outputs": ["out", "via/sentinel", "missing.png"] })).await;
    let result = &linked["structuredContent"];
    assert_eq!((&result["exitCode"], &result["truncated"], &result["outputs"][2]), (&json!(0), &json!(true), &json!({ "requested": "missing.png", "absent": true })), "{linked}");
    assert!(result["outputs"][0]["error"].as_str().unwrap().contains("out/link is a link") && result["outputs"][0]["local"].is_null(), "{linked}");
    assert!(result["outputs"][1]["error"].as_str().unwrap().contains("via is a link"), "{linked}");
    assert!(result["error"].as_str().unwrap().contains("Could not return 2"), "{linked}");
    assert!(result["outputTail"].as_str().unwrap().ends_with("line\nend\n"), "{linked}");
    assert_eq!(fs::read_to_string(result["log"].as_str().unwrap()).unwrap(), format!("{}end\n", "line\n".repeat(5000)));
    let folder = Path::new(result["log"].as_str().unwrap()).parent().unwrap();
    assert_eq!(fs::read_dir(folder.join("files")).unwrap().count(), 0);
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
    assert_eq!(fs::read_to_string(outside.join("sentinel")).unwrap(), "outside\n");

    let started = server.root.path().join("started");
    let held = format!("touch {0}; while [ -e {0} ]; do sleep 0.05; done", started.display());
    let holding = tokio::spawn({
        let (server_root, worktree, held) = (server.root.path().to_owned(), worktree.clone(), held.clone());
        async move {
            let mut child = Command::new(env!("CARGO_BIN_EXE_stampede"))
                .arg("chat-tools").arg("--data-dir").arg(server_root.join("data")).arg("--chat-id").arg(&worktree)
                .stdin(Stdio::piped()).stdout(Stdio::piped()).kill_on_drop(true).spawn().unwrap();
            child.stdin.take().unwrap().write_all(format!("{}\n", json!({
                "id": 1, "method": "tools/call", "params": { "name": "run_compute", "arguments": { "command": held } },
            })).as_bytes()).await.unwrap();
            let output = timeout(Duration::from_secs(60), child.wait_with_output()).await.unwrap().unwrap();
            serde_json::from_slice::<Value>(&output.stdout).unwrap()["result"].clone()
        }
    });
    timeout(Duration::from_secs(30), async { while !started.exists() { sleep(Duration::from_millis(20)).await; } }).await.unwrap();
    let busy = call(&server, &main, json!({ "command": "true" })).await;
    assert_eq!(busy["structuredContent"]["state"], "busy", "{busy}");
    put(&server, "/api/compute", json!({ "repository": repo.join(".git"), "enabled": false })).await;
    let revoked = holding.await.unwrap();
    assert_eq!(revoked["structuredContent"]["state"], "cancelled", "{revoked}");
    assert!(scratch(&server).is_empty());
    assert_eq!(status(&ticket), before);
}
