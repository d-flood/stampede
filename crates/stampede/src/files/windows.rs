use std::{fs, io, os::windows::{ffi::OsStrExt, fs::{FileTypeExt, OpenOptionsExt, symlink_dir, symlink_file}, io::FromRawHandle}, path::Path, ptr};
use windows_sys::Win32::{
    Foundation::{ERROR_ACCESS_DENIED, ERROR_PRIVILEGE_NOT_HELD, ERROR_SHARING_VIOLATION, GENERIC_WRITE, INVALID_HANDLE_VALUE, LocalFree},
    Security::{SECURITY_ATTRIBUTES, Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1}},
    Storage::FileSystem::{CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_DELETE, FILE_SHARE_READ, MoveFileExW},
};
use super::StagedUpload;

pub(super) fn stage_upload(parent: &Path) -> io::Result<(fs::File, StagedUpload)> {
    let (file, temporary) = tempfile::Builder::new()
        .prefix(".stampede-upload-")
        .make_in(parent, |path| fs::OpenOptions::new().write(true).create_new(true).share_mode(FILE_SHARE_DELETE).open(path))?
        .into_parts();
    Ok((file, StagedUpload::Named(temporary)))
}

pub(super) fn publish_upload(staged: StagedUpload, file: fs::File, path: &Path) -> io::Result<()> {
    drop(file);
    let StagedUpload::Named(temporary) = staged;
    rename_new(&temporary, path)
}

pub(crate) fn rename_when_unlocked(from: &Path, to: &Path) -> io::Result<()> {
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match rename_new(from, to) {
            Err(error) if matches!(error.raw_os_error().map(|code| code as u32), Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION))
                && Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            result => return result,
        }
    }
}

pub(crate) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    let wide = |path: &Path| -> io::Result<Vec<u16>> {
        let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let path = fs::canonicalize(parent)?.join(path.file_name().ok_or(io::ErrorKind::InvalidInput)?);
        Ok(path.as_os_str().encode_wide().chain([0]).collect())
    };
    let (from_wide, to_wide) = (wide(from)?, wide(to)?);
    if unsafe { MoveFileExW(from_wide.as_ptr(), to_wide.as_ptr(), 0) } != 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if fs::symlink_metadata(to).is_ok() {
        return Err(io::Error::from(io::ErrorKind::AlreadyExists));
    }
    Err(error)
}

pub(super) fn copy_symlink(source: &Path, destination: &Path) -> io::Result<()> {
    let target = fs::read_link(source)?;
    let result = if fs::symlink_metadata(source)?.file_type().is_symlink_dir() {
        symlink_dir(&target, destination)
    } else {
        symlink_file(&target, destination)
    };
    match result {
        Err(error) if error.raw_os_error() == Some(ERROR_PRIVILEGE_NOT_HELD as i32) => {
            super::copy_entry(&fs::canonicalize(source)?, destination)
        }
        result => result,
    }
}

pub(crate) fn create_private_file(path: &Path, exclusive: bool) -> io::Result<fs::File> {
    if !exclusive {
        match fs::remove_file(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {},
            result => result?,
        }
    }
    let path = std::path::absolute(path)?;
    let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut descriptor = ptr::null_mut();
    // Protect the file from inherited access rights; grant full access to its owner.
    let converted = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(windows_sys::w!("D:P(A;;GA;;;OW)"), SDDL_REVISION_1, &mut descriptor, ptr::null_mut())
    };
    if converted == 0 { return Err(io::Error::last_os_error()); }
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    let handle = unsafe { CreateFileW(name.as_ptr(), GENERIC_WRITE, FILE_SHARE_READ, &attributes, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, ptr::null_mut()) };
    let result = if handle == INVALID_HANDLE_VALUE {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { fs::File::from_raw_handle(handle) })
    };
    unsafe { LocalFree(descriptor); }
    result
}
