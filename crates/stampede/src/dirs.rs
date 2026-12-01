use std::{env, path::PathBuf};

pub(crate) fn home() -> PathBuf {
    env::home_dir().expect("HOME is not set")
}

#[cfg(unix)]
pub fn config_dir() -> PathBuf {
    home().join(".config/stampede")
}

pub fn config_file() -> PathBuf {
    config_dir().join("config.toml")
}

#[cfg(unix)]
pub fn data_dir() -> PathBuf {
    home().join(".local/share/stampede")
}

#[cfg(unix)]
pub fn program_dir() -> PathBuf {
    home().join(".local/lib/stampede")
}

#[cfg(unix)]
pub fn program_link() -> PathBuf {
    home().join(".local/bin/stampede")
}

pub fn user_themes() -> PathBuf {
    home().join(".config/ghostty/themes")
}

#[cfg(unix)]
fn font_data_dir() -> PathBuf {
    env::var_os("XDG_DATA_HOME").map_or_else(|| home().join(".local/share"), PathBuf::from)
}

#[cfg(target_os = "linux")]
pub fn font_roots() -> Vec<PathBuf> {
    vec![font_data_dir().join("fonts"), home().join(".fonts"), PathBuf::from("/usr/share/fonts"), PathBuf::from("/usr/local/share/fonts")]
}

#[cfg(target_os = "macos")]
pub fn font_roots() -> Vec<PathBuf> {
    vec![
        home().join("Library/Fonts"),
        PathBuf::from("/Library/Fonts"),
        PathBuf::from("/System/Library/Fonts"),
        font_data_dir().join("fonts"),
        home().join(".fonts"),
    ]
}

#[cfg(unix)]
pub fn claude_managed_settings() -> PathBuf {
    PathBuf::from("/etc/claude-code")
}

#[cfg(unix)]
pub fn null_device() -> &'static str {
    "/dev/null"
}

#[cfg(windows)]
pub fn config_dir() -> PathBuf {
    env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| home().join("AppData/Roaming")).join("stampede")
}

#[cfg(windows)]
pub fn data_dir() -> PathBuf {
    env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| home().join("AppData/Local")).join("stampede")
}

#[cfg(windows)]
pub fn program_dir() -> PathBuf {
    data_dir().join("program")
}

#[cfg(windows)]
pub fn program_link() -> PathBuf { data_dir().join("bin/stampede.cmd") }

#[cfg(windows)]
pub fn font_roots() -> Vec<PathBuf> {
    vec![
        env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows")).join("Fonts"),
        env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| home().join("AppData/Local")).join("Microsoft/Windows/Fonts"),
    ]
}

#[cfg(windows)]
pub fn claude_managed_settings() -> PathBuf {
    env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Program Files")).join("ClaudeCode")
}

#[cfg(windows)]
pub fn null_device() -> &'static str { "NUL" }

#[cfg(target_os = "linux")]
pub fn systemd_user_dir() -> PathBuf {
    home().join(".config/systemd/user")
}

#[cfg(target_os = "macos")]
pub fn launch_agents_dir() -> PathBuf {
    home().join("Library/LaunchAgents")
}

#[cfg(any(target_os = "macos", all(target_os = "linux", test)))]
pub fn logs_dir() -> PathBuf {
    home().join("Library/Logs")
}
