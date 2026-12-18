#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(target_os = "macos", path = "macos.rs")]
mod platform;
mod update;

use reqwest::blocking::Client;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tao::{
    event::{Event, StartCause},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
};
use tray_icon::{
    Icon, TrayIcon, TrayIconBuilder,
    menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

use std::{
    collections::HashSet,
    env,
    ffi::OsString,
    fs, io,
    net::{Ipv4Addr, TcpListener},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        mpsc::{self, Sender},
    },
    thread,
    time::{Duration, Instant},
};

const TITLE: &str = "Stampede Work";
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

fn client() -> reqwest::blocking::ClientBuilder {
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(1))
}

fn answers(client: &Client, port: u16) -> bool {
    let Ok(response) = client
        .get(format!("http://127.0.0.1:{port}/api/version"))
        .timeout(Duration::from_secs(1))
        .send()
    else {
        return false;
    };
    if !response.status().is_success() {
        return false;
    }
    response
        .json::<Version>()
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

fn start_host(client: &Client, sender: Sender<Action>) -> Result<(u16, OwnedHost), Error> {
    let probe = |port| answers(client, port);
    if probe(DEFAULT_PORT) {
        return Ok((DEFAULT_PORT, OwnedHost::default()));
    }
    let saved = config_path()?.with_file_name("work-port");
    let previous = fs::read_to_string(&saved)
        .ok()
        .and_then(|value| value.parse::<u16>().ok());
    let bind = |port| TcpListener::bind((Ipv4Addr::LOCALHOST, port));
    let listener = bind(previous.unwrap_or(DEFAULT_PORT))
        .or_else(|_| bind(DEFAULT_PORT))
        .or_else(|_| bind(0))?;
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
    command
        .env("STAMPEDE_WORK_TRAY", "direct")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    drop(listener);
    let mut host = OwnedHost {
        child: Some(command.spawn()?),
        sidecar: None,
    };
    let child = host.child.as_mut().unwrap();
    let pid = child.id();
    let input = child.stdout.take().unwrap();
    let output = child.stdin.take().unwrap();
    thread::spawn(move || update::serve(input, output, sender, pid));
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if let Some(status) = host.child.as_mut().unwrap().try_wait()? {
            return Err(format!("Stampede exited: {status}").into());
        }
        if probe(port) {
            // A Host that never answered may have exited beside another Host's holders.
            fs::write(saved, port.to_string())?;
            host.sidecar = Some(binary);
            if previous.is_none()
                && let Err(error) = platform::set_login(true)
            {
                platform::dialog(&format!("Couldn’t enable Start at login. {error}"), false);
            }
            return Ok((port, host));
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err("Stampede did not start".into())
}

fn browser_url(url: &str, chrome: bool) -> String {
    format!(
        "{url}?install={}",
        if chrome { "chrome" } else { "browser" }
    )
}

fn open(port: u16) -> Result<(), Error> {
    let url = format!("http://127.0.0.1:{port}/");
    // Chromium hashes the manifest URL identifier twice and encodes nibbles as a–p.
    let hash = Sha256::digest(Sha256::digest(url.as_bytes()));
    let id: String = hash[..16]
        .iter()
        .flat_map(|byte| [byte >> 4, byte & 15])
        .map(|n| char::from(b'a' + n))
        .collect();
    platform::open(&url, &id)
}

enum Action {
    Open,
    Start,
    Stop,
    Restart,
    Check,
    Quit,
    Login(bool),
    Install(u32, tempfile::TempDir),
    Exited(u32),
}

enum Status {
    Starting,
    Running,
    Separate,
    Stopped,
    Quit,
}

struct Tray {
    _icon: TrayIcon,
    status: MenuItem,
    start: MenuItem,
    stop: MenuItem,
    restart: MenuItem,
    login: CheckMenuItem,
}

impl Tray {
    fn new() -> Result<Self, Error> {
        let item = |id, text| MenuItem::with_id(id, text, true, None);
        let status = MenuItem::new("Starting Stampede…", false, None);
        let start = item("start", "Start service");
        let stop = item("stop", "Stop service");
        let restart = item("restart", "Restart service");
        let login =
            CheckMenuItem::with_id("login", "Start at login", true, platform::login(), None);
        let menu = Menu::with_items(&[
            &status,
            &item("open", "Open Stampede"),
            &PredefinedMenuItem::separator(),
            &start,
            &stop,
            &restart,
        ])?;
        menu.append_items(&[
            &PredefinedMenuItem::separator(),
            &login,
            &item("check", "Check for updates…"),
            &PredefinedMenuItem::separator(),
            &item("quit", "Quit Stampede Work"),
        ])?;
        let pixels = image::load_from_memory(include_bytes!("../icons/32x32.png"))?.into_rgba8();
        let icon = Icon::from_rgba(pixels.into_raw(), 32, 32)?;
        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip(TITLE)
            .with_icon(icon)
            .build()?;
        let tray = Self {
            _icon: tray,
            status,
            start,
            stop,
            restart,
            login,
        };
        tray.show(Status::Starting);
        Ok(tray)
    }

    fn show(&self, status: Status) {
        self.status.set_text(match status {
            Status::Starting => "Starting Stampede…",
            Status::Running => "Stampede is running",
            Status::Separate => "Using a separate Stampede service",
            Status::Stopped => "Stampede is stopped",
            Status::Quit => return,
        });
        self.start.set_enabled(matches!(status, Status::Stopped));
        self.stop.set_enabled(matches!(status, Status::Running));
        self.restart.set_enabled(matches!(status, Status::Running));
        self.login.set_checked(platform::login());
    }
}

fn manage(
    receiver: mpsc::Receiver<Action>,
    sender: Sender<Action>,
    proxy: EventLoopProxy<Status>,
) -> Result<(), Error> {
    let client = client().build()?;
    let mut service: Option<(u16, OwnedHost)> = None;
    for action in receiver {
        let owned = service
            .as_ref()
            .and_then(|(_, host)| host.child.as_ref())
            .map(Child::id);
        let result = (|| -> Result<bool, Error> {
            let mut package = None;
            let start = matches!(action, Action::Open | Action::Start | Action::Restart);
            let show = matches!(action, Action::Open);
            match action {
                Action::Exited(pid) => {
                    if owned == Some(pid) {
                        if let Some((_, mut host)) = service.take() {
                            host.sidecar = None;
                        }
                        return Err(
                            "Stampede stopped unexpectedly. Choose Start service to try again."
                                .into(),
                        );
                    }
                }
                Action::Login(enable) => platform::set_login(enable)?,
                Action::Check => package = update::from_menu(owned.is_some())?,
                Action::Install(pid, update) if owned == Some(pid) => package = Some(update),
                Action::Install(..) => (),
                Action::Quit | Action::Stop | Action::Restart => {
                    if owned.is_some() {
                        if !platform::dialog(
                            "Stop Stampede? This ends running Chats and Terminals on this Host.",
                            true,
                        ) {
                            return Ok(false);
                        }
                        service = None;
                    }
                    if matches!(action, Action::Quit) {
                        return Ok(true);
                    }
                }
                Action::Start | Action::Open => (),
            }
            if let Some(package) = package {
                drop(service.take());
                if let Err(error) = platform::install(package) {
                    if owned.is_some() {
                        service = Some(start_host(&client, sender.clone())?);
                    }
                    return Err(error);
                }
                return Ok(true);
            }
            if start {
                if service
                    .as_ref()
                    .is_some_and(|(port, host)| host.child.is_none() && !answers(&client, *port))
                {
                    service = None;
                }
                if service.is_none() {
                    let _ = proxy.send_event(Status::Starting);
                    service = Some(start_host(&client, sender.clone())?);
                }
                if show {
                    open(service.as_ref().unwrap().0)?;
                }
            }
            Ok(false)
        })();
        match result {
            Ok(true) => break,
            Err(error) => {
                platform::dialog(&error.to_string(), false);
            }
            _ => (),
        }
        let _ = proxy.send_event(match &service {
            None => Status::Stopped,
            Some((_, host)) if host.child.is_some() => Status::Running,
            _ => Status::Separate,
        });
    }
    Ok(())
}

fn run() -> Result<(), Error> {
    let quiet = env::args_os().any(|arg| arg == "--login");
    let (sender, receiver) = mpsc::channel();
    #[cfg(windows)]
    if !platform::single_instance(sender.clone(), quiet)? {
        return Ok(());
    }
    let events = EventLoopBuilder::<Status>::with_user_event().build();
    #[cfg(target_os = "macos")]
    let events = {
        let mut events = events;
        use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
        events.set_activation_policy(ActivationPolicy::Accessory);
        events
    };
    let proxy = events.create_proxy();
    let worker = sender.clone();
    let menu = sender.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |event| {
        let _ = menu.send(match event.id.as_ref() {
            "open" => Action::Open,
            "start" => Action::Start,
            "stop" => Action::Stop,
            "restart" => Action::Restart,
            "login" => Action::Login(!platform::login()),
            "check" => Action::Check,
            "quit" => Action::Quit,
            _ => return,
        });
    })));
    let mut tray = None;
    let mut start = Some((receiver, worker, proxy));
    events.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            Event::NewEvents(StartCause::Init) => {
                match Tray::new() {
                    Ok(icon) => tray = Some(icon),
                    Err(error) => {
                        platform::dialog(&error.to_string(), false);
                        *flow = ControlFlow::Exit;
                        return;
                    }
                }
                let (receiver, worker, proxy) = start.take().unwrap();
                thread::spawn(move || {
                    if let Err(error) = manage(receiver, worker, proxy.clone()) {
                        platform::dialog(&error.to_string(), false);
                    }
                    let _ = proxy.send_event(Status::Quit);
                });
                let _ = sender.send(if quiet { Action::Start } else { Action::Open });
            }
            Event::Reopen { .. } => {
                let _ = sender.send(Action::Open);
            }
            Event::UserEvent(Status::Quit) => *flow = ControlFlow::Exit,
            Event::UserEvent(status) => tray.as_ref().unwrap().show(status),
            _ => (),
        }
    });
}

fn main() {
    if let Err(error) = run() {
        platform::dialog(&error.to_string(), false);
    }
}
