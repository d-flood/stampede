use super::*;

pub fn supported() -> bool {
    if !["DISPLAY", "WAYLAND_DISPLAY"]
        .iter()
        .any(|key| env::var_os(key).is_some_and(|s| !s.is_empty()))
    {
        return false;
    }
    Command::new("busctl")
        .args(["--user", "--no-pager", "--no-legend", "--acquired", "list"])
        .output()
        .is_ok_and(|output| {
            output.status.success()
                && String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .any(|line| line.split_whitespace().next() == Some("org.kde.StatusNotifierWatcher"))
        })
}

fn login_file() -> PathBuf {
    env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| dirs::home().join(".config"))
        .join("autostart/stampede.desktop")
}

pub fn login() -> bool {
    login_file().is_file()
}

pub fn set_login(program: Option<&Path>) -> Result<(), Error> {
    let file = login_file();
    if let Some(program) = program {
        let path = program.to_str().ok_or("Invalid tray path")?;
        if path.contains(['\n', '\r']) {
            return Err("Invalid tray path".into());
        }
        let mut quoted = String::new();
        for c in path.chars() {
            if matches!(c, '"' | '$' | '`' | '\\') {
                quoted.push('\\');
            }
            if c == '%' {
                quoted.push('%');
            }
            quoted.push(c);
        }
        let quoted = quoted.replace('\\', "\\\\");
        fs::create_dir_all(file.parent().unwrap())?;
        fs::write(
            file,
            format!("[Desktop Entry]\nType=Application\nName=Stampede\nExec=\"{quoted}\" tray --login\n"),
        )?;
    } else if login() {
        fs::remove_file(file)?;
    }
    Ok(())
}

pub fn dialog(message: &str) {
    let _ = Command::new("notify-send").args([TITLE, message]).status();
}

pub fn open(url: &str, id: &str) -> Result<(), Error> {
    let apps = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| dirs::home().join(".local/share"))
        .join("applications");
    let flag = format!("--app-id={id}");
    for entry in fs::read_dir(apps).into_iter().flatten().flatten() {
        let file = entry.path();
        if file.extension().is_some_and(|ext| ext == "desktop")
            && entry.file_name().to_string_lossy().contains(id)
            && fs::read_to_string(&file).is_ok_and(|text| {
                text.lines()
                    .any(|line| line.starts_with("Exec=") && line.split_whitespace().any(|word| word == flag))
            })
            && Command::new("gio")
                .arg("launch")
                .arg(file)
                .status()
                .is_ok_and(|s| s.success())
        {
            return Ok(());
        }
    }
    for browser in [
        "google-chrome",
        "google-chrome-stable",
        "microsoft-edge",
        "microsoft-edge-stable",
        "brave-browser",
        "brave",
        "vivaldi",
        "vivaldi-stable",
        "chromium",
        "chromium-browser",
        "xdg-open",
    ] {
        if let Ok(mut child) = background(Path::new(browser))
            .arg(browser_url(url, browser.starts_with("google-chrome")))
            .spawn()
        {
            thread::spawn(move || {
                let _ = child.wait();
            });
            return Ok(());
        }
    }
    Err(format!("Open {url} in a browser.").into())
}
