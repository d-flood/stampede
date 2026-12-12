#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod update;

use std::{
    collections::HashSet,
    env,
    ffi::OsString,
    fs, io,
    net::{Ipv4Addr, TcpListener},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

use eventsource_stream::Eventsource;
use futures_util::StreamExt;
use serde::Deserialize;
use tauri::{
    AppHandle, Manager, RunEvent, Url, WebviewUrl, WebviewWindowBuilder, WindowEvent,
    menu::{Menu, MenuItem},
    tray::TrayIconBuilder,
};
use tauri_plugin_notification::NotificationExt;

const DEFAULT_PORT: u16 = 4580;
type Error = Box<dyn std::error::Error>;

#[derive(Default)]
struct OwnedHost {
    child: Option<Child>,
    sidecar: Option<PathBuf>,
}

impl Drop for OwnedHost {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(sidecar) = &self.sidecar {
            let _ = background(sidecar).arg("end-holders").status();
        }
    }
}

fn background(program: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Version {
    #[serde(rename = "version")]
    _version: semver::Version,
    build_id: String,
    #[serde(rename = "released")]
    _released: bool,
}

fn client() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(1))
}

async fn answers(client: &reqwest::Client, port: u16) -> bool {
    let Ok(response) = client
        .get(format!("http://127.0.0.1:{port}/api/version"))
        .timeout(Duration::from_secs(1))
        .send()
        .await
    else {
        return false;
    };
    if !response.status().is_success() {
        return false;
    }
    response
        .json::<Version>()
        .await
        .is_ok_and(|version| !version.build_id.is_empty())
}

fn config_path() -> io::Result<PathBuf> {
    let home = env::home_dir().ok_or_else(|| io::Error::other("Cannot find home directory"))?;
    #[cfg(target_os = "windows")]
    let config = env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join("AppData/Roaming"))
        .join("stampede");
    #[cfg(not(target_os = "windows"))]
    let config = home.join(".config/stampede");
    Ok(config.join("config.toml"))
}

fn default_edition() -> Result<(), Error> {
    let path = config_path()?;
    let text = match fs::read_to_string(&path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        text => text?,
    };
    let document: toml::Table = toml::from_str(&text)?;
    if !document.contains_key("edition") {
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, format!("edition = \"work\"\n{text}"))?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn login_path() -> Option<OsString> {
    use std::{io::Read, os::unix::ffi::OsStringExt, sync::mpsc};
    let mut shell = Command::new(env::var_os("SHELL")?)
        .args(["-l", "-c", "printf %s \"$PATH\""])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = shell.stdout.take()?;
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut output = Vec::new();
        let _ = stdout.read_to_end(&mut output);
        let _ = sender.send(output);
    });
    let output = receiver.recv_timeout(Duration::from_secs(3));
    let _ = shell.kill();
    let _ = shell.wait();
    let output = output.ok()?;
    // Skips anything the user's profile prints before the PATH.
    let path = output.rsplit(|byte| *byte == b'\n').next()?;
    (!path.is_empty()).then(|| OsString::from_vec(path.to_vec()))
}

fn host_path() -> Option<OsString> {
    #[cfg(target_os = "macos")]
    let path = login_path().or_else(|| env::var_os("PATH"));
    #[cfg(not(target_os = "macos"))]
    let path = env::var_os("PATH");
    let mut paths: Vec<PathBuf> = path.iter().flat_map(env::split_paths).collect();
    paths.extend(env::home_dir().map(|home| home.join(".local").join("bin")));
    let mut seen = HashSet::new();
    paths.retain(|path| seen.insert(path.clone()));
    env::join_paths(paths).ok()
}

fn start_host(client: &reqwest::Client) -> Result<(u16, OwnedHost), Error> {
    let probe = |port| tauri::async_runtime::block_on(answers(client, port));
    if probe(DEFAULT_PORT) {
        return Ok((DEFAULT_PORT, OwnedHost::default()));
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, DEFAULT_PORT))
        .or_else(|_| TcpListener::bind((Ipv4Addr::LOCALHOST, 0)))?;
    let port = listener.local_addr()?.port();
    default_edition()?;

    let binary = env::current_exe()?.with_file_name(if cfg!(windows) {
        "stampede.exe"
    } else {
        "stampede"
    });
    let mut command = background(&binary);
    command.args(["serve", "--port", &port.to_string()]);
    if let Some(path) = host_path() {
        command.env("PATH", path);
    }
    drop(listener);
    let mut host = OwnedHost {
        child: Some(command.spawn()?),
        sidecar: None,
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if let Some(status) = host.child.as_mut().unwrap().try_wait()? {
            return Err(format!("Stampede exited: {status}").into());
        }
        if probe(port) {
            // A Host that never answered may have exited beside another Host's holders.
            host.sidecar = Some(binary);
            return Ok((port, host));
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err("Stampede did not start".into())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Attention {
    chat_id: Option<String>,
    project_id: Option<String>,
    host: Option<String>,
    label: String,
    status: String,
    why: Option<Why>,
}

#[derive(Deserialize)]
struct Why {
    text: String,
}

#[derive(Deserialize)]
struct Call {
    item: Attention,
    title: Option<String>,
    showing: bool,
}

fn open(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn notify(app: &AppHandle, base: &Url, call: Call) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    if call.showing
        && window.is_visible().unwrap_or(false)
        && !window.is_minimized().unwrap_or(false)
    {
        return;
    }
    let item = call.item;
    let Some(chat_id) = item.chat_id else { return };
    let mut url = base.clone();
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("tab", &chat_id);
        if let Some(project) = item.project_id {
            let project = match item.host {
                Some(host) => format!("{project}@{host}"),
                None => project,
            };
            query.append_pair("project", &project);
        }
    }
    let reason = item.why.map(|why| why.text).unwrap_or_else(|| {
        if item.status == "waiting" {
            "Waiting for you"
        } else {
            "Done"
        }
        .to_owned()
    });
    let _ = app
        .notification()
        .builder()
        .title(call.title.unwrap_or(item.label))
        .body(reason)
        .extra("url", url.as_str())
        .show();
}

async fn notifications(app: AppHandle, client: reqwest::Client, base: Url, browser: String) {
    let url = base
        .join(&format!("api/attention/calls/{browser}"))
        .unwrap();
    loop {
        if let Ok(response) = client.get(url.clone()).send().await
            && response.status().is_success()
        {
            let mut events = response.bytes_stream().eventsource();
            while let Some(event) = events.next().await {
                let Ok(event) = event else { break };
                if let Ok(call) = serde_json::from_str::<Call>(&event.data) {
                    notify(&app, &base, call);
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

fn stop_host(app: &AppHandle) {
    if let Some(host) = app.try_state::<Mutex<OwnedHost>>() {
        drop(std::mem::take(&mut *host.lock().unwrap()));
    }
}

fn setup(app: &mut tauri::App) -> Result<(), Error> {
    let client = client().build()?;
    let (port, host) = start_host(&client)?;
    let base = Url::parse(&format!("http://127.0.0.1:{port}/"))?;
    let browser = uuid::Uuid::new_v4().to_string();
    let origin = base.origin().ascii_serialization();
    app.add_capability(
        tauri::ipc::CapabilityBuilder::new("work-update")
            .window("main")
            .local(false)
            .remote(origin.clone())
            .permission("allow-work-update"),
    )?;
    let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(base.clone()))
        .title("Stampede Work")
        .inner_size(1200.0, 800.0)
        .visible(false)
        .initialization_script(format!(
            r#"if (window === window.top && location.origin === {origin:?}) {{
                Object.defineProperty(window, 'stampedeDesktop', {{value: {browser:?}}});
                Object.defineProperty(window, 'stampedeWork', {{value: {{
                    version: "{}",
                    bundled: {},
                    check: () => window.__TAURI_INTERNALS__.invoke('check_work_update'),
                    download: version => window.__TAURI_INTERNALS__.invoke('download_work_update', {{version}}),
                    finish: install => window.__TAURI_INTERNALS__.invoke('finish_work_update', {{install}})
                }}}});
            }}"#,
            app.package_info().version, host.child.is_some()
        ))
        .build()?;
    window.on_window_event({
        let window = window.clone();
        move |event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        }
    });

    let show = MenuItem::with_id(app, "open", "Open Stampede Work", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &quit])?;
    TrayIconBuilder::new()
        .icon(app.default_window_icon().unwrap().clone())
        .tooltip("Stampede Work")
        .menu(&menu)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => open(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .build(app)?;

    let handle = app.handle().clone();
    app.notification().on_action(move |action| {
        if action.action_id() != "tap" {
            return;
        }
        let Some(url) = action
            .notification()
            .and_then(|notification| notification.extra().get("url"))
            .and_then(|url| url.as_str())
            .and_then(|url| Url::parse(url).ok())
        else {
            return;
        };
        if let Some(window) = handle.get_webview_window("main") {
            let _ = window.navigate(url);
            open(&handle);
        }
    })?;
    app.manage(Mutex::new(host));
    open(app.handle());
    tauri::async_runtime::spawn(notifications(app.handle().clone(), client, base, browser));
    Ok(())
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| open(app)))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(update::Pending::default())
        .invoke_handler(tauri::generate_handler![
            update::check_work_update,
            update::download_work_update,
            update::finish_work_update,
        ])
        .setup(setup)
        .build(tauri::generate_context!())
        .expect("cannot start Stampede Work")
        .run(|app, event| {
            if let RunEvent::Exit = event {
                stop_host(app);
            }
            #[cfg(target_os = "macos")]
            if let RunEvent::Reopen { .. } = event {
                open(app);
            }
        });
}
