use crate::common::Server;

use tokio_tungstenite::{
    connect_async,
    tungstenite::{Error, client::IntoClientRequest},
};

#[tokio::test]
async fn only_requests_addressed_to_the_host_are_served() {
    let server = Server::with_config("addresses-", "addresses = [\"stampede.example.com\"]\n").await;
    let base = format!("http://127.0.0.1:{}", server.port);
    let client = reqwest::Client::new();

    let mut upgrade = format!("ws://127.0.0.1:{}/ws", server.port).into_client_request().unwrap();
    upgrade.headers_mut().insert("origin", "http://evil.example".parse().unwrap());
    match connect_async(upgrade).await {
        Err(Error::Http(response)) => assert_eq!(response.status(), 403),
        other => panic!("foreign WebSocket upgrade was not refused: {:?}", other.map(|(_, response)| response.status())),
    }

    let fetch = format!("{base}/api/projects/missing/git/fetch");
    let refused = [
        client.post(&fetch).header("origin", "http://evil.example"),
        client.get(format!("{base}/api/version")).header("host", "evil.example"),
        client.post(&fetch).header("origin", "null"),
    ];
    for request in refused {
        assert_eq!(request.send().await.unwrap().status(), 403);
    }

    let served = [
        client.get(format!("{base}/api/version")),
        client.get(format!("{base}/api/version")).header("host", "stampede.example.com").header("origin", "https://stampede.example.com"),
    ];
    for request in served {
        assert_eq!(request.send().await.unwrap().status(), 200);
    }
}
