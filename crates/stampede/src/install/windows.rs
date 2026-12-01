use super::*;
use base64ct::{Base64, Encoding};
use std::{net::TcpListener, os::windows::process::CommandExt};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

pub(super) const TAILSCALE_URL: &str = "https://tailscale.com/download/windows";

pub(super) fn command(program: &str) -> Command {
    let mut command = Command::new(crate::programs::resolve(program, None));
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

pub(super) fn available(program: &str) -> bool { crate::programs::resolve(program, None).is_file() }

fn account() -> io::Result<String> {
    crate::ipc::user_sid()
}

fn task_name(name: &str) -> io::Result<String> {
    Ok(format!("{name}-{}", account()?))
}

fn scheduler(name: &str, verb: &str, extra: &[&str]) -> io::Result<()> {
    run(&[&["schtasks", verb, "/TN", &task_name(name)?], extra].concat())
}

fn query(name: &str, extra: &[&str]) -> io::Result<String> {
    let output = command("schtasks").args(["/Query", "/TN", &task_name(name)?]).args(extra).output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!("schtasks /Query: {}", String::from_utf8_lossy(&output.stderr))));
    }
    let bytes = &output.stdout;
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.get(1) == Some(&0) {
        let bytes = bytes.strip_prefix(&[0xff, 0xfe]).unwrap_or(bytes);
        Ok(String::from_utf16_lossy(&bytes.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect::<Vec<_>>()))
    } else {
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }
}

pub fn installed(name: &str) -> io::Result<Installed> {
    let xml = query(name, &["/XML"])?;
    let marker = xml.split_once("<Description>X-Stampede:").and_then(|(_, rest)| rest.split_once("</Description>"))
        .map(|(marker, _)| marker).ok_or_else(|| io::Error::other("Task was not installed by Stampede"))?;
    let json = Base64::decode_vec(marker).map_err(io::Error::other)?;
    serde_json::from_slice(&json).map_err(io::Error::other)
}

fn xml(value: &str) -> String {
    value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

fn next_port(default: u16, busy: impl Fn(u16) -> bool) -> io::Result<u16> {
    (default..=u16::MAX).find(|port| !busy(*port)).ok_or_else(|| io::Error::other("No free port"))
}

fn serve_status() -> Value {
    command("tailscale").args(["serve", "status", "--json"]).output().ok()
        .filter(|output| output.status.success())
        .and_then(|output| serde_json::from_slice(&output.stdout).ok()).unwrap_or_default()
}

fn https_busy(status: &Value, port: u16) -> bool {
    std::iter::once(status).chain(status["Foreground"].as_object().into_iter().flat_map(|configs| configs.values()))
        .any(|config| config["TCP"].get(port.to_string()).is_some()
            || config["Web"].as_object().is_some_and(|web| web.keys().any(|name| name.ends_with(&format!(":{port}")))))
}

pub fn install(args: InstallArgs) -> io::Result<()> {
    let previous = installed(&args.unit_name).ok();
    let previous_running = previous.is_some() && service_running(&args.unit_name);
    let port = match args.port {
        Some(port) => port,
        None => next_port(previous.as_ref().map_or(4580, |task| task.port), |port| {
            !(previous_running && previous.as_ref().is_some_and(|task| task.port == port)) && TcpListener::bind(("127.0.0.1", port)).is_err()
        })?,
    };
    if args.port.is_none() && port != 4580 { println!("Using port {port} instead of 4580"); }
    let https_port = if args.local_only { 0 } else if let Some(port) = args.https_port { port } else {
        let status = serve_status();
        next_port(previous.as_ref().filter(|task| task.https_port != 0).map_or(8443, |task| task.https_port),
            |port| https_busy(&status, port) && !crate::addresses::proxied(&status, previous.as_ref().map_or(0, |task| task.port))
                .any(|name| name.ends_with(&format!(":{port}"))))?
    };
    if args.https_port.is_none() && https_port != 0 && https_port != 8443 { println!("Using HTTPS port {https_port} instead of 8443"); }
    let task = Installed {
        port, https_port,
        data_dir: std::path::absolute(args.data_dir.unwrap_or_else(crate::data_dir))?,
        config: std::path::absolute(args.config.unwrap_or_else(crate::dirs::config_file))?,
        program: env::current_exe()?,
    };
    let account = xml(&account()?);
    let metadata = Base64::encode_string(&serde_json::to_vec(&task)?);
    let quote_path = |path: &Path| {
        let text = path.to_string_lossy();
        format!("\"{text}{}\"", "\\".repeat(text.chars().rev().take_while(|ch| *ch == '\\').count()))
    };
    let arguments = format!("serve --login-task --port {port} --data-dir {} --config {}", quote_path(&task.data_dir), quote_path(&task.config));
    let content = format!(r#"<?xml version="1.0" encoding="UTF-8"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>X-Stampede:{metadata}</Description></RegistrationInfo>
  <Triggers><LogonTrigger><UserId>{account}</UserId></LogonTrigger></Triggers>
  <Principals><Principal id="User"><UserId>{account}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <RestartOnFailure><Interval>PT1M</Interval><Count>255</Count></RestartOnFailure>
  </Settings>
  <Actions Context="User"><Exec><Command>{}</Command><Arguments>{}</Arguments></Exec></Actions>
</Task>
"#, xml(&task.program.to_string_lossy()), xml(&arguments));
    let target = task.address();
    let https = format!("--https={https_port}");
    let serve = ["tailscale", "serve", "--bg", &https, &target];
    if args.dry_run {
        println!("{content}\nschtasks /Create /TN \"{}\" /XML <task.xml> /F\nschtasks /Run /TN \"{}\"", task_name(&args.unit_name)?, task_name(&args.unit_name)?);
        if https_port != 0 { println!("{}", serve.join(" ")); }
        return Ok(());
    }
    if let Some(previous) = &previous {
        if previous_running { scheduler(&args.unit_name, "/End", &[])?; }
        if previous.https_port != 0 && previous.https_port != https_port && available("tailscale") && serving(previous)? {
            run(&["tailscale", "serve", &format!("--https={}", previous.https_port), "off"])?;
        }
    }
    let mut file = tempfile::NamedTempFile::new()?;
    use std::io::Write;
    file.write_all(content.as_bytes())?;
    scheduler(&args.unit_name, "/Create", &["/XML", &file.path().to_string_lossy(), "/F"])?;
    scheduler(&args.unit_name, "/Run", &[])?;
    let tailnet = https_port != 0 && available("tailscale")
        && attempt(&serve, &format!("{} (in an administrator terminal if required by Tailscale)", serve.join(" ")));
    println!("Local: {target}");
    if tailnet { print_tailnet_address(https_port); }
    toolkit_report();
    Ok(())
}

pub fn start(args: ServiceArgs) -> io::Result<()> {
    installed(&args.unit_name)?;
    scheduler(&args.unit_name, "/Run", &[])
}

pub fn stop(args: ServiceArgs) -> io::Result<()> {
    installed(&args.unit_name)?;
    scheduler(&args.unit_name, "/End", &[])
}

pub(super) fn service_running(name: &str) -> bool {
    let Ok(name) = task_name(name) else { return false };
    command("powershell.exe").args(["-NoProfile", "-NonInteractive", "-Command",
        "$s=New-Object -ComObject Schedule.Service; $s.Connect(); if ($s.GetFolder('\\').GetTask($env:STAMPEDE_TASK_NAME).State -eq 4) { exit 0 }; exit 1"])
        .env("STAMPEDE_TASK_NAME", name).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .status().is_ok_and(|status| status.success())
}

pub fn uninstall(args: UninstallArgs) -> io::Result<()> {
    let task = installed(&args.unit_name)?;
    if task.https_port != 0 && available("tailscale") && serving(&task)? {
        run(&["tailscale", "serve", &format!("--https={}", task.https_port), "off"])?;
    }
    stop(ServiceArgs { unit_name: args.unit_name.clone() })?;
    scheduler(&args.unit_name, "/Delete", &["/F"])?;
    if args.purge {
        remove_dir(&task.data_dir)?;
        remove_dir(&crate::dirs::config_dir())?;
    }
    Ok(())
}

pub(super) fn open(address: &str) -> io::Result<()> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    let address: Vec<u16> = address.encode_utf16().chain([0]).collect();
    let result = unsafe { ShellExecuteW(std::ptr::null_mut(), std::ptr::null(), address.as_ptr(), std::ptr::null(), std::ptr::null(), 1) };
    if result as isize > 32 { Ok(()) } else { Err(io::Error::other(format!("Cannot open Stampede: {}", result as isize))) }
}

pub(super) fn toolkit_report() {
    for (name, program, install) in [
        ("Git for Windows", "git".to_owned(), "winget install --id Git.Git -e --source winget"),
        ("GitHub CLI", "gh".to_owned(), "winget install --id GitHub.cli --source winget"),
        ("Claude Code", "claude".to_owned(), "irm https://claude.ai/install.ps1 | iex"),
        ("Codex", "codex".to_owned(), "npm install -g @openai/codex"),
        ("GitHub Copilot", env::var("COPILOT_CLI_PATH").unwrap_or_else(|_| "copilot".into()), "winget install GitHub.Copilot"),
        ("Google Antigravity", env::var("AGY_CLI_PATH").unwrap_or_else(|_| "agy".into()), "irm https://antigravity.google/cli/install.ps1 | iex"),
    ] {
        if !available(&program) { println!("Missing: {name}; install with: {install}"); }
    }
    if !available("tailscale") {
        println!("Optional, for phones and other computers: install Tailscale ({TAILSCALE_URL}), then rerun stampede install");
    }
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD};
    let key: Vec<u16> = r"SYSTEM\CurrentControlSet\Control\FileSystem".encode_utf16().chain([0]).collect();
    let value: Vec<u16> = "LongPathsEnabled".encode_utf16().chain([0]).collect();
    let mut enabled = 0u32;
    let mut len = size_of::<u32>() as u32;
    let result = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), RRF_RT_REG_DWORD,
        std::ptr::null_mut(), (&mut enabled as *mut u32).cast(), &mut len) };
    if result != 0 || enabled != 1 {
        println!("Warning: Windows long paths are disabled; deep worktrees can fail. Turning on LongPathsEnabled requires an administrator.");
    }
}

pub(crate) async fn restart(unit: &str, end: Option<impl FnOnce()>) -> Result<(), String> {
    stop(ServiceArgs { unit_name: unit.into() }).map_err(|error| error.to_string())?;
    if let Some(end) = end { end(); }
    start_restored(unit).await
}
pub(crate) async fn stop_for_restore(unit: &str) { let _ = stop(ServiceArgs { unit_name: unit.into() }); }
pub(crate) async fn start_restored(unit: &str) -> Result<(), String> { start(ServiceArgs { unit_name: unit.into() }).map_err(|error| error.to_string()) }
pub(crate) fn swap(_: &Path, _: &Path, _: &[u8]) -> io::Result<()> { Err(crate::windows_unsupported("Update")) }
pub(crate) fn restore_program(_: &Path, _: &Path) -> io::Result<()> { Err(crate::windows_unsupported("Update")) }

pub(crate) fn prepare_login_task() -> io::Result<()> {
    #[repr(C)]
    struct Options { mode: i32, use_show_window: i32, show_window: u16 }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AllocConsoleWithOptions(options: *const Options, result: *mut i32) -> i32;
    }
    // Give console children somewhere to attach without opening a window.
    let options = Options { mode: 2, use_show_window: 0, show_window: 0 };
    let result = unsafe { AllocConsoleWithOptions(&options, std::ptr::null_mut()) };
    if result < 0 { Err(io::Error::other(format!("Cannot allocate the service's windowless console: {result:#x}"))) } else { Ok(()) }
}
