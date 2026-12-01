use std::{fs, io, os::windows::{ffi::OsStrExt, io::FromRawHandle}, path::Path, ptr};
use windows_sys::Win32::{
    Foundation::{GENERIC_WRITE, INVALID_HANDLE_VALUE, LocalFree},
    Security::{SECURITY_ATTRIBUTES, Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1}},
    Storage::FileSystem::{CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ},
};
use super::StagedUpload;

pub(super) fn stage_upload(_: &Path) -> io::Result<(fs::File, StagedUpload)> { Err(crate::windows_unsupported("Upload")) }
pub(super) fn publish_upload(_: StagedUpload, _: fs::File, _: &Path) -> io::Result<()> { Err(crate::windows_unsupported("Upload")) }
pub(super) fn rename_new(_: &Path, _: &Path) -> io::Result<()> { Err(crate::windows_unsupported("Rename")) }
pub(super) fn copy_symlink(_: &Path, _: &Path) -> io::Result<()> { Err(crate::windows_unsupported("Copying symlinks")) }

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
