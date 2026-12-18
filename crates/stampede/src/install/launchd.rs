use super::*;
use std::collections::HashMap;
#[cfg(target_os = "macos")]
use tokio::time::{Instant, sleep, timeout};

#[cfg(target_os = "macos")]
pub(super) const OPENER: &str = "open";
#[cfg(target_os = "macos")]
pub(super) const TAILSCALE_URL: &str = "https://tailscale.com/download/macos";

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
        remove_dir(&crate::dirs::config_dir())?;
        fs::remove_file(log_path(&args.unit_name)).or_else(ignore_missing)?;
    }
    Ok(())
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

#[cfg(target_os = "macos")]
pub fn stop(args: ServiceArgs) -> io::Result<()> {
    let _ = installed(&args.unit_name)?;
    bootout_if_loaded(&args.unit_name);
    Ok(())
}

#[cfg(target_os = "macos")]
pub(super) fn service_running(name: &str) -> bool {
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

#[cfg(target_os = "macos")]
pub fn installed(name: &str) -> io::Result<Installed> {
    let path = plist_path(name);
    let text = fs::read_to_string(&path)
        .map_err(|error| io::Error::new(error.kind(), format!("{}: {error}", path.display())))?;
    parse_plist(&path, &text)
}

#[cfg(target_os = "macos")]
fn plist_path(name: &str) -> PathBuf {
    crate::dirs::launch_agents_dir().join(format!("{}.plist", launchd_label(name)))
}

#[cfg(target_os = "macos")]
fn launchd_domain() -> String {
    format!("gui/{}", nix::unistd::Uid::current())
}

#[cfg(target_os = "macos")]
fn launchd_service(name: &str) -> String {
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

fn launchd_label(name: &str) -> String {
    format!("io.github.d-flood.{name}")
}

fn log_path(name: &str) -> PathBuf {
    crate::dirs::logs_dir().join(format!("{name}.log"))
}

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
    let config = std::path::absolute(args.config.clone().unwrap_or_else(crate::dirs::config_file))?;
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
            .unwrap_or_else(crate::dirs::config_file),
        port: port("Port")?,
        https_port: port("HttpsPort")?,
        #[cfg(target_os = "linux")]
        added_linger: false,
    })
}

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

fn plist_block<'a>(text: &'a str, key: &str, open_tag: &str, close_tag: &str) -> Option<&'a str> {
    let needle = format!("<key>{key}</key>");
    let after_key = text.split_once(&needle)?.1;
    let after_open = after_key.split_once(open_tag)?.1;
    Some(after_open.split_once(close_tag)?.0)
}

fn plist_strings(mut block: &str) -> Vec<String> {
    let mut values = Vec::new();
    while let Some((_, after)) = block.split_once("<string>") {
        let Some((value, rest)) = after.split_once("</string>") else { break };
        values.push(xml_unescape(value));
        block = rest;
    }
    values
}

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

#[cfg(target_os = "macos")]
pub(crate) async fn restart(unit: &str, end: Option<impl FnOnce()>) -> Result<(), String> {
    let service = launchd_service(unit);
    let domain = launchd_domain();
    let plist = plist_path(unit);
    let plist = plist.to_string_lossy();
    if let Some(end) = end {
        bootout(&service).await;
        end();
        bootstrap_update(&domain, &plist).await?;
    } else if launchctl_ok(&["print", &service]).await {
        launchctl(&["kickstart", "-k", &service]).await?;
    } else {
        bootstrap_update(&domain, &plist).await?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) async fn stop_for_restore(unit: &str) {
    bootout(&launchd_service(unit)).await;
}

#[cfg(target_os = "macos")]
pub(crate) async fn start_restored(unit: &str) -> Result<(), String> {
    bootstrap_update(&launchd_domain(), &plist_path(unit).to_string_lossy()).await
}

#[cfg(target_os = "macos")]
async fn launchctl(args: &[&str]) -> Result<(), String> {
    let command = || format!("launchctl {}", args.join(" "));
    let mut cmd = tokio::process::Command::new("launchctl");
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::null()).kill_on_drop(true);
    match timeout(SERVICE_TIMEOUT, cmd.status()).await {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(Ok(status)) => Err(format!("`{}` {status}", command())),
        Ok(Err(error)) => Err(format!("cannot run `{}`: {error}", command())),
        Err(_) => Err(format!("`{}` timed out", command())),
    }
}

#[cfg(target_os = "macos")]
async fn launchctl_ok(args: &[&str]) -> bool {
    let mut cmd = tokio::process::Command::new("launchctl");
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    matches!(timeout(SERVICE_TIMEOUT, cmd.status()).await, Ok(Ok(status)) if status.success())
}

#[cfg(target_os = "macos")]
async fn bootout(service: &str) {
    if !launchctl_ok(&["print", service]).await {
        return;
    }
    let _ = launchctl_ok(&["bootout", service]).await;
    let deadline = Instant::now() + ENDING;
    while launchctl_ok(&["print", service]).await && Instant::now() < deadline {
        sleep(Duration::from_millis(50)).await;
    }
}

#[cfg(target_os = "macos")]
async fn bootstrap_update(domain: &str, plist: &str) -> Result<(), String> {
    let mut last = None;
    for attempt in 0..5 {
        if attempt > 0 {
            sleep(Duration::from_millis(100)).await;
        }
        match launchctl(&["bootstrap", domain, plist]).await {
            Ok(()) => return Ok(()),
            Err(error) => last = Some(error),
        }
    }
    Err(last.unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plist_round_trips_special_characters() {
        let args = InstallArgs {
            dry_run: false,
            no_tray: false,
            work: false,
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
