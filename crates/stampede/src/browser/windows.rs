use std::process::Stdio;
use tokio::process::{Child, Command};
use crate::processes::{Group, Job, spawn_grouped_async};
use super::{Failure, upstream};

pub(super) fn spawn_serve(port: u16) -> Result<(Child, Option<Job>), Failure> {
    let mut command = Command::new(crate::programs::resolve("tailscale", None));
    command.args(["serve", "--yes", &format!("--https={port}"), &format!("http://127.0.0.1:{port}")])
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let (child, job) = spawn_grouped_async(&mut command, Group::WithoutTerminal).map_err(upstream)?.into_parts();
    Ok((child, Some(job)))
}
