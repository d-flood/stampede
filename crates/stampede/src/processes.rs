pub use platform::{arguments, children, cwd, environment, executable, parents, pids, started};

pub(crate) use platform::{adopt_orphans, reap};
mod unix;
pub(crate) use unix::*;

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
