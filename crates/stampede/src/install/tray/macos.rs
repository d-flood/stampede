use super::*;

fn login_file() -> PathBuf {
    env::home_dir()
        .unwrap()
        .join("Library/LaunchAgents/com.stampede.work.plist")
}

pub fn login() -> bool {
    login_file().is_file()
}

pub fn set_login(program: Option<&Path>) -> Result<(), Error> {
    let file = login_file();
    if let Some(program) = program {
        fs::create_dir_all(file.parent().unwrap())?;
        let mut agent = plist::Dictionary::new();
        agent.insert("Label".into(), "com.stampede.work".into());
        agent.insert(
            "ProgramArguments".into(),
            plist::Value::Array(vec![
                program.to_string_lossy().as_ref().into(),
                "tray".into(),
                "--login".into(),
            ]),
        );
        agent.insert("RunAtLoad".into(), true.into());
        plist::Value::Dictionary(agent).to_file_xml(file)?;
    } else if login() {
        fs::remove_file(file)?;
    }
    Ok(())
}

pub fn dialog(message: &str) {
    let _ = Command::new("/usr/bin/osascript")
        .args([
            "-e",
            "on run argv",
            "-e",
            r#"display dialog (item 1 of argv) with title "Stampede" buttons {"OK"}"#,
            "-e",
            "end run",
            "--",
            message,
        ])
        .status();
}

fn installed(folder: &Path, id: &str, depth: u8) -> bool {
    fs::read_dir(folder).into_iter().flatten().flatten().any(|entry| {
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "app") {
            return depth > 0 && entry.file_type().is_ok_and(|t| t.is_dir()) && installed(&path, id, depth - 1);
        }
        plist::Value::from_file(path.join("Contents/Info.plist")).is_ok_and(|info| {
            info.as_dictionary()
                .and_then(|map| map.get("CrAppModeShortcutID"))
                .and_then(|v| v.as_string())
                == Some(id)
        }) && Command::new("/usr/bin/open")
            .arg(&path)
            .status()
            .is_ok_and(|s| s.success())
    })
}

pub fn open(url: &str, id: &str) -> Result<(), Error> {
    if installed(&env::home_dir().unwrap().join("Applications"), id, 1) {
        return Ok(());
    }
    for (index, bundle) in [
        "com.google.Chrome",
        "com.microsoft.edgemac",
        "com.brave.Browser",
        "com.vivaldi.Vivaldi",
        "org.chromium.Chromium",
    ]
    .iter()
    .enumerate()
    {
        if Command::new("/usr/bin/open")
            .args(["-b", bundle, &browser_url(url, index == 0)])
            .status()?
            .success()
        {
            return Ok(());
        }
    }
    if Command::new("/usr/bin/open")
        .arg(browser_url(url, false))
        .status()?
        .success()
    {
        Ok(())
    } else {
        Err(format!("Open {url} in a browser.").into())
    }
}

pub fn supported() -> bool {
    super::super::succeeds(&["launchctl", "print", &format!("gui/{}", nix::unistd::getuid())])
}
