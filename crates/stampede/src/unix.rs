use std::{
    fs::{self, File},
    io,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};

pub struct SocketPath {
    path: PathBuf,
    _directory: Option<File>,
}

impl AsRef<Path> for SocketPath {
    fn as_ref(&self) -> &Path { &self.path }
}

pub fn path(path: &Path) -> io::Result<SocketPath> {
    if path.as_os_str().len() < 100 {
        return Ok(SocketPath { path: path.to_owned(), _directory: None });
    }
    let parent = path.parent().ok_or_else(|| io::Error::other("socket has no directory"))?;
    let name = path.file_name().ok_or_else(|| io::Error::other("socket has no filename"))?;
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        let directory = File::open(parent)?;
        let short = PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd())).join(name);
        Ok(SocketPath { path: short, _directory: Some(directory) })
    }
    #[cfg(not(target_os = "linux"))]
    Ok(SocketPath { path: alias(parent)?.join(name), _directory: None })
}

pub fn alias_path(target: &Path) -> PathBuf {
    let name: String = Sha256::digest(target.as_os_str().as_encoded_bytes()).iter().take(8).map(|byte| format!("{byte:02x}")).collect();
    PathBuf::from(format!("/tmp/stampede-{}", nix::unistd::geteuid())).join(name)
}

/// Links a short path to `target`, since Chrome and others bind Unix sockets beneath it and a socket path must fit in
/// 104 bytes on macOS and 108 on Linux.
pub fn alias(target: &Path) -> io::Result<PathBuf> {
    let link = alias_path(target);
    let base = link.parent().expect("an alias has a parent");
    match fs::DirBuilder::new().mode(0o700).create(base) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {},
        result => result?,
    }
    let metadata = fs::symlink_metadata(base)?;
    if !metadata.is_dir() || metadata.uid() != nix::unistd::geteuid().as_raw() || metadata.mode() & 0o077 != 0 {
        return Err(io::Error::other(format!("{} is not a private directory", base.display())));
    }
    match std::os::unix::fs::symlink(target, &link) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists && fs::read_link(&link)? == target => {},
        result => result?,
    }
    Ok(link)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::{UnixListener, UnixStream};

    #[test]
    fn a_long_socket_path_connects_through_its_directory() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("a".repeat(120));
        std::fs::create_dir(&directory).unwrap();
        let socket = directory.join("test.sock");
        let address = path(&socket).unwrap();
        let listener = UnixListener::bind(&address).unwrap();
        let _connection = UnixStream::connect(&address).unwrap();
        listener.accept().unwrap();
        assert!(socket.exists());
    }
}
