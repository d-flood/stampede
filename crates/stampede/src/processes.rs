pub use platform::{arguments, children, cwd, environment, executable, parents, pids, started};

pub(crate) use platform::{adopt_orphans, reap};
#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub(crate) use unix::*;
#[cfg(windows)]
#[path = "processes/windows.rs"]
mod platform;
#[cfg(windows)]
pub(crate) use platform::{Detach, detach, Group, spawn_grouped, spawn_grouped_async, end_group, DescendantKind, DescendantShutdown, foreground, lower_priority, Holder, holders, end_holders};

#[cfg(target_os = "linux")]
#[path = "processes/linux.rs"]
mod platform;

#[cfg(target_os = "macos")]
#[path = "processes/macos.rs"]
mod platform;

/// `pid`'s command line, its arguments joined by spaces.
pub fn command(pid: u32) -> Option<String> {
    Some(String::from_utf8_lossy(&platform::arguments(pid)?).replace('\0', " "))
}
