use std::os::windows::io::OwnedHandle;
use tokio::process::Child;
use super::{Failure, upstream};

pub(super) fn spawn_serve(_: u16) -> Result<(Child, Option<OwnedHandle>), Failure> {
    Err(upstream(crate::windows_unsupported("Browser exposure")))
}
