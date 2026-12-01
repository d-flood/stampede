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

pub(crate) fn adopt_orphans() {
    let _ = nix::sys::prctl::set_child_subreaper(true);
}

pub(crate) fn reap(child: Option<u32>) {
    use nix::sys::wait::{Id, WaitPidFlag, waitid, waitpid};

    while let Ok(status) = waitid(Id::All, WaitPidFlag::WEXITED | WaitPidFlag::WNOHANG | WaitPidFlag::WNOWAIT) {
        let Some(pid) = status.pid().filter(|pid| Some(pid.as_raw() as u32) != child) else { break };
        let _ = waitpid(pid, Some(WaitPidFlag::WNOHANG));
    }
}

/// This program, for starting holders.
pub fn executable() -> std::io::Result<PathBuf> {
    // Keep running this program after an update replaces its file.
    Ok(PathBuf::from("/proc/self/exe"))
}
