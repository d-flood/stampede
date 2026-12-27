//! General keeps its Chat while a new Agent Session takes over after an idle turn.

use super::*;

#[derive(Clone)]
pub(crate) struct Snapshot {
    pub chat: Chat,
    pub seq: u64,
    pub characters: usize,
}

impl Chats {
    pub(crate) fn snapshot_general(&self, id: &str) -> Option<Snapshot> {
        let entry = self.get(id)?;
        let transcript = entry.transcript.lock().unwrap();
        if !Self::settled(&entry, &transcript) { return None; }
        let chat = entry.chat.lock().unwrap();
        if !matches!(chat.owner, Owner::Assistant(_)) || chat.closing || chat.parent.is_some() || chat.errand.is_some()
            || chat.agent_session.is_none() || chat.location_error.is_some() || !chat.side_runs.is_empty()
            || chat.side_questions.iter().any(|side| side.state == SideState::Asking) { return None; }
        let characters = transcript.items.iter().map(|item| match item {
            Item::Text { text, .. } | Item::User { text, .. } => text.len(),
            _ => 0,
        }).sum();
        Some(Snapshot { chat: chat.clone(), seq: transcript.seq, characters })
    }

    pub(crate) fn still(&self, snapshot: &Snapshot) -> bool {
        self.snapshot_general(&snapshot.chat.id).is_some_and(|now| now.seq == snapshot.seq && now.chat.status_since == snapshot.chat.status_since
            && now.chat.session_key() == snapshot.chat.session_key() && now.chat.rig == snapshot.chat.rig)
    }

    pub(crate) fn caught_up(&self, chat: &Chat, items: &[Item]) -> bool {
        let Some(entry) = self.get(&chat.id) else { return false };
        let transcript = entry.transcript.lock().unwrap();
        fn prompts(items: &[Item]) -> impl DoubleEndedIterator<Item = &str> {
            items.iter().filter_map(|item| match item {
                Item::User { text, .. } => Some(text.trim()),
                _ => None,
            })
        }
        let mut live = prompts(&transcript.items);
        let Some(last) = live.next_back() else { return true };
        let mut saved = prompts(items);
        saved.next_back() == Some(last) && saved.count() >= live.count()
    }

    pub(crate) async fn summarize_general(&self, chat: &Chat, prompt: &str) -> io::Result<String> {
        let entry = self.get(&chat.id).ok_or_else(|| io::Error::other("General closed."))?;
        let mut prepared = None;
        let env = self.side_env(&entry, chat, &mut prepared).await?;
        crate::rigs::ask_agent(&self.data_dir, &chat.cwd, chat.agent, env, &chat.settings.chosen, prompt).await
    }

    /// Commit the summary while sends and the next Agent's first read are both excluded.
    pub(crate) fn rotate_general(&self, snapshot: &Snapshot, rig: &Rig, reset: bool, commit: impl FnOnce() -> io::Result<()>) -> io::Result<bool> {
        let seen = &snapshot.chat;
        let store = sessions::store(rig.agent, &rig.env);
        let Some(entry) = self.get(&seen.id) else { return Ok(false) };
        {
            let transcript = entry.transcript.lock().unwrap();
            if !Self::settled(&entry, &transcript) || transcript.seq != snapshot.seq { return Ok(false); }
            let mut chats = self.chats.lock().unwrap();
            let Some(index) = chats.iter().position(|other| Arc::ptr_eq(other, &entry)) else { return Ok(false) };
            let chat = entry.chat.lock().unwrap();
            if chat.closing || chat.status_since != seen.status_since || chat.session_key() != seen.session_key() || chat.rig != seen.rig
                || !chat.side_runs.is_empty() || chat.side_questions.iter().any(|side| side.state == SideState::Asking) { return Ok(false); }
            let mut next = Chat {
                id: chat.id.clone(), created: chat.created, dormant: true, draft: chat.draft.clone(), draft_images: chat.draft_images.clone(),
                queue_revision: chat.queue_revision, viewed_since_done: chat.viewed_since_done, status_since: chat.status_since, called: chat.called,
                ..Chat::new(chat.owner.clone(), &chat.cwd, rig, store, None)?
            };
            if !reset { next.side_questions.clone_from(&chat.side_questions); }
            if chat.rig == rig.name && chat.agent == rig.agent {
                next.settings = chat.settings.clone();
                next.restore_settings = true;
            }
            let _writing = entry.writing.lock().unwrap();
            write_record(&self.data_dir, &next)?;
            if let Err(error) = commit() {
                write_record(&self.data_dir, &chat)?;
                return Err(error);
            }
            let empty = Transcript { seq: transcript.seq + 1, ..Transcript::new(Status::Done) };
            let mut next = Entry::dormant(next, empty, Capabilities { ready: true, ..Capabilities::default() });
            if entry.driver.get().is_some() { next.predecessor = Some(watch::Sender::new(true)); }
            chats[index] = Arc::clone(entry.successor.get_or_init(|| Arc::new(next)));
        }
        entry.side.lock().unwrap().retire();
        entry.handoff.lock().unwrap().retire();
        if let Some(driver) = entry.driver.get() { driver.close(); }
        let _ = self.changed.send(Change::Chats(seen.owner.clone()));
        let _ = self.changed.send(Change::Truncated(seen.id.clone()));
        Ok(true)
    }
}
