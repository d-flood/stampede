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

fn spawn_call(server: &Server, chat: &str, arguments: Value) -> tokio::task::JoinHandle<Value> {
    let (data, chat) = (server.root.path().join("data"), chat.to_owned());
    tokio::spawn(async move {
        let mut child = Command::new(env!("CARGO_BIN_EXE_stampede"))
            .arg("chat-tools").arg("--data-dir").arg(data).arg("--chat-id").arg(chat)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).kill_on_drop(true).spawn().unwrap();
        child.stdin.take().unwrap().write_all(format!("{}\n", json!({
            "id": 1, "method": "tools/call", "params": { "name": "run_compute", "arguments": arguments },
        })).as_bytes()).await.unwrap();
        let output = timeout(Duration::from_secs(60), child.wait_with_output()).await.unwrap().unwrap();
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["result"].clone()
    })
}

async fn call(server: &Server, chat: &str, arguments: Value) -> Value {
    spawn_call(server, chat, arguments).await.unwrap()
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

const RIG: &str = "[[rig]]\nname = \"source\"\nagent = \"claude-code\"\n";
const OUTPUT: &str = "cwd=scripts\nargs=two words|it's\ntracked=edited\nbinary=000102ff0a\nmodes\nfailing\n";

async fn server() -> Server {
    Server::with_env("compute", RIG, vec![("STAMPEDE_FAKE_FIXTURE", "simple-turn".into())]).await
}

/// A repository with `SCRIPT`, its Ticket Worktree with staged, unstaged, deleted, binary and ignored changes, and a separate clone.
fn dirty_ticket(root: &Path) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
    let repo = init(root, "repo");
    fs::create_dir(repo.join("scripts")).unwrap();
    fs::write(repo.join("scripts/check.sh"), SCRIPT).unwrap();
    fs::set_permissions(repo.join("scripts/check.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    for (name, text) in [("tracked.txt", "committed\n"), ("doomed.txt", "doomed\n"), (".gitignore", "secret.env\n")] { fs::write(repo.join(name), text).unwrap(); }
    git(&repo, &["add", "."]);
    git(&repo, &["-c", "commit.gpgsign=false", "commit", "-qm", "Fixture"]);
    let ticket = root.join("ticket");
    git(&repo, &["worktree", "add", "-q", "-b", "ticket", ticket.to_str().unwrap()]);
    let clone = root.join("clone");
    git(root, &["clone", "-q", repo.to_str().unwrap(), clone.to_str().unwrap()]);
    fs::write(ticket.join("tracked.txt"), "staged\n").unwrap();
    git(&ticket, &["add", "tracked.txt"]);
    fs::write(ticket.join("tracked.txt"), "edited\n").unwrap();
    fs::remove_file(ticket.join("doomed.txt")).unwrap();
    fs::write(ticket.join("added.bin"), [0u8, 1, 2, 255, 10]).unwrap();
    fs::write(ticket.join("secret.env"), "TOKEN=1\n").unwrap();
    (repo, ticket, clone)
}

#[tokio::test]
async fn a_chat_runs_a_script_on_a_private_copy_of_its_dirty_linked_worktree() {
    let mut server = server().await;
    let (repo, ticket, clone) = dirty_ticket(server.root.path());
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
    assert_eq!(result["outputTail"], OUTPUT);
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
    assert_eq!(status(&ticket), before);
}

/// Waits until `chat` shows a job queued for `reason`, and returns its id.
async fn queued(socket: &mut Socket, chat: &str, reason: &str) -> String {
    timeout(Duration::from_secs(30), async {
        loop {
            let message = next_control(socket, "chat.compute").await;
            if message["chatId"] != chat { continue; }
            if let Some(job) = message["jobs"].as_array().unwrap().iter().find(|job| job["phase"] == "queued" && job["reason"] == reason) {
                return job["id"].as_str().unwrap().to_owned();
            }
        }
    }).await.unwrap_or_else(|_| panic!("{chat} never queued for {reason}"))
}

#[tokio::test]
async fn a_queued_job_runs_its_submitted_files_once_and_a_cancelled_or_revoked_waiter_never_runs() {
    let server = server().await;
    let root = server.root.path().to_owned();
    let (one, two) = (init(&root, "one"), init(&root, "two"));
    for repo in [&one, &two] {
        fs::write(repo.join("input.txt"), "submitted\n").unwrap();
        git(repo, &["add", "."]);
        git(repo, &["-c", "commit.gpgsign=false", "commit", "-qm", "Fixture"]);
    }
    let mut socket = connect(server.port).await;
    let (a, b, c) = (chat(&mut socket, &one).await, chat(&mut socket, &two).await, chat(&mut socket, &one).await);
    for repo in [&one, &two] { put(&server, "/api/compute", json!({ "repository": repo.join(".git"), "enabled": true })).await; }
    let (mut other, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut other, json!({ "type": "hello", "deviceId": "other" })).await;
    next_control(&mut other, "hello").await;

    let held = root.join("held");
    let holding = spawn_call(&server, &a, json!({ "command": format!("touch {0}; while [ -e {0} ]; do sleep 0.05; done", held.display()) }));
    timeout(Duration::from_secs(30), async { while !held.exists() { sleep(Duration::from_millis(20)).await; } }).await.unwrap();
    let cancelling = spawn_call(&server, &b, json!({ "command": format!("touch {}", root.join("b-ran").display()) }));
    let b_job = queued(&mut socket, &b, "1 job ahead").await;
    let running = spawn_call(&server, &c, json!({ "command": format!("cat input.txt; echo ran >> {}", root.join("c-ran").display()) }));
    let c_job = queued(&mut socket, &c, "2 jobs ahead").await;
    fs::write(one.join("input.txt"), "edited\n").unwrap();

    control(&mut other, json!({ "type": "compute.cancel", "chatId": a, "jobId": c_job })).await;
    control(&mut other, json!({ "type": "compute.cancel", "chatId": b, "jobId": b_job })).await;
    let cancelled = timeout(Duration::from_secs(10), cancelling).await.unwrap().unwrap();
    assert_eq!(cancelled["structuredContent"]["state"], "cancelled", "{cancelled}");
    let revoking = spawn_call(&server, &b, json!({ "command": format!("touch {}", root.join("d-ran").display()) }));
    queued(&mut socket, &b, "2 jobs ahead").await;
    put(&server, "/api/compute", json!({ "repository": two.join(".git"), "enabled": false })).await;
    let revoked = timeout(Duration::from_secs(10), revoking).await.unwrap().unwrap();
    assert_eq!(revoked["structuredContent"]["state"], "cancelled", "{revoked}");
    assert!(held.exists() && !root.join("b-ran").exists() && !root.join("d-ran").exists());

    fs::remove_file(&held).unwrap();
    assert_eq!(holding.await.unwrap()["structuredContent"]["exitCode"], 0);
    let ran = running.await.unwrap();
    assert_eq!((&ran["structuredContent"]["exitCode"], &ran["structuredContent"]["outputTail"]), (&json!(0), &json!("submitted\n")), "{ran}");
    assert_eq!(fs::read_to_string(root.join("c-ran")).unwrap(), "ran\n");
    assert_eq!(timeout(Duration::from_secs(10), call(&server, &a, json!({ "command": "true" }))).await.unwrap()["structuredContent"]["exitCode"], 0);
    assert!(scratch(&server).is_empty());
    assert_eq!(fs::read_to_string(root.join("data/compute-jobs.json")).unwrap(), "[]");
}

async fn send(server: &Server, method: reqwest::Method, path: &str, body: Option<Value>) -> (u16, Value) {
    let mut request = reqwest::Client::new().request(method, format!("http://127.0.0.1:{}{path}", server.port));
    if let Some(body) = body { request = request.header("content-type", "application/json").body(body.to_string()); }
    let response = request.send().await.unwrap();
    let status = response.status().as_u16();
    let text = response.text().await.unwrap();
    (status, serde_json::from_str(&text).unwrap_or(Value::String(text)))
}

fn connections(root: &Path) -> usize {
    fs::read_to_string(root.join("ssh/connections.log")).map_or(0, |log| log.lines().count())
}

#[tokio::test]
async fn an_ssh_destination_keeps_its_identity_and_an_explicit_check_explains_what_blocks_it() {
    let mut server = Server::start("compute").await;
    let root = server.root.path().to_owned();
    let remote = |alias: &str, behavior: Option<&str>| {
        fs::create_dir_all(root.join("ssh").join(alias).join("home")).unwrap();
        if let Some(behavior) = behavior { fs::write(root.join("ssh").join(alias).join("behavior"), behavior).unwrap(); }
    };
    remote("builder", None);
    remote("stranger", Some("unknown-host-key"));
    remote("windows", Some("cmd"));
    remote("full", None);
    fs::write(root.join("ssh/full/home/.cache"), "").unwrap();
    let add = |name: &str, alias: &str| json!({ "name": name, "alias": alias, "capabilities": [] });

    assert_eq!(send(&server, reqwest::Method::POST, "/api/compute/destinations", Some(add("Sneaky", "-oProxyCommand=touch pwned"))).await.0, 400);
    let (status, created) = send(&server, reqwest::Method::POST, "/api/compute/destinations", Some(json!({ "name": "GPU box", "alias": "builder", "capabilities": ["CUDA", " gpu-24gb ", "cuda"] }))).await;
    assert_eq!(status, 201, "{created}");
    assert_eq!((&created["capabilities"], &created["capacity"], &created.get("check")), (&json!(["cuda", "gpu-24gb"]), &json!(1), &None));
    let id = created["id"].as_str().unwrap().to_owned();
    let path = format!("/api/compute/destinations/{id}");
    let (status, renamed) = send(&server, reqwest::Method::PUT, &path, Some(json!({ "name": "Render box", "alias": "builder", "capabilities": ["cuda"] }))).await;
    assert_eq!((status, &renamed["id"], &renamed["name"]), (200, &json!(id), &json!("Render box")), "{renamed}");
    server.restart().await;
    let (_, listed) = send(&server, reqwest::Method::GET, "/api/compute/destinations", None).await;
    assert_eq!((&listed["destinations"][0]["id"], &listed["destinations"][0]["name"], &listed["destinations"][0]["capabilities"]), (&json!(id), &json!("Render box"), &json!(["cuda"])), "{listed}");
    assert_eq!(connections(&root), 0);

    let (status, checked) = send(&server, reqwest::Method::POST, &format!("{path}/check"), None).await;
    assert_eq!((status, &checked["check"]["state"], &checked["check"]["shell"]), (200, &json!("ready"), &json!("sh")), "{checked}");
    assert!(matches!(checked["check"]["platform"].as_str(), Some("linux" | "macos")), "{checked}");
    assert!(!root.join("ssh/builder/home/.cache/stampede-compute").exists());
    assert_eq!(connections(&root), 1);

    for (name, alias, problem) in [("Typo", "nowhere", "unknown-host"), ("Stranger", "stranger", "host-key"), ("Windows", "windows", "shell"), ("Full", "full", "scratch")] {
        let (_, other) = send(&server, reqwest::Method::POST, "/api/compute/destinations", Some(add(name, alias))).await;
        let (_, checked) = send(&server, reqwest::Method::POST, &format!("/api/compute/destinations/{}/check", other["id"].as_str().unwrap()), None).await;
        assert_eq!((&checked["check"]["state"], &checked["check"]["problem"]), (&json!("failed"), &json!(problem)), "{checked}");
    }

    let (_, retargeted) = send(&server, reqwest::Method::PUT, &path, Some(json!({ "name": "Render box", "alias": "stranger", "capabilities": ["cuda"] }))).await;
    assert_eq!((&retargeted["id"], retargeted.get("check")), (&json!(id), None), "{retargeted}");
    assert_eq!(send(&server, reqwest::Method::DELETE, &path, None).await.0, 204);
    let (_, readded) = send(&server, reqwest::Method::POST, "/api/compute/destinations", Some(add("Render box", "builder"))).await;
    assert_ne!(readded["id"], json!(id));
    assert_eq!(send(&server, reqwest::Method::POST, &format!("{path}/check"), None).await.0, 404);
}

/// Adds a computer for the fake `alias`, checks it ready and returns its id.
async fn computer(server: &Server, alias: &str) -> String {
    fs::create_dir_all(server.root.path().join("ssh").join(alias).join("home")).unwrap();
    let (_, created) = send(server, reqwest::Method::POST, "/api/compute/destinations", Some(json!({ "name": alias, "alias": alias, "capabilities": [] }))).await;
    let id = created["id"].as_str().unwrap().to_owned();
    let (_, checked) = send(server, reqwest::Method::POST, &format!("/api/compute/destinations/{id}/check"), None).await;
    assert_eq!(checked["check"]["state"], "ready", "{checked}");
    id
}

/// Every job step `ssh` was asked to start, as `(step, job)`.
fn steps(root: &Path) -> Vec<(String, String)> {
    fs::read_to_string(root.join("ssh/connections.log")).unwrap_or_default().lines().filter_map(|line| {
        let command = serde_json::from_str::<Value>(line).unwrap()["command"].to_string();
        let (_, rest) = command.split_once("stampede-compute-")?;
        let mut words = rest.split([' ', '"']);
        Some((words.next()?.to_owned(), words.next()?.to_owned()))
    }).collect()
}

fn behave(server: &Server, alias: &str, behavior: &str) {
    fs::write(server.root.path().join("ssh").join(alias).join("behavior"), behavior).unwrap();
}

fn lines(path: &Path) -> usize {
    fs::read_to_string(path).map_or(0, |text| text.lines().count())
}

async fn exists(path: &Path) {
    timeout(Duration::from_secs(30), async { while !path.exists() { sleep(Duration::from_millis(20)).await; } }).await.unwrap_or_else(|_| panic!("{} never appeared", path.display()));
}

#[tokio::test]
async fn a_granted_computer_runs_a_pinned_ticket_copy_and_no_other_clone_or_target_receives_anything() {
    let server = server().await;
    let root = server.root.path().to_owned();
    let (repo, ticket, clone) = dirty_ticket(&root);
    let before = status(&ticket);
    let mut socket = connect(server.port).await;
    let (main, worktree, other) = (chat(&mut socket, &repo).await, chat(&mut socket, &ticket).await, chat(&mut socket, &clone).await);
    let id = computer(&server, "builder").await;
    let script = json!({ "command": "./check.sh 'two words' \"it's\"", "cwd": "scripts", "outputs": ["out"], "destination": id });
    let grant = |enabled: bool| json!({ "repository": repo.join(".git"), "destination": id, "enabled": enabled });

    refused(&call(&server, &worktree, script.clone()).await, "may not use builder");
    put(&server, "/api/compute", grant(true)).await;
    refused(&call(&server, &other, script.clone()).await, "may not use builder");
    refused(&call(&server, &worktree, json!({ "command": "true", "destination": "nowhere" })).await, &format!("`{id}` builder"));
    put(&server, "/api/edition", json!("work")).await;
    refused(&call(&server, &worktree, script.clone()).await, "Stampede Work");
    put(&server, "/api/edition", json!("stampede")).await;
    assert!(steps(&root).is_empty());

    let ran = call(&server, &worktree, script.clone()).await;
    let result = &ran["structuredContent"];
    assert_eq!((&ran["isError"], &result["state"], &result["exitCode"], &result["destination"], &result["outputTail"]),
        (&json!(false), &json!("completed"), &json!(3), &json!(id), &json!(OUTPUT)), "{ran}");
    assert_eq!(fs::read(Path::new(returned(&ran, 0)).join("nested/shot.bin")).unwrap(), b"\xff\x00edited");
    assert_eq!(status(&ticket), before);
    let jobs = root.join("ssh/builder/home/.cache/stampede-compute");
    assert_eq!(fs::read_dir(&jobs).unwrap().count(), 0);

    let outside = root.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("sentinel"), "outside\n").unwrap();
    let escaping = call(&server, &worktree, json!({ "command": format!("mkdir out && ln -s {0} out/link && ln -s {0} via", outside.display()), "outputs": ["out", "via/sentinel"], "destination": id })).await;
    let result = &escaping["structuredContent"];
    assert_eq!((&result["exitCode"], &result["fault"]), (&json!(0), &json!("collection")), "{escaping}");
    assert!(result["outputs"].as_array().unwrap().iter().all(|output| output["error"].as_str().unwrap().contains("is a link") && output["local"].is_null()), "{escaping}");
    assert_eq!(fs::read_dir(Path::new(result["log"].as_str().unwrap()).parent().unwrap().join("files")).map_or(0, |files| files.count()), 0);
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);

    let held = root.join("held");
    let holding = spawn_call(&server, &worktree, json!({ "command": format!("touch {0}; while [ -e {0} ]; do sleep 0.05; done", held.display()), "destination": id }));
    exists(&held).await;
    let waiting = spawn_call(&server, &main, json!({ "command": format!("touch {}", root.join("waiter-ran").display()), "destination": id }));
    let waiter = queued(&mut socket, &main, "1 job ahead").await;
    put(&server, "/api/compute", grant(false)).await;
    let (held_result, waited) = (timeout(Duration::from_secs(30), holding).await.unwrap().unwrap(), timeout(Duration::from_secs(10), waiting).await.unwrap().unwrap());
    assert_eq!((&held_result["structuredContent"]["state"], &waited["structuredContent"]["state"]), (&json!("cancelled"), &json!("cancelled")), "{held_result} {waited}");
    assert!(held_result["structuredContent"]["error"].as_str().unwrap().contains("Stampede stopped it on builder"), "{held_result}");
    assert!(held.exists() && !root.join("waiter-ran").exists() && !steps(&root).iter().any(|(_, job)| *job == waiter));

    put(&server, "/api/compute", grant(true)).await;
    fs::create_dir_all(root.join("ssh/elsewhere/home")).unwrap();
    send(&server, reqwest::Method::PUT, &format!("/api/compute/destinations/{id}"), Some(json!({ "name": "builder", "alias": "elsewhere", "capabilities": [] }))).await;
    send(&server, reqwest::Method::POST, &format!("/api/compute/destinations/{id}/check"), None).await;
    let sent = steps(&root).len();
    refused(&call(&server, &worktree, script).await, "may not use builder");
    assert_eq!(steps(&root).len(), sent);
    assert_eq!(fs::read_dir(&jobs).unwrap().count(), 0);
    assert!(!root.join("ssh/elsewhere/home/.cache/stampede-compute").exists());
}

#[tokio::test]
async fn a_remote_job_tells_setup_failure_exit_lost_connection_and_restart_apart_and_never_runs_twice() {
    let mut server = server().await;
    let root = server.root.path().to_owned();
    let repo = init(&root, "repo");
    let mut socket = connect(server.port).await;
    let (a, b) = (chat(&mut socket, &repo).await, chat(&mut socket, &repo).await);
    let id = computer(&server, "box").await;
    put(&server, "/api/compute", json!({ "repository": repo.join(".git"), "destination": id, "enabled": true })).await;
    let pinned = |command: String| json!({ "command": command, "destination": id });
    let runs = root.join("runs.log");
    let once = |flag: &Path| format!("echo run >> {}; touch {1}; while [ -e {1} ]; do sleep 0.05; done", runs.display(), flag.display());

    behave(&server, "box", "hide tar");
    let missing = call(&server, &a, pinned(format!("echo run >> {}", runs.display()))).await;
    assert_eq!((&missing["structuredContent"]["state"], &missing["structuredContent"]["fault"]), (&json!("error"), &json!("setup")), "{missing}");
    assert!(missing["structuredContent"]["error"].as_str().unwrap().contains("missing tar"), "{missing}");
    behave(&server, "box", "");
    let failing = call(&server, &a, pinned("echo failing; exit 7".to_owned())).await;
    assert_eq!((&failing["isError"], &failing["structuredContent"]["exitCode"], failing["structuredContent"].get("fault")), (&json!(false), &json!(7), None), "{failing}");
    behave(&server, "box", "refuse finish");
    let uncollected = call(&server, &a, json!({ "command": "mkdir out && echo shot > out/shot.png && exit 5", "outputs": ["out"], "destination": id })).await;
    let result = &uncollected["structuredContent"];
    assert_eq!((&result["exitCode"], &result["fault"]), (&json!(5), &json!("collection")), "{uncollected}");
    assert!(result["outputs"][0]["error"].as_str().unwrap().contains("Connection refused") && result["error"].as_str().unwrap().contains("delete it there"), "{uncollected}");
    assert_eq!(lines(&runs), 0);

    let (first, second) = (root.join("first"), root.join("second"));
    behave(&server, "box", "drop-after-start");
    let lost = call(&server, &a, pinned(once(&first))).await;
    assert_eq!((&lost["structuredContent"]["state"], &lost["structuredContent"]["fault"]), (&json!("error"), &json!("lost")), "{lost}");
    assert!(lost["structuredContent"]["error"].as_str().unwrap().contains("reconnected and stopped it"), "{lost}");
    assert!(lines(&runs) <= 1);

    behave(&server, "box", "drop-after-start\nrefuse stop");
    let uncertain = call(&server, &a, pinned(once(&second))).await;
    assert_eq!((&uncertain["structuredContent"]["state"], &uncertain["structuredContent"]["fault"]), (&json!("uncertain"), &json!("lost")), "{uncertain}");
    exists(&second).await;
    behave(&server, "box", "refuse stop");
    let after = root.join("after");
    let waiting = spawn_call(&server, &b, pinned(format!("touch {}", after.display())));
    queued(&mut socket, &b, "Waiting for an interrupted job to stop").await;
    assert!(!after.exists());
    control(&mut socket, json!({ "type": "compute.resolve", "chatId": a, "jobId": uncertain["structuredContent"]["jobId"] })).await;
    assert_eq!(timeout(Duration::from_secs(30), waiting).await.unwrap().unwrap()["structuredContent"]["exitCode"], 0);
    assert!(after.exists());
    fs::remove_file(&second).unwrap();

    behave(&server, "box", "");
    let restarted = root.join("restarted");
    let interrupted = spawn_call(&server, &a, pinned(once(&restarted)));
    exists(&restarted).await;
    let before = lines(&runs);
    server.restart().await;
    refused(&interrupted.await.unwrap(), "won't rerun it");
    let next = timeout(Duration::from_secs(60), call(&server, &b, pinned("true".to_owned()))).await.unwrap();
    assert_eq!(next["structuredContent"]["exitCode"], 0, "{next}");
    assert!(restarted.exists());
    assert_eq!(lines(&runs), before);
    let journal: Value = serde_json::from_str(&fs::read_to_string(root.join("data/compute-jobs.json")).unwrap()).unwrap();
    assert_eq!(journal, json!([]));
}
