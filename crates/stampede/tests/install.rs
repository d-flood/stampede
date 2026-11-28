use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

use tempfile::TempDir;

fn fake(bin: &Path, name: &str, status: u8) {
    let path = bin.join(name);
    fs::write(&path, format!("#!/bin/sh\necho \"{name} $*\" >> \"${{0%/*}}/calls\"\nexit {status}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn install_survives_refused_linger_and_tailscale() {
    let home = TempDir::new().unwrap();
    let bin = home.path().join("bin");
    fs::create_dir(&bin).unwrap();
    fake(&bin, "systemctl", 0);
    fake(&bin, "loginctl", 1);
    fake(&bin, "tailscale", 1);
    let output = Command::new(env!("CARGO_BIN_EXE_stampede"))
        .args(["install", "--unit-name", "stampede-install-test", "--port", "4999", "--https-port", "8443"])
        .env("HOME", home.path())
        .env("USER", "stampede-install-test")
        .env("PATH", &bin)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(stderr.contains("run: sudo loginctl enable-linger stampede-install-test"), "{stderr}");
    assert!(stderr.contains("run: sudo tailscale set --operator=stampede-install-test && tailscale serve --bg --https=8443 http://127.0.0.1:4999"), "{stderr}");

    let unit = fs::read_to_string(home.path().join(".config/systemd/user/stampede-install-test.service")).unwrap();
    assert!(unit.contains("\nHttpsPort=8443\nAddedLinger=no\n"), "{unit}");
    assert_eq!(fs::read_to_string(bin.join("calls")).unwrap(), [
        "loginctl enable-linger stampede-install-test",
        "systemctl --user daemon-reload",
        "systemctl --user enable --now stampede-install-test",
        "tailscale serve --bg --https=8443 http://127.0.0.1:4999",
        "",
    ].join("\n"));
}

#[test]
fn uninstall_preserves_data_unless_purged() {
    let home = TempDir::new().unwrap();
    let bin = home.path().join("bin");
    let data = home.path().join("custom data");
    let config = home.path().join(".config/stampede");
    fs::create_dir(&bin).unwrap();
    fs::create_dir(&data).unwrap();
    fs::create_dir_all(&config).unwrap();
    fs::write(data.join("session"), "data").unwrap();
    fs::write(config.join("config.toml"), "config").unwrap();
    fake(&bin, "systemctl", 0);
    fake(&bin, "loginctl", 0);

    let stampede = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_stampede"))
            .args(args)
            .env("HOME", home.path())
            .env("USER", "stampede-install-test")
            .env("PATH", &bin)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        output
    };

    let install = ["install", "--data-dir", data.to_str().unwrap()];
    let output = stampede(&install);
    assert!(String::from_utf8_lossy(&output.stdout).contains("install Tailscale"));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("sudo tailscale"));
    stampede(&["uninstall"]);
    assert_eq!(fs::read_to_string(data.join("session")).unwrap(), "data");
    assert_eq!(fs::read_to_string(config.join("config.toml")).unwrap(), "config");

    stampede(&install);
    stampede(&["uninstall", "--purge"]);
    assert!(!data.exists());
    assert!(!config.exists());
    assert!(Path::new(env!("CARGO_BIN_EXE_stampede")).exists());

    let legacy = home.path().join("legacy $data 100%");
    let default = home.path().join(".local/share/stampede");
    fs::create_dir(&legacy).unwrap();
    fs::create_dir_all(&default).unwrap();
    fs::write(default.join("session"), "data").unwrap();
    let escaped = legacy.to_str().unwrap().replace('$', "$$").replace('%', "%%");
    fs::write(home.path().join(".config/systemd/user/stampede.service"), format!(
        "[Service]\nExecStart=\"/usr/bin/stampede\" serve --port 4580 --data-dir \"{escaped}\"\n\n[X-Stampede]\nPort=4580\nHttpsPort=0\nAddedLinger=no\n"
    )).unwrap();
    stampede(&["uninstall", "--purge"]);
    assert!(!legacy.exists());
    assert_eq!(fs::read_to_string(default.join("session")).unwrap(), "data");
}
