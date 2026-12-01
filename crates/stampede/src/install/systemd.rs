use super::*;
use std::collections::HashMap;
use tokio::time::timeout;

pub(super) const OPENER: &str = "xdg-open";
pub(super) const TAILSCALE_URL: &str = "https://tailscale.com/download/linux";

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
        remove_dir(&crate::dirs::config_dir())?;
    }
    Ok(())
}

pub fn start(args: ServiceArgs) -> io::Result<()> {
    run(&["systemctl", "--user", "start", &args.unit_name])
}

pub fn stop(args: ServiceArgs) -> io::Result<()> {
    run(&["systemctl", "--user", "stop", &args.unit_name])
}

pub(super) fn service_running(name: &str) -> bool {
    succeeds(&["systemctl", "--user", "is-active", "--quiet", name])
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
    let config = std::path::absolute(args.config.clone().unwrap_or_else(crate::dirs::config_file))?;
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
            .unwrap_or_else(crate::dirs::config_file),
        port: port("Port")?,
        https_port: port("HttpsPort")?,
        added_linger: field("AddedLinger")? == "yes",
    })
}

fn unit_path(name: &str) -> PathBuf {
    crate::dirs::systemd_user_dir().join(format!("{name}.service"))
}

pub(crate) async fn restart(unit: &str, end: Option<impl FnOnce()>) -> Result<(), String> {
    if let Some(end) = end {
        systemctl(&["stop", unit]).await?;
        end();
    }
    systemctl(&["reset-failed", unit]).await?;
    systemctl(&["restart", unit]).await
}

pub(crate) async fn stop_for_restore(unit: &str) {
    let _ = systemctl(&["stop", unit]).await;
}

pub(crate) async fn start_restored(unit: &str) -> Result<(), String> {
    systemctl(&["reset-failed", unit]).await?;
    systemctl(&["start", unit]).await
}

async fn systemctl(args: &[&str]) -> Result<(), String> {
    let command = || format!("systemctl --user {}", args.join(" "));
    let mut systemctl = tokio::process::Command::new("systemctl");
    systemctl.arg("--user").args(args).stdin(Stdio::null()).stdout(Stdio::null()).kill_on_drop(true);
    match timeout(SERVICE_TIMEOUT, systemctl.status()).await {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(Ok(status)) => Err(format!("`{}` {status}", command())),
        Ok(Err(error)) => Err(format!("cannot run `{}`: {error}", command())),
        Err(_) => Err(format!("`{}` timed out", command())),
    }
}
