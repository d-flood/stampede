use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use serde_json::Value;

#[derive(clap::Args)]
pub struct InstallArgs {
    /// Skip the desktop tray and disable its login entry
    #[arg(long)]
    pub no_tray: bool,
    /// Select the Work edition
    #[arg(long)]
    pub work: bool,
    #[arg(long)]
    pub dry_run: bool,
    #[arg(long, default_value_t = 4580)]
    #[cfg(unix)]
    pub port: u16,
    #[cfg(windows)]
    #[arg(long)]
    pub port: Option<u16>,
    #[cfg(unix)]
    #[arg(long, default_value_t = 8443)]
    pub https_port: u16,
    #[cfg(windows)]
    #[arg(long)]
    pub https_port: Option<u16>,
    #[arg(long)]
    pub local_only: bool,
    #[arg(long, value_name = "FILE")]
    pub config: Option<PathBuf>,
    #[arg(long, hide = true, default_value = "stampede")]
    pub unit_name: String,
    #[arg(long, hide = true, value_name = "DIR")]
    pub data_dir: Option<PathBuf>,
}

#[derive(clap::Args)]
pub struct UninstallArgs {
    #[arg(long, help = "Also remove Stampede data and configuration")]
    pub purge: bool,
    #[arg(long, hide = true, default_value = "stampede")]
    pub unit_name: String,
}

#[derive(clap::Args)]
pub struct ServiceArgs {
    #[arg(long, hide = true, default_value = "stampede")]
    pub unit_name: String,
}

#[cfg_attr(windows, derive(Clone, serde::Serialize, serde::Deserialize))]
pub struct Installed {
    pub port: u16,
    pub https_port: u16,
    pub data_dir: PathBuf,
    pub config: PathBuf,
    pub program: PathBuf,
    #[cfg(target_os = "linux")]
    added_linger: bool,
}

impl Installed {
    fn address(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

#[cfg(target_os = "linux")]
#[path = "install/systemd.rs"]
mod platform;

#[cfg(target_os = "macos")]
#[path = "install/launchd.rs"]
mod platform;

#[cfg(windows)]
#[path = "install/windows.rs"]
mod platform;
#[cfg(windows)]
pub(crate) use platform::{prepare_login_task, restore_program, swap, restart_update, update_lock, update_files, UpdateFiles};

#[cfg(all(target_os = "linux", test))]
mod launchd;

#[cfg(unix)]
#[path = "install/unix.rs"]
mod shared;
#[cfg(unix)]
use shared::{available, remove_program};
#[cfg(unix)]
pub(crate) use shared::{available_in, find_program};
#[cfg(windows)]
pub(crate) use platform::available_in;
#[cfg(unix)]
pub(crate) use shared::{restore_program, swap, restart_update, update_lock, update_files, UpdateFiles};

pub use platform::installed;
pub(crate) mod tray;
#[cfg(windows)]
pub(crate) mod store;

pub fn install(args: InstallArgs) -> io::Result<()> {
    #[cfg(windows)]
    if crate::dirs::package_dir().is_some() {
        return Err(io::Error::other("Manage Stampede Work in Windows Settings."));
    }
    let desktop = !args.dry_run && args.unit_name == "stampede";
    let skip = args.no_tray;
    if args.work && !args.dry_run {
        let config = args.config.clone().unwrap_or_else(crate::dirs::config_file);
        if let Some(parent) = config.parent() { fs::create_dir_all(parent)?; }
        crate::config::write_edition(&config, crate::config::Edition::Work).map_err(io::Error::other)?;
    }
    platform::install(args)?;
    if desktop {
        tray::configure(skip);
    }
    Ok(())
}

pub fn uninstall(args: UninstallArgs) -> io::Result<()> {
    #[cfg(windows)]
    if crate::dirs::package_dir().is_some() {
        return Err(io::Error::other("Manage Stampede Work in Windows Settings."));
    }
    if args.unit_name == "stampede" { tray::configure(true); }
    platform::uninstall(args)
}

pub fn start(args: ServiceArgs) -> io::Result<()> {
    let unit = args.unit_name.clone();
    platform::start(args)?;
    tray::refresh(&unit);
    Ok(())
}

pub fn stop(args: ServiceArgs) -> io::Result<()> {
    let unit = args.unit_name.clone();
    platform::stop(args)?;
    tray::refresh(&unit);
    Ok(())
}
pub(crate) use platform::{start_restored, stop_for_restore};

const SERVICE_TIMEOUT: Duration = Duration::from_secs(45);
#[cfg(target_os = "macos")]
const ENDING: Duration = Duration::from_secs(5);

fn remove_dir(path: &Path) -> io::Result<()> {
    fs::remove_dir_all(path).or_else(ignore_missing)
}

fn ignore_missing(error: io::Error) -> io::Result<()> {
    if error.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(error) }
}

pub async fn status(args: ServiceArgs) -> io::Result<i32> {
    let installed = installed(&args.unit_name)?;
    let running = platform::service_running(&args.unit_name);
    println!("Service: {}", if running { "running" } else { "stopped" });
    let address = installed.address();
    let version = if running {
        async {
            let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().ok()?;
            let response = client.get(format!("{address}/api/version")).send().await.ok()?.error_for_status().ok()?;
            let body: Value = serde_json::from_slice(&response.bytes().await.ok()?).ok()?;
            Some(body["version"].as_str()?.to_owned())
        }.await
    } else {
        Command::new(&installed.program).arg("--version").output().ok()
            .filter(|output| output.status.success())
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .map(|version| version.trim().strip_prefix("stampede ").unwrap_or(version.trim()).to_owned())
    };
    println!("Version: {}", version.as_deref().unwrap_or("unavailable"));
    println!("Local: {address}");
    if installed.https_port != 0
        && let Some(serve) = crate::addresses::tailscale_status(&["serve", "status", "--json"]).await
    {
        let names = crate::addresses::proxied(&serve, installed.port).collect::<Vec<_>>();
        if !names.is_empty() {
            let status = crate::addresses::tailscale_status(&["status", "--json"]).await;
            let config = crate::config::Config::load(&installed.config).unwrap_or_default();
            let logins = status.as_ref().and_then(crate::addresses::owner).into_iter()
                .chain(config.tailnet_users.iter().map(String::as_str)).collect::<Vec<_>>();
            let logins = if logins.is_empty() { "none".to_owned() } else { logins.join(", ") };
            for name in names {
                println!("Tailnet: https://{name} (logins: {logins})");
            }
        }
    }
    toolkit_report();
    Ok(if running { 0 } else { 3 })
}

pub fn open(args: ServiceArgs) -> io::Result<()> {
    let address = installed(&args.unit_name)?.address();
    #[cfg(unix)]
    if !available(platform::OPENER) {
        println!("{address}");
        return Ok(());
    }
    open_url(&address)
}

pub(crate) fn open_url(address: &str) -> io::Result<()> {
    #[cfg(windows)]
    return platform::open(address);
    #[cfg(unix)]
    run(&[platform::OPENER, address])
}

fn print_tailnet_address(port: u16) {
    let Ok(output) = command("tailscale").args(["status", "--json"]).output() else { return };
    if output.status.success()
        && let Ok(status) = serde_json::from_slice(&output.stdout)
        && let Some(name) = tailnet_name(&status)
    {
        println!("Tailnet: https://{name}:{port}");
    }
}

fn tailnet_name(status: &Value) -> Option<&str> {
    let name = status["Self"]["DNSName"].as_str()?.trim_end_matches('.');
    (!name.is_empty()).then_some(name)
}

#[cfg(unix)]
fn succeeds(command: &[&str]) -> bool {
    self::command(command[0]).args(&command[1..]).stdin(Stdio::null())
        .stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|status| status.success())
}

#[cfg(unix)]
fn toolkit_report() {
    agents_report();
    if !available("gh") {
        println!("Missing: GitHub CLI (gh)");
    } else if !succeeds(&["gh", "auth", "status"]) {
        println!("Log in to GitHub CLI: gh auth login");
    }
    if !crate::stampede_browser::installed() {
        println!("Optional: set up the Stampede browser in Settings → Browser.");
    }
    if !available("tailscale") {
        let url = platform::TAILSCALE_URL;
        println!("Optional, for phones and other computers: install Tailscale ({url}), then rerun stampede install");
    }
}

fn agents_report() {
    let env = std::collections::BTreeMap::new();
    for agent in crate::config::Agent::ALL {
        let entry = crate::toolkit::check(agent, &env);
        let program = crate::toolkit::program(agent, &env);
        if !entry.installed {
            println!("Optional: install {} with: {}", entry.name, crate::toolkit::install_command(agent));
        } else if entry.signed_in == Some(false) {
            println!("Log in to {}: {}", entry.name, [program.as_str()].iter().chain(crate::toolkit::sign_in_arguments(agent)).copied().collect::<Vec<_>>().join(" "));
        } else if agent == crate::config::Agent::Opencode && let Some(problem) = crate::chats::opencode::outdated(&crate::programs::resolve(&program, None)) {
            println!("{problem}");
        }
    }
}

fn serving(installed: &Installed) -> io::Result<bool> {
    let output = command("tailscale").args(["serve", "status", "--json"]).output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!("`tailscale serve status` {}", output.status)));
    }
    let status: Value = serde_json::from_slice(&output.stdout).unwrap_or_default();
    let host = format!(":{}", installed.https_port);
    Ok(crate::addresses::proxied(&status, installed.port).any(|name| name.ends_with(&host)))
}

fn run(command: &[&str]) -> io::Result<()> {
    let status = self::command(command[0]).args(&command[1..]).status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("`{}` {status}", command.join(" "))))
    }
}

fn attempt(command: &[&str], remedy: &str) -> bool {
    run(command)
        .inspect_err(|error| eprintln!("stampede: warning: {error}; to finish, run: {remedy}"))
        .is_ok()
}

#[cfg(unix)]
fn user() -> io::Result<String> {
    env::var("USER").map_err(|_| io::Error::other("USER is not set"))
}

#[cfg(windows)]
use platform::{command, toolkit_report};
#[cfg(unix)]
fn command(program: &str) -> Command { Command::new(program) }
