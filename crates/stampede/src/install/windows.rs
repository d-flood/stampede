use super::*;
use base64ct::{Base64, Encoding};
use std::{net::TcpListener, os::windows::process::CommandExt};
use windows_sys::Win32::{Foundation::ERROR_ACCESS_DENIED, System::Threading::{CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW}};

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

fn task_xml(task: &Installed) -> io::Result<String> {
    let account = xml(&account()?);
    let metadata = Base64::encode_string(&serde_json::to_vec(&task)?);
    let quote_path = |path: &Path| {
        let text = path.to_string_lossy();
        format!("\"{text}{}\"", "\\".repeat(text.chars().rev().take_while(|ch| *ch == '\\').count()))
    };
    let arguments = format!("serve --login-task --port {} --data-dir {} --config {}", task.port, quote_path(&task.data_dir), quote_path(&task.config));
    Ok(format!(r#"<?xml version="1.0" encoding="UTF-16"?>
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
"#, xml(&task.program.to_string_lossy()), xml(&arguments)))
}

fn register(unit: &str, task: &Installed) -> io::Result<()> {
    use std::io::Write;
    let mut file = tempfile::NamedTempFile::new()?;
    // schtasks reads its XML as UTF-16 and refuses to switch to any other declared encoding.
    let bytes: Vec<u8> = std::iter::once(0xFEFF).chain(task_xml(task)?.encode_utf16()).flat_map(u16::to_le_bytes).collect();
    file.write_all(&bytes)?;
    // Close the file first: schtasks cannot read it while this handle is open.
    let path = file.into_temp_path();
    scheduler(unit, "/Create", &["/XML", &path.to_string_lossy(), "/F"])
}

fn managed(program: &Path) -> bool {
    program.parent().is_some_and(|folder| {
        folder.parent() == Some(crate::dirs::program_dir().as_path())
            && folder.file_name().and_then(|name| name.to_str()).is_some_and(|name| semver::Version::parse(name).is_ok())
    })
}

fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let mut staged = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    staged.write_all(bytes)?;
    staged.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn point_command(program: &Path) -> io::Result<()> {
    let link = crate::dirs::program_link();
    fs::create_dir_all(link.parent().unwrap())?;
    let current = link.with_extension("current");
    if !managed(program) {
        return Err(io::Error::other("Stampede must be installed in a versioned program folder"));
    }
    let version = program.parent().unwrap().file_name().unwrap().to_string_lossy();
    // `(goto)` leaves the batch before Stampede runs, so cmd never rereads a shim that uninstall deleted.
    let shim = b"@echo off\r\nsetlocal DisableDelayedExpansion\r\nset \"stampede_version=\"\r\nset /p \"stampede_version=\"<\"%~dp0stampede.current\"\r\nif not defined stampede_version exit /b 1\r\n(goto) 2>nul & \"%~dp0..\\program\\%stampede_version%\\stampede.exe\" %*\r\n";
    atomic_write(&current, format!("{version}\r\n").as_bytes())?;
    if fs::read(&link).as_deref().ok() != Some(shim.as_slice()) {
        atomic_write(&link, shim)?;
    }
    Ok(())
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
    let content = task_xml(&task)?;
    let target = task.address();
    let https = format!("--https={https_port}");
    let serve = ["tailscale", "serve", "--bg", &https, &target];
    if args.dry_run {
        println!("{content}\nschtasks /Create /TN \"{}\" /XML <task.xml> /F\nschtasks /Run /TN \"{}\"", task_name(&args.unit_name)?, task_name(&args.unit_name)?);
        if https_port != 0 { println!("{}", serve.join(" ")); }
        return Ok(());
    }
    if let Some(previous) = &previous {
        if previous_running {
            scheduler(&args.unit_name, "/End", &[])?;
            wait_stopped(&args.unit_name);
        }
        if previous.https_port != 0 && previous.https_port != https_port && available("tailscale") && serving(previous)? {
            run(&["tailscale", "serve", &format!("--https={}", previous.https_port), "off"])?;
        }
    }
    register(&args.unit_name, &task)?;
    if managed(&task.program) { point_command(&task.program)?; }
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

/// Waits for an ended task to leave Running, since IgnoreNew drops a /Run issued before then.
fn wait_stopped(name: &str) {
    let deadline = std::time::Instant::now() + SERVICE_TIMEOUT;
    while service_running(name) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
    }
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
    if managed(&task.program) {
        let holders = crate::processes::holders(&task.data_dir);
        let script = r#"
                Wait-Process -Id $env:STAMPEDE_UNINSTALL_PID -ErrorAction SilentlyContinue
                $ErrorActionPreference = 'Stop'
                function Remove-Retrying($path) {
                    for ($i = 0; $i -lt 60; $i++) {
                        try {
                            if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path -Recurse -Force }
                            return
                        } catch {
                            if ($i -eq 59) { throw }
                            Start-Sleep -Milliseconds 500
                        }
                    }
                }
                Remove-Retrying $env:STAMPEDE_UNINSTALL_PROGRAM
                if ($env:STAMPEDE_UNINSTALL_PURGE) {
                    Remove-Retrying $env:STAMPEDE_UNINSTALL_DATA
                    Remove-Retrying $env:STAMPEDE_UNINSTALL_CONFIG
                }
            "#;
        let encoded = Base64::encode_string(&script.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>());
        let mut cleanup = command("powershell.exe");
        cleanup.args(["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded])
            .env("STAMPEDE_UNINSTALL_PID", std::process::id().to_string())
            .env("STAMPEDE_UNINSTALL_PROGRAM", crate::dirs::program_dir())
            .env("STAMPEDE_UNINSTALL_DATA", &task.data_dir)
            .env("STAMPEDE_UNINSTALL_CONFIG", crate::dirs::config_dir())
            .env("STAMPEDE_UNINSTALL_PURGE", if args.purge { "1" } else { "" })
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::inherit())
            // Run from a Terminal, this process dies with the holders it ends; the cleanup must not.
            .creation_flags(CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB);
        match cleanup.spawn() {
            Err(error) if error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => { cleanup.creation_flags(CREATE_NO_WINDOW).spawn()?; }
            result => { result?; }
        }
        let link = crate::dirs::program_link();
        fs::remove_file(&link).or_else(ignore_missing)?;
        fs::remove_file(link.with_extension("current")).or_else(ignore_missing)?;
        crate::processes::end_holders(&holders, Duration::from_secs(5));
    } else if args.purge {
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
        ("OpenCode", env::var(crate::chats::opencode::PATH_VARIABLE).unwrap_or_else(|_| "opencode".into()), crate::chats::opencode::INSTALL),
    ] {
        if !available(&program) { println!("Missing: {name}; install with: {install}"); }
        else if name == "OpenCode" && let Some(problem) = crate::chats::opencode::outdated(&crate::programs::resolve(&program, None)) { println!("{problem}"); }
    }
    if !crate::stampede_browser::installed() {
        println!("Optional, for the Stampede browser: install OpenCode Browse with: {}", crate::stampede_browser::INSTALL_COMMAND);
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

pub(crate) async fn restart_update(unit: &str, installed: &Installed, replacement: &Path, end: Option<impl FnOnce()>) -> Result<(), String> {
    stop(ServiceArgs { unit_name: unit.into() }).map_err(|error| error.to_string())?;
    let deadline = tokio::time::Instant::now() + SERVICE_TIMEOUT;
    while tokio::net::TcpStream::connect(("127.0.0.1", installed.port)).await.is_ok() {
        if tokio::time::Instant::now() >= deadline { return Err("the previous Host did not stop".into()); }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    wait_stopped(unit);
    if let Some(end) = end { end(); }
    let task = Installed { program: replacement.to_owned(), ..installed.clone() };
    register(unit, &task).map_err(|error| error.to_string())?;
    point_command(&task.program).map_err(|error| error.to_string())?;
    start_restored(unit).await
}

pub(crate) async fn stop_for_restore(unit: &str) {
    let _ = stop(ServiceArgs { unit_name: unit.into() });
    wait_stopped(unit);
}
pub(crate) async fn start_restored(unit: &str) -> Result<(), String> { start(ServiceArgs { unit_name: unit.into() }).map_err(|error| error.to_string()) }

pub(crate) type UpdateFiles = std::collections::HashMap<String, Vec<u8>>;
const FILES: [&str; 4] = ["stampede.exe", "conpty.dll", "OpenConsole.exe", "ConPTY-LICENSE.txt"];

pub(crate) fn update_files(name: &str, archive: &[u8], signature: &[u8], sha256: &str) -> Result<UpdateFiles, String> {
    use std::io::Read;
    crate::release::verify_archive(name, archive, signature, sha256)?;
    let mut files = UpdateFiles::new();
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    let error = |error: io::Error| format!("cannot unpack {name}: {error}");
    for entry in archive.entries().map_err(error)? {
        let mut entry = entry.map_err(error)?;
        let path = entry.path().map_err(error)?;
        let Some(file) = FILES.iter().find(|file| path.as_os_str() == **file) else { continue };
        if !entry.header().entry_type().is_file() || files.contains_key(*file) {
            return Err(format!("invalid archive entry {file}"));
        }
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).map_err(error)?;
        files.insert((*file).to_owned(), bytes);
    }
    if files.len() != FILES.len() { return Err(format!("{name} is missing Windows Release files")); }
    Ok(files)
}

pub(crate) fn update_lock(_: &Path) -> PathBuf { crate::dirs::program_dir().join("rebuild.lock") }

fn remove_release(folder: &Path) -> io::Result<()> {
    // Do not touch the dependencies while a holder still runs this program.
    fs::remove_file(folder.join("stampede.exe")).or_else(ignore_missing)?;
    remove_dir(folder)
}

pub(crate) fn swap(installed: &Installed, version: &str, new: &UpdateFiles) -> io::Result<PathBuf> {
    if !managed(&installed.program) {
        return Err(io::Error::other("Stampede must be installed in a versioned program folder"));
    }
    let root = crate::dirs::program_dir();
    let folder = root.join(version);
    if folder.exists() { remove_release(&folder)?; }
    let staged = tempfile::tempdir_in(&root)?;
    for (file, bytes) in new { fs::write(staged.path().join(file), bytes)?; }
    fs::rename(staged.path(), &folder)?;
    Ok(folder.join("stampede.exe"))
}

pub(crate) fn restore_program(unit: &str, installed: &Installed, _: &Path) -> io::Result<()> {
    register(unit, installed)?;
    point_command(&installed.program)
}

fn clean_releases() {
    let program = crate::program_path();
    if !managed(program) { return; }
    // The updater retains the previous Release until the new Host answers.
    let Ok(lock) = fs::OpenOptions::new().create(true).write(true).truncate(false).open(update_lock(program)) else { return };
    if lock.try_lock().is_err() { return; }
    let Ok(folders) = fs::read_dir(crate::dirs::program_dir()) else { return };
    for folder in folders.flatten().map(|entry| entry.path()) {
        let candidate = folder.join("stampede.exe");
        if candidate != program && managed(&candidate) && folder.is_dir() {
            let _ = remove_release(&folder);
        }
    }
}

pub(crate) fn prepare_login_task() -> io::Result<()> {
    clean_releases();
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
