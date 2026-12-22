use crate::common;

use std::{fs, path::Path, time::Duration};

use common::{Server, close_chat, control, next, next_control};
use serde_json::{Value, json};
use tokio::{net::TcpStream, time::timeout};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

const CLAUDE: [&str; 3] = [
    "Count from 1 to 30, one number per line. Use no tools.",
    "Then also say banana.",
    "Count from 1 to 300, one number per line. Use no tools.",
];
const CODEX: [&str; 3] = [
    "Count from 1 to 60, one number per line. Use no tools.",
    "Stop counting and reply with only the word \"banana\".",
    "Count from 1 to 300, one number per line. Use no tools.",
];

#[derive(Default)]
struct View {
    items: Vec<Value>,
    statuses: Vec<Value>,
    queued: Vec<Value>,
    unread: Vec<Value>,
}

#[tokio::test]
async fn a_claude_chat_steers_mid_turn_queues_for_the_next_and_interrupts() {
    let (server, mut socket, chat_id) = launch("claude-code").await;
    let [first, steer, queued] = CLAUDE;
    let mut view = View::default();

    send(&mut socket, &chat_id, first, false).await;
    view.follow(&mut socket, &chat_id, |view| streaming(view, 1)).await;
    send(&mut socket, &chat_id, queued, true).await;
    view.follow(&mut socket, &chat_id, |view| !view.queued.is_empty()).await;
    assert_eq!(view.queued, [json!([queued])]);
    assert_eq!(record(&server, &chat_id)["queued"], json!([queued]));

    send(&mut socket, &chat_id, steer, false).await;
    view.follow(&mut socket, &chat_id, |view| streaming(view, 5)).await;
    assert_eq!(view.queued, [json!([queued]), json!([])]);
    assert_eq!(record(&server, &chat_id)["queued"], json!([]));
    send(&mut socket, &chat_id, "Never sent", true).await;
    interrupt(&mut socket, &chat_id).await;
    view.follow(&mut socket, &chat_id, |view| view.statuses.last().is_some_and(|status| status == "done")).await;

    assert_eq!(view.statuses, ["working", "done"]);
    assert_eq!(view.queued, [json!([queued]), json!([]), json!(["Never sent"]), json!([])]);
    assert_eq!(view.items, claude_items());
    close_chat(&mut socket, server.root.path(), &chat_id).await;
}

#[tokio::test]
async fn a_codex_chat_steers_mid_turn_queues_for_the_next_and_interrupts() {
    let (server, mut socket, chat_id) = launch("codex").await;
    let [first, steer, queued] = CODEX;
    let mut view = View::default();

    send(&mut socket, &chat_id, first, false).await;
    view.follow(&mut socket, &chat_id, |view| streaming(view, 1)).await;
    send(&mut socket, &chat_id, queued, true).await;
    view.follow(&mut socket, &chat_id, |view| !view.queued.is_empty()).await;
    assert_eq!(view.queued, [json!([queued])]);

    send(&mut socket, &chat_id, steer, false).await;
    view.follow(&mut socket, &chat_id, |view| streaming(view, 5)).await;
    assert_eq!(view.queued, [json!([queued]), json!([])]);
    interrupt(&mut socket, &chat_id).await;
    view.follow(&mut socket, &chat_id, |view| view.statuses.last().is_some_and(|status| status == "done")).await;

    assert_eq!(view.statuses, ["working", "done"]);
    let counted = json!({ "kind": "text", "text": "1\n2\n3\n", "streaming": false, "phase": "final" });
    assert_eq!(
        view.items,
        [
            json!({ "kind": "user", "text": first, "images": 0 }),
            counted.clone(),
            json!({ "kind": "user", "text": steer, "images": 0, "rewindFrom": 0 }),
            json!({ "kind": "text", "text": "banana", "streaming": false, "phase": "final" }),
            json!({ "kind": "user", "text": queued, "images": 0 }),
            counted,
            json!({ "kind": "notice", "notice": "interrupted", "text": "Interrupted" }),
        ]
    );

    close_chat(&mut socket, server.root.path(), &chat_id).await;
    let received = received(server.root.path());
    let methods: Vec<&Value> = received.iter().map(|message| &message["method"]).collect();
    assert_eq!(
        methods,
        [
            "initialize",
            "initialized",
            "config/read",
            "thread/start",
            "model/list",
            "skills/list",
            "turn/start",
            "turn/steer",
            "turn/start",
            "turn/interrupt",
            "thread/unsubscribe"
        ]
    );
    let thread = "01a14671-e0ff-7190-bdcf-13fce013710f";
    let input = |text: &str| json!([{ "type": "text", "text": text, "text_elements": [] }]);
    assert_eq!(
        received[7]["params"],
        json!({ "threadId": thread, "input": input(steer), "expectedTurnId": "01a14671-e17e-7fe0-9319-de9ae90d79be" })
    );
    assert_eq!(received[8]["params"], json!({ "threadId": thread, "input": input(queued) }));
    assert_eq!(
        received[9]["params"],
        json!({ "threadId": thread, "turnId": "01a14671-f13a-7471-a47e-3a969b05eea6" })
    );
}

#[tokio::test]
async fn cancelling_a_queued_message_preserves_the_turn_and_rejects_stale_cancellations() {
    for agent in ["claude-code", "codex", "copilot"] {
        let fixture = if agent == "copilot" { "interrupt" } else { "steer-queue-interrupt" };
        let (server, mut socket, chat_id) = launch_fixture(agent, fixture).await;
        let first = if agent == "codex" { CODEX[0] } else { CLAUDE[0] };
        let mut view = View::default();
        send(&mut socket, &chat_id, first, false).await;
        view.follow(&mut socket, &chat_id, |view| streaming(view, 1)).await;
        let image = json!({ "mediaType": "image/png", "data": "aGVsbG8=" });
        let other = json!({ "mediaType": "image/png", "data": "d29ybGQ=" });
        send(&mut socket, &chat_id, "Keep queued", true).await;
        for attachment in [&image, &other] {
            control(&mut socket, json!({ "type": "chat.send", "chatId": chat_id, "text": "Same text", "queue": true, "images": [attachment] })).await;
        }
        view.follow(&mut socket, &chat_id, |view| view.queued.last().is_some_and(|queue| queue.as_array().unwrap().len() == 3)).await;
        let revision = record(&server, &chat_id)["queueRevision"].as_u64().unwrap();
        let cancel = json!({ "type": "chat.unqueue", "chatId": chat_id, "index": 1, "revision": revision });
        control(&mut socket, cancel.clone()).await;
        assert_eq!(next_control(&mut socket, "chat.unqueued").await, json!({ "type": "chat.unqueued", "chatId": chat_id, "text": "Same text", "images": [image] }));
        let queued = next_control(&mut socket, "chat.queued").await;
        assert_eq!(queued["queued"], json!(["Keep queued", "Same text"]));
        assert_eq!(queued["revision"], revision + 1);
        assert_eq!(record(&server, &chat_id)["queuedImages"], json!([[], [other]]));
        assert_eq!(record(&server, &chat_id)["status"], "working");

        control(&mut socket, cancel).await;
        control(&mut socket, json!({ "type": "chat.unqueue", "chatId": chat_id, "index": 99, "revision": revision + 1 })).await;
        control(&mut socket, json!({ "type": "ping" })).await;
        timeout(Duration::from_secs(10), async {
            loop {
                let message = next(&mut socket).await;
                assert_ne!(message["type"], "chat.unqueued");
                if message["type"] == "pong" { break; }
            }
        }).await.unwrap();
        assert_eq!(record(&server, &chat_id)["queued"], json!(["Keep queued", "Same text"]));
        assert_eq!(record(&server, &chat_id)["queueRevision"], revision + 1);
        assert_eq!(view.items.iter().filter(|item| item["kind"] == "user").count(), 1);
        close_chat(&mut socket, server.root.path(), &chat_id).await;
    }
}

#[tokio::test]
async fn a_queued_message_survives_a_server_restart() {
    let (mut server, mut socket, chat_id) = launch("claude-code").await;
    let [first, steer, queued] = CLAUDE;
    let mut view = View::default();
    send(&mut socket, &chat_id, first, false).await;
    view.follow(&mut socket, &chat_id, |view| streaming(view, 1)).await;
    let image = json!({ "mediaType": "image/png", "data": "aGVsbG8=" });
    control(&mut socket, json!({ "type": "chat.send", "chatId": chat_id, "text": queued, "queue": true, "images": [image] })).await;
    view.follow(&mut socket, &chat_id, |view| !view.queued.is_empty()).await;

    server.restart().await;
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "device" })).await;
    let hello = next_control(&mut socket, "hello").await;
    let chat = hello["chats"].as_array().unwrap().iter().find(|chat| chat["id"] == chat_id).cloned();
    let chat = chat.expect("the chat was not restored");
    assert_eq!(chat["status"], "working");
    assert_eq!(chat["queued"], json!([queued]));
    assert_eq!(chat["queuedImages"], json!([[image]]));
    control(&mut socket, json!({ "type": "chat.attach", "chatId": chat_id })).await;
    let items = next_control(&mut socket, "chat.items").await["items"].as_array().unwrap().clone();
    let mut view = View { items, ..View::default() };

    send(&mut socket, &chat_id, steer, false).await;
    view.follow(&mut socket, &chat_id, |view| streaming(view, 5)).await;
    assert_eq!(view.queued, [json!([])]);
    interrupt(&mut socket, &chat_id).await;
    view.follow(&mut socket, &chat_id, |view| view.statuses.last().is_some_and(|status| status == "done")).await;
    assert_eq!(view.statuses, ["done"]);
    let mut expected = claude_items();
    expected[4]["images"] = json!(1);
    expected[4]["imageUrls"] = view.items[4]["imageUrls"].clone();
    assert_eq!(expected[4]["imageUrls"].as_array().unwrap().len(), 1);
    assert_eq!(view.items, expected);
    assert_eq!(record(&server, &chat_id)["queued"], json!([]));
}

fn claude_items() -> [Value; 7] {
    let [first, steer, queued] = CLAUDE;
    let counted: Vec<String> = (1..=30).map(|number| number.to_string()).collect();
    let interrupted: Vec<String> = (1..=16).map(|number| number.to_string()).collect();
    [
        json!({ "kind": "user", "text": first, "images": 0 }),
        json!({ "kind": "text", "text": counted.join("\n"), "streaming": false, "phase": "final" }),
        json!({ "kind": "user", "text": steer, "images": 0 }),
        json!({ "kind": "text", "text": "banana 🍌", "streaming": false, "phase": "final" }),
        json!({ "kind": "user", "text": queued, "images": 0 }),
        json!({ "kind": "text", "text": interrupted.join("\n"), "streaming": false, "phase": "final" }),
        json!({ "kind": "notice", "notice": "interrupted", "text": "Interrupted" }),
    ]
}

/// Whether the item at `index` is text still streaming, which the fixtures pause in until the test acts.
fn streaming(view: &View, index: usize) -> bool {
    view.items.get(index).is_some_and(|item| item["streaming"] == true)
}

async fn launch(agent: &str) -> (Server, Socket, String) {
    launch_fixture(agent, "steer-queue-interrupt").await
}

async fn launch_fixture(agent: &str, fixture: &str) -> (Server, Socket, String) {
    let config = format!(
        r#"
[[rig]]
name = "agent"
agent = "{agent}"
command = "agent"
env = {{ STAMPEDE_FAKE_FIXTURE = '{fixture}' }}
"#
    );
    let server = Server::with_config("chat-input", &config).await;
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "device" })).await;
    next_control(&mut socket, "hello").await;
    control(&mut socket, json!({ "type": "project.open", "path": "~" })).await;
    let project_id = next_control(&mut socket, "project.opened").await["projectId"].clone();
    control(&mut socket, json!({ "type": "chat.create", "projectId": project_id, "rig": "agent" })).await;
    let created = timeout(Duration::from_secs(10), next_control(&mut socket, "chat.created"));
    let chat_id = created.await.expect("the chat was never created")["chat"]["id"].as_str().unwrap().to_owned();
    control(&mut socket, json!({ "type": "chat.attach", "chatId": chat_id })).await;
    assert_eq!(next_control(&mut socket, "chat.items").await["items"], json!([]));
    (server, socket, chat_id)
}

async fn send(socket: &mut Socket, chat_id: &str, text: &str, queue: bool) {
    control(socket, json!({ "type": "chat.send", "chatId": chat_id, "text": text, "queue": queue })).await;
}

async fn interrupt(socket: &mut Socket, chat_id: &str) {
    control(socket, json!({ "type": "chat.interrupt", "chatId": chat_id })).await;
}

fn record(server: &Server, chat_id: &str) -> Value {
    serde_json::from_slice(&fs::read(server.root.path().join(format!("data/chats/{chat_id}.json"))).unwrap()).unwrap()
}

/// What the fake Codex daemon was sent, in order.
fn received(root: &Path) -> Vec<Value> {
    let log = fs::read_to_string(root.join("home/.codex/fake-daemon/received.jsonl")).unwrap();
    log.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
}

impl View {
    async fn follow(&mut self, socket: &mut Socket, chat_id: &str, until: impl Fn(&Self) -> bool) {
        timeout(Duration::from_secs(20), async {
            while !until(self) {
                let message = next(socket).await;
                if message["chatId"] != chat_id {
                    continue;
                }
                match message["type"].as_str().unwrap() {
                    "chat.status" => self.statuses.push(message["status"].clone()),
                    "chat.queued" => self.queued.push(message["queued"].clone()),
                    "chat.unread" => self.unread.push(message["unread"].clone()),
                    "chat.item" => {
                        let index = message["index"].as_u64().unwrap() as usize;
                        assert!(index <= self.items.len(), "{message}");
                        match self.items.get_mut(index) {
                            Some(item) => *item = message["item"].clone(),
                            None => self.items.push(message["item"].clone()),
                        }
                    }
                    _ => {}
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("timed out with {:?} {:?} {:?}", self.statuses, self.queued, self.items));
    }
}

#[tokio::test]
async fn images_reach_both_agents_and_load_from_the_transcript() {
    for agent in ["claude-code", "codex"] {
        let (mut server, mut socket, chat_id) = launch_fixture(agent, "simple-turn").await;
        let image = json!({ "mediaType": "image/png", "data": "aGVsbG8=" });
        control(&mut socket, json!({ "type": "chat.send", "chatId": chat_id, "text": "Greet the reader", "images": [image] })).await;
        let mut view = View::default();
        view.follow(&mut socket, &chat_id, |view| view.statuses.last().is_some_and(|status| status == "done")).await;
        assert_eq!(view.items[0]["images"], 1);
        assert_eq!(view.unread, [json!([{ "text": "Greet the reader", "images": 1 }]), json!([])]);
        let url = view.items[0]["imageUrls"][0].as_str().unwrap().to_owned();
        let response = reqwest::get(format!("http://127.0.0.1:{}{url}", server.port)).await.unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["content-type"], "image/png");
        assert_eq!(response.bytes().await.unwrap().as_ref(), b"hello");
        assert!(!view.items.iter().any(|item| item.to_string().contains("aGVsbG8=")));
        close_chat(&mut socket, server.root.path(), &chat_id).await;
        server.restart().await;
        let response = reqwest::get(format!("http://127.0.0.1:{}{url}", server.port)).await.unwrap();
        assert_eq!(response.bytes().await.unwrap().as_ref(), b"hello");
        let log = if agent == "codex" { received(server.root.path()) } else {
            fs::read_to_string(server.root.path().join("home/.claude/fake-received.jsonl")).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect()
        };
        if agent == "codex" {
            let sent = log.iter().find(|message| message["method"] == "turn/start").unwrap();
            assert_eq!(sent["params"]["input"][1], json!({ "type": "image", "url": "data:image/png;base64,aGVsbG8=" }));
        } else {
            let sent = log.iter().find(|message| message["type"] == "user").unwrap();
            assert_eq!(sent["message"]["content"][1], json!({ "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "aGVsbG8=" } }));
        }
    }
}
