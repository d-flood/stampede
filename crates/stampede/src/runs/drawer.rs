use std::{ffi::OsString, fs, io, path::{Path, PathBuf}, sync::Arc, time::Duration};

use super::Runs;
use crate::{chats::Chat, files::{copy_entry, remove_entry, rename_new}, holder::Owner, paths, snapshots::Turn, website_access};

impl Runs {
    pub async fn move_chat_to_project(&self, chat_id: &str, project_id: &str) -> Result<Chat, String> {
        let _moving = self.moving_drawer.lock().await;
        let source = self.chats.movable(chat_id).map_err(|error| error.to_string())?;
        if source.owner != Owner::Drawer {
            return Err("Only a Drawer Chat can move to a Project.".into());
        }
        let projects = self.projects.list();
        let project = projects.iter().find(|project| project.id == project_id).ok_or("The Project is no longer open.")?;
        let cwd = Path::new(&project.path);
        let scratch = paths::canonicalize(&source.cwd).map_err(|error| error.to_string())?;
        let drawer = paths::canonicalize(self.data_dir.join("drawer")).map_err(|error| error.to_string())?;
        if scratch.parent() != Some(drawer.as_path()) || fs::symlink_metadata(&source.cwd).map_err(|error| error.to_string())?.is_symlink() {
            return Err("The Chat’s scratch folder is no longer in the Drawer.".into());
        }
        if cwd.starts_with(&scratch) {
            return Err("Choose a Project outside the Chat’s scratch folder.".into());
        }
        if self.chats.list().iter().any(|other| other.id != chat_id && other.cwd == source.cwd) {
            return Err("Another Chat uses this scratch folder. Close it before moving this Chat.".into());
        }
        available(&scratch, cwd).map_err(|error| error.to_string())?;
        let continuation = match &source.continuation {
            Some(path) => Some(tokio::fs::read_to_string(path).await.map_err(|error| error.to_string())?),
            None => None,
        };
        let source = self.chats.movable(chat_id).map_err(|error| error.to_string())?;
        let websites = self.grants.held(chat_id);
        tokio::time::timeout(Duration::from_secs(30), self.chats.stop(chat_id)).await
            .map_err(|_| "The Chat did not stop.")?.map_err(|error| error.to_string())?;

        let rigs = self.config.borrow().rigs.clone();
        let note = format!("FYI: Stampede moved this Chat from the Drawer to the Project at {}. Its files are now there.", project.path);
        let record = |chat: Option<Turn>| {
            let (snapshots, project, root) = (Arc::clone(&self.snapshots), project_id.to_owned(), cwd.to_owned());
            tokio::task::spawn_blocking(move || snapshots.moved(&project, &root, chat))
        };
        let result = async {
            let _ = record(None).await;
            let destination = cwd.to_owned();
            let mut transfer = tokio::task::spawn_blocking(move || Transfer::start(scratch, destination)).await.map_err(io::Error::other)??;
            if !self.projects.list().iter().any(|project| project.id == project_id) {
                return Err(io::Error::other("The Project is no longer open."));
            }
            let chat = self.chats.relocate(&source, project_id, cwd, &note, &rigs, continuation.clone()).await?;
            transfer.committed = true;
            let _ = record(Some(Turn { chat: chat.id.clone(), title: chat.title.clone().unwrap_or_else(|| chat.rig.clone()), turn: None, session: chat.session_key() })).await;
            tokio::task::spawn_blocking(move || drop(transfer)).await.map_err(io::Error::other)?;
            Ok(chat)
        }.await;
        match result {
            Ok(chat) => Ok(chat),
            Err(error) => {
                self.chats.reopen(source, &rigs, continuation).await
                    .map_err(|reopen| format!("{error}. Could not reopen the Drawer Chat: {reopen}"))?;
                for (website, level) in websites {
                    self.grants.grant(website_access::Owner::Chat(chat_id.to_owned()), &website, level, None);
                }
                Err(error.to_string())
            }
        }
    }
}

fn available(from: &Path, to: &Path) -> io::Result<Vec<OsString>> {
    let mut names = Vec::new();
    let mut clashes = Vec::new();
    for entry in fs::read_dir(from)? {
        let name = entry?.file_name();
        match fs::symlink_metadata(to.join(&name)) {
            Ok(_) => clashes.push(name.to_string_lossy().into_owned()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        names.push(name);
    }
    if !clashes.is_empty() {
        clashes.sort();
        return Err(io::Error::other(format!("Already in the Project: {}", clashes.join(", "))));
    }
    Ok(names)
}

struct Transfer {
    scratch: PathBuf,
    parked: PathBuf,
    project: PathBuf,
    moved: Vec<OsString>,
    copied: Vec<OsString>,
    committed: bool,
}

impl Transfer {
    fn start(scratch: PathBuf, project: PathBuf) -> io::Result<Self> {
        let parked = scratch.with_file_name(format!(".moving-{}", uuid::Uuid::new_v4()));
        #[cfg(windows)]
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            match rename_new(&scratch, &parked) {
                Ok(()) => break,
                #[cfg(windows)]
                Err(error) if error.raw_os_error() == Some(windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION as i32)
                    && std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
                Err(error) => return Err(io::Error::new(error.kind(), format!("Could not move {}: {error}", scratch.display()))),
            }
        }
        let mut transfer = Self { scratch, parked, project, moved: Vec::new(), copied: Vec::new(), committed: false };
        for name in available(&transfer.parked, &transfer.project)? {
            let from = transfer.parked.join(&name);
            let to = transfer.project.join(&name);
            match rename_new(&from, &to) {
                Ok(()) => transfer.moved.push(name),
                Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
                    copy_entry(&from, &to).map_err(|error| io::Error::other(format!("Could not move {}: {error}", name.to_string_lossy())))?;
                    transfer.copied.push(name);
                }
                Err(error) => return Err(io::Error::other(format!("Could not move {}: {error}", name.to_string_lossy()))),
            }
        }
        Ok(transfer)
    }
}

impl Drop for Transfer {
    fn drop(&mut self) {
        if self.committed {
            if let Err(error) = fs::remove_dir_all(&self.parked) {
                eprintln!("cannot remove {} after moving its Chat: {error}", self.parked.display());
            }
            return;
        }
        for name in &self.moved {
            if let Err(error) = rename_new(&self.project.join(name), &self.parked.join(name)) {
                eprintln!("cannot return {} to the Drawer: {error}", name.to_string_lossy());
            }
        }
        for name in &self.copied {
            if let Err(error) = remove_entry(&self.project.join(name)) {
                eprintln!("cannot roll back {}: {error}", name.to_string_lossy());
            }
        }
        if let Err(error) = rename_new(&self.parked, &self.scratch) {
            eprintln!("cannot restore {} from {}: {error}", self.scratch.display(), self.parked.display());
        }
    }
}
