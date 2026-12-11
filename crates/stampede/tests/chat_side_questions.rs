use crate::common::{Server, apply, control, next, next_control, chat_turn};
use serde_json::{Value, json};
use std::{fs, time::Duration};
use tokio::time::{sleep, timeout};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};
type Socket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

#[tokio::test]
async fn forked_side_questions_leave_main_untouched_and_stop_at_tools() {
    for agent in ["codex", "copilot", "opencode"] {
        let gates = tempfile::tempdir().unwrap();
        let fixture = if agent == "codex" { format!("{}/tests/fixtures/chats/{agent}/side-question.synthetic.jsonl", env!("CARGO_MANIFEST_DIR")).replace('\\', "/") } else { "side-question".to_owned() };
        let model = match agent { "copilot" => "claude-sonnet-4.6", "opencode" => "anthropic/claude-sonnet", _ => "gpt-6.1-sol" };
        let config = format!(r#"
[[rig]]
name = "agent"
agent = "{agent}"
model = "{model}"
effort = "high"
env = {{ STAMPEDE_FAKE_FIXTURE = '{fixture}' }}
"#);
        let mut server = Server::with_env("side-question", &config, vec![("STAMPEDE_FAKE_GATES", gates.path().as_os_str().to_owned())]).await;
        let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
        control(&mut socket, json!({ "type": "hello", "deviceId": "device" })).await;
        next_control(&mut socket, "hello").await;
        control(&mut socket, json!({ "type": "project.open", "path": "~" })).await;
        let project = next_control(&mut socket, "project.opened").await["projectId"].clone();
        control(&mut socket, json!({ "type": "chat.create", "projectId": project, "rig": "agent" })).await;
        let chat = next_control(&mut socket, "chat.created").await["chat"].clone();
        let id = chat["id"].as_str().unwrap();
        control(&mut socket, json!({ "type": "chat.attach", "chatId": id })).await;
        next_control(&mut socket, "chat.items").await;
        let (_, mut items) = chat_turn(&mut socket, id, &chat["status"], "Remember the project.").await;
        control(&mut socket, json!({ "type": "chat.send", "chatId": id, "text": "Work on the next step." })).await;
        timeout(Duration::from_secs(20), async {
            loop {
                let message = next(&mut socket).await;
                if message["chatId"] == id && matches!(message["type"].as_str(), Some("chat.item" | "chat.append")) {
                    apply(&mut items, &message);
                }
                if items.iter().any(|item| item["text"] == "The current step is the blue draft." && item["streaming"] == false) { break; }
            }
        }).await.expect("Main never reached its running turn");
        let gate = gates.path().join("main-running");
        timeout(Duration::from_secs(5), async {
            while !gate.exists() { sleep(Duration::from_millis(20)).await; }
        }).await.unwrap();
        let before = items.clone();
        control(&mut socket, json!({ "type": "chat.sideQuestion", "chatId": id, "question": "What draft?" })).await;
        if agent == "copilot" {
            let side_gate = gates.path().join("side-running");
            timeout(Duration::from_secs(10), async {
                while !side_gate.exists() { sleep(Duration::from_millis(20)).await; }
            }).await.expect("The side run never started");
            let record: Value = serde_json::from_slice(&fs::read(server.root.path().join(format!("data/chats/{id}.json"))).unwrap()).unwrap();
            let fork = record["sideRuns"][0].as_str().unwrap();
            assert!(server.root.path().join(format!("copilot/{fork}.json")).exists());
            let source = record["agentSession"].as_str().unwrap();
            fs::copy(server.root.path().join(format!("copilot/{source}.json")), server.root.path().join("copilot/real-history.json")).unwrap();
            assert_hidden(&mut socket, &project, fork).await;
            fs::remove_file(side_gate).unwrap();
        }
        let answered = timeout(Duration::from_secs(20), async {
            loop {
                let message = next(&mut socket).await;
                if message["chatId"] != id { continue; }
                match message["type"].as_str() {
                    Some("chat.item" | "chat.append") => apply(&mut items, &message),
                    Some("chat.sideQuestions") if message["thread"][0]["state"] != "asking" => break message["thread"][0].clone(),
                    _ => {}
                }
            }
        }).await.expect("Side question never settled");
        assert_eq!(answered, json!({
            "question": "What draft?", "state": "answered", "answer": "The blue draft.", "copy": false,
            "notice": "Side questions can't use tools. Ask in the main conversation to check."
        }));
        assert_eq!(items, before);
        let path = match agent { "codex" => "home/.codex/fake-daemon/received.jsonl", "copilot" => "copilot/received.jsonl", _ => "opencode/received.jsonl" };
        let log = fs::read_to_string(server.root.path().join(path)).unwrap();
        let received: Vec<Value> = log.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        let record_path = server.root.path().join(format!("data/chats/{id}.json"));
        let mut record: Value = serde_json::from_slice(&fs::read(&record_path).unwrap()).unwrap();
        assert!(record["sideRuns"].is_null() || record["sideRuns"] == json!([]));
        let source = record["agentSession"].as_str().unwrap();
        if agent == "copilot" {
            let source_path = server.root.path().join(format!("copilot/{source}.json"));
            let events: Vec<Value> = serde_json::from_slice(&fs::read(&source_path).unwrap()).unwrap();
            let boundary = events.iter().find(|event| event["data"]["content"] == "Work on the next step.").unwrap();
            let fork = received.iter().find(|message| message["method"] == "sessions.fork").unwrap();
            assert_eq!(fork["params"]["sessionId"], source);
            assert_eq!(fork["params"]["toEventId"], boundary["id"]);
            let deleted = received.iter().find(|message| message["method"] == "sessions.delete").unwrap();
            let fork_id = deleted["params"]["sessionId"].as_str().unwrap();
            assert_ne!(fork_id, source);
            assert!(!server.root.path().join(format!("copilot/{fork_id}.json")).exists());
            let resumed = received.iter().find(|message| message["method"] == "session.resume" && message["params"]["sessionId"] == fork_id).unwrap();
            let main = received.iter().find(|message| message["method"] == "session.create" && message["params"]["sessionId"] == source).unwrap();
            for field in ["mcp", "systemMessage", "tools", "model"] { assert_eq!(resumed["params"][field], main["params"][field]); }
            let turn = received.iter().find(|message| message["method"] == "session.send" && message["params"]["sessionId"] == fork_id).unwrap();
            let prompt = turn["params"]["prompt"].as_str().unwrap();
            assert_running_prompt(prompt);
            assert!(received.iter().any(|message| message["method"] == "session.permissions.handlePendingPermissionRequest" && message["params"]["sessionId"] == fork_id && message["params"]["result"]["kind"] == "reject"));
            assert!(received.iter().any(|message| message["method"] == "session.abort" && message["params"]["sessionId"] == fork_id));

            // Leave a copied Session on disk, as if the Host crashed before deleting it.
            server.stop().await;
            let leftover = server.root.path().join("copilot/crashed-side.json");
            fs::copy(&source_path, &leftover).unwrap();
            record["sideRuns"] = json!(["crashed-side"]);
            fs::write(&record_path, serde_json::to_vec(&record).unwrap()).unwrap();
            server.restart().await;
            let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
            control(&mut socket, json!({ "type": "hello", "deviceId": "device" })).await;
            next_control(&mut socket, "hello").await;
            assert!(!leftover.exists(), "Host startup must delete the recorded fork");
            let restored: Value = serde_json::from_slice(&fs::read(&record_path).unwrap()).unwrap();
            assert!(restored["sideRuns"].is_null() || restored["sideRuns"] == json!([]));
            assert_hidden(&mut socket, &project, "crashed-side").await;
        } else if agent == "opencode" {
            let path = format!("/api/session/{source}");
            let fork_path = format!("{path}/fork");
            let prompt_path = format!("{path}/prompt");
            let user = received.iter().find(|message| message["path"] == prompt_path && message["body"]["text"] == "Work on the next step.").unwrap();
            let fork = received.iter().find(|message| message["path"] == fork_path).unwrap();
            assert_eq!(fork["body"]["before"], user["body"]["id"]);
            let side = received.iter().find(|message| message["path"].as_str().is_some_and(|path| path.ends_with("/prompt")) && message["body"]["text"].as_str().is_some_and(|prompt| prompt.contains("Side question: What draft?"))).unwrap();
            let fork_path = side["path"].as_str().unwrap().strip_suffix("/prompt").unwrap();
            assert_ne!(fork_path, path);
            assert_running_prompt(side["body"]["text"].as_str().unwrap());
            assert!(received.iter().any(|message| message["method"] == "DELETE" && message["path"] == fork_path));
            assert!(received.iter().any(|message| message["path"] == format!("{fork_path}/interrupt")));
            assert!(received.iter().any(|message| message["path"].as_str().is_some_and(|path| path.starts_with(&format!("{fork_path}/permission/"))) && message["body"]["decision"] == "reject"));
            let rules = received.iter().find(|message| message["method"] == "PATCH" && message["path"] == fork_path).unwrap();
            for action in ["edit", "bash"] {
                assert!(rules["body"]["permissions"].as_array().unwrap().iter().any(|rule| rule["action"] == action && rule["effect"] == "ask"));
            }
            fs::write(server.root.path().join("opencode/side-main"), "").unwrap();
        } else {
            let main = received.iter().find(|message| message["method"] == "thread/start").unwrap();
            let fork = received.iter().find(|message| message["method"] == "thread/fork").unwrap();
            assert_eq!(fork["params"]["ephemeral"], true);
            assert_eq!(fork["params"]["sandbox"], "read-only");
            assert_eq!(fork["params"]["excludeTurns"], true);
            assert_eq!(fork["params"]["config"], main["params"]["config"]);
            assert_eq!(fork["params"]["developerInstructions"], main["params"]["developerInstructions"]);
            assert_eq!(fork["params"]["threadId"], "01a14644-9d4c-76e3-85ad-597b2ce8db9f");
            assert_eq!(fork["params"]["model"], main["params"]["model"]);
            assert_eq!(fork["params"]["cwd"], main["params"]["cwd"]);
            assert!(fork["params"].get("lastTurnId").is_none());
            let turn = received.iter().find(|message| message["method"] == "turn/start" && message["params"]["threadId"] == "ephemeral-side").unwrap();
            let prompt = turn["params"]["input"][0]["text"].as_str().unwrap();
            assert!(prompt.contains("without using tools") && prompt.ends_with("Side question: What draft?"));
            assert!(!prompt.contains("blue draft"), "Codex's uncut fork already has the running turn");
            assert!(received.iter().any(|message| message["id"] == 700 && message["result"]["decision"] == "decline"));
            for method in ["turn/interrupt", "thread/unsubscribe"] {
                assert!(received.iter().any(|message| message["method"] == method && message["params"]["threadId"] == "ephemeral-side"));
            }
        }
        fs::remove_file(gate).unwrap();
    }
}

fn assert_running_prompt(prompt: &str) {
    assert!(prompt.contains("without using tools") && prompt.ends_with("Side question: What draft?"));
    assert!(prompt.contains("Work on the next step.") && prompt.contains("The current step is the blue draft."));
    assert!(!prompt.contains("Remember the project."), "Finished turns belong in the fork, not the prompt");
}

async fn assert_hidden(socket: &mut Socket, project: &Value, hidden: &str) {
    control(socket, json!({ "type": "sessions.list", "projectId": project })).await;
    timeout(Duration::from_secs(15), async {
        loop {
            let listed = next_control(socket, "sessions.listed").await;
            let sessions = listed["sessions"].as_array().unwrap();
            assert!(sessions.iter().all(|session| session["key"]["sessionId"] != hidden));
            if sessions.iter().any(|session| session["key"]["sessionId"] == "real-history") { break; }
        }
    }).await.expect("Session list did not finish scanning");
    control(socket, json!({ "type": "sessions.search", "searchId": hidden, "projectId": project, "query": "Remembered" })).await;
    timeout(Duration::from_secs(15), async {
        loop {
            let found = next_control(socket, "sessions.found").await;
            if found["searchId"] != hidden { continue; }
            let results = found["results"].as_array().unwrap();
            assert!(results.iter().all(|session| session["key"]["sessionId"] != hidden));
            if results.iter().any(|session| session["key"]["sessionId"] == "real-history") { break; }
        }
    }).await.expect("Session search did not finish indexing");
}
