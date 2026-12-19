use super::{ServiceArgs, installed, platform as service};
use crate::{dirs, ipc};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};
#[cfg(not(target_os = "linux"))]
use tao::{
    event::{Event, StartCause},
    event_loop::{ControlFlow, EventLoopBuilder},
};
use tray_icon::{
    Icon, TrayIcon, TrayIconBuilder,
    menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

#[cfg_attr(windows, path = "tray/windows.rs")]
#[cfg_attr(target_os = "macos", path = "tray/macos.rs")]
#[cfg_attr(target_os = "linux", path = "tray/linux.rs")]
mod platform;

const TITLE: &str = "Stampede";
const UNIT: &str = "stampede";
type Error = Box<dyn std::error::Error>;

fn browser_url(url: &str, chrome: bool) -> String {
    format!("{url}?install={}", if chrome { "chrome" } else { "browser" })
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
    Refresh,
    Reload,
}

enum Status {
    Starting,
    Running,
    Stopped,
    #[cfg(not(target_os = "linux"))]
    Quit,
}

struct Tray {
    _icon: TrayIcon,
    status: MenuItem,
    start: MenuItem,
    stop: MenuItem,
    restart: MenuItem,
    check: MenuItem,
    login: CheckMenuItem,
}

impl Tray {
    fn new() -> Result<Self, Error> {
        let item = |id, text| MenuItem::with_id(id, text, true, None);
        let status = MenuItem::new("Starting Stampede…", false, None);
        let start = item("start", "Start service");
        let stop = item("stop", "Stop service");
        let restart = item("restart", "Restart service");
        let check = item("check", "Check for updates…");
        let login = CheckMenuItem::with_id("login", "Start tray at login", true, platform::login(), None);
        let menu = Menu::with_items(&[
            &status,
            &item("open", "Open Stampede"),
            &PredefinedMenuItem::separator(),
            &start,
            &stop,
            &restart,
        ])?;
        menu.append_items(&[&PredefinedMenuItem::separator(), &login])?;
        if !crate::release::bundled() {
            menu.append(&check)?;
        }
        menu.append_items(&[&PredefinedMenuItem::separator(), &item("quit", "Quit tray")])?;
        let pixels = image::load_from_memory(include_bytes!("../../../../app/icons/32x32.png"))?.into_rgba8();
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
            check,
            login,
        };
        tray.show(Status::Starting);
        Ok(tray)
    }

    fn show(&self, status: Status) {
        self.status.set_text(match status {
            Status::Starting => "Starting Stampede…",
            Status::Running => "Stampede is running",
            Status::Stopped => "Stampede is stopped",
            #[cfg(not(target_os = "linux"))]
            Status::Quit => return,
        });
        self.start.set_enabled(matches!(status, Status::Stopped));
        self.stop.set_enabled(matches!(status, Status::Running));
        self.restart.set_enabled(matches!(status, Status::Running));
        self.check.set_enabled(matches!(status, Status::Running));
        self.login.set_checked(platform::login());
    }
}

pub(super) fn background(program: &Path) -> Command {
    let mut command = Command::new(program);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    command
}

fn local_session() -> bool {
    #[cfg(target_os = "linux")]
    if fs::read_to_string("/proc/sys/kernel/osrelease")
        .is_ok_and(|name| name.to_ascii_lowercase().contains("microsoft"))
    {
        return false;
    }
    ![
        "SSH_CLIENT",
        "SSH_CONNECTION",
        "SSH_TTY",
        "WSL_INTEROP",
        "WSL_DISTRO_NAME",
    ]
    .iter()
    .any(|name| env::var_os(name).is_some())
}

fn socket() -> PathBuf {
    dirs::config_dir().join("tray.sock")
}

fn signal(message: u8) -> bool {
    ipc::connect_blocking(&socket())
        .and_then(|mut stream| stream.write_all(&[message]))
        .is_ok()
}

pub(super) fn refresh(unit: &str) {
    if unit == UNIT {
        signal(b's');
    }
}

pub(crate) fn updated(unit: &str) {
    if unit != UNIT {
        return;
    }
    #[cfg(windows)]
    if platform::login()
        && let Ok(host) = installed(UNIT)
        && let Err(error) = platform::set_login(Some(&host.program))
    {
        eprintln!("Couldn’t update tray login entry. {error}");
    }
    signal(b'r');
}

fn launch(program: &Path, open: bool) -> io::Result<()> {
    let mode = if open { "--open" } else { "--login" };
    #[cfg(windows)]
    {
        let command: Vec<u16> = format!("stampede.exe tray {mode}").encode_utf16().collect();
        crate::processes::create_detached(program, &command)?;
    }
    #[cfg(unix)]
    background(program).args(["tray", mode]).spawn()?;
    Ok(())
}

pub(super) fn configure(skip: bool) {
    if skip {
        signal(b'q');
        if let Err(error) = platform::set_login(None) {
            eprintln!("Couldn’t disable the tray. {error}");
        }
        return;
    }
    if !local_session() || !platform::supported() {
        return;
    }
    let program = crate::program_path();
    if let Err(error) = platform::set_login(Some(program)) {
        eprintln!("Couldn’t enable the tray at login. {error}");
    }
    if let Err(error) = launch(program, false) {
        eprintln!("Couldn’t start the tray. {error}");
    }
}

fn manage(receiver: mpsc::Receiver<Action>, show: impl Fn(Status)) -> Result<(), Error> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()?;
    let args = || ServiceArgs { unit_name: UNIT.into() };
    for action in receiver {
        if matches!(action, Action::Quit) {
            break;
        }
        if matches!(action, Action::Reload) {
            let host = installed(UNIT)?;
            ipc::remove(&socket())?;
            launch(&host.program, false)?;
            break;
        }
        let result = (|| -> Result<(), Error> {
            match action {
                Action::Login(enable) => {
                    let host = installed(UNIT)?;
                    platform::set_login(enable.then_some(host.program.as_path()))?;
                }
                Action::Stop => service::stop(args())?,
                Action::Start | Action::Open | Action::Restart => {
                    let host = installed(UNIT)?;
                    let running = service::service_running(UNIT);
                    if running && matches!(action, Action::Restart) {
                        service::stop(args())?;
                    }
                    if !running || matches!(action, Action::Restart) {
                        show(Status::Starting);
                        service::start(args())?;
                    }
                    if matches!(action, Action::Open) {
                        runtime.block_on(crate::update::answers(host.port, None))?;
                        open(host.port)?;
                    }
                }
                Action::Check => {
                    let host = installed(UNIT)?;
                    let version: Option<String> = runtime.block_on(async {
                        let response = client
                            .post(format!("{}/api/update-check", host.address()))
                            .header("Origin", host.address())
                            .send()
                            .await?
                            .error_for_status()?;
                        Ok::<_, Error>(serde_json::from_slice(&response.bytes().await?)?)
                    })?;
                    let message = version.map_or_else(
                        || "Stampede is up to date.".into(),
                        |version| format!("Stampede {version} is available. Open Settings → General to update."),
                    );
                    platform::dialog(&message);
                }
                _ => (),
            }
            Ok(())
        })();
        if let Err(error) = result {
            platform::dialog(&error.to_string());
        }
        show(if service::service_running(UNIT) {
            Status::Running
        } else {
            Status::Stopped
        });
    }
    Ok(())
}

pub fn run(login: bool, open: bool) -> Result<(), Error> {
    if !local_session() || (!login && !open && !platform::supported()) {
        return Err("No supported desktop tray in this session.".into());
    }
    #[cfg(windows)]
    if login {
        unsafe {
            windows_sys::Win32::System::Console::FreeConsole();
        }
    }
    installed(UNIT)?;
    fs::create_dir_all(dirs::config_dir())?;
    let path = socket();
    let lock = fs::File::options()
        .create(true)
        .write(true)
        .truncate(false)
        .open(path.with_extension("lock"))?;
    lock.lock()?;
    if signal(if open { b'o' } else { b's' }) {
        return Ok(());
    }
    ipc::remove(&path)?;
    let listener = ipc::BlockingListener::bind(&path)?;
    drop(lock);
    let (sender, receiver) = mpsc::channel();
    let control = sender.clone();
    thread::spawn(move || {
        for mut connection in listener.incoming().flatten() {
            let mut request = [0];
            let _ = connection.set_read_timeout(Some(Duration::from_secs(1)));
            if connection.read_exact(&mut request).is_err() {
                continue;
            }
            let action = match request[0] {
                b'o' => Action::Open,
                b'q' => Action::Quit,
                b'r' => Action::Reload,
                _ => Action::Refresh,
            };
            if control.send(action).is_err() || matches!(request[0], b'r' | b'q') {
                break;
            }
        }
    });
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
    sender.send(if open { Action::Open } else { Action::Refresh })?;
    #[cfg(target_os = "linux")]
    {
        let tray = Tray::new()?;
        manage(receiver, |status| tray.show(status))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let events = EventLoopBuilder::<Status>::with_user_event().build();
        #[cfg(target_os = "macos")]
        let events = {
            let mut events = events;
            use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
            events.set_activation_policy(ActivationPolicy::Accessory);
            events
        };
        let proxy = events.create_proxy();
        let mut tray = None;
        let mut start = Some((receiver, proxy));
        events.run(move |event, _, flow| {
            *flow = ControlFlow::Wait;
            match event {
                Event::NewEvents(StartCause::Init) => {
                    match Tray::new() {
                        Ok(icon) => tray = Some(icon),
                        Err(error) => {
                            platform::dialog(&error.to_string());
                            *flow = ControlFlow::Exit;
                            return;
                        }
                    }
                    let (receiver, proxy) = start.take().unwrap();
                    thread::spawn(move || {
                        if let Err(error) = manage(receiver, |status| {
                            let _ = proxy.send_event(status);
                        }) {
                            platform::dialog(&error.to_string());
                        }
                        let _ = proxy.send_event(Status::Quit);
                    });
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
}

#[cfg(not(target_os = "linux"))]
fn install_desktop() -> Result<PathBuf, Error> {
    let source = crate::program_path();
    let root = dirs::program_dir();
    fs::create_dir_all(&root)?;
    #[cfg(target_os = "macos")]
    {
        let link = dirs::program_link();
        let program = root.join("stampede");
        fs::create_dir_all(link.parent().unwrap())?;
        let mut staged = tempfile::NamedTempFile::new_in(&root)?;
        io::copy(&mut fs::File::open(source)?, &mut staged)?;
        staged.as_file().set_permissions(source.metadata()?.permissions())?;
        staged.persist_noclobber(&program)?;
        if let Err(error) = std::os::unix::fs::symlink(&program, &link) {
            fs::remove_file(&program)?;
            return Err(error.into());
        }
        Ok(program)
    }
    #[cfg(windows)]
    {
        let destination = root.join(crate::release::version());
        let staged = tempfile::tempdir_in(&root)?;
        for file in service::FILES {
            fs::copy(source.with_file_name(file), staged.path().join(file))?;
        }
        fs::rename(staged.path(), &destination)?;
        Ok(destination.join("stampede.exe"))
    }
}

#[cfg(not(target_os = "linux"))]
pub fn desktop(login: bool, uninstall: bool) -> Result<(), Error> {
    #[cfg(windows)]
    if dirs::package_dir().is_some() {
        if uninstall {
            return Err("Uninstall Stampede Work in Windows Settings.".into());
        }
        super::store::start()?;
        if !login || platform::login() {
            launch(crate::program_path(), !login)?;
        }
        return Ok(());
    }
    if login {
        return Err("Desktop login requires the Microsoft Store package.".into());
    }
    let marker = dirs::program_dir().join("desktop");
    if uninstall {
        if marker.is_file()
            && let Ok(host) = installed(UNIT)
        {
            let status = background(&host.program).arg("uninstall").status()?;
            if !status.success() {
                return Err("Couldn’t uninstall the Stampede service.".into());
            }
        }
        return Ok(());
    }
    if let Ok(host) = installed(UNIT)
        && host.program.is_file()
    {
        if !background(&host.program).args(["tray", "--help"]).status()?.success() {
            return Err("Run stampede update to enable the tray for your installed Host.".into());
        }
        return Ok(launch(&host.program, true)?);
    }
    let config = dirs::config_file();
    let work = !config.exists()
        || !fs::read_to_string(&config)?
            .parse::<toml::Table>()?
            .contains_key("edition");
    let program = install_desktop()?;
    let mut install = background(&program);
    install.args(["install", "--local-only"]);
    if work {
        install.arg("--work");
    }
    #[cfg(target_os = "macos")]
    if std::net::TcpListener::bind(("127.0.0.1", 4580)).is_err() {
        let port = std::net::TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port();
        install.arg("--port").arg(port.to_string());
    }
    let result = install.stderr(Stdio::piped()).output();
    if !result.as_ref().is_ok_and(|output| output.status.success()) {
        if installed(UNIT).is_err() {
            #[cfg(target_os = "macos")]
            let _ = super::remove_program(&program);
            #[cfg(windows)]
            let _ = super::remove_dir(program.parent().unwrap());
        }
        return Err(format!(
            "Couldn’t install Stampede. {}",
            String::from_utf8_lossy(&result?.stderr)
        )
        .into());
    }
    #[cfg(windows)]
    fs::write(marker, [])?;
    Ok(launch(&program, true)?)
}
