use crate::{
    common::{self, Server, View},
    terminal_survives_restart::{alive, marker},
};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(windows)]
use std::{path::Path, os::windows::fs::OpenOptionsExt};
use std::{
    collections::HashMap,
    env,
    ffi::OsString,
    fs,
    io::Cursor,
    net::TcpListener as PortListener,
    path::PathBuf,
    process::{Output, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{Router, http::{StatusCode, Uri}};
use flate2::{Compression, write::GzEncoder};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use tokio::{net::{TcpListener, TcpStream}, process::Command, time::{sleep, timeout}};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

const GATE: &str = include_str!("../keys/gate.key");
const GATE_RECOVERY: &str = include_str!("../keys/gate-recovery.key");
const UNIT: &str = "stampede-update";
const RUNNING: &str = "0.1.0";
const ARCH: &str = std::env::consts::ARCH;
const OS: &str = std::env::consts::OS;

fn manifest() -> Vec<u8> {
    described(1, b"")
}

/// The newest Release's `release.json`, oldest Terminal holder protocol `terminal`, listing `archive` for this computer.
fn described(terminal: u16, archive: &[u8]) -> Vec<u8> {
    let entry = |version: &str| json!({ "version": version, "notes": [format!("Notes for {version}.")] });
    let entries = ["0.3.1", "0.2.0", "0.1.0", "0.0.9"].map(entry);
    let sha256: String = Sha256::digest(archive).iter().map(|byte| format!("{byte:02x}")).collect();
    let artifacts = json!({ format!("{ARCH}-{OS}"): { "sha256": sha256 } });
    let manifest = json!({ "version": "0.3.1", "holders": { "terminal": terminal, "chat": 1 }, "entries": entries, "artifacts": artifacts });
    serde_json::to_vec(&manifest).unwrap()
}

fn sign(key: &str, bytes: &[u8]) -> Vec<u8> {
    let key = minisign::SecretKeyBox::from_string(key).unwrap().into_unencrypted_secret_key().unwrap();
    minisign::sign(None, &key, Cursor::new(bytes), None, None).unwrap().into_string().into_bytes()
}

/// A releases root serving `latest/download/release.json` and `signature`, recording each path asked for.
async fn releases(signature: Vec<u8>) -> (OsString, Arc<Mutex<Vec<String>>>) {
    serving([("latest/download/release.json".to_owned(), manifest()), ("latest/download/release.json.minisig".to_owned(), signature)]).await
}

async fn serving(files: impl IntoIterator<Item = (String, Vec<u8>)>) -> (OsString, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let root = format!("http://{}/releases", listener.local_addr().unwrap());
    let files: Arc<HashMap<String, Vec<u8>>> = Arc::new(files.into_iter().map(|(path, file)| (format!("/releases/{path}"), file)).collect());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let asked = Arc::clone(&requests);
    let app = Router::new().fallback(async move |uri: Uri| {
        asked.lock().unwrap().push(uri.path().to_owned());
        files.get(uri.path()).map_or((StatusCode::NOT_FOUND, Vec::new()), |file| (StatusCode::OK, file.clone()))
    });
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (root.into(), requests)
}

/// A releases root whose newest Release, 0.3.1, is an archive holding `program`, signed over `signed` when given.
async fn release(terminal: u16, program: &[u8], signed: Option<&[u8]>) -> OsString {
    release_with_digest(terminal, program, signed, true).await
}

async fn release_with_digest(terminal: u16, program: &[u8], signed: Option<&[u8]>, matching_digest: bool) -> OsString {
    let mut builder = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    let mut append = |name: &str, bytes: &[u8]| {
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        builder.append_data(&mut header, name, bytes).unwrap();
    };
    #[cfg(unix)]
    append("stampede", program);
    #[cfg(windows)]
    {
        append("stampede.exe", program);
        for file in ["conpty.dll", "OpenConsole.exe"] {
            append(file, &fs::read(Path::new(env!("CARGO_BIN_EXE_stampede")).with_file_name(file)).unwrap());
        }
        append("ConPTY-LICENSE.txt", b"test licence");
        append("Monty-LICENSE.txt", b"test licence");
    }
    let archive = builder.into_inner().unwrap().finish().unwrap();
    let manifest = described(terminal, if matching_digest { &archive } else { b"some other archive" });
    let files = [
        ("latest/download/release.json.minisig".to_owned(), sign(GATE, &manifest)),
        ("latest/download/release.json".to_owned(), manifest),
        (format!("download/v0.3.1/stampede-{ARCH}-{OS}.tar.gz.minisig"), sign(GATE, signed.unwrap_or(&archive))),
        (format!("download/v0.3.1/stampede-{ARCH}-{OS}.tar.gz"), archive),
    ];
    serving(files).await.0
}

/// A Release 0.3.1 that runs this build.
#[cfg(unix)]
fn newer() -> Vec<u8> {
    format!("#!/bin/sh\nSTAMPEDE_GATE_VERSION=0.3.1 exec '{}' \"$@\"\n", env!("CARGO_BIN_EXE_stampede")).into_bytes()
}

#[cfg(windows)]
fn newer() -> Vec<u8> { fs::read(env!("CARGO_BIN_EXE_stampede")).unwrap() }

/// Starts or stops the unit it names with its ExecStart, as systemd would with KillMode=process.
#[cfg(target_os = "linux")]
const SYSTEMCTL: &str = r#"#!/bin/sh
echo "$*" >> "${0%/*}/calls"
unit="$HOME/.config/systemd/user/$3.service"
pidfile="${0%/*}/$3.pid"
log="${0%/*}/$3.log"
stop() {
    [ -f "$pidfile" ] || return 0
    pid=$(cat "$pidfile")
    kill "$pid" 2>/dev/null
    tries=0
    while kill -0 "$pid" 2>/dev/null && [ "$tries" -lt 200 ]; do
        case "$(ps -o state= -p "$pid" 2>/dev/null)" in Z*) break ;; esac
        tries=$((tries + 1))
        sleep 0.05
    done
    rm -f "$pidfile"
}
start() {
    while IFS= read -r assignment; do
        [ -n "$assignment" ] && export "$assignment"
    done <<EOF
$(sed -n 's/^Environment=//p' "$unit")
EOF
    eval "set -- $(sed -n 's/^ExecStart=//p' "$unit")"
    "$@" </dev/null >>"$log" 2>&1 &
    echo $! > "$pidfile"
}
case $2 in
    start) start ;;
    stop) stop ;;
    restart) while [ -f "${0%/*}/hold" ]; do sleep 0.05; done; stop; start ;;
    reset-failed) ;;
    *) exit 1 ;;
esac
"#;

/// Starts or stops the LaunchAgent it names with its ProgramArguments, as launchd would with AbandonProcessGroup.
#[cfg(target_os = "macos")]
const LAUNCHCTL: &str = r#"#!/bin/sh
dir="${0%/*}"
label() { printf '%s\n' "${1##*/}"; }
stop() {
    pidfile="$dir/$1.pid"
    [ -f "$pidfile" ] || return 0
    pid=$(cat "$pidfile")
    kill "$pid" 2>/dev/null
    tries=0
    while kill -0 "$pid" 2>/dev/null && [ "$tries" -lt 200 ]; do
        case "$(ps -o state= -p "$pid" 2>/dev/null)" in Z*) break ;; esac
        tries=$((tries + 1))
        sleep 0.05
    done
    rm -f "$pidfile"
}
start() {
    plist="$1"
    name=$(basename "$plist" .plist)
    python3 -c '
import os, plistlib, subprocess, sys
with open(sys.argv[1], "rb") as f:
    data = plistlib.load(f)
env = os.environ | {k: str(v) for k, v in data.get("EnvironmentVariables", {}).items()}
with open(sys.argv[2], "ab") as log:
    proc = subprocess.Popen(data["ProgramArguments"], env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=log)
with open(sys.argv[3], "w") as pid:
    pid.write(str(proc.pid))
' "$plist" "$dir/$name.log" "$dir/$name.pid"
    : > "$dir/$name.loaded"
}
case $1 in
    print)
        name=$(label "$2")
        [ -f "$dir/$name.loaded" ] || exit 113
        echo "state = running"
        ;;
    bootstrap)
        echo "$*" >> "$dir/calls"
        start "$3"
        ;;
    bootout)
        echo "$*" >> "$dir/calls"
        name=$(label "$2")
        stop "$name"
        rm -f "$dir/$name.loaded"
        ;;
    kickstart)
        echo "$*" >> "$dir/calls"
        shift
        [ "$1" = "-k" ] && shift
        while [ -f "$dir/hold" ]; do sleep 0.05; done
        name=$(label "$1")
        stop "$name"
        start "$HOME/Library/LaunchAgents/$name.plist"
        ;;
    *) exit 1 ;;
esac
"#;

/// A Stampede service installed under a temporary home, run by a fake service manager.
struct Host {
    root: TempDir,
    port: u16,
    program: PathBuf,
    releases: OsString,
}

impl Host {
    async fn install(releases: OsString) -> Self {
        let parent = env::var_os("STAMPEDE_E2E_ROOT").map_or_else(env::temp_dir, PathBuf::from);
        let root = tempfile::Builder::new().prefix("stampede-update-").tempdir_in(parent).unwrap();
        let home = root.path().join("home");
        #[cfg(unix)]
        let program = home.join(".local/lib/stampede/stampede");
        #[cfg(windows)]
        let program = home.join(format!("AppData/Local/stampede/program/{RUNNING}/stampede.exe"));
        fs::create_dir_all(program.parent().unwrap()).unwrap();
        fs::copy(env!("CARGO_BIN_EXE_stampede"), &program).unwrap();
        fs::create_dir(root.path().join("bin")).unwrap();
        #[cfg(windows)]
        for file in ["conpty.dll", "OpenConsole.exe"] {
            fs::copy(Path::new(env!("CARGO_BIN_EXE_stampede")).with_file_name(file), program.with_file_name(file)).unwrap();
        }
        let (data, config) = (root.path().join("data"), root.path().join("config.toml"));
        fs::write(&config, "").unwrap();
        let port = PortListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        #[cfg(target_os = "linux")]
        let host = {
            let systemctl = root.path().join("bin/systemctl");
            fs::write(&systemctl, SYSTEMCTL).unwrap();
            fs::set_permissions(&systemctl, fs::Permissions::from_mode(0o755)).unwrap();
            let units = home.join(".config/systemd/user");
            fs::create_dir_all(&units).unwrap();
            let (program_, data_, config_) = (program.display(), data.display(), config.display());
            fs::write(units.join(format!("{UNIT}.service")), format!(
                "[Service]\nEnvironment=STAMPEDE_UNIT={UNIT}\nEnvironment=STAMPEDE_GATE_VERSION={RUNNING}\nExecStart=\"{program_}\" serve --port {port} --data-dir \"{data_}\" --config \"{config_}\"\nKillMode=process\n\n\
                 [X-Stampede]\nPort={port}\nHttpsPort=0\nAddedLinger=no\nDataDir={data_}\nConfig={config_}\n"
            )).unwrap();
            let host = Self { root, port, program, releases };
            assert!(host.command("systemctl").args(["--user", "start", UNIT]).status().await.unwrap().success());
            host
        };
        #[cfg(target_os = "macos")]
        let host = {
            let launchctl = root.path().join("bin/launchctl");
            fs::write(&launchctl, LAUNCHCTL).unwrap();
            fs::set_permissions(&launchctl, fs::Permissions::from_mode(0o755)).unwrap();
            let agents = home.join("Library/LaunchAgents");
            fs::create_dir_all(&agents).unwrap();
            let label = format!("io.github.d-flood.{UNIT}");
            let plist = agents.join(format!("{label}.plist"));
            let (program_, data_, config_) = (program.display(), data.display(), config.display());
            fs::write(&plist, format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
                 <plist version=\"1.0\"><dict>\n\
                 <key>Label</key><string>{label}</string>\n\
                 <key>ProgramArguments</key><array>\
                 <string>{program_}</string><string>serve</string><string>--port</string><string>{port}</string>\
                 <string>--data-dir</string><string>{data_}</string><string>--config</string><string>{config_}</string>\
                 </array>\n\
                 <key>EnvironmentVariables</key><dict>\
                 <key>STAMPEDE_UNIT</key><string>{UNIT}</string>\
                 <key>STAMPEDE_GATE_VERSION</key><string>{RUNNING}</string>\
                 </dict>\n\
                 <key>X-Stampede</key><dict>\
                 <key>Port</key><integer>{port}</integer>\
                 <key>HttpsPort</key><integer>0</integer>\
                 <key>DataDir</key><string>{data_}</string>\
                 <key>Config</key><string>{config_}</string>\
                 </dict>\n\
                 </dict></plist>\n"
            )).unwrap();
            let domain = format!("gui/{}", nix::unistd::Uid::current());
            let host = Self { root, port, program, releases };
            assert!(host.command("launchctl").args(["bootstrap", &domain, plist.to_str().unwrap()]).status().await.unwrap().success());
            host
        };
        #[cfg(windows)]
        let host = {
            common::fake_program(&root.path().join("bin"), "schtasks");
            let host = Self { root, port, program, releases };
            let output = host.command(&host.program).args(["install", "--local-only", "--unit-name", UNIT, "--port", &port.to_string(), "--data-dir"])
                .arg(data).arg("--config").arg(config).output().await.unwrap();
            assert!(output.status.success(), "{}", stderr(&output));
            host
        };
        common::listening(port).await;
        host
    }

    fn start_call(&self) -> String {
        #[cfg(windows)]
        { "/create\n/run\n".to_owned() }

        #[cfg(target_os = "linux")]
        {
            format!("--user start {UNIT}\n")
        }
        #[cfg(target_os = "macos")]
        {
            let domain = format!("gui/{}", nix::unistd::Uid::current());
            let plist = self.root.path().join(format!("home/Library/LaunchAgents/io.github.d-flood.{UNIT}.plist"));
            format!("bootstrap {domain} {}\n", plist.display())
        }
    }

    fn restarted(&self) -> bool {
        let calls = self.calls();
        #[cfg(windows)]
        { calls.matches("/run").count() > 1 }

        #[cfg(target_os = "linux")]
        {
            calls.contains("restart")
        }
        #[cfg(target_os = "macos")]
        {
            calls.contains("kickstart")
        }
    }

    fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut command = common::command(program, self.root.path());
        #[cfg(unix)]
        let path = format!("{}:{}/tests/fake:{}", self.root.path().join("bin").display(), env!("CARGO_MANIFEST_DIR"), env::var("PATH").unwrap());
        #[cfg(windows)]
        let path = {
            let base = command.as_std().get_envs().find_map(|(name, value)| (name == "PATH").then_some(value).flatten()).unwrap();
            let path = env::join_paths(std::iter::once(self.root.path().join("bin")).chain(env::split_paths(base))).unwrap();
            command.env("STAMPEDE_UNIT", UNIT)
                .env("STAMPEDE_FAKE_TASK_ROOT", self.root.path()).env("STAMPEDE_FAKE_TASK_RUN", "1");
            path
        };
        command.env("PATH", path).env("STAMPEDE_RELEASES_URL", &self.releases).env("STAMPEDE_GATE_VERSION", RUNNING).stdin(Stdio::null());
        command
    }

    async fn update(&self, program: impl AsRef<std::ffi::OsStr>, args: &[&str]) -> Output {
        self.command(program).args(["update", "--unit-name", UNIT]).args(args).output().await.unwrap()
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.root.path().join("bin/calls")).unwrap()
    }

    fn progress(&self) -> Option<Value> {
        match fs::read(self.root.path().join("data/update.json")) {
            Ok(bytes) => Some(serde_json::from_slice(&bytes).expect("invalid update.json")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => panic!("cannot read update.json: {error}"),
        }
    }

    async fn version(&self) -> Option<String> {
        let response = reqwest::get(format!("http://127.0.0.1:{}/api/version", self.port)).await.ok()?;
        let body: Value = serde_json::from_slice(&response.bytes().await.ok()?).ok()?;
        Some(body["version"].as_str()?.to_owned())
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            if let Ok(pid) = fs::read_to_string(self.root.path().join("running")) {
                let _ = std::process::Command::new("taskkill").args(["/PID", pid.trim(), "/F"]).output();
            }
            common::reboot(self.root.path());
        }
        #[cfg(unix)]
        let _ = std::process::Command::new("python3")
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/check_cleanup.py"))
            .arg(self.root.path())
            .status();
    }
}

fn stderr(output: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))
}

async fn device(port: u16) -> Socket {
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{port}/ws")).await.unwrap();
    common::control(&mut socket, json!({ "type": "hello", "deviceId": "update-device" })).await;
    common::next_control(&mut socket, "hello").await;
    socket
}

/// The update a Device hears of next once it reaches `state`.
async fn reaches(socket: &mut Socket, state: &str) -> Value {
    timeout(Duration::from_secs(60), async {
        loop {
            let heard = update(socket).await;
            if heard["state"] == state {
                return heard;
            }
        }
    }).await.unwrap_or_else(|_| panic!("no Device heard of an update {state}"))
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
    let server = Server::with_env("stampede-update-", "", vec![("STAMPEDE_RELEASES_URL", root), ("STAMPEDE_GATE_VERSION", RUNNING.into())]).await;
    let mut socket = device(server.port).await;
    let entry = |version: &str| json!({ "version": version, "notes": [format!("Notes for {version}.")] });
    assert_eq!(
        update(&mut socket).await,
        json!({ "kind": "release", "version": "0.3.1", "entries": [entry("0.3.1"), entry("0.2.0")], "endsTerminals": false, "state": "available", "interrupts": [] })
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
    let server = Server::with_env("stampede-update-", "", vec![("STAMPEDE_RELEASES_URL", root), ("STAMPEDE_GATE_VERSION", RUNNING.into())]).await;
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
async fn with_automatic_checks_off_a_manual_check_still_reaches_devices() {
    let (root, requests) = releases(sign(GATE, &manifest())).await;
    let server = Server::with_env("stampede-update-", "update_check = false\n", vec![("STAMPEDE_RELEASES_URL", root), ("STAMPEDE_GATE_VERSION", RUNNING.into())]).await;
    let mut socket = device(server.port).await;
    sleep(Duration::from_secs(2)).await;
    assert_eq!(*requests.lock().unwrap(), Vec::<String>::new());
    let response = reqwest::Client::new().post(format!("http://127.0.0.1:{}/api/update-check", server.port)).send().await.unwrap();
    assert_eq!(response.error_for_status().unwrap().text().await.unwrap(), r#""0.3.1""#);
    assert_eq!(update(&mut socket).await["version"], "0.3.1");
}

async fn shell(port: u16) -> (View, u32) {
    let mut view = View::open(port, "update-device", None).await;
    view.settle(common::shell_prompt).await;
    view.send(common::shell_command("printf 'marker %d\\n' $$; read -r _\r", "Write-Output \"marker $PID\"; [Console]::ReadLine() | Out-Null\r")).await;
    view.settle(|text| marker(text).is_some()).await;
    let pid = marker(&view.text()).unwrap();
    (view, pid)
}

#[tokio::test]
async fn a_signed_newer_release_runs_beside_the_previous_and_keeps_terminals() {
    let host = Host::install(release(1, &newer(), None).await).await;
    let (before, pid) = shell(host.port).await;

    let output = host.update(&host.program, &[]).await;
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(host.version().await.as_deref(), Some("0.3.1"));
    #[cfg(unix)]
    assert!(host.program.with_file_name("stampede.previous").exists());
    #[cfg(windows)]
    {
        let old = host.program.parent().unwrap();
        let new = old.with_file_name("0.3.1");
        for file in ["stampede.exe", "conpty.dll", "OpenConsole.exe", "ConPTY-LICENSE.txt", "Monty-LICENSE.txt"] {
            assert!(new.join(file).is_file(), "missing {file}");
        }
        assert!(old.join("stampede.exe").is_file());
        let link = old.parent().unwrap().parent().unwrap().join("bin/stampede.cmd");
        assert_eq!(fs::read_to_string(link.with_extension("current")).unwrap().trim(), "0.3.1");
    }

    let mut after = View::open(host.port, "update-device", Some(&before.terminal_id)).await;
    after.settle(|text| marker(text).is_some()).await;
    assert!(alive(pid), "the Terminal's shell {pid} ended with the Update");
    #[cfg(windows)]
    {
        after.close().await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        let old = host.program.parent().unwrap();
        while fs::OpenOptions::new().write(true).share_mode(0).open(&host.program).is_err() {
            assert!(tokio::time::Instant::now() < deadline, "old holder did not exit");
            sleep(Duration::from_millis(100)).await;
        }
        let new = old.with_file_name("0.3.1").join("stampede.exe");
        for action in ["stop", "start"] {
            let output = host.command(&new).args([action, "--unit-name", UNIT]).output().await.unwrap();
            assert!(output.status.success(), "{}", stderr(&output));
        }
        common::listening(host.port).await;
        assert!(!old.exists(), "old Release survived startup");
        let output = host.command(&new).args(["uninstall", "--unit-name", UNIT]).output().await.unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        let root = old.parent().unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        while root.exists() {
            assert!(tokio::time::Instant::now() < deadline, "uninstall left program folders: {}", stderr(&output));
            sleep(Duration::from_millis(100)).await;
        }
        assert!(!root.parent().unwrap().join("bin/stampede.cmd").exists());
    }
}

#[cfg(unix)]
async fn update_agent(host: &Host) -> StatusCode {
    let request = json!({ "action": "update", "agents": ["antigravity"] }).to_string();
    let url = format!("http://127.0.0.1:{}/api/toolkit", host.port);
    reqwest::Client::new().post(url).header("Content-Type", "application/json").body(request).send().await.unwrap().status()
}

/// Starts an Agent update that runs until the returned file exists.
#[cfg(unix)]
async fn updating_agent(host: &Host) -> PathBuf {
    let agy = host.root.path().join("bin/agy");
    fs::write(&agy, r#"#!/bin/sh
case "$*" in
    --version) if test -f "$HOME/updated"; then echo 1.5.30; else echo 1.5.27; fi ;;
    update) while ! test -f "$HOME/finish"; do sleep 0.05; done; : > "$HOME/updated" ;;
    *) exit 1 ;;
esac
"#).unwrap();
    fs::set_permissions(&agy, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(update_agent(host).await, StatusCode::OK);
    let url = format!("http://127.0.0.1:{}/api/toolkit", host.port);
    timeout(Duration::from_secs(20), async {
        while !reqwest::get(&url).await.unwrap().text().await.unwrap().contains(r#""phase":"updating""#) { sleep(Duration::from_millis(50)).await; }
    }).await.expect("the Agent update never started");
    host.root.path().join("home/finish")
}

#[tokio::test]
async fn a_device_applies_the_update_it_was_shown_and_not_a_stale_one() {
    let host = Host::install(release(1, &newer(), None).await).await;
    // Waits until the server watches update.json.
    host.version().await;
    let interrupted = json!({ "version": "0.3.1", "state": "downloading" });
    fs::write(host.root.path().join("data/update.json"), interrupted.to_string()).unwrap();
    let mut socket = device(host.port).await;
    let offer = reaches(&mut socket, "refused").await;
    assert_eq!(offer["version"], "0.3.1");

    common::control(&mut socket, json!({ "type": "update.apply", "version": "0.3.0", "endsTerminals": false })).await;
    sleep(Duration::from_secs(2)).await;
    assert_eq!((host.calls(), host.progress()), (host.start_call(), Some(interrupted.clone())));

    #[cfg(unix)]
    let finish = updating_agent(&host).await;
    common::control(&mut socket, json!({ "type": "update.apply", "version": "0.3.1", "endsTerminals": false })).await;
    #[cfg(unix)]
    {
        reaches(&mut socket, "queued").await;
        sleep(Duration::from_secs(1)).await;
        assert_eq!((host.calls(), host.progress()), (host.start_call(), Some(interrupted)), "the restart would cut the Agent update short");
        let hold = host.root.path().join("bin/hold");
        fs::write(&hold, "").unwrap();
        fs::write(finish, "").unwrap();
        reaches(&mut socket, "restarting").await;
        assert_eq!(update_agent(&host).await, StatusCode::CONFLICT, "the restart would lose the queued Agent");
        fs::remove_file(hold).unwrap();
    }
    timeout(Duration::from_secs(60), async {
        while !host.restarted() || host.progress().is_some() { sleep(Duration::from_millis(50)).await; }
    }).await.expect("the Update never finished");
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", host.port)).await.unwrap();
    common::control(&mut socket, json!({ "type": "hello", "deviceId": "update-device" })).await;
    assert_eq!(common::next_control(&mut socket, "hello").await["version"], "0.3.1");
}

#[tokio::test]
async fn an_archive_whose_signature_fails_is_refused_and_leaves_the_host_alone() {
    for (signed, matching_digest, expected) in [
        (Some(b"some other archive".as_slice()), true, "not signed by a trusted key"),
        (None, false, "does not match release.json"),
    ] {
        let host = Host::install(release_with_digest(1, &newer(), signed, matching_digest).await).await;
        let original = fs::read(&host.program).unwrap();
        let mut socket = device(host.port).await;
        assert_eq!(update(&mut socket).await["state"], "available");

        let output = host.update(&host.program, &[]).await;
        assert!(!output.status.success(), "{}", stderr(&output));
        assert_eq!(fs::read(&host.program).unwrap(), original);
        assert_eq!(host.calls(), host.start_call());
        let refused = reaches(&mut socket, "refused").await;
        assert!(refused["failure"].as_str().unwrap().contains(expected), "{refused}");
    }
}

#[tokio::test]
async fn a_release_that_cannot_start_is_replaced_by_the_previous() {
    let host = Host::install(release(1, b"#!/bin/sh\nexit 1\n", None).await).await;
    let original = fs::read(&host.program).unwrap();
    let expire = host.root.path().join("expire");
    let first = host.command(&host.program).env("STAMPEDE_GATE_EXPIRE", &expire)
        .args(["update", "--unit-name", UNIT]).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    timeout(Duration::from_secs(20), async {
        while !host.progress().is_some_and(|progress| progress["state"] == "restarting") { sleep(Duration::from_millis(50)).await; }
    }).await.expect("the Update never restarted the service");
    let second = host.update(env!("CARGO_BIN_EXE_stampede"), &[]).await;
    assert!(stderr(&second).contains("another update or ./rebuild is running"), "{}", stderr(&second));
    fs::write(expire, "").unwrap();

    let output = first.wait_with_output().await.unwrap();
    assert!(!output.status.success(), "{}", stderr(&output));
    assert_eq!(host.version().await.as_deref(), Some(RUNNING));
    assert_eq!(fs::read(&host.program).unwrap(), original);
    #[cfg(windows)]
    assert_eq!(fs::read_to_string(host.program.parent().unwrap().parent().unwrap().parent().unwrap().join("bin/stampede.current")).unwrap().trim(), RUNNING);
    let mut socket = device(host.port).await;
    let restored = reaches(&mut socket, "restored").await;
    assert!(restored["failure"].as_str().unwrap().contains("did not answer"), "{restored}");
}

#[tokio::test]
async fn a_release_that_no_longer_speaks_a_terminals_protocol_ends_it() {
    let host = Host::install(release(8, &newer(), None).await).await;
    let (mut before, pid) = shell(host.port).await;
    let unaccepted = host.update(&host.program, &[]).await;
    assert!(stderr(&unaccepted).contains("--yes"), "{}", stderr(&unaccepted));

    let log = host.root.path().join("typed.log");
    #[cfg(unix)]
    before.send(&format!(
        "\rPATH='{}':\"$PATH\" '{}' update --unit-name {UNIT} --yes > '{}' 2>&1\r",
        host.root.path().join("bin").display(),
        host.program.display(),
        log.display()
    )).await;
    #[cfg(windows)]
    {
        let command = host.command(&host.program);
        let path = command.as_std().get_envs().find_map(|(name, value)| (name == "PATH").then_some(value).flatten()).unwrap();
        let path_file = host.root.path().join("path.txt");
        fs::write(&path_file, path.to_string_lossy().as_bytes()).unwrap();
        let shim = host.program.parent().unwrap().parent().unwrap().parent().unwrap().join("bin/stampede.cmd");
        before.send(&format!("\r$env:PATH = [IO.File]::ReadAllText('{}'); & '{}' update --unit-name {UNIT} --yes > '{}' 2>&1\r", path_file.display(), shim.display(), log.display())).await;
    }
    timeout(Duration::from_secs(60), async {
        while host.version().await.as_deref() != Some("0.3.1") {
            let output = fs::read_to_string(&log).unwrap_or_default();
            assert!(!output.contains("stampede update:"), "{output}");
            sleep(Duration::from_millis(250)).await;
        }
    }).await.unwrap_or_else(|_| panic!("the Update typed in the Terminal never finished: {}", fs::read_to_string(&log).unwrap_or_default()));
    assert!(!alive(pid), "the Terminal's shell {pid} outlived the Update");
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", host.port)).await.unwrap();
    common::control(&mut socket, json!({ "type": "hello", "deviceId": "update-device" })).await;
    let hello = common::next_control(&mut socket, "hello").await;
    let listed = hello["terminals"].as_array().unwrap().iter().find(|terminal| terminal["id"] == *before.terminal_id).cloned();
    assert_eq!(listed.map(|terminal| terminal["state"].clone()), Some(json!("ended")));
    let mut after = View::open(host.port, "update-device", Some(&before.terminal_id)).await;
    after.settle(|text| marker(text) == Some(pid)).await;
}
