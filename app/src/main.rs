#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(target_os = "macos")]
use std::{collections::HashSet, ffi::OsString, path::PathBuf, thread, time::Duration};
use std::{
    env, io,
    process::{Command, Stdio},
};

#[cfg(target_os = "macos")]
fn login_path() -> Option<OsString> {
    use std::{io::Read, os::unix::ffi::OsStringExt, sync::mpsc};
    let mut shell = Command::new(env::var_os("SHELL")?)
        .args(["-l", "-c", "printf %s \"$PATH\""])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = shell.stdout.take()?;
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut output = Vec::new();
        let _ = stdout.read_to_end(&mut output);
        let _ = sender.send(output);
    });
    let output = receiver.recv_timeout(Duration::from_secs(3));
    let _ = shell.kill();
    let _ = shell.wait();
    let output = output.ok()?;
    // Skips anything the user's profile prints before the PATH.
    let path = output.rsplit(|byte| *byte == b'\n').next()?;
    (!path.is_empty()).then(|| OsString::from_vec(path.to_vec()))
}

#[cfg(target_os = "macos")]
fn host_path() -> Option<OsString> {
    let path = login_path().or_else(|| env::var_os("PATH"));
    let mut paths: Vec<PathBuf> = path.iter().flat_map(env::split_paths).collect();
    paths.extend(env::home_dir().map(|home| home.join(".local").join("bin")));
    let mut seen = HashSet::new();
    paths.retain(|path| seen.insert(path.clone()));
    env::join_paths(paths).ok()
}

fn run() -> io::Result<()> {
    let program = env::current_exe()?.with_file_name(if cfg!(windows) {
        "stampede.exe"
    } else {
        "stampede"
    });
    let mut command = Command::new(program);
    command.arg("desktop").stdin(Stdio::null());
    #[cfg(windows)]
    if env::current_exe()?.ends_with("stampede-login.exe") {
        command.arg("--login");
    }
    #[cfg(target_os = "macos")]
    if let Some(path) = host_path() {
        command.env("PATH", path);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let output = command.output()?;
    if !output.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ));
    }
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        let message = format!("Couldn’t open Stampede. {error}");
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::UI::WindowsAndMessaging::{MB_OK, MessageBoxW};
            let text = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
            MessageBoxW(
                std::ptr::null_mut(),
                text(&message).as_ptr(),
                text("Stampede Work").as_ptr(),
                MB_OK,
            );
        }
        #[cfg(target_os = "macos")]
        let _ = Command::new("/usr/bin/osascript")
            .args([
                "-e",
                "on run argv",
                "-e",
                "display dialog (item 1 of argv) buttons {\"OK\"}",
                "-e",
                "end run",
                "--",
                &message,
            ])
            .status();
    }
}
