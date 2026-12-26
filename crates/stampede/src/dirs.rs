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
pub(crate) fn package_dir() -> Option<&'static PathBuf> {
    use std::sync::LazyLock;
    use windows_sys::Win32::Storage::Packaging::Appx::{GetCurrentPackageFamilyName, PACKAGE_FAMILY_NAME_MAX_LENGTH};
    static PACKAGE: LazyLock<Option<PathBuf>> = LazyLock::new(|| {
        let mut family = [0; PACKAGE_FAMILY_NAME_MAX_LENGTH as usize + 1];
        let mut length = family.len() as u32;
        if unsafe { GetCurrentPackageFamilyName(&mut length, family.as_mut_ptr()) } != 0
            || !crate::program_path().with_file_name("stampede-login.exe").is_file()
        {
            return None;
        }
        let name = String::from_utf16_lossy(&family[..length as usize - 1]);
        Some(local_app_data().join("Packages").join(name).join("LocalState"))
    });
    PACKAGE.as_ref()
}

#[cfg(windows)]
pub(crate) fn local_app_data() -> PathBuf {
    env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| home().join("AppData/Local"))
}

#[cfg(windows)]
pub fn config_dir() -> PathBuf {
    if let Some(dir) = package_dir() { return dir.join("config"); }
    env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| home().join("AppData/Roaming")).join("stampede")
}

#[cfg(windows)]
pub fn data_dir() -> PathBuf {
    if let Some(dir) = package_dir() { return dir.join("data"); }
    local_app_data().join("stampede")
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

#[cfg(target_os = "linux")]
pub fn documents() -> Option<PathBuf> {
    let config = env::var_os("XDG_CONFIG_HOME").filter(|dir| !dir.is_empty()).map_or_else(|| home().join(".config"), PathBuf::from);
    let dirs = std::fs::read_to_string(config.join("user-dirs.dirs")).ok()?;
    let value = dirs.lines().find_map(|line| line.trim().strip_prefix("XDG_DOCUMENTS_DIR="))?.trim().trim_matches('"');
    match value.strip_prefix("$HOME") {
        Some(rest) => Some(home().join(rest.trim_start_matches('/'))),
        None => value.starts_with('/').then(|| PathBuf::from(value)),
    }
}

#[cfg(target_os = "macos")]
pub fn documents() -> Option<PathBuf> {
    use std::ffi::{CStr, c_char};
    unsafe extern "C" {
        fn sysdir_start_search_path_enumeration(directory: u32, domains: u32) -> u32;
        fn sysdir_get_next_search_path_enumeration(state: u32, path: *mut c_char) -> u32;
    }
    const DOCUMENT_DIRECTORY: u32 = 9;
    const USER_DOMAIN: u32 = 1;
    let mut path = [0 as c_char; 1024];
    let state = unsafe { sysdir_start_search_path_enumeration(DOCUMENT_DIRECTORY, USER_DOMAIN) };
    if unsafe { sysdir_get_next_search_path_enumeration(state, path.as_mut_ptr()) } == 0 {
        return None;
    }
    let path = unsafe { CStr::from_ptr(path.as_ptr()) }.to_str().ok()?;
    Some(path.strip_prefix("~/").map_or_else(|| PathBuf::from(path), |rest| home().join(rest)))
}

#[cfg(windows)]
pub fn documents() -> Option<PathBuf> {
    known_folder(&windows_sys::Win32::UI::Shell::FOLDERID_Documents)
}

#[cfg(windows)]
pub fn desktop() -> Option<PathBuf> {
    known_folder(&windows_sys::Win32::UI::Shell::FOLDERID_Desktop)
}

#[cfg(windows)]
fn known_folder(id: &windows_sys::core::GUID) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::{System::Com::CoTaskMemFree, UI::Shell::SHGetKnownFolderPath};
    let mut path = std::ptr::null_mut();
    let result = unsafe { SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut path) };
    let found = (result == 0).then(|| unsafe {
        let length = (0..).take_while(|&index| *path.add(index) != 0).count();
        PathBuf::from(std::ffi::OsString::from_wide(std::slice::from_raw_parts(path, length)))
    });
    unsafe { CoTaskMemFree(path.cast()) };
    found
}
