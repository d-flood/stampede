use std::process::Stdio;
use tokio::process::{Child, Command};
use crate::processes::{Group, Job, spawn_grouped_async};

pub(super) fn spawn_serve(port: u16, target: u16, scheme: &str) -> Result<(Child, Option<Job>), String> {
    let mut command = Command::new(crate::programs::resolve("tailscale", None));
    command.args(["serve", "--yes", &format!("--{scheme}={port}"), &format!("http://127.0.0.1:{target}")])
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let (child, job) = spawn_grouped_async(&mut command, Group::WithoutTerminal).map_err(|error| format!("Tailscale Serve: {error}"))?.into_parts();
    Ok((child, Some(job)))
}
