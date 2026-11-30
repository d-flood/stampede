use std::{io, path::PathBuf};

pub use platform::{arguments, children, cwd, environment, parents, pids, started};

#[cfg(target_os = "linux")]
mod platform {
    use std::{fs, path::PathBuf};

    pub fn pids() -> Vec<u32> {
        fs::read_dir("/proc").into_iter().flatten().flatten()
            .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
            .collect()
    }

    /// Live processes as `(pid, parent)` pairs.
    pub fn parents() -> Vec<(u32, u32)> {
        pids().into_iter().filter_map(|pid| {
            let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
            let (_, fields) = stat.rsplit_once(") ")?;
            let mut fields = fields.split(' ');
            let (state, parent) = (fields.next()?, fields.next()?.parse().ok()?);
            (state != "Z").then_some((pid, parent))
        }).collect()
    }

    pub fn children(pid: u32) -> Vec<u32> {
        let children = fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).unwrap_or_default();
        children.split_whitespace().filter_map(|child| child.parse().ok()).collect()
    }

    pub fn arguments(pid: u32) -> Option<Vec<u8>> {
        fs::read(format!("/proc/{pid}/cmdline")).ok()
    }

    pub fn cwd(pid: u32) -> Option<PathBuf> {
        fs::read_link(format!("/proc/{pid}/cwd")).ok()
    }

    /// `pid`'s environment as `NAME=value` entries.
    pub fn environment(pid: u32) -> Vec<Vec<u8>> {
        let environment = fs::read(format!("/proc/{pid}/environ")).unwrap_or_default();
        environment.split(|byte| *byte == 0).filter(|entry| !entry.is_empty()).map(<[u8]>::to_vec).collect()
    }

    /// When a live `pid` started, which tells it apart from a later process given the same pid.
    pub fn started(pid: u32) -> Option<String> {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let (_, fields) = stat.rsplit_once(") ")?;
        if fields.starts_with('Z') { return None }
        fields.split_whitespace().nth(19).map(str::to_owned)
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::{ffi::{CStr, OsStr}, mem, os::unix::ffi::OsStrExt, path::PathBuf, ptr};

    use nix::libc;

    fn info<T>(pid: u32, flavor: libc::c_int) -> Option<T> {
        let mut info = mem::MaybeUninit::<T>::zeroed();
        let size = mem::size_of::<T>() as libc::c_int;
        let read = unsafe { libc::proc_pidinfo(pid as libc::c_int, flavor, 0, info.as_mut_ptr().cast(), size) };
        (read == size).then(|| unsafe { info.assume_init() })
    }

    fn listed(list: impl Fn(*mut libc::c_void, libc::c_int) -> libc::c_int) -> Vec<u32> {
        let count = list(ptr::null_mut(), 0);
        if count <= 0 { return Vec::new() }
        // Leaves room for processes started between the two calls.
        let mut pids = vec![0 as libc::pid_t; count as usize + 32];
        let count = list(pids.as_mut_ptr().cast(), (pids.len() * mem::size_of::<libc::pid_t>()) as libc::c_int);
        pids.truncate(count.max(0) as usize);
        pids.into_iter().filter(|pid| *pid > 0).map(|pid| pid as u32).collect()
    }

    pub fn pids() -> Vec<u32> {
        listed(|buffer, size| unsafe { libc::proc_listallpids(buffer, size) })
    }

    /// Live processes as `(pid, parent)` pairs.
    pub fn parents() -> Vec<(u32, u32)> {
        pids().into_iter().filter_map(|pid| {
            let info = info::<libc::proc_bsdinfo>(pid, libc::PROC_PIDTBSDINFO)?;
            (info.pbi_status != libc::SZOMB).then_some((pid, info.pbi_ppid))
        }).collect()
    }

    pub fn children(pid: u32) -> Vec<u32> {
        listed(|buffer, size| unsafe { libc::proc_listchildpids(pid as libc::pid_t, buffer, size) })
    }

    pub fn cwd(pid: u32) -> Option<PathBuf> {
        let info = info::<libc::proc_vnodepathinfo>(pid, libc::PROC_PIDVNODEPATHINFO)?;
        let path = unsafe { CStr::from_ptr(info.pvi_cdir.vip_path.as_ptr().cast()) };
        (!path.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(path.to_bytes())))
    }

    /// When a live `pid` started, which tells it apart from a later process given the same pid.
    pub fn started(pid: u32) -> Option<String> {
        let info = info::<libc::proc_bsdinfo>(pid, libc::PROC_PIDTBSDINFO)?;
        (info.pbi_status != libc::SZOMB).then(|| format!("{}.{:06}", info.pbi_start_tvsec, info.pbi_start_tvusec))
    }

    /// `pid`'s argc, executable path, arguments, and environment, as the kernel lays them out.
    fn procargs(pid: u32) -> Option<Vec<u8>> {
        let mut max: libc::c_int = 0;
        let mut size = mem::size_of_val(&max);
        let mut name = [libc::CTL_KERN, libc::KERN_ARGMAX];
        if unsafe { libc::sysctl(name.as_mut_ptr(), 2, (&raw mut max).cast(), &mut size, ptr::null_mut(), 0) } != 0 { return None }
        let mut buffer = vec![0u8; max.max(0) as usize];
        let mut size = buffer.len();
        let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as libc::c_int];
        if unsafe { libc::sysctl(name.as_mut_ptr(), 3, buffer.as_mut_ptr().cast(), &mut size, ptr::null_mut(), 0) } != 0 { return None }
        buffer.truncate(size);
        Some(buffer)
    }

    /// Splits `procargs` into the arguments and the environment after them.
    fn split(buffer: &[u8]) -> Option<(Vec<&[u8]>, Vec<&[u8]>)> {
        let argc = i32::from_ne_bytes(buffer.get(..4)?.try_into().ok()?).max(0) as usize;
        let mut strings = buffer[4..].split(|byte| *byte == 0);
        strings.next();
        let mut strings = strings.skip_while(|string| string.is_empty());
        let arguments = strings.by_ref().take(argc).collect();
        let environment = strings.take_while(|string| !string.is_empty()).collect();
        Some((arguments, environment))
    }

    pub fn arguments(pid: u32) -> Option<Vec<u8>> {
        Some(split(&procargs(pid)?)?.0.join(&0))
    }

    /// `pid`'s environment as `NAME=value` entries.
    pub fn environment(pid: u32) -> Vec<Vec<u8>> {
        procargs(pid).and_then(|buffer| Some(split(&buffer)?.1.into_iter().map(<[u8]>::to_vec).collect())).unwrap_or_default()
    }
}

/// `pid`'s command line, its arguments joined by spaces.
pub fn command(pid: u32) -> Option<String> {
    Some(String::from_utf8_lossy(&platform::arguments(pid)?).replace('\0', " "))
}

/// This program, for starting holders.
pub fn executable() -> io::Result<PathBuf> {
    // Linux's link still runs this program after an update replaces its file.
    if cfg!(target_os = "linux") { Ok(PathBuf::from("/proc/self/exe")) } else { std::env::current_exe() }
}
