use crate::common::{self, Server};

use std::{
    collections::HashMap,
    ffi::OsString,
    io::Cursor,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{Router, http::{StatusCode, Uri}};
use serde_json::{Value, json};
use tokio::{net::{TcpListener, TcpStream}, time::{sleep, timeout}};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

const GATE: &str = include_str!("../keys/gate.key");
const GATE_RECOVERY: &str = include_str!("../keys/gate-recovery.key");

fn manifest() -> Vec<u8> {
    let entry = |version: &str| json!({ "version": version, "notes": [format!("Notes for {version}.")] });
    let entries = ["0.3.1", "0.2.0", "0.1.0", "0.0.9"].map(entry);
    let manifest = json!({ "version": "0.3.1", "holders": { "terminal": 1, "chat": 1 }, "entries": entries, "artifacts": {} });
    serde_json::to_vec(&manifest).unwrap()
}

fn sign(key: &str, bytes: &[u8]) -> Vec<u8> {
    let key = minisign::SecretKeyBox::from_string(key).unwrap().into_unencrypted_secret_key().unwrap();
    minisign::sign(None, &key, Cursor::new(bytes), None, None).unwrap().into_string().into_bytes()
}

/// A releases root serving `latest/download/release.json` and `signature`, recording each path asked for.
async fn releases(signature: Vec<u8>) -> (OsString, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let root = format!("http://{}/releases", listener.local_addr().unwrap());
    let files = Arc::new(HashMap::from([
        ("/releases/latest/download/release.json".to_owned(), manifest()),
        ("/releases/latest/download/release.json.minisig".to_owned(), signature),
    ]));
    let requests = Arc::new(Mutex::new(Vec::new()));
    let asked = Arc::clone(&requests);
    let app = Router::new().fallback(async move |uri: Uri| {
        asked.lock().unwrap().push(uri.path().to_owned());
        files.get(uri.path()).map_or((StatusCode::NOT_FOUND, Vec::new()), |file| (StatusCode::OK, file.clone()))
    });
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (root.into(), requests)
}

async fn device(port: u16) -> Socket {
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{port}/ws")).await.unwrap();
    common::control(&mut socket, json!({ "type": "hello", "deviceId": "update-device" })).await;
    common::next_control(&mut socket, "hello").await;
    socket
}

async fn update(socket: &mut Socket) -> Value {
    let heard = timeout(Duration::from_secs(20), async {
        loop {
            let changed = common::next_control(socket, "origin.changed").await;
            if !changed["update"].is_null() {
                return changed["update"].clone();
            }
        }
    });
    heard.await.expect("no Device heard of an update")
}

async fn release_reaches_devices(key: &str) {
    let (root, _) = releases(sign(key, &manifest())).await;
    let server = Server::with_env("stampede-update-", "", vec![("STAMPEDE_RELEASES_URL", root)]).await;
    let mut socket = device(server.port).await;
    let entry = |version: &str| json!({ "version": version, "notes": [format!("Notes for {version}.")] });
    assert_eq!(
        update(&mut socket).await,
        json!({ "kind": "release", "version": "0.3.1", "entries": [entry("0.3.1"), entry("0.2.0")], "endsTerminals": false, "state": "available" })
    );
}

#[tokio::test]
async fn a_signed_newer_release_reaches_devices_with_only_the_newer_entries() {
    release_reaches_devices(GATE).await;
}

#[tokio::test]
async fn a_release_signed_by_a_second_trusted_key_is_accepted() {
    release_reaches_devices(GATE_RECOVERY).await;
}

#[tokio::test]
async fn a_release_whose_signature_fails_produces_no_update() {
    let (root, requests) = releases(sign(GATE, b"some other release.json")).await;
    let server = Server::with_env("stampede-update-", "", vec![("STAMPEDE_RELEASES_URL", root)]).await;
    let mut socket = device(server.port).await;
    let signed = timeout(Duration::from_secs(20), async {
        while !requests.lock().unwrap().iter().any(|path| path.ends_with(".minisig")) {
            sleep(Duration::from_millis(20)).await;
        }
    });
    signed.await.expect("the signature was never fetched");
    assert!(timeout(Duration::from_secs(2), update(&mut socket)).await.is_err(), "a badly signed Release reached a Device");
}

#[tokio::test]
async fn with_the_check_off_no_request_is_made() {
    let (root, requests) = releases(sign(GATE, &manifest())).await;
    let server = Server::with_env("stampede-update-", "update_check = false\n", vec![("STAMPEDE_RELEASES_URL", root)]).await;
    let _socket = device(server.port).await;
    sleep(Duration::from_secs(2)).await;
    assert_eq!(*requests.lock().unwrap(), Vec::<String>::new());
}
