use tokio::sync::oneshot;
use uuid::Uuid;

use super::{Change, Chat, Chats, Request, RequestKind};
use crate::{holder::Owner, website_access::{self, Level}};

/// The user's answer to a Website access request: the level granted, or a refusal with what they said instead.
pub type Reply = Result<Level, Option<String>>;

impl Chats {
    /// Whom a Chat's Website access belongs to: its Project, or the Drawer Chat it is or works for.
    pub fn website_owner(&self, id: &str) -> Option<website_access::Owner> {
        owner(&self.get(id)?.chat.lock().unwrap())
    }

    /// Answers the requests still waiting in `owner`'s Chats that its grants now cover, so parallel calls ask once.
    pub fn release_websites(&self, owner_of: &website_access::Owner, held: impl Fn(&str) -> Option<Level>) {
        let entries = self.chats.lock().unwrap().clone();
        for entry in &entries {
            let mut transcript = entry.transcript.lock().unwrap();
            if owner(&entry.chat.lock().unwrap()).as_ref() != Some(owner_of) { continue; }
            let covered: Vec<_> = transcript.requests.iter().filter_map(|request| match &request.kind {
                RequestKind::Website { id, website, level, .. } => held(website).filter(|held| held >= level).map(|held| (id.clone(), held)),
                _ => None,
            }).collect();
            for (id, level) in covered {
                if let Some(waiting) = transcript.websites.remove(&id) { let _ = waiting.send(Ok(level)); }
            }
        }
    }

    pub fn title(&self, id: &str) -> Option<String> {
        self.get(id)?.chat.lock().unwrap().title.clone()
    }

    /// Asks the user in the Chat whether its owner may use `website` at `level`, waiting for the answer.
    pub async fn ask_website(&self, chat_id: &str, website: &str, level: Level, expected: &website_access::Owner, disconnected: impl Future<Output = ()>) -> Option<Reply> {
        let Some(entry) = self.get(chat_id) else { return Some(Err(None)) };
        let id = format!("website:{}", Uuid::new_v4());
        let (sender, receiver) = oneshot::channel();
        {
            let mut transcript = entry.transcript.lock().unwrap();
            if owner(&entry.chat.lock().unwrap()).as_ref() != Some(expected) { return None; }
            let drawer = matches!(expected, website_access::Owner::Chat(_));
            transcript.websites.insert(id.clone(), sender);
            let request = Request { kind: RequestKind::Website { id: id.clone(), website: website.to_owned(), level, drawer }, subagent: None };
            transcript.requests.push(request.clone());
            transcript.seq += 1;
            let _ = self.changed.send(Change::Request { chat_id: chat_id.to_owned(), seq: transcript.seq, request });
            self.settle(&entry, &transcript);
        }
        let reply = tokio::select! {
            reply = receiver => reply.unwrap_or(Err(None)),
            () = disconnected => Err(None),
        };
        let mut transcript = entry.transcript.lock().unwrap();
        if self.resolve(&mut transcript, chat_id, &id) {
            self.settle(&entry, &transcript);
        }
        (owner(&entry.chat.lock().unwrap()).as_ref() == Some(expected)).then_some(reply)
    }
}

fn owner(chat: &Chat) -> Option<website_access::Owner> {
    if chat.location_error.is_some() { return None; }
    Some(match &chat.owner {
        Owner::Project(project) => website_access::Owner::Project(project.clone()),
        Owner::Assistant(_) | Owner::Drawer => website_access::Owner::Chat(chat.parent.clone().unwrap_or_else(|| chat.id.clone())),
    })
}
