use super::*;
use std::os::unix::fs::PermissionsExt;

pub(super) fn remove_program(program: &Path) -> io::Result<()> {
    let directory = crate::dirs::program_dir();
    if !directory.is_dir() || directory.is_symlink() {
        return Ok(());
    }
    let directory = crate::paths::canonicalize(directory)?;
    let link = crate::dirs::program_link();
    if let Ok(target) = fs::read_link(&link) {
        let target = link.parent().unwrap().join(target);
        if target.parent().and_then(|path| crate::paths::canonicalize(path).ok()).as_deref() == Some(directory.as_path())
        {
            fs::remove_file(link)?;
        }
    }
    if program.parent().and_then(|path| crate::paths::canonicalize(path).ok()).as_deref() == Some(directory.as_path()) {
        fs::remove_file(program).or_else(ignore_missing)?;
        let mut previous = program.as_os_str().to_owned();
        previous.push(".previous");
        fs::remove_file(Path::new(&previous)).or_else(ignore_missing)?;
    }
    Ok(())
}

pub(super) fn available(command: &str) -> bool {
    available_in(command, None)
}

pub(crate) fn available_in(command: &str, paths: Option<&str>) -> bool {
    find_program(command, paths).is_some()
}

pub(crate) fn find_program(command: &str, paths: Option<&str>) -> Option<PathBuf> {
    use nix::unistd::{access, AccessFlags};
    let executable = |path: &Path| path.is_file() && access(path, AccessFlags::X_OK).is_ok();
    let path = Path::new(command);
    if command.contains('/') {
        executable(path).then(|| path.to_owned())
    } else {
        paths.map(std::ffi::OsString::from).or_else(|| env::var_os("PATH"))
            .and_then(|paths| env::split_paths(&paths).map(|dir| dir.join(path)).find(|file| executable(file)))
    }
}

pub(crate) type UpdateFiles = Vec<u8>;
pub(crate) fn update_files(name: &str, archive: &[u8], signature: &[u8], sha256: &str) -> Result<UpdateFiles, String> {
    crate::release::program_in(name, archive, signature, sha256)
}
pub(crate) fn update_lock(program: &Path) -> PathBuf { program.with_file_name("rebuild.lock") }

pub(crate) async fn restart_update(unit: &str, _: &Installed, _: &Path, end: Option<impl FnOnce()>) -> Result<(), String> {
    super::platform::restart(unit, end).await
}

pub(crate) fn swap(installed: &Installed, _: &str, new: &UpdateFiles) -> io::Result<PathBuf> {
    let program = &installed.program;
    let mut previous = program.clone().into_os_string();
    previous.push(".previous");
    let previous = PathBuf::from(previous);
    let staged = |path: &Path| {
        let mut staged = path.as_os_str().to_owned();
        staged.push(".new");
        PathBuf::from(staged)
    };
    let (kept, replacement) = (staged(&previous), staged(program));
    let swapped = (|| {
        fs::copy(program, &kept)?;
        fs::rename(&kept, &previous)?;
        fs::write(&replacement, new)?;
        fs::set_permissions(&replacement, fs::Permissions::from_mode(0o755))?;
        fs::rename(&replacement, program)
    })();
    if swapped.is_err() {
        let _ = fs::remove_file(kept);
        let _ = fs::remove_file(replacement);
    }
    swapped.map(|()| previous)
}

pub(crate) fn restore_program(_: &str, installed: &Installed, previous: &Path) -> io::Result<()> {
    fs::rename(previous, &installed.program)
}
