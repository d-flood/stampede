use std::{io, sync::mpsc};
use tokio::sync::broadcast;
use super::{Changed, Signal};
use crate::projects::Project;

pub(super) struct Event;
pub(super) fn start(_: Project, _: broadcast::Sender<Changed>) -> io::Result<mpsc::Sender<Signal>> {
    Err(crate::windows_unsupported("File watching"))
}
