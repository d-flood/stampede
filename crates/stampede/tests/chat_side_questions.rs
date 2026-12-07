use crate::common::{Server, apply, control, next, next_control, chat_turn};
use serde_json::{Value, json};
use std::{fs, time::Duration};
use tokio::time::{sleep, timeout};
use tokio_tungstenite::connect_async;

#[tokio::test]
async fn forked_side_questions_leave_main_untouched_and_stop_at_tools() {
    for agent in ["codex"] {
        let gates = tempfile::tempdir().unwrap();
        let fixture = format!("{}/tests/fixtures/chats/{agent}/side-question.synthetic.jsonl", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
        let config = format!(r#"
[[rig]]
name = "agent"
agent = "{agent}"
model = "gpt-6.1-sol"
effort = "high"
env = {{ STAMPEDE_FAKE_FIXTURE = '{fixture}' }}
"#);
        let server = Server::with_env("side-question", &config, vec![("STAMPEDE_FAKE_GATES", gates.path().as_os_str().to_owned())]).await;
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
        let log = fs::read_to_string(server.root.path().join("home/.codex/fake-daemon/received.jsonl")).unwrap();
        let received: Vec<Value> = log.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        let main = received.iter().find(|message| message["method"] == "thread/start").unwrap();
        let fork = received.iter().find(|message| message["method"] == "thread/fork").unwrap();
        assert_eq!(fork["params"]["ephemeral"], true);
        assert_eq!(fork["params"]["sandbox"], "read-only");
        assert_eq!(fork["params"]["excludeTurns"], true);
        assert_eq!(fork["params"]["config"], main["params"]["config"]);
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
        fs::remove_file(gate).unwrap();
    }
}
