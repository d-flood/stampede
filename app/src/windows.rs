use super::*;
use windows::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0},
    System::{
        Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            IPersistFile, STGM_READ,
        },
        Threading::{CreateEventW, INFINITE, SetEvent, WaitForSingleObject},
    },
    UI::{
        Shell::{IShellLinkW, ShellExecuteW, ShellLink},
        WindowsAndMessaging::{IDYES, MB_DEFBUTTON2, MB_OK, MB_YESNO, MessageBoxW, SW_SHOWNORMAL},
    },
};
use windows::core::{HSTRING, Interface, PCWSTR, w};
use winreg::{RegKey, enums::HKEY_CURRENT_USER};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

pub fn login() -> bool {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(RUN)
        .and_then(|key| key.get_value::<String, _>(TITLE))
        .is_ok()
}

pub fn set_login(enable: bool) -> Result<(), Error> {
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN)?;
    if enable {
        key.set_value(
            TITLE,
            &format!(r#""{}" --login"#, env::current_exe()?.display()),
        )?;
    } else if login() {
        key.delete_value(TITLE)?;
    }
    Ok(())
}

pub fn single_instance(sender: Sender<Action>, quiet: bool) -> Result<bool, Error> {
    let event = unsafe { CreateEventW(None, false, false, w!("Local\\com.stampede.work.open"))? };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        if !quiet {
            unsafe { SetEvent(event)? };
        }
        return Ok(false);
    }
    let cached = env::current_exe()?.with_file_name("stampede-work-update.exe");
    if cached.exists() {
        thread::spawn(move || {
            for _ in 0..20 {
                match fs::remove_file(&cached) {
                    Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                        thread::sleep(Duration::from_millis(250))
                    }
                    _ => break,
                }
            }
        });
    }
    let handle = event.0 as usize;
    thread::spawn(move || {
        while unsafe { WaitForSingleObject(HANDLE(handle as _), INFINITE) } == WAIT_OBJECT_0 {
            if sender.send(Action::Open).is_err() {
                break;
            }
        }
    });
    Ok(true)
}

pub fn dialog(message: &str, confirm: bool) -> bool {
    let flags = if confirm {
        MB_YESNO | MB_DEFBUTTON2
    } else {
        MB_OK
    };
    unsafe { MessageBoxW(None, &HSTRING::from(message), &HSTRING::from(TITLE), flags) == IDYES }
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
        shortcut
            .cast::<IPersistFile>()?
            .Load(&HSTRING::from(link), STGM_READ)?;
        let mut args = [0; 2048];
        shortcut.GetArguments(&mut args)?;
        let args = String::from_utf16_lossy(
            &args[..args.iter().position(|c| *c == 0).unwrap_or(args.len())],
        );
        let expected = format!("--app-id={id}");
        Ok(args
            .split_whitespace()
            .any(|arg| arg.trim_matches('"') == expected))
    }
}

fn installed(folder: &Path, id: &str, depth: u8) -> bool {
    fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            let path = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                return depth > 0 && installed(&path, id, depth - 1);
            }
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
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
            if path.is_file()
                && Command::new(path)
                    .arg(browser_url(url, index == 0))
                    .spawn()
                    .is_ok()
            {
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

pub fn install(package: tempfile::TempDir) -> Result<(), Error> {
    let installer = env::current_exe()?.with_file_name("stampede-work-update.exe");
    fs::rename(package.path().join("update.exe"), &installer)?;
    background(&installer).args(["/S", "/RESTART"]).spawn()?;
    Ok(())
}
