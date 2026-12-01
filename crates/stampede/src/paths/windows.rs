use std::{ffi::OsString, io, os::windows::ffi::{OsStrExt, OsStringExt}, path::{Component, Path, PathBuf, Prefix}};
use windows_sys::Win32::{
    Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives},
    System::WindowsProgramming::{DRIVE_CDROM, DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOVABLE},
};

pub(super) fn without_verbatim(path: PathBuf) -> io::Result<PathBuf> {
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else { return Ok(path) };
    let mut native = match prefix.kind() {
        Prefix::VerbatimDisk(drive) => PathBuf::from(format!("{}:", char::from(drive.to_ascii_uppercase()))),
        Prefix::VerbatimUNC(server, share) => {
            let mut prefix = OsString::from(r"\\");
            prefix.push(server);
            prefix.push(r"\");
            prefix.push(share);
            PathBuf::from(prefix)
        }
        Prefix::Verbatim(_) => return Err(io::Error::other("Path has no native drive or share")),
        _ => return Ok(path),
    };
    native.extend(parts);
    Ok(native)
}

pub(crate) fn native(path: PathBuf) -> PathBuf {
    let wide: Vec<_> = path.as_os_str().encode_wide().map(|ch| if ch == b'/' as u16 { b'\\' as u16 } else { ch }).collect();
    PathBuf::from(OsString::from_wide(&wide))
}

fn drive_root(letter: u8) -> PathBuf {
    PathBuf::from(format!("{}:\\", char::from(letter)))
}

pub(crate) fn local(path: &Path) -> bool {
    let Some(Component::Prefix(prefix)) = path.components().next() else { return false };
    let drive = match prefix.kind() {
        Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => drive,
        _ => return false,
    };
    let root: Vec<_> = drive_root(drive).as_os_str().encode_wide().chain(Some(0)).collect();
    matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, DRIVE_FIXED | DRIVE_REMOVABLE | DRIVE_CDROM | DRIVE_RAMDISK)
}

pub(crate) fn drives() -> Vec<PathBuf> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26).filter(|index| mask & (1 << index) != 0).map(|index| drive_root(b'A' + index)).filter(|path| local(path)).collect()
}
