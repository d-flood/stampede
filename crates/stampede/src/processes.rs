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
pub(crate) use platform::{Job, terminal_status, terminal_cwd, Detach, detach, Group, spawn_agent, spawn_grouped_async, end_group, DescendantKind, DescendantShutdown, lower_priority, Holder, holders, end_holders};

#[cfg(target_os = "linux")]
#[path = "processes/linux.rs"]
mod platform;

#[cfg(target_os = "macos")]
#[path = "processes/macos.rs"]
mod platform;

/// The command line on Unix, or program name on Windows.
pub fn command(pid: u32) -> Option<String> {
    #[cfg(unix)]
    { Some(String::from_utf8_lossy(&platform::arguments(pid)?).replace('\0', " ")) }
    #[cfg(windows)]
    { platform::command(pid) }
}

#[cfg(windows)]
pub use platform::terminal_shell;

#[cfg(unix)]
pub(crate) type AgentChild = tokio::process::Child;
#[cfg(windows)]
pub(crate) type AgentChild = platform::Grouped<tokio::process::Child>;

pub(crate) fn spawn_agent_async(command: &mut tokio::process::Command) -> std::io::Result<AgentChild> {
    #[cfg(unix)]
    { command.spawn() }
    #[cfg(windows)]
    { spawn_grouped_async(command, Group::WithoutTerminal) }
}
