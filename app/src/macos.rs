use super::*;

fn login_file() -> PathBuf {
    env::home_dir()
        .unwrap()
        .join("Library/LaunchAgents/com.stampede.work.plist")
}

pub fn login() -> bool {
    login_file().is_file()
}

pub fn set_login(enable: bool) -> Result<(), Error> {
    let file = login_file();
    if enable {
        fs::create_dir_all(file.parent().unwrap())?;
        let mut agent = plist::Dictionary::new();
        agent.insert("Label".into(), "com.stampede.work".into());
        agent.insert(
            "ProgramArguments".into(),
            plist::Value::Array(vec![
                env::current_exe()?.to_string_lossy().as_ref().into(),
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

pub fn dialog(message: &str, confirm: bool) -> bool {
    let buttons = if confirm {
        r#"{"Cancel", "Continue"} default button 1 cancel button 1"#
    } else {
        r#"{"OK"}"#
    };
    Command::new("/usr/bin/osascript")
        .args([
            "-e",
            "on run argv",
            "-e",
            &format!(
                r#"display dialog (item 1 of argv) with title "Stampede Work" buttons {buttons}"#
            ),
            "-e",
            "end run",
            "--",
            message,
        ])
        .status()
        .is_ok_and(|status| status.success())
}

fn installed(folder: &Path, id: &str, depth: u8) -> bool {
    fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "app") {
                return depth > 0
                    && entry.file_type().is_ok_and(|t| t.is_dir())
                    && installed(&path, id, depth - 1);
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

pub fn install(package: tempfile::TempDir) -> Result<(), Error> {
    let executable = env::current_exe()?;
    let app = executable
        .ancestors()
        .nth(3)
        .ok_or("Cannot locate Stampede Work.")?;
    if app.extension().is_none_or(|extension| extension != "app")
        || !executable.ends_with("Contents/MacOS/stampede-work")
    {
        return Err("Run Stampede Work from its installed app bundle.".into());
    }
    let stage = tempfile::tempdir_in(app.parent().unwrap())?;
    let candidate = stage.path().join("Stampede Work.app");
    if !Command::new("/usr/bin/tar")
        .arg("-xzf")
        .arg(package.path().join("update.tgz"))
        .arg("-C")
        .arg(stage.path())
        .status()?
        .success()
        || !Command::new("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict"])
            .arg(&candidate)
            .status()?
            .success()
    {
        return Err("Cannot unpack or verify Stampede Work.".into());
    }
    let old = stage.path().join("previous.app");
    fs::rename(app, &old)?;
    let replace = fs::rename(&candidate, app).and_then(|_| {
        Command::new(&executable)
            .arg("--login")
            .spawn()
            .inspect_err(|_| {
                let _ = fs::rename(app, &candidate);
            })
    });
    if let Err(error) = replace {
        if fs::rename(&old, app).is_err() {
            return Err(format!("Previous app saved in {}", stage.keep().display()).into());
        }
        return Err(error.into());
    }
    Ok(())
}
