use std::{
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    extract::{Request, State},
    http::{HeaderMap, StatusCode, header, uri::Authority},
    middleware::Next,
    response::{IntoResponse, Response},
};
use reqwest::Url;
use serde_json::Value;
use tokio::{process::Command, sync::watch, time::timeout};

use crate::config::Config;

const REFRESH: Duration = Duration::from_secs(5);
const HOST_DEFAULTS: &[u16] = &[80, 443];

#[derive(Clone, Debug, PartialEq)]
pub struct Address {
    host: String,
    port: Option<u16>,
}

impl Address {
    pub fn parse(text: &str) -> Option<Self> {
        let authority: Authority = text.parse().ok()?;
        if authority.as_str().contains('@') || authority.host().is_empty() {
            return None;
        }
        Some(Self { host: authority.host().to_ascii_lowercase(), port: authority.port_u16() })
    }

    fn origin(text: &str) -> Option<(Self, u16)> {
        let url = Url::parse(text).ok()?;
        let bare = url.username().is_empty() && url.password().is_none() && url.path() == "/" && url.query().is_none() && url.fragment().is_none() && !text.ends_with('/');
        if !matches!(url.scheme(), "http" | "https") || !bare {
            return None;
        }
        Some((Self { host: url.host_str()?.to_owned(), port: url.port() }, url.port_or_known_default()?))
    }

    fn matches(&self, other: &Self, defaults: &[u16]) -> bool {
        self.host == other.host
            && match (self.port, other.port) {
                (a, b) if a == b => true,
                (Some(port), None) | (None, Some(port)) => defaults.contains(&port),
                _ => false,
            }
    }
}

pub struct Addresses {
    port: u16,
    config: watch::Receiver<Arc<Config>>,
    tailnet: Mutex<Vec<Address>>,
    checked: tokio::sync::Mutex<Option<Instant>>,
}

impl Addresses {
    pub fn new(port: u16, config: watch::Receiver<Arc<Config>>) -> Arc<Self> {
        let addresses = Arc::new(Self { port, config, tailnet: Mutex::default(), checked: tokio::sync::Mutex::default() });
        let startup = Arc::clone(&addresses);
        tokio::spawn(async move { startup.refresh().await });
        addresses
    }

    fn known(&self, address: &Address, defaults: &[u16]) -> bool {
        let loopback = ["127.0.0.1", "localhost", "[::1]"].map(|host| Address { host: host.to_owned(), port: Some(self.port) });
        let config = self.config.borrow();
        let tailnet = self.tailnet.lock().unwrap();
        loopback.iter().chain(&config.addresses).chain(tailnet.iter()).any(|known| known.matches(address, defaults))
    }

    async fn refresh(&self) {
        let mut checked = self.checked.lock().await;
        if checked.is_some_and(|at| at.elapsed() < REFRESH) {
            return;
        }
        if let Some(names) = served(self.port).await {
            *self.tailnet.lock().unwrap() = names;
        }
        *checked = Some(Instant::now());
    }
}

pub async fn guard(State(addresses): State<Arc<Addresses>>, request: Request, next: Next) -> Response {
    let Some((host, origin)) = asked(request.headers()) else {
        return refused();
    };
    if !addresses.known(&host, HOST_DEFAULTS) {
        addresses.refresh().await;
    }
    let allowed = addresses.known(&host, HOST_DEFAULTS) && origin.is_none_or(|(origin, default)| addresses.known(&origin, &[default]));
    if allowed { next.run(request).await } else { refused() }
}

fn asked(headers: &HeaderMap) -> Option<(Address, Option<(Address, u16)>)> {
    let mut hosts = headers.get_all(header::HOST).iter();
    let host = Address::parse(hosts.next()?.to_str().ok()?)?;
    if hosts.next().is_some() {
        return None;
    }
    let mut origins = headers.get_all(header::ORIGIN).iter();
    let origin = match origins.next() {
        None => None,
        Some(value) => Some(Address::origin(value.to_str().ok()?)?),
    };
    if origins.next().is_some() {
        return None;
    }
    Some((host, origin))
}

fn refused() -> Response {
    (StatusCode::FORBIDDEN, "Stampede answers only requests addressed to this Host.\n").into_response()
}

async fn served(port: u16) -> Option<Vec<Address>> {
    let status = Command::new("tailscale")
        .args(["serve", "status", "--json"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = timeout(Duration::from_secs(3), status).await.ok()?.ok()?;
    if !output.status.success() {
        return None;
    }
    let status: Value = serde_json::from_slice(&output.stdout).ok()?;
    Some(proxied(&status, port).filter_map(Address::parse).collect())
}

pub fn proxied(status: &Value, port: u16) -> impl Iterator<Item = &str> {
    let target = format!("http://127.0.0.1:{port}");
    status["Web"].as_object().into_iter().flatten()
        .filter(move |(_, server)| server["Handlers"]["/"]["Proxy"] == target)
        .map(|(name, _)| name.as_str())
}
