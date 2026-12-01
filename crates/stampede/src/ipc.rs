use std::{io, path::{Path, PathBuf}};

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::{BlockingListener, BlockingStream, Listener, Stream, OwnedReadHalf, OwnedWriteHalf, alive, connect, connect_blocking, remove};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

pub fn gone(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound)
}

pub fn short_temp_dir(directory: &Path) -> io::Result<PathBuf> {
    #[cfg(unix)]
    { unix::alias(directory) }
    #[cfg(not(unix))]
    { Ok(directory.to_owned()) }
}

pub fn remove_temp_alias(directory: &Path) -> io::Result<()> {
    #[cfg(unix)]
    { std::fs::remove_file(unix::alias_path(directory)) }
    #[cfg(not(unix))]
    { let _ = directory; Ok(()) }
}
