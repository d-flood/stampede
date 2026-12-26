use crate::{automations::{self, MINUTE, NINE}, common, integrations::{self, Lamp}};

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    time::Duration,
};

use common::{Server, chat_turn, close_chat, control, git, init, next, next_control};
use serde_json::{Value, json};
use tokio::{
    net::TcpStream,
    time::{Instant, sleep, timeout},
};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

#[tokio::test]
async fn a_claude_chat_keeps_its_changes_through_refusals_then_moves_to_a_new_worktree() {
    moves("claude-code", "simple-turn").await;
}

#[tokio::test]
async fn a_codex_chat_moves_to_a_new_worktree_with_its_uncommitted_changes() {
    moves("codex", &format!("{}/tests/fixtures/chats/codex/move.synthetic.jsonl", env!("CARGO_MANIFEST_DIR"))).await;
}

#[tokio::test]
async fn a_copilot_chat_moves_to_a_new_worktree_with_its_uncommitted_changes() {
    moves("copilot", "simple-turn").await;
}

async fn moves(agent: &str, fixture: &str) {
    let (server, mut socket, repo, project, source) = launch(agent, fixture, false).await;
    let source_id = source["id"].as_str().unwrap();
    fs::write(repo.join("tracked.txt"), "changed\n").unwrap();
    if agent == "claude-code" {
        refused_moves(&mut socket, &server, &repo, &project, source_id).await;
    }
    chat_turn(&mut socket, source_id, &source["status"], "Say hello").await;
    let session = record(&server, source_id)["agentSession"].clone();
    assert!(session.is_string());
    fs::write(repo.join("staged.txt"), "staged\n").unwrap();
    git(&repo, &["add", "staged.txt"]);
    fs::write(repo.join("untracked.txt"), "untracked\n").unwrap();
    let commit = output(&repo, &["rev-parse", "--short", "HEAD"]);

    let chat = moved(&mut socket, source_id, "feat/moved").await;
    let worktree = stampede::paths::canonicalize(server.root.path()).unwrap().join("data").join("worktrees").join("_branches").join(&project).join("feat-moved");
    assert_ne!(chat["id"], source["id"]);
    assert_ne!(chat["owner"]["project"], project);
    assert_eq!((&chat["cwd"], &chat["rig"], &chat["agent"]), (&json!(worktree), &source["rig"], &source["agent"]));
    assert_eq!(chat["agentSession"], session);
    let draft = chat["draft"].as_str().unwrap();
    assert!(draft.starts_with("FYI: Stampede moved this Chat to a new git worktree."), "{draft}");
    assert!(draft.contains(&format!("`{}`, on the new branch `feat/moved`, cut from `master` at `{commit}`, and the uncommitted changes moved with it", worktree.display())), "{draft}");
    assert!(draft.contains(&format!("under `{}` are now under `{}`", repo.display(), worktree.display())), "{draft}");
    assert_eq!(record(&server, chat["id"].as_str().unwrap())["draft"], draft);
    assert!(!server.root.path().join(format!("data/chats/{source_id}.json")).exists());
    let git_status = reqwest::get(format!("http://127.0.0.1:{}/api/projects/{}/git", server.port, chat["owner"]["project"].as_str().unwrap())).await.unwrap();
    assert_eq!(serde_json::from_str::<Value>(&git_status.text().await.unwrap()).unwrap()["branch"], "feat/moved");

    assert_eq!(output(&repo, &["status", "--porcelain"]), "");
    assert_eq!(output(&worktree, &["status", "--porcelain"]), "A  staged.txt\n M tracked.txt\n?? untracked.txt");
    assert_eq!(output(&repo, &["stash", "list"]), "");
    let running = if cfg!(windows) {
        common::leftovers(&stampede::paths::canonicalize(server.root.path()).unwrap())
    } else {
        running_in(&worktree).await
    };
    match agent {
        "claude-code" => {
            let session = session.as_str().unwrap();
            assert!(running.iter().any(|cmdline| cmdline.contains(&format!(" --resume {session}")) || cmdline.contains(&format!(" --resume \"{session}\""))), "{running:?}");
        }
        "codex" => {
            let resumed = received(&server, "home/.codex/fake-daemon/received.jsonl", "thread/resume");
            assert_eq!((&resumed["params"]["threadId"], &resumed["params"]["cwd"]), (&session, &json!(worktree)));
        }
        _ => assert_eq!(received(&server, "copilot/received.jsonl", "session.resume")["params"]["sessionId"], session),
    }
    close_chat(&mut socket, server.root.path(), chat["id"].as_str().unwrap()).await;
}

#[tokio::test]
async fn a_clean_checkout_moves_without_touching_older_stashes() {
    let (server, mut socket, repo, project, source) = launch("claude-code", "simple-turn", false).await;
    fs::write(repo.join("tracked.txt"), "stashed long ago\n").unwrap();
    git(&repo, &["stash", "push", "-q", "-m", "older"]);

    let chat = moved(&mut socket, source["id"].as_str().unwrap(), "clean").await;
    let worktree = stampede::paths::canonicalize(server.root.path()).unwrap().join("data").join("worktrees").join("_branches").join(&project).join("clean");
    assert_eq!(chat["cwd"], json!(worktree));
    assert!(!chat["draft"].as_str().unwrap().contains("uncommitted"));
    assert_eq!(output(&worktree, &["status", "--porcelain"]), "");
    assert_eq!(output(&repo, &["stash", "list", "--format=%gs"]), "On master: older");
    close_chat(&mut socket, server.root.path(), chat["id"].as_str().unwrap()).await;
}

async fn refused_moves(socket: &mut Socket, server: &Server, repo: &Path, project: &str, source_id: &str) {
    let taken = stampede::paths::canonicalize(server.root.path()).unwrap().join("data").join("worktrees").join("_branches").join(project).join("taken");
    fs::create_dir_all(&taken).unwrap();

    let refused = [
        ("bad..name", "bad..name is not a valid branch name".to_owned()),
        ("taken", format!("{} already exists", taken.display())),
    ];
    for (branch, error) in refused {
        control(socket, json!({ "type": "chat.move", "chatId": source_id, "branch": branch })).await;
        let message = next_control(socket, "chat.move.error").await;
        assert_eq!((&message["chatId"], &message["error"]), (&json!(source_id), &json!(error)));
    }
    assert_eq!(record(server, source_id)["cwd"], json!(repo));
    assert_eq!(output(repo, &["status", "--porcelain"]), " M tracked.txt");
}

#[tokio::test]
async fn a_drawer_chat_moves_its_files_and_resumes_once_name_clashes_are_resolved() {
    let fixture = format!("{}/tests/fixtures/chats/codex/move.synthetic.jsonl", env!("CARGO_MANIFEST_DIR"));
    let (server, mut socket, project_dir, project, source) = launch("codex", &fixture, true).await;
    let id = source["id"].as_str().unwrap();
    let scratch = Path::new(source["cwd"].as_str().unwrap());
    fs::write(scratch.join("tracked.txt"), "drawer").unwrap();
    fs::write(scratch.join("report.md"), "report").unwrap();
    fs::create_dir(scratch.join(".git")).unwrap();

    control(&mut socket, json!({ "type": "chat.move.project", "chatId": id, "projectId": project })).await;
    let reply = next_control(&mut socket, "chat.move.error").await;
    assert_eq!(reply["chatId"], id);
    let error = reply["error"].as_str().unwrap();
    assert!(error.contains("tracked.txt") && error.contains(".git"), "{error}");
    assert_eq!(fs::read_to_string(project_dir.join("tracked.txt")).unwrap(), "original\n");
    assert!(!project_dir.join("report.md").exists());
    assert_eq!(fs::read_to_string(scratch.join("tracked.txt")).unwrap(), "drawer");
    assert_eq!(fs::read_to_string(scratch.join("report.md")).unwrap(), "report");
    assert!(scratch.join(".git").is_dir());
    let chat = record(&server, id);
    assert_eq!((&chat["owner"], &chat["cwd"], &chat["draft"]), (&source["owner"], &source["cwd"], &source["draft"]));

    fs::remove_dir(scratch.join(".git")).unwrap();
    fs::remove_file(scratch.join("tracked.txt")).unwrap();
    chat_turn(&mut socket, id, &source["status"], "Say hello").await;
    let session = record(&server, id)["agentSession"].clone();
    fs::create_dir(scratch.join("sources")).unwrap();
    fs::write(scratch.join("sources/notes"), "notes").unwrap();

    control(&mut socket, json!({ "type": "chat.move.project", "chatId": id, "projectId": project })).await;
    let chat = moved_reply(&mut socket, id).await;
    assert_ne!(chat["id"], id);
    assert_eq!(chat["owner"]["project"], project);
    assert_eq!(chat["draft"], format!("FYI: Stampede moved this Chat from the Drawer to the Project at {}. Its files are now there.", project_dir.display()));
    assert_eq!(fs::read_to_string(project_dir.join("report.md")).unwrap(), "report");
    assert_eq!(fs::read_to_string(project_dir.join("sources/notes")).unwrap(), "notes");
    assert!(!scratch.exists());
    let resumed = received(&server, "home/.codex/fake-daemon/received.jsonl", "thread/resume");
    assert_eq!((&resumed["params"]["threadId"], &resumed["params"]["cwd"]), (&session, &json!(project_dir)));
    close_chat(&mut socket, server.root.path(), chat["id"].as_str().unwrap()).await;
}

async fn launch(agent: &str, fixture: &str, drawer: bool) -> (Server, Socket, PathBuf, String, Value) {
    let config = format!("[[rig]]\nname = 'rig'\nagent = '{agent}'\nenv = {{ STAMPEDE_FAKE_FIXTURE = '{fixture}' }}\n");
    let server = Server::with_config("chat-move", &config).await;
    let repo = init(&stampede::paths::canonicalize(server.root.path()).unwrap(), "repo");
    git(&repo, &["config", "user.name", "stampede"]);
    git(&repo, &["config", "user.email", "test@stampede.invalid"]);
    fs::write(repo.join("tracked.txt"), "original\n").unwrap();
    git(&repo, &["add", "tracked.txt"]);
    git(&repo, &["commit", "-q", "-m", "Initial commit"]);
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "device" })).await;
    next_control(&mut socket, "hello").await;
    control(&mut socket, json!({ "type": "project.open", "path": repo })).await;
    let project = next_control(&mut socket, "project.opened").await["projectId"].as_str().unwrap().to_owned();
    let create = if drawer { json!({ "type": "chat.create", "owner": "drawer", "rig": "rig" }) }
        else { json!({ "type": "chat.create", "projectId": project, "rig": "rig" }) };
    control(&mut socket, create).await;
    let source = timeout(Duration::from_secs(20), next_control(&mut socket, "chat.created")).await.expect("the Chat never started")["chat"].clone();
    control(&mut socket, json!({ "type": "chat.attach", "chatId": source["id"] })).await;
    next_control(&mut socket, "chat.items").await;
    (server, socket, repo, project, source)
}

async fn moved(socket: &mut Socket, chat_id: &str, branch: &str) -> Value {
    control(socket, json!({ "type": "chat.move", "chatId": chat_id, "branch": branch })).await;
    moved_reply(socket, chat_id).await
}

async fn moved_reply(socket: &mut Socket, chat_id: &str) -> Value {
    timeout(Duration::from_secs(20), async {
        loop {
            let message = next(socket).await;
            assert_ne!(message["type"], "chat.move.error", "{message}");
            if message["type"] == "chat.moved" {
                assert_eq!(message["chatId"], chat_id);
                break message["chat"].clone();
            }
        }
    })
    .await
    .expect("the Chat never moved")
}

fn record(server: &Server, chat_id: &str) -> Value {
    serde_json::from_slice(&fs::read(server.root.path().join(format!("data/chats/{chat_id}.json"))).unwrap()).unwrap()
}

fn output(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git").arg("-C").arg(dir).args(args).env("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" }).output().unwrap();
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().trim_end().to_owned()
}

fn received(server: &Server, log: &str, method: &str) -> Value {
    let log = fs::read_to_string(server.root.path().join(log)).unwrap();
    let messages = log.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
    messages.filter(|message| message["method"] == method).last().unwrap_or_else(|| panic!("no {method} in {log}"))
}

async fn running_in(dir: &Path) -> Vec<String> {
    let dir = stampede::paths::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let running: Vec<String> = stampede::processes::pids().into_iter().filter_map(|pid| {
            let cwd = stampede::processes::cwd(pid)?;
            let cwd = stampede::paths::canonicalize(&cwd).unwrap_or(cwd);
            (cwd == dir).then_some(())?;
            stampede::processes::command(pid)
        }).collect();
        if !running.is_empty() {
            return running;
        }
        assert!(Instant::now() < deadline, "nothing runs in {}", dir.display());
        sleep(Duration::from_millis(50)).await;
    }
}

pub(super) async fn tour(fixture: &str) -> (Server, Socket, PathBuf, String, Value, PathBuf) {
    let (server, socket, repo, project, chat) = launch("opencode", fixture, false).await;
    let external = repo.parent().unwrap().join("external");
    fs::create_dir_all(server.root.path().join("opencode")).unwrap();
    git(&repo, &["worktree", "add", "-q", "-b", "outside", external.to_str().unwrap()]);
    fs::create_dir(external.join("inside")).unwrap();
    (server, socket, repo, project, chat, external)
}

pub(super) fn stage(server: &Server, repo: &Path, id: &str) -> Value {
    let cli = common::Cli { data_dir: server.root.path().join("data") };
    let request = json!({ "id": 1, "method": "tools/call", "params": { "name": "stage_command", "arguments": { "command": "pwd" } } });
    let response = cli.ok(repo, &["chat-tools", "--chat-id", id], &format!("{request}\n"));
    serde_json::from_str::<Value>(&response).unwrap()["result"].take()
}

#[tokio::test]
async fn opencode_follows_main_into_an_open_checkout_and_back_in_one_turn() {
    let (server, mut socket, repo, project, source, external) = tour("move").await;
    let id = source["id"].as_str().unwrap();
    control(&mut socket, json!({ "type": "project.open", "path": external })).await;
    let nested = next_control(&mut socket, "project.opened").await["projectId"].clone();
    control(&mut socket, json!({ "type": "chat.send", "chatId": id, "text": "Tour" })).await;
    let mut moves = Vec::new();
    let mut items = Vec::new();
    let mut projects = Value::Null;
    timeout(Duration::from_secs(20), async {
        loop {
            let message = next(&mut socket).await;
            match message["type"].as_str().unwrap() {
                "projects.changed" => projects = message["projects"].clone(),
                "chat.item" | "chat.append" => common::apply(&mut items, &message),
                "chat.status" if message["status"] == "working" => fs::write(server.root.path().join("opencode/enter"), "").unwrap(),
                "chat.status" if message["status"] == "done" => break,
                "chat.relocated" => {
                    let chat = &message["chat"];
                    assert_eq!(chat["id"], id);
                    assert_eq!(chat["created"], source["created"]);
                    assert_eq!(chat["status"], "working");
                    assert!(chat["locationError"].is_null(), "{chat}");
                    if moves.is_empty() {
                        assert_eq!(chat["cwd"], json!(external.join("inside")));
                        assert_eq!(record(&server, id)["owner"]["project"], nested);
                        fs::write(server.root.path().join("opencode/leave"), "").unwrap();
                    }
                    moves.push((message["from"].clone(), chat.clone()));
                }
                _ => {}
            }
        }
    }).await.unwrap();
    assert_eq!(moves.len(), 2);
    let calls = fs::read_to_string(server.root.path().join("opencode/received.jsonl")).unwrap();
    assert_eq!(calls.lines().filter(|line| line.contains("/prompt")).count(), 1);
    assert_eq!((&moves[0].0, &moves[0].1["owner"]["project"]), (&json!(project), &nested));
    assert_eq!((&moves[1].0, &moves[1].1["owner"]["project"]), (&nested, &json!(project)));
    assert_eq!(moves[1].1["agentSession"], moves[0].1["agentSession"]);
    assert_eq!(moves[1].1["settings"], moves[0].1["settings"]);
    assert_eq!(record(&server, id)["cwd"], json!(repo));
    assert_eq!(items.iter().filter(|item| item["kind"] == "user").count(), 1);
    assert!(items.iter().any(|item| item["text"] == "Back home."));
    assert_eq!(projects.as_array().unwrap().len(), 2);
    let adopted = projects.as_array().unwrap().iter().find(|p| p["id"] == nested).unwrap();
    assert_eq!(adopted["worktree"], json!({ "parent": project, "branch": "outside", "existing": true }));
    assert!(external.is_dir());
    let response = reqwest::Client::new().delete(format!("http://127.0.0.1:{}/api/projects/{}/worktree", server.port, nested.as_str().unwrap())).send().await.unwrap();
    assert_eq!(response.status(), 204, "{}", response.text().await.unwrap());
    assert!(!external.exists());
    assert_eq!(output(&repo, &["rev-parse", "outside"]), output(&repo, &["rev-parse", "HEAD"]));
}

#[tokio::test]
async fn an_unrelated_checkout_blocks_project_tools_until_main_returns() {
    let (server, mut socket, repo, project, chat) = launch("opencode", "move", false).await;
    let external = init(server.root.path(), "external");
    fs::create_dir(external.join("inside")).unwrap();
    fs::create_dir_all(server.root.path().join("opencode")).unwrap();
    fs::write(server.root.path().join("opencode/enter"), "").unwrap();
    let id = chat["id"].as_str().unwrap();
    control(&mut socket, json!({ "type": "chat.send", "chatId": id, "text": "Tour" })).await;
    let rejected = timeout(Duration::from_secs(15), next_control(&mut socket, "chat.relocated")).await.unwrap();
    assert_eq!(rejected["chat"]["owner"]["project"], project);
    let error = rejected["chat"]["locationError"].as_str().unwrap();
    assert!(error.contains("Cannot verify"), "{error}");
    let response = stage(&server, &repo, id);
    assert_eq!(response["isError"], true);
    assert_eq!(response["content"][0]["text"], error);
    fs::write(server.root.path().join("opencode/leave"), "").unwrap();
    let returned = timeout(Duration::from_secs(10), next_control(&mut socket, "chat.relocated")).await.unwrap();
    assert!(returned["chat"]["locationError"].is_null());
}

#[tokio::test]
async fn main_reports_each_checkout_in_order_and_can_recover_to_the_same_project() {
    for agent in ["codex", "claude-code", "copilot"] {
        let codex = format!("{}/tests/fixtures/chats/codex/checkout.synthetic.jsonl", env!("CARGO_MANIFEST_DIR"));
        let fixture = if agent == "codex" { &codex } else { "checkout" };
        let (mut server, mut socket, repo, project, chat) = launch(agent, fixture, false).await;
        let external = repo.parent().unwrap().join("integration");
        git(&repo, &["worktree", "add", "-q", "-b", "outside", external.to_str().unwrap()]);
        let destination = if agent == "codex" {
            fs::create_dir(external.join("inside")).unwrap();
            external.join("inside")
        } else { external };
        control(&mut socket, json!({ "type": "chat.send", "chatId": chat["id"], "text": "Tour" })).await;
        let mut changes = Vec::new();
        let mut edit = Value::Null;
        timeout(Duration::from_secs(20), async {
            loop {
                let mut message = next(&mut socket).await;
                match message["type"].as_str() {
                    Some("chat.item") if message["item"]["kind"] == "edit" => edit = message["item"]["path"].take(),
                    Some("chat.relocated") => changes.push(message["chat"].take()),
                    Some("chat.status") if message["status"] == "done" => break,
                    _ => {}
                }
            }
        }).await.unwrap_or_else(|_| panic!("{agent} did not finish"));
        if agent == "codex" {
            assert_eq!(edit, "inside/sample.txt");
            assert!(changes.pop().unwrap()["locationError"].is_string());
            server.restart().await;
            let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
            control(&mut socket, json!({ "type": "hello", "deviceId": "device" })).await;
            let hello = next_control(&mut socket, "hello").await;
            let blocked = &hello["chats"][0];
            assert_eq!(blocked["id"], chat["id"]);
            assert_eq!(blocked["dormant"], true);
            assert!(blocked["recovery"].as_array().is_some_and(|choices| !choices.is_empty()));
        }
        assert_eq!(changes.len(), 4, "{agent}: {changes:?}");
        assert!(changes[0]["locationError"].as_str().unwrap().contains("missing"), "{agent}");
        for (index, change) in changes.iter().enumerate() {
            assert_eq!(change["id"], chat["id"]);
            assert_eq!(change["agentSession"], changes[0]["agentSession"]);
            assert_eq!(change["locationError"].is_null(), index != 0);
            assert_eq!(change["owner"]["project"] == project, index != 2);
            assert_eq!(change["cwd"], json!(if index == 2 { &destination } else { &repo }));
        }
    }
}

#[tokio::test]
async fn drawer_and_active_ticket_chats_ignore_main_checkout_changes() {
    let (server, mut socket, repo, _, drawer) = launch("copilot", "checkout", true).await;
    control(&mut socket, json!({ "type": "chat.send", "chatId": drawer["id"], "text": "Tour" })).await;
    let cli = common::Cli { data_dir: server.root.path().join("data") };
    cli.ok(&repo, &["epic", "add", "work", "--title", "Work", "--brief", "-"], "The Brief.");
    cli.ok(&repo, &["ticket", "add", "work", "1", "--title", "Ticket", "--body", "-"], "Do the work.");
    cli.ok(&repo, &["epic", "set-setup", "work", ""], "");
    reqwest::Client::new().post(format!("http://127.0.0.1:{}/api/epics/work", server.port))
        .header("content-type", "application/json").body(json!({ "kind": "run.started", "rig": "rig", "parallel": 1 }).to_string())
        .send().await.unwrap().error_for_status().unwrap();
    let mut finished = Vec::new();
    timeout(Duration::from_secs(20), async {
        while finished.len() < 2 {
            let message = next(&mut socket).await;
            assert_ne!(message["type"], "chat.relocated", "{message}");
            if message["type"] == "chat.status" && message["status"] == "done" {
                finished.push(message["chatId"].clone());
            }
        }
    }).await.unwrap();
    assert!(finished.contains(&drawer["id"]));
    let ticket = finished.iter().find(|id| **id != drawer["id"]).unwrap();
    let ticket = record(&server, ticket.as_str().unwrap());
    assert_eq!(Path::new(ticket["cwd"].as_str().unwrap()), repo.parent().unwrap().join("data/worktrees/work/1"));
}

#[tokio::test]
async fn a_thread_and_its_approved_calls_stay_with_one_checkout_until_the_user_chooses_another() {
    let server = automations::start("thread-target", NINE - 60 * MINUTE).await;
    let root = stampede::paths::canonicalize(server.root.path()).unwrap();
    let repo = init(&root, "repo");
    git(&repo, &["-c", "user.name=stampede", "-c", "user.email=test@stampede.invalid", "commit", "-q", "--allow-empty", "-m", "Start"]);
    git(&repo, &["worktree", "add", "-q", "../tree", "-b", "tree"]);
    let mut devices = Vec::new();
    for device in ["laptop", "phone"] {
        let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
        control(&mut socket, json!({ "type": "hello", "deviceId": device })).await;
        next_control(&mut socket, "hello").await;
        devices.push(socket);
    }
    let [laptop, phone] = &mut devices[..] else { unreachable!() };
    let mut projects = Vec::new();
    for path in ["repo", "tree"] {
        control(laptop, json!({ "type": "project.open", "path": root.join(path) })).await;
        projects.push(next_control(laptop, "project.opened").await["projectId"].clone());
    }
    let [main, tree] = &projects[..] else { unreachable!() };
    let first = async |socket: &mut Socket, expected: &dyn Fn(&Value) -> bool| timeout(Duration::from_secs(20), async {
        loop {
            let thread = next_control(socket, "assistants.changed").await["assistants"][0]["threads"][0].clone();
            if expected(&thread) { break thread; }
        }
    }).await.expect("the Thread never changed as expected");
    control(laptop, json!({ "type": "assistant.enable", "rig": "claude", "projectId": tree })).await;
    let thread = first(laptop, &|_| true).await["id"].clone();
    control(laptop, json!({ "type": "thread.open", "threadId": thread })).await;
    let chat = first(laptop, &|thread| thread["chatId"].is_string()).await["chatId"].as_str().unwrap().to_owned();

    let lamp = Arc::new(Mutex::new(Lamp { says: Some("Lights a room."), ..Lamp::default() }));
    let url = integrations::light(&lamp).await;
    let id = integrations::proposed(automations::offer(&server, &chat, json!({ "action": "propose", "kind": "server", "name": "Lamp", "description": "Lights a room.", "url": url })).await);
    integrations::approve(&server, &id).await;
    integrations::settled(&server, &id).await;
    assert_eq!(integrations::choose(&server, &id, "glow", None).await, 204);
    let elsewhere = automations::call(&server, &chat, automations::glow(&id, "09:00", json!(repo.join("lamp")))).await;
    assert_eq!(elsewhere["content"][0]["text"], "This Thread acts only on its own target. The user can start a Thread in the other checkout.");
    let program = |argument: &Path| json!({ "action": "propose", "program": { "path": "git", "arguments": ["-C", argument, "status"] }, "at": "2030-01-07T10:00", "time_zone": "America/New_York" });
    assert_eq!(automations::call(&server, &chat, program(&repo)).await["content"][0]["text"], elsewhere["content"][0]["text"]);
    let checked = automations::arrange(&server, &chat, program(&root.join("tree"))).await;
    let kept = automations::arrange(&server, &chat, automations::glow(&id, "09:00", json!("porch"))).await;
    let redirected = automations::arrange(&server, &chat, automations::glow(&id, "10:00", json!("porch"))).await;

    let send = automations::arrange(&server, &chat, json!({ "action": "propose", "send": { "to": "this", "text": "Check this tree.", "reopen": true }, "in_minutes": 180 })).await;
    // Another Device working elsewhere and closing the target leave both the Thread and what was approved alone.
    control(phone, json!({ "type": "thread.create", "assistantId": automations::get(&server, &kept).await["assistant"], "title": "Main", "projectId": main })).await;
    next_control(phone, "thread.created").await;
    control(phone, json!({ "type": "project.close", "projectId": tree })).await;
    let open = async || serde_json::from_slice::<Value>(&fs::read(root.join("data/projects.json")).unwrap()).unwrap().as_array().unwrap().iter().map(|project| project["id"].clone()).collect::<Vec<_>>();
    timeout(Duration::from_secs(10), async { while open().await != [main.clone()] { sleep(Duration::from_millis(20)).await; } }).await.expect("the Project never closed");
    automations::set_clock(&root, NINE);
    automations::fired(&server, &kept, "succeeded").await;
    assert_eq!(automations::calls(&lamp), 1);

    fs::remove_dir_all(root.join("tree")).unwrap();
    git(&root, &["clone", "-q", "repo", "tree"]);
    control(laptop, json!({ "type": "chat.attach", "chatId": chat })).await;
    control(laptop, json!({ "type": "chat.send", "chatId": chat, "text": "Remind me to water the ferns." })).await;
    let lost = first(phone, &|thread| !thread["target"]["lost"].is_null()).await;
    assert_eq!((&lost["target"]["project"], &lost["target"]["lost"], &lost["chatId"]), (tree, &json!("replaced"), &json!(chat)));
    assert_eq!((record(&server, &chat)["dormant"].clone(), record(&server, &chat)["queued"].clone()), (json!(true), json!(["Remind me to water the ferns."])));
    automations::set_clock(&root, NINE + 60 * MINUTE);
    for id in [&redirected, &checked, &send] {
        let stopped = automations::until(&server, id, |shown| shown["status"] == "proposed").await;
        assert!(stopped["held"].as_str().unwrap().ends_with("is no longer the checkout this was for."), "{stopped}");
        assert!(stopped["latest"].is_null() || stopped["latest"]["outcome"] == "blocked", "{stopped}");
    }
    assert_eq!((automations::calls(&lamp), open().await), (1, vec![main.clone()]));
    let rebind = automations::act(&server, &redirected, json!({ "action": "rebind", "revision": 1 })).await;
    assert!(rebind.unwrap_err().contains("must choose a target"));

    let targets = format!("http://127.0.0.1:{}/api/threads/{}/targets", server.port, thread.as_str().unwrap());
    let choices: Value = serde_json::from_str(&reqwest::get(&targets).await.unwrap().text().await.unwrap()).unwrap();
    assert_eq!(choices.as_array().unwrap().iter().map(|choice| &choice["project"]).collect::<Vec<_>>(), [main]);
    let choose = async |token: &Value| reqwest::Client::new().post(&targets).header("content-type", "application/json").body(json!({ "token": token }).to_string()).send().await.unwrap().status().as_u16();
    assert_eq!((choose(&json!("made up")).await, choose(&choices[0]["token"]).await, choose(&choices[0]["token"]).await), (409, 204, 409));
    timeout(Duration::from_secs(20), async {
        while { let message = next(laptop).await; message["type"] != "chat.unread" || message["unread"][0]["text"] != "Remind me to water the ferns." } {}
    }).await.expect("the waiting message was never sent");

    // The approval was for the old checkout, so the new one needs its own.
    assert!(automations::act(&server, &send, json!({ "action": "approve", "revision": 1 })).await.is_err());
    automations::act(&server, &send, json!({ "action": "rebind", "revision": 1 })).await.unwrap();
    let rebound = automations::get(&server, &send).await;
    assert_eq!((&rebound["status"], &rebound["steps"][0]["to"]["checkout"]["path"]), (&json!("proposed"), &json!(repo)));
    automations::act(&server, &redirected, json!({ "action": "rebind", "revision": 1 })).await.unwrap();
    let again = automations::get(&server, &redirected).await;
    assert_eq!((&again["status"], &again["steps"][0]["project"]["id"]), (&json!("proposed"), main));
    assert_eq!(automations::calls(&lamp), 1);

    git(&repo, &["worktree", "add", "-q", "nested", "-b", "nested"]);
    control(laptop, json!({ "type": "project.open", "path": repo.join("nested") })).await;
    let nested = next_control(laptop, "project.opened").await["projectId"].clone();
    for argument in [nested, json!(repo.join("nested/lamp"))] {
        let refused = automations::call(&server, &chat, automations::glow(&id, "11:00", argument)).await;
        assert_eq!(refused["content"][0]["text"], elsewhere["content"][0]["text"]);
    }
}
