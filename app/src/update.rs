use super::{Action, Sender};
use minisign_verify::{PublicKey, Signature};
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Write};
use std::process::{ChildStdin, ChildStdout};
use std::{env::consts, time::Duration};

const RELEASES: &str = "https://github.com/d-flood/stampede/releases";
const CHECK_FAILED: &str = "Couldn’t check for Stampede Work updates. Try again.";
const INVALID: &str = "Stampede Work couldn’t verify this update. Nothing was installed.";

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
struct Offer {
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

fn fetch(path: &str) -> Result<Vec<u8>, &'static str> {
    let client = reqwest::blocking::Client::builder()
        .https_only(true)
        .user_agent("Stampede Work")
        .timeout(Duration::from_secs(
            if path.ends_with(".exe") || path.ends_with(".tgz") {
                300
            } else {
                20
            },
        ))
        .build()
        .map_err(|_| CHECK_FAILED)?;
    let response = client
        .get(format!("{RELEASES}/{path}"))
        .send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .map_err(|_| CHECK_FAILED)?;
    response
        .bytes()
        .map(|bytes| bytes.to_vec())
        .map_err(|_| CHECK_FAILED)
}

fn check() -> Result<Option<Offer>, &'static str> {
    let bytes = fetch("latest/download/release.json")?;
    let signature = fetch("latest/download/release.json.minisig")?;
    let signature = Signature::decode(&String::from_utf8_lossy(&signature)).map_err(|_| INVALID)?;
    let key = [env!("SIGNING"), env!("RECOVERY")]
        .into_iter()
        .find(|key| {
            PublicKey::from_base64(key)
                .is_ok_and(|key| key.verify(&bytes, &signature, false).is_ok())
        })
        .ok_or(INVALID)?;
    let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    let current = &Version::parse(env!("WORK_VERSION")).unwrap();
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

fn download(version: &str) -> Result<tempfile::TempDir, &'static str> {
    let offer = check()?
        .filter(|offer| offer.version.to_string() == version)
        .ok_or("The available version changed. Check for updates again.")?;
    let name = filename();
    let path = format!("download/v{version}/{name}");
    let signature = fetch(&format!("{path}.minisig"))?;
    let signature = Signature::decode(&String::from_utf8_lossy(&signature)).map_err(|_| INVALID)?;
    let bytes = fetch(&path)?;
    PublicKey::from_base64(offer.key)
        .and_then(|key| key.verify(&bytes, &signature, false))
        .map_err(|_| INVALID)?;
    let digest: String = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if digest != offer.sha256
        || signature.trusted_comment() != format!("file:{name}\tversion:{version}")
    {
        return Err(INVALID);
    }
    let failure = "Couldn’t save the update. Check free disk space.";
    #[cfg(windows)]
    let dir = tempfile::tempdir_in(
        std::env::current_exe()
            .map_err(|_| failure)?
            .parent()
            .unwrap(),
    );
    #[cfg(not(windows))]
    let dir = tempfile::tempdir();
    let dir = dir.map_err(|_| failure)?;
    let file = if cfg!(windows) {
        "update.exe"
    } else {
        "update.tgz"
    };
    std::fs::write(dir.path().join(file), bytes).map_err(|_| failure)?;
    Ok(dir)
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
enum Request {
    Check,
    Download { version: String },
    Finish { install: bool },
}

pub fn serve(input: ChildStdout, mut output: ChildStdin, sender: Sender<Action>, pid: u32) {
    let mut pending = None;
    for line in BufReader::new(input).lines().map_while(Result::ok) {
        let Some(payload) = line.strip_prefix("work-update ") else {
            continue;
        };
        let mut install_now = None;
        let result = match serde_json::from_str::<Request>(payload) {
            Err(_) => Err("Unknown update request."),
            Ok(Request::Check) => check().map(|offer| json!(offer)),
            Ok(Request::Download { version }) => {
                pending = None;
                download(&version).map(|package| {
                    pending = Some(package);
                    Value::Null
                })
            }
            Ok(Request::Finish { install }) => pending
                .take()
                .ok_or("Check for updates again.")
                .map(|package| {
                    if install {
                        install_now = Some(package);
                    }
                    Value::Null
                }),
        };
        if writeln!(output, "{}", json!(result)).is_err() {
            break;
        }
        if let Some(package) = install_now {
            let _ = sender.send(Action::Install(pid, package));
        }
    }
    let _ = sender.send(Action::Exited(pid));
}

pub fn from_menu(owned: bool) -> Result<Option<tempfile::TempDir>, &'static str> {
    let Some(offer) = check()? else {
        super::platform::dialog("Stampede Work is up to date.", false);
        return Ok(None);
    };
    if owned {
        super::platform::dialog(
            &format!(
                "Stampede Work {} is available. Open Settings → General in Stampede to review and install it.",
                offer.version
            ),
            false,
        );
        return Ok(None);
    }
    if super::platform::dialog(
        &format!(
            "Install Stampede Work {} and restart the tray?",
            offer.version
        ),
        true,
    ) {
        return download(&offer.version.to_string()).map(Some);
    }
    Ok(None)
}
