use std::{fs, io, path::{Path, PathBuf}};

#[cfg(windows)]
#[path = "paths/windows.rs"]
mod windows;
#[cfg(windows)]
pub(crate) use windows::{drives, local, native};

#[cfg(not(windows))]
pub(crate) fn drives() -> Vec<PathBuf> { Vec::new() }

#[cfg(not(windows))]
pub(crate) fn local(_: &Path) -> bool { true }

#[cfg(not(windows))]
pub(crate) fn native(path: PathBuf) -> PathBuf { path }

pub fn canonicalize(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    let path = fs::canonicalize(path)?;
    #[cfg(windows)]
    let path = windows::without_verbatim(path)?;
    Ok(path)
}

pub(crate) fn wire(path: &Path) -> Option<String> {
    let path = path.to_str()?;
    #[cfg(windows)]
    let path = path.replace('\\', "/");
    Some(path.to_owned())
}

pub(crate) fn from_wire(path: &str) -> PathBuf {
    native(PathBuf::from(path))
}
