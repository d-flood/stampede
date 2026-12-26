use std::{
    fs, io,
    path::{Path, PathBuf},
};

use tokio::sync::watch;

use crate::config::Edition;

/// Tells a Stampede Work installation that predates Terminals in Work where to find them, once.
pub struct TerminalNotice {
    file: PathBuf,
    due: watch::Sender<bool>,
}

impl TerminalNotice {
    /// Call before Layouts loads: the directory it creates marks a Host that has served before.
    pub fn load(data_dir: &Path, edition: Edition) -> io::Result<Self> {
        let file = data_dir.join("terminal-notice");
        let due = match fs::read(&file) {
            Ok(saved) => saved == b"due",
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let due = edition == Edition::Work && data_dir.join("devices").is_dir();
                fs::create_dir_all(data_dir)?;
                fs::write(&file, if due { "due" } else { "seen" })?;
                due
            }
            Err(error) => return Err(error),
        };
        Ok(Self { file, due: watch::Sender::new(due) })
    }

    pub fn subscribe(&self) -> watch::Receiver<bool> {
        self.due.subscribe()
    }

    /// Hides the notice on every Device.
    pub fn acknowledge(&self) -> io::Result<()> {
        fs::write(&self.file, "seen")?;
        self.due.send_if_modified(|due| std::mem::take(due));
        Ok(())
    }
}
