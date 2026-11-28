use std::{net::IpAddr, time::Duration};

use minisign_verify::{PublicKey, Signature};
use reqwest::Url;
use serde::{Deserialize, Serialize};

const ROOT: &str = "https://github.com/d-flood/stampede/releases";
const LIMIT: Duration = Duration::from_secs(60);

/// Stand-ins for the production keys: neither decodes, so neither verifies anything.
const SIGNING: &str = "PLACEHOLDER: the CI signing key's public key";
const RECOVERY: &str = "PLACEHOLDER: the offline recovery key's public key";
#[cfg(feature = "gate")]
const GATE: &[&str] = &[
    "RWQqOP3soCyUEhGrWJXCnBdwjT1yj4UHWSNMwdax8ewTLKRxDfYo0ZWX",
    "RWSPPWGC/vuRZWtTP/ObR/GwR29ZbUJz4COJ3gyI8sFweHkR3/tBdF58",
];
#[cfg(not(feature = "gate"))]
const GATE: &[&str] = &[];

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Holders {
    pub terminal: u16,
    pub chat: u16,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub version: String,
    pub notes: Vec<String>,
}

/// A Release's `release.json`.
#[derive(Debug, Deserialize)]
pub struct Manifest {
    pub version: String,
    pub holders: Holders,
    pub entries: Vec<Entry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Available,
}

/// A newer Release than this one, as Devices see it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Available {
    pub version: String,
    pub entries: Vec<Entry>,
    pub ends_terminals: bool,
    pub state: State,
}

pub fn released() -> bool {
    env!("STAMPEDE_RELEASE") == "1" || cfg!(feature = "gate")
}

/// The oldest holder protocols this build speaks, as the Release build records them in `release.json`.
pub fn info() -> String {
    let holders = Holders { terminal: crate::protocol::OLDEST, chat: crate::chats::protocol::OLDEST };
    serde_json::json!({ "version": env!("CARGO_PKG_VERSION"), "holders": holders }).to_string()
}

/// Whether a trusted key made `signature` over `bytes`.
pub fn verified(bytes: &[u8], signature: &str) -> bool {
    let Ok(signature) = Signature::decode(signature) else { return false };
    [SIGNING, RECOVERY]
        .iter()
        .chain(GATE)
        .filter_map(|key| PublicKey::from_base64(key).ok())
        .any(|key| key.verify(bytes, &signature, false).is_ok())
}

/// Where Releases are published: HTTPS, or plain HTTP on loopback.
pub fn root() -> Result<Url, String> {
    let root = std::env::var("STAMPEDE_RELEASES_URL").unwrap_or_else(|_| ROOT.to_owned());
    let mut url = Url::parse(&root).map_err(|error| format!("releases root {root}: {error}"))?;
    let loopback = match url.host_str().map(|host| host.trim_start_matches('[').trim_end_matches(']')) {
        Some("localhost") => true,
        Some(host) => host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()),
        None => false,
    };
    if !(url.scheme() == "https" || url.scheme() == "http" && loopback) {
        return Err(format!("releases root {root} must use HTTPS unless it is on loopback"));
    }
    if !url.path().ends_with('/') {
        url.set_path(&format!("{}/", url.path()));
    }
    Ok(url)
}

/// The newest Release, once its signature verifies; `Ok(None)` when it does not.
pub async fn latest() -> Result<Option<Manifest>, String> {
    let root = root()?;
    let client = reqwest::Client::builder().timeout(LIMIT).build().map_err(|error| error.to_string())?;
    let fetch = async |path: &str| -> Result<Vec<u8>, String> {
        let url = root.join(path).map_err(|error| error.to_string())?;
        let response = client.get(url.clone()).send().await.and_then(reqwest::Response::error_for_status);
        let body = response.map_err(|error| format!("cannot fetch {url}: {error}"))?.bytes().await;
        Ok(body.map_err(|error| format!("cannot fetch {url}: {error}"))?.to_vec())
    };
    let manifest = fetch("latest/download/release.json").await?;
    let signature = fetch("latest/download/release.json.minisig").await?;
    if !verified(&manifest, &String::from_utf8_lossy(&signature)) {
        eprintln!("ignoring the newest Release: release.json is not signed by a trusted key");
        return Ok(None);
    }
    serde_json::from_slice(&manifest).map(Some).map_err(|error| format!("cannot read release.json: {error}"))
}

/// What Devices learn of `manifest` on a Host running `running` whose oldest live holders speak `terminal` and `chat`.
pub fn available(manifest: Manifest, running: &str, terminal: Option<u16>, chat: Option<u16>) -> Option<Available> {
    let running = semver::Version::parse(running).ok()?;
    let newer = |version: &str| semver::Version::parse(version).is_ok_and(|version| version > running);
    if !newer(&manifest.version) {
        return None;
    }
    let ends_terminals =
        terminal.is_some_and(|oldest| oldest < manifest.holders.terminal) || chat.is_some_and(|oldest| oldest < manifest.holders.chat);
    let entries = manifest.entries.into_iter().filter(|entry| newer(&entry.version)).collect();
    Some(Available { version: manifest.version, entries, ends_terminals, state: State::Available })
}
