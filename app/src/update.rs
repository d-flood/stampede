use std::{env::consts, time::Duration};

use base64::{Engine, engine::general_purpose::STANDARD};
use minisign_verify::{PublicKey, Signature};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, State};
use tauri_plugin_updater::{Update, UpdaterExt};
use tokio::sync::Mutex;

const RELEASES: &str = "https://github.com/d-flood/stampede/releases";
const CHECK_FAILED: &str = "Couldn’t check for Stampede Work updates. Try again.";
const INVALID: &str = "Stampede Work couldn’t verify this update. Nothing was installed.";

#[derive(Default)]
pub struct Pending(Mutex<Option<(Update, Vec<u8>)>>);

#[derive(Deserialize)]
struct Manifest {
    version: Version,
    entries: Vec<Entry>,
    artifacts: std::collections::HashMap<String, Artifact>,
}

#[derive(Deserialize)]
struct Artifact {
    sha256: String,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    version: Version,
    notes: Vec<String>,
}

#[derive(Serialize)]
pub struct Offer {
    version: Version,
    entries: Vec<Entry>,
    #[serde(skip)]
    sha256: String,
    #[serde(skip)]
    key: &'static str,
}

fn filename() -> String {
    let extension = if cfg!(windows) { "exe" } else { "tgz" };
    format!("stampede-work-{}-{}.{extension}", consts::ARCH, consts::OS)
}

async fn fetch(path: &str) -> Result<Vec<u8>, &'static str> {
    let client = reqwest::Client::builder()
        .https_only(true)
        .user_agent("Stampede Work")
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|_| CHECK_FAILED)?;
    let response = client
        .get(format!("{RELEASES}/{path}"))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| CHECK_FAILED)?;
    response
        .bytes()
        .await
        .map(|bytes| bytes.to_vec())
        .map_err(|_| CHECK_FAILED)
}

#[tauri::command]
pub async fn check_work_update(app: AppHandle) -> Result<Option<Offer>, &'static str> {
    let bytes = fetch("latest/download/release.json").await?;
    let signature = fetch("latest/download/release.json.minisig").await?;
    let signature = Signature::decode(&String::from_utf8_lossy(&signature)).map_err(|_| INVALID)?;
    let key = [env!("SIGNING"), env!("RECOVERY")]
        .into_iter()
        .find(|key| {
            PublicKey::from_base64(key)
                .is_ok_and(|key| key.verify(&bytes, &signature, false).is_ok())
        })
        .ok_or(INVALID)?;
    let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    let current = &app.package_info().version;
    let Some(artifact) = manifest.artifacts.get(&filename()) else {
        return Ok(None);
    };
    Ok((manifest.version > *current).then(|| Offer {
        version: manifest.version,
        entries: manifest
            .entries
            .into_iter()
            .filter(|entry| entry.version > *current)
            .collect(),
        sha256: artifact.sha256.clone(),
        key,
    }))
}

#[tauri::command]
pub async fn download_work_update(
    app: AppHandle,
    pending: State<'_, Pending>,
    version: String,
) -> Result<(), &'static str> {
    let mut pending = pending
        .0
        .try_lock()
        .map_err(|_| "Another update is in progress.")?;
    *pending = None;
    let offer = check_work_update(app.clone())
        .await?
        .filter(|offer| offer.version.to_string() == version)
        .ok_or("The available version changed. Check for updates again.")?;
    let path = format!("download/v{version}/{}", filename());
    let signature = fetch(&format!("{path}.minisig")).await?;
    let handle = app.clone();
    let updater = app
        .updater_builder()
        // Require the same key for the manifest and package, including during key rotation.
        .pubkey(STANDARD.encode(format!("untrusted comment: Stampede\n{}\n", offer.key)))
        .configure_client(|client| client.https_only(true).timeout(Duration::from_secs(300)))
        .on_before_exit(move || {
            super::stop_host(&handle);
            handle.cleanup_before_exit();
        })
        .build()
        .map_err(|_| INVALID)?;
    let update = updater
        .restore_update(serde_json::json!({
            "version": version,
            "url": format!("{RELEASES}/{path}"),
            "signature": STANDARD.encode(signature)
        }))
        .map_err(|_| INVALID)?
        .ok_or(INVALID)?;
    let bytes = update
        .download(|_, _| {}, || {})
        .await
        .map_err(|_| "Couldn’t download or verify Stampede Work. Try again.")?;
    let digest: String = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if digest != offer.sha256 {
        return Err(INVALID);
    }
    *pending = Some((update, bytes));
    Ok(())
}

#[tauri::command]
pub async fn finish_work_update(
    app: AppHandle,
    pending: State<'_, Pending>,
    install: bool,
) -> Result<(), &'static str> {
    let mut pending = pending
        .0
        .try_lock()
        .map_err(|_| "Another update is in progress.")?;
    let (update, bytes) = pending.take().ok_or("Check for updates again.")?;
    if install {
        update
            .install(bytes)
            .map_err(|_| "Couldn’t install Stampede Work. Reopen the app and try again.")?;
        app.request_restart();
    }
    Ok(())
}
