use crate::common;

use std::fs;

use common::{Server, chat_turn, close_chat, control, next_control};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

const CONFIG: &str = r#"
[[rig]]
name = "claude"
agent = "claude-code"
command = "claude"
env = { STAMPEDE_FAKE_FIXTURE = "snapshot" }
"#;

async fn connect(port: u16) -> (Socket, Value) {
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{port}/ws")).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "device" })).await;
    let hello = next_control(&mut socket, "hello").await;
    (socket, hello)
}

#[tokio::test]
async fn a_drawer_chat_works_in_its_own_scratch_folder_and_survives_a_restart() {
    let mut server = Server::with_config("chat-drawer", CONFIG).await;
    let (mut socket, _) = connect(server.port).await;
    control(&mut socket, json!({ "type": "chat.create", "owner": "drawer", "rig": "claude" })).await;
    let chat = next_control(&mut socket, "chat.created").await["chat"].clone();
    let chat_id = chat["id"].as_str().unwrap().to_owned();
    assert_eq!(chat["owner"], "drawer");
    control(&mut socket, json!({ "type": "chat.attach", "chatId": chat_id })).await;
    next_control(&mut socket, "chat.items").await;
    chat_turn(&mut socket, &chat_id, &chat["status"], "Tidy the budget.").await;
    let scratch = server.root.path().join("data/drawer").join(&chat_id);
    assert_eq!(fs::read_to_string(scratch.join("budget.csv")).unwrap(), "rewritten by a script\n");

    server.restart().await;
    let (mut socket, hello) = connect(server.port).await;
    let restored = hello["chats"].as_array().unwrap().iter().find(|listed| listed["id"] == chat_id).unwrap_or_else(|| panic!("{chat_id} is gone: {hello}"));
    assert_eq!((&restored["owner"], &restored["cwd"]), (&json!("drawer"), &chat["cwd"]));
    close_chat(&mut socket, server.root.path(), &chat_id).await;
}
