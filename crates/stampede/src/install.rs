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
    added_linger: bool,
}

impl Installed {
    fn address(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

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

pub fn start(args: ServiceArgs) -> io::Result<()> {
    run(&["systemctl", "--user", "start", &args.unit_name])
}

pub fn stop(args: ServiceArgs) -> io::Result<()> {
    run(&["systemctl", "--user", "stop", &args.unit_name])
}

pub async fn status(args: ServiceArgs) -> io::Result<i32> {
    let installed = installed(&args.unit_name)?;
    let running = succeeds(&["systemctl", "--user", "is-active", "--quiet", &args.unit_name]);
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
    if available("xdg-open") {
        run(&["xdg-open", &address])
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
        println!("Optional, for phones and other computers: install Tailscale (https://tailscale.com/download/linux), then rerun stampede install");
    }
}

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

fn quoted(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%").replace('\n', "\\n").replace('\r', "\\r"))
}

fn argument(value: &str) -> String {
    quoted(&value.replace('$', "$$"))
}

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

fn unit_path(name: &str) -> PathBuf {
    crate::home().join(".config/systemd/user").join(format!("{name}.service"))
}

fn user() -> io::Result<String> {
    env::var("USER").map_err(|_| io::Error::other("USER is not set"))
}
