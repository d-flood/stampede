use std::{
    collections::HashMap,
    env, fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use serde_json::Value;

#[derive(clap::Args)]
pub struct InstallArgs {
    #[arg(long)]
    pub dry_run: bool,
    #[arg(long, default_value_t = 4580)]
    pub port: u16,
    #[arg(long, default_value_t = 8443)]
    pub https_port: u16,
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

pub struct Installed {
    pub port: u16,
    pub https_port: u16,
    pub data_dir: PathBuf,
    pub config: PathBuf,
    pub program: PathBuf,
    #[allow(dead_code)]
    added_linger: bool,
}

impl Installed {
    fn address(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

#[cfg(not(target_os = "macos"))]
pub fn install(args: InstallArgs) -> io::Result<()> {
    let user = user()?;
    let path = unit_path(&args.unit_name);
    let lingering = Path::new("/var/lib/systemd/linger").join(&user).exists();
    let kept_linger = lingering && installed(&args.unit_name).is_ok_and(|installed| installed.added_linger);
    let https = format!("--https={}", args.https_port);
    let target = format!("http://127.0.0.1:{}", args.port);
    let linger = ["loginctl", "enable-linger", &user];
    let serve = ["tailscale", "serve", "--bg", &https, &target];
    let commands = [
        &["systemctl", "--user", "daemon-reload"][..],
        &["systemctl", "--user", "enable", "--now", &args.unit_name],
    ];
    if args.dry_run {
        let unit = unit(&args, !lingering || kept_linger)?;
        let dir = path.parent().unwrap().display();
        print!("mkdir -p {dir}\ncat > {} <<'EOF'\n{unit}EOF\n", path.display());
        println!();
        for command in commands.into_iter().chain([&linger[..]]).chain((!args.local_only).then_some(&serve[..])) {
            println!("{}", command.join(" "));
        }
        return Ok(());
    }
    let added_linger = kept_linger || (!lingering && attempt(&linger, &format!("sudo loginctl enable-linger {user}")));
    fs::create_dir_all(path.parent().unwrap())?;
    fs::write(&path, unit(&args, added_linger)?)?;
    commands.iter().try_for_each(|command| run(command))?;
    let tailnet = !args.local_only && available("tailscale")
        && attempt(&serve, &format!("sudo tailscale set --operator={user} && {}", serve.join(" ")));
    println!("Local: {target}");
    if tailnet {
        print_tailnet_address(args.https_port);
    }
    toolkit_report();
    Ok(())
}

#[cfg(target_os = "macos")]
pub fn install(args: InstallArgs) -> io::Result<()> {
    let user = user()?;
    let path = plist_path(&args.unit_name);
    let log = log_path(&args.unit_name);
    let domain = launchd_domain();
    let path_str = path.to_string_lossy().into_owned();
    let https = format!("--https={}", args.https_port);
    let target = format!("http://127.0.0.1:{}", args.port);
    let bootstrap_command = ["launchctl", "bootstrap", &domain, &path_str];
    let serve = ["tailscale", "serve", "--bg", &https, &target];
    if args.dry_run {
        let content = plist(&args)?;
        let dir = path.parent().unwrap().display();
        let logs = log.parent().unwrap().display();
        print!("mkdir -p {dir} {logs}\ncat > {} <<'EOF'\n{content}EOF\n", path.display());
        println!();
        for command in [&bootstrap_command[..]].into_iter().chain((!args.local_only).then_some(&serve[..])) {
            println!("{}", command.join(" "));
        }
        return Ok(());
    }
    fs::create_dir_all(path.parent().unwrap())?;
    fs::create_dir_all(log.parent().unwrap())?;
    fs::write(&path, plist(&args)?)?;
    bootout_if_loaded(&args.unit_name);
    bootstrap(&path)?;
    let tailnet = !args.local_only && available("tailscale")
        && attempt(&serve, &format!("sudo tailscale set --operator={user} && {}", serve.join(" ")));
    println!("Local: {target}");
    if tailnet {
        print_tailnet_address(args.https_port);
    }
    toolkit_report();
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub fn uninstall(args: UninstallArgs) -> io::Result<()> {
    let path = unit_path(&args.unit_name);
    let installed = installed(&args.unit_name)?;
    if installed.https_port != 0 && available("tailscale") && serving(&installed)? {
        run(&["tailscale", "serve", &format!("--https={}", installed.https_port), "off"])?;
    }
    run(&["systemctl", "--user", "disable", "--now", &args.unit_name])?;
    fs::remove_file(&path)?;
    run(&["systemctl", "--user", "daemon-reload"])?;
    if installed.added_linger {
        run(&["loginctl", "disable-linger", &user()?])?;
    }
    remove_program(&installed.program)?;
    if args.purge {
        remove_dir(&installed.data_dir)?;
        remove_dir(&crate::home().join(".config/stampede"))?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub fn uninstall(args: UninstallArgs) -> io::Result<()> {
    let path = plist_path(&args.unit_name);
    let installed = installed(&args.unit_name)?;
    if installed.https_port != 0 && available("tailscale") && serving(&installed)? {
        run(&["tailscale", "serve", &format!("--https={}", installed.https_port), "off"])?;
    }
    bootout_if_loaded(&args.unit_name);
    fs::remove_file(&path).or_else(ignore_missing)?;
    remove_program(&installed.program)?;
    if args.purge {
        remove_dir(&installed.data_dir)?;
        remove_dir(&crate::home().join(".config/stampede"))?;
        fs::remove_file(log_path(&args.unit_name)).or_else(ignore_missing)?;
    }
    Ok(())
}

fn remove_dir(path: &Path) -> io::Result<()> {
    fs::remove_dir_all(path).or_else(ignore_missing)
}

fn remove_program(program: &Path) -> io::Result<()> {
    let directory = crate::home().join(".local/lib/stampede");
    if !directory.is_dir() || directory.is_symlink() {
        return Ok(());
    }
    let directory = directory.canonicalize()?;
    let link = crate::home().join(".local/bin/stampede");
    if let Ok(target) = fs::read_link(&link) {
        let target = link.parent().unwrap().join(target);
        if target.parent().and_then(|path| path.canonicalize().ok()).as_deref() == Some(directory.as_path())
        {
            fs::remove_file(link)?;
        }
    }
    if program.parent().and_then(|path| path.canonicalize().ok()).as_deref() == Some(directory.as_path()) {
        fs::remove_file(program).or_else(ignore_missing)?;
        let mut previous = program.as_os_str().to_owned();
        previous.push(".previous");
        fs::remove_file(Path::new(&previous)).or_else(ignore_missing)?;
    }
    Ok(())
}

fn ignore_missing(error: io::Error) -> io::Result<()> {
    if error.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(error) }
}

#[cfg(not(target_os = "macos"))]
pub fn start(args: ServiceArgs) -> io::Result<()> {
    run(&["systemctl", "--user", "start", &args.unit_name])
}

#[cfg(target_os = "macos")]
pub fn start(args: ServiceArgs) -> io::Result<()> {
    let path = plist_path(&args.unit_name);
    let _ = installed(&args.unit_name)?;
    let service = launchd_service(&args.unit_name);
    if succeeds(&["launchctl", "print", &service]) {
        run(&["launchctl", "kickstart", &service])
    } else {
        bootstrap(&path)
    }
}

#[cfg(not(target_os = "macos"))]
pub fn stop(args: ServiceArgs) -> io::Result<()> {
    run(&["systemctl", "--user", "stop", &args.unit_name])
}

#[cfg(target_os = "macos")]
pub fn stop(args: ServiceArgs) -> io::Result<()> {
    let _ = installed(&args.unit_name)?;
    bootout_if_loaded(&args.unit_name);
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn service_running(name: &str) -> bool {
    succeeds(&["systemctl", "--user", "is-active", "--quiet", name])
}

#[cfg(target_os = "macos")]
fn service_running(name: &str) -> bool {
    let service = launchd_service(name);
    Command::new("launchctl")
        .args(["print", &service])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())
        .is_some_and(|output| String::from_utf8_lossy(&output.stdout).lines().any(|line| line.trim() == "state = running"))
}

pub async fn status(args: ServiceArgs) -> io::Result<i32> {
    let installed = installed(&args.unit_name)?;
    let running = service_running(&args.unit_name);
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
    let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    if available(opener) {
        run(&[opener, &address])
    } else {
        println!("{address}");
        Ok(())
    }
}

fn print_tailnet_address(port: u16) {
    let Ok(output) = Command::new("tailscale").args(["status", "--json"]).output() else { return };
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

fn available(command: &str) -> bool {
    use nix::unistd::{access, AccessFlags};
    let executable = |path: &Path| path.is_file() && access(path, AccessFlags::X_OK).is_ok();
    let path = Path::new(command);
    if command.contains('/') {
        executable(path)
    } else {
        env::var_os("PATH").is_some_and(|paths| env::split_paths(&paths).any(|dir| executable(&dir.join(path))))
    }
}

fn succeeds(command: &[&str]) -> bool {
    Command::new(command[0]).args(&command[1..]).stdin(Stdio::null())
        .stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|status| status.success())
}

fn toolkit_report() {
    if !available("claude") {
        println!("Optional: install Claude Code with: curl -fsSL https://claude.ai/install.sh | bash");
    } else {
        let config = env::var_os("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty()).map(PathBuf::from)
            .unwrap_or_else(|| crate::home().join(".claude"));
        if !config.join(".credentials.json").exists() && !env::var_os("ANTHROPIC_API_KEY").is_some_and(|key| !key.is_empty()) {
            println!("Log in to Claude Code: run claude, then /login");
        }
    }
    if !available("codex") {
        println!("Optional: install Codex with: npm install --global --prefix ~/.local @openai/codex");
    } else if !succeeds(&["codex", "login", "status"]) {
        println!("Log in to Codex: codex login");
    }
    for (name, variable, command) in [("GitHub Copilot", "COPILOT_CLI_PATH", "copilot"), ("Google Antigravity", "AGY_CLI_PATH", "agy")] {
        if !available(&env::var(variable).unwrap_or_else(|_| command.to_owned())) {
            println!("Missing: {name} ({command})");
        }
    }
    if !available("gh") {
        println!("Missing: GitHub CLI (gh)");
    } else if !succeeds(&["gh", "auth", "status"]) {
        println!("Log in to GitHub CLI: gh auth login");
    }
    if !available("tailscale") {
        let url = if cfg!(target_os = "macos") { "https://tailscale.com/download/macos" } else { "https://tailscale.com/download/linux" };
        println!("Optional, for phones and other computers: install Tailscale ({url}), then rerun stampede install");
    }
}

#[cfg(not(target_os = "macos"))]
fn unit(args: &InstallArgs, added_linger: bool) -> io::Result<String> {
    let mut exec = format!("{} serve --port {}", argument(&env::current_exe()?.to_string_lossy()), args.port);
    if let Some(dir) = &args.data_dir {
        exec += &format!(" --data-dir {}", argument(&std::path::absolute(dir)?.to_string_lossy()));
    }
    if let Some(config) = &args.config {
        exec += &format!(" --config {}", argument(&std::path::absolute(config)?.to_string_lossy()));
    }
    let data_dir = std::path::absolute(args.data_dir.clone().unwrap_or_else(crate::data_dir))?;
    let config = std::path::absolute(args.config.clone().unwrap_or_else(|| crate::home().join(".config/stampede/config.toml")))?;
    let path = quoted(&format!("PATH={}", env::var("PATH").unwrap_or_default()));
    Ok(format!(
        "[Unit]
Description=Stampede

[Service]
ExecStart={exec}
Environment={path}
Environment=STAMPEDE_UNIT={}
Restart=on-failure
KillMode=process

[Install]
WantedBy=default.target

[X-Stampede]
Port={}
HttpsPort={}
AddedLinger={}
DataDir={}
Config={}
",
        args.unit_name,
        args.port,
        if args.local_only { 0 } else { args.https_port },
        if added_linger { "yes" } else { "no" },
        data_dir.display(),
        config.display(),
    ))
}

#[cfg(not(target_os = "macos"))]
fn quoted(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%").replace('\n', "\\n").replace('\r', "\\r"))
}

#[cfg(not(target_os = "macos"))]
fn argument(value: &str) -> String {
    quoted(&value.replace('$', "$$"))
}

#[cfg(not(target_os = "macos"))]
pub fn installed(name: &str) -> io::Result<Installed> {
    let path = unit_path(name);
    let text = fs::read_to_string(&path)
        .map_err(|error| io::Error::new(error.kind(), format!("{}: {error}", path.display())))?;
    let fields: HashMap<_, _> = text
        .lines()
        .skip_while(|line| *line != "[X-Stampede]")
        .filter_map(|line| line.split_once('='))
        .collect();
    let field = |key| {
        fields.get(key).copied().ok_or_else(|| {
            let path = path.display();
            io::Error::other(format!("{path} has no {key}; stampede install did not write it"))
        })
    };
    let port = |key| field(key)?.parse().map_err(io::Error::other);
    let arguments: Vec<_> = text.lines().find_map(|line| line.strip_prefix("ExecStart="))
        .and_then(shlex::split).filter(|parts| !parts.is_empty())
        .ok_or_else(|| io::Error::other(format!("cannot read ExecStart in {}", path.display())))?
        .into_iter().map(|part| part.replace("%%", "%").replace("$$", "$")).collect();
    let option = |name: &str| arguments.windows(2).find(|pair| pair[0] == name).map(|pair| PathBuf::from(&pair[1]));
    Ok(Installed {
        program: PathBuf::from(&arguments[0]),
        data_dir: fields.get("DataDir").map(PathBuf::from).or_else(|| option("--data-dir")).unwrap_or_else(crate::data_dir),
        config: fields.get("Config").map(PathBuf::from).or_else(|| option("--config"))
            .unwrap_or_else(|| crate::home().join(".config/stampede/config.toml")),
        port: port("Port")?,
        https_port: port("HttpsPort")?,
        added_linger: field("AddedLinger")? == "yes",
    })
}

#[cfg(target_os = "macos")]
pub fn installed(name: &str) -> io::Result<Installed> {
    let path = plist_path(name);
    let text = fs::read_to_string(&path)
        .map_err(|error| io::Error::new(error.kind(), format!("{}: {error}", path.display())))?;
    parse_plist(&path, &text)
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn launchd_label(name: &str) -> String {
    format!("io.github.d-flood.{name}")
}

#[cfg(target_os = "macos")]
pub(crate) fn plist_path(name: &str) -> PathBuf {
    crate::home().join("Library/LaunchAgents").join(format!("{}.plist", launchd_label(name)))
}

#[cfg(any(target_os = "macos", test))]
fn log_path(name: &str) -> PathBuf {
    crate::home().join("Library/Logs").join(format!("{name}.log"))
}

#[cfg(target_os = "macos")]
pub(crate) fn launchd_domain() -> String {
    format!("gui/{}", nix::unistd::Uid::current())
}

#[cfg(target_os = "macos")]
pub(crate) fn launchd_service(name: &str) -> String {
    format!("{}/{}", launchd_domain(), launchd_label(name))
}

#[cfg(target_os = "macos")]
fn bootout_if_loaded(name: &str) {
    let service = launchd_service(name);
    if !succeeds(&["launchctl", "print", &service]) {
        return;
    }
    let _ = Command::new("launchctl")
        .args(["bootout", &service])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while succeeds(&["launchctl", "print", &service]) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(target_os = "macos")]
fn bootstrap(path: &Path) -> io::Result<()> {
    let domain = launchd_domain();
    let path = path.to_string_lossy();
    let mut last = None;
    for attempt in 0..5 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(100));
        }
        match run(&["launchctl", "bootstrap", &domain, &path]) {
            Ok(()) => return Ok(()),
            Err(error) => last = Some(error),
        }
    }
    Err(last.unwrap())
}

#[cfg(any(target_os = "macos", test))]
fn plist(args: &InstallArgs) -> io::Result<String> {
    let mut arguments = vec![
        env::current_exe()?.to_string_lossy().into_owned(),
        "serve".to_owned(),
        "--port".to_owned(),
        args.port.to_string(),
    ];
    if let Some(dir) = &args.data_dir {
        arguments.push("--data-dir".to_owned());
        arguments.push(std::path::absolute(dir)?.to_string_lossy().into_owned());
    }
    if let Some(config) = &args.config {
        arguments.push("--config".to_owned());
        arguments.push(std::path::absolute(config)?.to_string_lossy().into_owned());
    }
    let data_dir = std::path::absolute(args.data_dir.clone().unwrap_or_else(crate::data_dir))?;
    let config = std::path::absolute(args.config.clone().unwrap_or_else(|| crate::home().join(".config/stampede/config.toml")))?;
    let path_env = env::var("PATH").unwrap_or_default();
    let label = launchd_label(&args.unit_name);
    let log = log_path(&args.unit_name);
    let https_port = if args.local_only { 0 } else { args.https_port };
    let program_args: String = arguments
        .iter()
        .map(|arg| format!("        <string>{}</string>\n", xml_escape(arg)))
        .collect();
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">
<plist version=\"1.0\">
<dict>
    <key>Label</key>
    <string>{}</string>
    <key>ProgramArguments</key>
    <array>
{program_args}    </array>
    <key>EnvironmentVariables</key>
    <dict>
        <key>PATH</key>
        <string>{}</string>
        <key>STAMPEDE_UNIT</key>
        <string>{}</string>
    </dict>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <dict>
        <key>SuccessfulExit</key>
        <false/>
    </dict>
    <key>AbandonProcessGroup</key>
    <true/>
    <key>StandardOutPath</key>
    <string>{}</string>
    <key>StandardErrorPath</key>
    <string>{}</string>
    <key>X-Stampede</key>
    <dict>
        <key>Port</key>
        <integer>{}</integer>
        <key>HttpsPort</key>
        <integer>{}</integer>
        <key>DataDir</key>
        <string>{}</string>
        <key>Config</key>
        <string>{}</string>
    </dict>
</dict>
</plist>
",
        xml_escape(&label),
        xml_escape(&path_env),
        xml_escape(&args.unit_name),
        xml_escape(&log.to_string_lossy()),
        xml_escape(&log.to_string_lossy()),
        args.port,
        https_port,
        xml_escape(&data_dir.to_string_lossy()),
        xml_escape(&config.to_string_lossy()),
    ))
}

#[cfg(any(target_os = "macos", test))]
fn parse_plist(path: &Path, text: &str) -> io::Result<Installed> {
    let arguments = plist_block(text, "ProgramArguments", "<array>", "</array>")
        .map(plist_strings)
        .filter(|parts| !parts.is_empty())
        .ok_or_else(|| io::Error::other(format!("cannot read ProgramArguments in {}", path.display())))?;
    let fields = plist_block(text, "X-Stampede", "<dict>", "</dict>")
        .map(plist_dict)
        .unwrap_or_default();
    let field = |key: &str| {
        fields.get(key).map(String::as_str).ok_or_else(|| {
            let path = path.display();
            io::Error::other(format!("{path} has no {key}; stampede install did not write it"))
        })
    };
    let port = |key: &str| field(key)?.parse().map_err(io::Error::other);
    let option = |name: &str| arguments.windows(2).find(|pair| pair[0] == name).map(|pair| PathBuf::from(&pair[1]));
    Ok(Installed {
        program: PathBuf::from(&arguments[0]),
        data_dir: fields.get("DataDir").map(PathBuf::from).or_else(|| option("--data-dir")).unwrap_or_else(crate::data_dir),
        config: fields.get("Config").map(PathBuf::from).or_else(|| option("--config"))
            .unwrap_or_else(|| crate::home().join(".config/stampede/config.toml")),
        port: port("Port")?,
        https_port: port("HttpsPort")?,
        added_linger: false,
    })
}

#[cfg(any(target_os = "macos", test))]
fn xml_escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

#[cfg(any(target_os = "macos", test))]
fn xml_unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        if let Some(semi) = rest.find(';') {
            let decoded = match &rest[..=semi] {
                "&amp;" => Some('&'),
                "&lt;" => Some('<'),
                "&gt;" => Some('>'),
                "&quot;" => Some('"'),
                "&apos;" => Some('\''),
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &rest[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = &rest[1..];
    }
    out.push_str(rest);
    out
}

#[cfg(any(target_os = "macos", test))]
fn plist_block<'a>(text: &'a str, key: &str, open_tag: &str, close_tag: &str) -> Option<&'a str> {
    let needle = format!("<key>{key}</key>");
    let after_key = text.split_once(&needle)?.1;
    let after_open = after_key.split_once(open_tag)?.1;
    Some(after_open.split_once(close_tag)?.0)
}

#[cfg(any(target_os = "macos", test))]
fn plist_strings(mut block: &str) -> Vec<String> {
    let mut values = Vec::new();
    while let Some((_, after)) = block.split_once("<string>") {
        let Some((value, rest)) = after.split_once("</string>") else { break };
        values.push(xml_unescape(value));
        block = rest;
    }
    values
}

#[cfg(any(target_os = "macos", test))]
fn plist_dict(mut block: &str) -> HashMap<String, String> {
    let mut values = HashMap::new();
    while let Some((_, after_key)) = block.split_once("<key>") {
        let Some((key, rest)) = after_key.split_once("</key>") else { break };
        let rest = rest.trim_start();
        let value = if let Some(after) = rest.strip_prefix("<string>") {
            after.split_once("</string>")
        } else if let Some(after) = rest.strip_prefix("<integer>") {
            after.split_once("</integer>")
        } else {
            block = rest;
            continue;
        };
        let Some((raw, rest)) = value else { break };
        values.insert(xml_unescape(key), xml_unescape(raw));
        block = rest;
    }
    values
}

fn serving(installed: &Installed) -> io::Result<bool> {
    let output = Command::new("tailscale").args(["serve", "status", "--json"]).output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!("`tailscale serve status` {}", output.status)));
    }
    let status: Value = serde_json::from_slice(&output.stdout).unwrap_or_default();
    let host = format!(":{}", installed.https_port);
    Ok(crate::addresses::proxied(&status, installed.port).any(|name| name.ends_with(&host)))
}

fn run(command: &[&str]) -> io::Result<()> {
    let status = Command::new(command[0]).args(&command[1..]).status()?;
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

#[cfg(not(target_os = "macos"))]
fn unit_path(name: &str) -> PathBuf {
    crate::home().join(".config/systemd/user").join(format!("{name}.service"))
}

fn user() -> io::Result<String> {
    env::var("USER").map_err(|_| io::Error::other("USER is not set"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plist_round_trips_special_characters() {
        let args = InstallArgs {
            dry_run: false,
            port: 4999,
            https_port: 8443,
            local_only: false,
            config: Some(PathBuf::from("/tmp/cfg & <1>/config.toml")),
            unit_name: "stampede-test".to_owned(),
            data_dir: Some(PathBuf::from("/tmp/data $100% \"quoted\" 's'")),
        };
        let rendered = plist(&args).unwrap();
        assert!(rendered.contains("<key>AbandonProcessGroup</key>\n    <true/>"), "{rendered}");
        let parsed = parse_plist(Path::new("test.plist"), &rendered).unwrap();
        assert_eq!(parsed.port, 4999);
        assert_eq!(parsed.https_port, 8443);
        assert_eq!(parsed.data_dir, PathBuf::from("/tmp/data $100% \"quoted\" 's'"));
        assert_eq!(parsed.config, PathBuf::from("/tmp/cfg & <1>/config.toml"));
        assert_eq!(parsed.program, env::current_exe().unwrap());
    }
}
