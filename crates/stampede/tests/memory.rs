use crate::common;

use std::{fs, io::Write, path::Path, time::Duration};

use common::{Server, View, apply, control, expand, next, next_control, watching};
use serde_json::{Value, json};
use tempfile::NamedTempFile;
use tokio::{
    net::{TcpSocket, TcpStream},
    time::{Instant, sleep, timeout},
};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, client_async, connect_async};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

const CONFIG: &str = r#"
[[rig]]
name = "claude"
agent = "claude-code"
command = "claude"
env = { STAMPEDE_FAKE_FIXTURE = 'PATH_TO_FIXTURE' }
"#;

fn recorded(fixture: &str) -> Vec<Value> {
    let path = format!("{}/tests/fixtures/chats/claude-code/{fixture}.recorded.jsonl", env!("CARGO_MANIFEST_DIR"));
    fs::read_to_string(path).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect()
}

fn written(entries: &[Value]) -> NamedTempFile {
    let fixture = NamedTempFile::new().unwrap();
    fs::write(&fixture, entries.iter().map(Value::to_string).collect::<Vec<_>>().join("\n")).unwrap();
    fixture
}

/// The simple turn, with `events` streamed inside its text block.
fn turn(events: impl Iterator<Item = Value>) -> NamedTempFile {
    let mut entries = recorded("simple-turn");
    let at = entries.iter().position(|entry| entry["stdout"]["event"]["type"] == "content_block_delta").unwrap();
    let streamed: Vec<Value> = events.map(|event| {
        if event.get("gate").is_some() { return event; }
        let mut entry = entries[at].clone();
        entry["stdout"]["event"] = event;
        entry
    }).collect();
    entries.splice(at + 1..at + 1, streamed);
    written(&entries)
}

/// The simple turn, with one Bash call per entry in `outputs` before its result.
fn commands_turn(outputs: &[&str]) -> NamedTempFile {
    let approval = recorded("approval");
    let call = approval.iter().find(|entry| entry["stdout"]["type"] == "assistant" && entry["stdout"]["message"]["content"][0]["name"] == "Bash").unwrap();
    let result = approval.iter().find(|entry| entry["stdout"]["type"] == "user" && entry["stdout"]["message"]["content"][0]["type"] == "tool_result").unwrap();
    let mut entries = recorded("simple-turn");
    let at = entries.iter().position(|entry| entry["stdout"]["type"] == "result").unwrap();
    let mut extra = Vec::with_capacity(outputs.len() * 2);
    for (i, output) in outputs.iter().enumerate() {
        let id = format!("toolu_mem_{i}");
        let mut c = call.clone();
        c["stdout"]["message"]["id"] = json!(format!("msg_mem_{i}"));
        c["stdout"]["message"]["content"][0]["id"] = json!(id);
        let mut r = result.clone();
        r["stdout"]["message"]["content"][0]["tool_use_id"] = json!(id);
        r["stdout"]["message"]["content"][0]["content"] = json!(output);
        r["stdout"]["tool_use_result"]["stdout"] = json!(output);
        extra.push(c);
        extra.push(r);
    }
    entries.splice(at..at, extra);
    written(&entries)
}

/// The simple turn, with a Bash call before its result whose output is `output`.
fn command_turn(output: &str) -> NamedTempFile {
    commands_turn(&[output])
}

/// The simple turn, with a subagent that runs a subagent of its own before its result.
fn nested_subagent_turn() -> NamedTempFile {
    let message = |kind: &str, parent: Option<&str>, content: Value, result: Value| json!({ "stdout": {
        "type": kind, "parent_tool_use_id": parent, "message": { "content": [content] }, "tool_use_result": result,
    } });
    let agent = |id: &str| json!({ "type": "tool_use", "id": id, "name": "Agent", "input": { "description": id } });
    let report = |id: &str| json!({ "type": "tool_result", "tool_use_id": id, "content": [{ "type": "text", "text": "Found." }] });
    let completed = json!({ "status": "completed", "content": [{ "type": "text", "text": "Found." }], "totalDurationMs": 1000, "totalToolUseCount": 1 });
    let mut entries = recorded("simple-turn");
    let at = entries.iter().position(|entry| entry["stdout"]["type"] == "result").unwrap();
    entries.splice(at..at, [
        message("assistant", None, agent("outer"), Value::Null),
        message("assistant", Some("outer"), agent("inner"), Value::Null),
        message("assistant", Some("inner"), json!({ "type": "tool_use", "id": "read", "name": "Read", "input": { "file_path": "/tmp/stampede-chat/notes.txt" } }), Value::Null),
        message("user", Some("inner"), json!({ "type": "tool_result", "tool_use_id": "read", "content": "notes" }), Value::Null),
        message("user", Some("outer"), report("inner"), completed.clone()),
        message("user", None, report("outer"), completed),
    ]);
    written(&entries)
}

async fn launch(fixture: &str) -> Server {
    Server::with_config("memory", &CONFIG.replace("PATH_TO_FIXTURE", fixture)).await
}

async fn finish_turn(socket: &mut Socket, chat_id: &Value) {
    control(socket, json!({ "type": "chat.send", "chatId": chat_id, "text": "Greet the reader." })).await;
    timeout(Duration::from_secs(60), async {
        for status in ["working", "done"] {
            while next_control(socket, "chat.status").await["status"] != status {}
        }
    })
    .await
    .expect("the turn never ended");
}

async fn device(port: u16, id: &str) -> Socket {
    let (socket, _) = connect_async(format!("ws://127.0.0.1:{port}/ws")).await.unwrap();
    hello(socket, id).await
}

/// A Device whose socket buffers little, so the server's own queue takes what it does not read; and its local port.
async fn unbuffered_device(port: u16, id: &str) -> (Socket, u16) {
    let socket = TcpSocket::new_v4().unwrap();
    socket.set_recv_buffer_size(4096).unwrap();
    let stream = socket.connect(([127, 0, 0, 1], port).into()).await.unwrap();
    let local = stream.local_addr().unwrap().port();
    let (socket, _) = client_async(format!("ws://127.0.0.1:{port}/ws"), MaybeTlsStream::Plain(stream)).await.unwrap();
    (hello(socket, id).await, local)
}

/// Whether the server's end of the connection from `client` is no longer established.
fn closed_by_server(port: u16, client: u16) -> bool {
    let (server, client) = (format!("0100007F:{port:04X}"), format!("0100007F:{client:04X}"));
    !fs::read_to_string("/proc/net/tcp").unwrap().lines().skip(1).any(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        fields[1] == server && fields[2] == client && fields[3] == "01"
    })
}

async fn hello(mut socket: Socket, id: &str) -> Socket {
    control(&mut socket, json!({ "type": "hello", "deviceId": id })).await;
    next_control(&mut socket, "hello").await;
    socket
}

async fn attached_chat(socket: &mut Socket) -> Value {
    control(socket, json!({ "type": "project.open", "path": "~" })).await;
    let project_id = next_control(socket, "project.opened").await["projectId"].clone();
    control(socket, json!({ "type": "chat.create", "projectId": project_id, "rig": "claude" })).await;
    let chat_id = next_control(socket, "chat.created").await["chat"]["id"].clone();
    control(socket, json!({ "type": "chat.attach", "chatId": chat_id })).await;
    next_control(socket, "chat.items").await;
    chat_id
}

fn resident_bytes(pid: u32) -> u64 {
    let status = fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).unwrap();
    let line = status.lines().find(|line| line.starts_with("Rss:")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse::<u64>().unwrap() * 1024
}

fn holder(root: &Path, terminal_id: &str) -> u32 {
    let data_dir = root.join("data");
    fs::read_dir("/proc").unwrap().flatten().find_map(|entry| {
        let pid = entry.file_name().to_str()?.parse().ok()?;
        let cmdline = String::from_utf8_lossy(&fs::read(entry.path().join("cmdline")).ok()?).replace('\0', " ");
        (cmdline.contains(&format!(" hold --data-dir {}", data_dir.display())) && cmdline.contains(&format!("--id {terminal_id} "))).then_some(pid)
    }).expect("the terminal has no holder")
}

#[tokio::test]
#[ignore = "performance"]
async fn an_empty_host_releases_memory_on_startup_and_after_disconnect() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("home")).unwrap();
    fs::write(root.path().join("config.toml"), "rig = []\nroots = []\n").unwrap();
    let mut host = common::command(env!("CARGO_BIN_EXE_stampede"), root.path());
    // The test owner heartbeat wakes the runtime every 100 ms.
    host.env_remove("STAMPEDE_TEST_OWNER").env_remove("TOKIO_WORKER_THREADS");
    let (server, port) = common::spawn_host(root.path(), 0, host).await;
    let pid = server.id().unwrap();
    let client = reqwest::Client::new();
    for _ in 0..20 {
        client.get(format!("http://127.0.0.1:{port}/api/version")).send().await.unwrap().error_for_status().unwrap();
    }
    drop(client);
    let budget = if cfg!(debug_assertions) { 20 << 20 } else { 10_000_000 };
    for stage in ["startup", "disconnect"] {
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            let resident = resident_bytes(pid);
            if resident < budget {
                println!("idle after {stage}: {resident} bytes");
                break;
            }
            assert!(Instant::now() < deadline, "idle after {stage}: {resident} bytes, budget {budget}");
            sleep(Duration::from_millis(250)).await;
        }
        let mut socket = device(port, "idle").await;
        socket.close(None).await.unwrap();
    }
}

#[tokio::test]
#[ignore = "performance"]
async fn a_device_that_stops_reading_is_cut_off() {
    let block = "x".repeat(256 << 10);
    let fixture = turn((0..160).flat_map(|_| [
        json!({ "type": "content_block_start", "index": 1, "content_block": { "type": "text", "text": block } }),
        json!({ "type": "content_block_stop", "index": 1 }),
    ]));
    let server = launch(fixture.path().to_str().unwrap()).await;
    let mut watcher = device(server.port, "watcher").await;
    let (mut stalled, local) = unbuffered_device(server.port, "stalled").await;
    let chat_id = attached_chat(&mut stalled).await;
    control(&mut stalled, json!({ "type": "chat.send", "chatId": chat_id, "text": "Greet the reader." })).await;

    timeout(Duration::from_secs(60), async {
        for status in ["working", "done"] {
            while next_control(&mut watcher, "chat.status").await["status"] != status {}
        }
    })
    .await
    .expect("the flooding turn never ended");

    let deadline = Instant::now() + Duration::from_secs(30);
    while !closed_by_server(server.port, local) {
        assert!(Instant::now() < deadline, "the server kept the stalled Device connected");
        sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn streamed_text_reaches_a_device_as_appends() {
    let gates = tempfile::tempdir().unwrap();
    let gate = gates.path().join("midway");
    let chunk = |i| format!("{i:04}{}", "x".repeat(4092));
    let delta = |i| json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": chunk(i) } });
    let fixture = turn((0..200).map(delta).chain([json!({ "gate": "midway" })]).chain((200..400).map(delta)));
    let config = CONFIG.replace("PATH_TO_FIXTURE", fixture.path().to_str().unwrap());
    let mut server = Server::with_env("memory", &config, vec![("STAMPEDE_FAKE_GATES", gates.path().into())]).await;
    let mut socket = device(server.port, "reader").await;
    let chat_id = attached_chat(&mut socket).await;
    control(&mut socket, json!({ "type": "chat.send", "chatId": chat_id, "text": "Greet the reader." })).await;

    let (mut items, mut received, mut working) = (Vec::new(), 0, false);
    let mut streaming = false;
    timeout(Duration::from_secs(60), async {
        loop {
            let message = next(&mut socket).await;
            match message["type"].as_str().unwrap() {
                "chat.item" | "chat.append" => {
                    received += message.to_string().len();
                    apply(&mut items, &message);
                    if !streaming && message["type"] == "chat.append" {
                        while !gate.exists() { sleep(Duration::from_millis(20)).await; }
                        fs::remove_file(&gate).unwrap();
                        streaming = true;
                    }
                }
                "chat.status" if message["status"] == "working" => working = true,
                "chat.status" if message["status"] == "done" && working => break,
                _ => {}
            }
        }
    })
    .await
    .expect("the streaming turn never ended");

    let text = items.iter().find(|item| item["kind"] == "text").unwrap()["text"].as_str().unwrap();
    assert!(streaming);
    assert_eq!(text.matches('x').count(), 400 * 4092);
    assert!(text.contains(&(0..400).map(chunk).collect::<String>()), "lost, reordered or duplicated deltas");
    assert!(received < 4 * text.len(), "the Device received {received} bytes for {} bytes of text", text.len());

    server.restart().await;
    let mut restored = device(server.port, "reader").await;
    control(&mut restored, json!({ "type": "chat.attach", "chatId": chat_id })).await;
    let snapshot = next_control(&mut restored, "chat.items").await;
    assert!(snapshot["items"] == json!(items), "replaying a long reply changed its content");
}

#[tokio::test]
#[ignore = "performance"]
async fn a_terminal_flood_stays_bounded_while_a_device_stops_reading() {
    let server = Server::start("resync").await;
    let mut view = View::open(server.port, "slow", None).await;
    view.settle(|text| text.contains('$')).await;
    let row = "0123456789".repeat(8);
    view.send(&format!("yes {row}\r")).await;
    view.read_until(|view, _| view.text().lines().filter(|line| *line == row).count() >= 3).await;
    let holder = holder(server.root.path(), &view.terminal_id);

    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline {
        for (name, pid) in [("server", server.pid()), ("holder", holder)] {
            let resident = resident_bytes(pid);
            assert!(resident < 128 << 20, "the {name} grew to {} MiB while the Device stopped reading", resident >> 20);
        }
        sleep(Duration::from_millis(100)).await;
    }

    view.send("\x03").await;
    view.send("echo caught-up-$((6*7))\r").await;
    view.settle(|text| text.contains("caught-up-42")).await;
}

#[tokio::test]
#[ignore = "performance"]
async fn replaying_a_long_session_leaves_the_server_near_its_idle_size() {
    let mut server = launch("tools").await;
    let mut socket = device(server.port, "device").await;
    let chat_id = attached_chat(&mut socket).await;
    finish_turn(&mut socket, &chat_id).await;
    let idle = resident_bytes(server.pid());
    let projects = server.root.path().join("home/.claude/projects");
    let session = fs::read_dir(&projects).unwrap().flatten().flat_map(|project| fs::read_dir(project.path()).unwrap().flatten())
        .map(|entry| entry.path()).find(|path| path.extension().is_some_and(|extension| extension == "jsonl")).unwrap();
    let filler = json!({ "type": "progress", "isSidechain": true, "data": "x".repeat(100 << 10) }).to_string() + "\n";
    server.stop().await;
    common::reboot(server.root.path());
    let history = fs::read_to_string(&session).unwrap().replace("All steps are done:", "Read from disk:");
    let mut file = fs::File::create(&session).unwrap();
    for _ in 0..400 { file.write_all(filler.as_bytes()).unwrap(); }
    file.write_all(history.as_bytes()).unwrap();
    drop(file);

    server.restart().await;
    let mut restored = device(server.port, "device").await;
    control(&mut restored, json!({ "type": "chat.attach", "chatId": chat_id })).await;
    let snapshot = timeout(Duration::from_secs(10), next_control(&mut restored, "chat.items")).await.unwrap();
    assert_eq!(snapshot["chatId"], chat_id);
    let last = snapshot["items"].as_array().unwrap().last().unwrap();
    assert!(last["text"].as_str().unwrap().starts_with("Read from disk:"), "{snapshot}");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let resident = resident_bytes(server.pid());
        if resident < idle + (8 << 20) { break; }
        assert!(Instant::now() < deadline, "replaying 40 MiB left the server at {} MiB, idle {} MiB", resident >> 20, idle >> 20);
        sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn a_long_command_output_reaches_a_device_once_it_expands_the_command() {
    let output = "0123456789abcdef\n".repeat(4096);
    let fixture = command_turn(&output);
    let server = launch(fixture.path().to_str().unwrap()).await;
    let mut socket = device(server.port, "device").await;
    let chat_id = attached_chat(&mut socket).await;
    finish_turn(&mut socket, &chat_id).await;

    let mut other = device(server.port, "other").await;
    control(&mut other, json!({ "type": "chat.attach", "chatId": chat_id })).await;
    let items = next_control(&mut other, "chat.items").await["items"].as_array().unwrap().clone();
    let index = items.iter().position(|item| item["kind"] == "command").unwrap();
    assert_eq!(items[index]["output"], "");
    assert_eq!(items[index]["elided"], true);
    let expanded = expand(&mut other, chat_id.as_str().unwrap(), index).await;
    assert_eq!(expanded["output"], output);
    assert_eq!(expanded.get("elided"), None);
}

#[tokio::test]
#[ignore = "performance"]
async fn large_command_outputs_stay_out_of_resident_memory_until_expanded() {
    let output = "0123456789abcdef".repeat(256 << 10);
    let outputs = [output.as_str(); 6];
    let fixture = commands_turn(&outputs);
    let server = launch(fixture.path().to_str().unwrap()).await;
    let mut socket = device(server.port, "device").await;
    let chat_id = attached_chat(&mut socket).await;
    let baseline = resident_bytes(server.pid());
    finish_turn(&mut socket, &chat_id).await;

    let deadline = Instant::now() + Duration::from_secs(35);
    loop {
        let grown = resident_bytes(server.pid()).saturating_sub(baseline);
        println!("after 24 MiB of command outputs: +{:.1} MiB", grown as f64 / (1 << 20) as f64);
        if grown < 10 << 20 { break; }
        assert!(Instant::now() < deadline, "24 MiB of command outputs grew the server by {} MiB", grown >> 20);
        sleep(Duration::from_millis(250)).await;
    }

    let mut other = device(server.port, "other").await;
    control(&mut other, json!({ "type": "chat.attach", "chatId": chat_id })).await;
    let items = next_control(&mut other, "chat.items").await["items"].as_array().unwrap().clone();
    let index = items.iter().position(|item| item["kind"] == "command").unwrap();
    let expanded = expand(&mut other, chat_id.as_str().unwrap(), index).await;
    assert_eq!(expanded["output"].as_str().unwrap().len(), output.len());
}

#[tokio::test]
async fn a_finished_subagent_keeps_its_nested_subagents_briefed() {
    let fixture = nested_subagent_turn();
    let server = launch(fixture.path().to_str().unwrap()).await;
    let mut socket = device(server.port, "device").await;
    let chat_id = attached_chat(&mut socket).await;
    finish_turn(&mut socket, &chat_id).await;

    let mut other = device(server.port, "other").await;
    control(&mut other, json!({ "type": "chat.attach", "chatId": chat_id })).await;
    let items = next_control(&mut other, "chat.items").await["items"].as_array().unwrap().clone();
    let index = items.iter().position(|item| item["kind"] == "subagent").unwrap();
    let outer = &items[index];
    assert_eq!((&outer["status"], &outer["elided"]), (&json!("done"), &json!(true)));
    let [inner] = outer["items"].as_array().unwrap().as_slice() else { panic!("{outer}") };
    assert_eq!((&inner["id"], &inner["status"], &inner["elided"], &inner["items"]), (&json!("inner"), &json!("done"), &json!(true), &json!([])));
    let expanded = expand(&mut other, chat_id.as_str().unwrap(), index).await;
    assert_eq!(expanded["items"][0]["items"][0]["kind"], "tools");
}

#[tokio::test]
#[ignore = "performance"]
async fn watching_a_project_of_many_directories_stays_small() {
    let server = Server::with_config("tree-memory", "rig = []\nroots = []\n").await;
    let tree = server.root.path().join("home/tree");
    for outer in 0..200 {
        for inner in 0..200 {
            fs::create_dir_all(tree.join(format!("{outer:03}/{inner:03}"))).unwrap();
        }
    }
    let mut socket = device(server.port, "device").await;
    let idle = resident_bytes(server.pid());
    control(&mut socket, json!({ "type": "project.open", "path": tree })).await;
    next_control(&mut socket, "project.opened").await;
    watching(&mut socket, &tree).await;

    let deadline = Instant::now() + Duration::from_secs(35);
    loop {
        let grown = resident_bytes(server.pid()).saturating_sub(idle);
        println!("watching 40,000 directories: {:.1} MiB", grown as f64 / (1 << 20) as f64);
        if grown < 16 << 20 { break; }
        assert!(Instant::now() < deadline, "watching 40,000 directories grew the server by {} MiB", grown >> 20);
        sleep(Duration::from_millis(250)).await;
    }

    #[cfg(target_os = "linux")]
    {
        let mut scan = inotify::Inotify::init().unwrap();
        scan.watches().add(&tree, inotify::WatchMask::OPEN).unwrap();
        fs::write(tree.join(".gitignore"), "ignored/\n").unwrap();
        timeout(Duration::from_secs(15), async {
            loop {
                if let Ok(mut events) = scan.read_events(&mut [0; 4096])
                    && events.any(|event| event.mask.contains(inotify::EventMask::ISDIR) && event.name.is_some())
                {
                    break;
                }
                sleep(Duration::from_millis(5)).await;
            }
            fs::write(tree.join("during.txt"), "during").unwrap();
            loop {
                let change = next_control(&mut socket, "fs.changed").await;
                if change["paths"].as_array().unwrap().iter().any(|path| path == "during.txt") { break; }
            }
        }).await.expect("missed a file created during the .gitignore rescan");
    }
}
