use super::*;
use windows::Win32::{
    System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistFile, STGM_READ,
    },
    UI::{
        Shell::{IShellLinkW, ShellExecuteW, ShellLink},
        WindowsAndMessaging::{MB_OK, MessageBoxW, SW_SHOWNORMAL},
    },
};
use windows::core::{HSTRING, Interface, PCWSTR, w};
use winreg::{RegKey, enums::HKEY_CURRENT_USER};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

pub fn login() -> bool {
    if dirs::package_dir().is_some() {
        return !dirs::config_dir().join("hide-tray").exists();
    }
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(RUN)
        .and_then(|key| key.get_value::<String, _>(TITLE))
        .is_ok()
}

pub fn set_login(program: Option<&Path>) -> Result<(), Error> {
    if dirs::package_dir().is_some() {
        let hidden = dirs::config_dir().join("hide-tray");
        if program.is_none() {
            fs::write(hidden, [])?;
        } else if hidden.exists() {
            fs::remove_file(hidden)?;
        }
        return Ok(());
    }
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN)?;
    if let Some(program) = program {
        key.set_value(TITLE, &format!(r#""{}" tray --login"#, program.display()))?;
    } else if login() {
        key.delete_value(TITLE)?;
    }
    Ok(())
}

pub fn dialog(message: &str) {
    unsafe {
        let _ = MessageBoxW(None, &HSTRING::from(message), &HSTRING::from(TITLE), MB_OK);
    }
}

fn launch(target: &Path) -> bool {
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(target),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    result.0 as isize > 32
}

fn matches(link: &Path, id: &str) -> windows::core::Result<bool> {
    unsafe {
        let shortcut: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        shortcut.cast::<IPersistFile>()?.Load(&HSTRING::from(link), STGM_READ)?;
        let mut args = [0; 2048];
        shortcut.GetArguments(&mut args)?;
        let args = String::from_utf16_lossy(&args[..args.iter().position(|c| *c == 0).unwrap_or(args.len())]);
        let expected = format!("--app-id={id}");
        Ok(args.split_whitespace().any(|arg| arg.trim_matches('"') == expected))
    }
}

fn installed(folder: &Path, id: &str, depth: u8) -> bool {
    fs::read_dir(folder).into_iter().flatten().flatten().any(|entry| {
        let path = entry.path();
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            return depth > 0 && installed(&path, id, depth - 1);
        }
        path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
            && matches(&path, id).unwrap_or(false)
            && launch(&path)
    })
}

pub fn open(url: &str, id: &str) -> Result<(), Error> {
    static COM: std::sync::Once = std::sync::Once::new();
    COM.call_once(|| unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    });
    if let Some(root) = env::var_os("APPDATA")
        && installed(
            &PathBuf::from(root).join(r"Microsoft\Windows\Start Menu\Programs"),
            id,
            2,
        )
    {
        return Ok(());
    }
    for (index, browser) in [
        r"Google\Chrome\Application\chrome.exe",
        r"Microsoft\Edge\Application\msedge.exe",
        r"BraveSoftware\Brave-Browser\Application\brave.exe",
        r"Vivaldi\Application\vivaldi.exe",
        r"Chromium\Application\chrome.exe",
    ]
    .iter()
    .enumerate()
    {
        for root in ["LOCALAPPDATA", "ProgramFiles", "ProgramFiles(x86)"]
            .into_iter()
            .filter_map(env::var_os)
        {
            let path = PathBuf::from(root).join(browser);
            if path.is_file() && Command::new(path).arg(browser_url(url, index == 0)).spawn().is_ok() {
                return Ok(());
            }
        }
    }
    if launch(Path::new(&browser_url(url, false))) {
        Ok(())
    } else {
        Err(format!("Open {url} in a browser.").into())
    }
}

pub fn supported() -> bool {
    unsafe { !windows::Win32::UI::WindowsAndMessaging::GetShellWindow().is_invalid() }
}
