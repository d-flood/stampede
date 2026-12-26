//! What a server must show before a warning may lead to a sign-out, in the data its tools give with their answers:
//! - `find` answers `{"login": {"id", "name"}}`, or `{"login": null}` when no one is signed in. `id` is never used for another sign-in.
//! - `warn` answers `{"login": {"id"}, "displayed_at"}` once the warning is on that sign-in's screen.
//! - `sign_out` answers `{"login": {"id"}, "signed_out_at"}` once that sign-in has ended.
//! - `find` may add `receipts`, the latest answers of the other two, which settle one Stampede never heard.

use jiff::Timestamp;
use serde_json::Value;

use crate::assistants::calls::Role;

/// How far a server's clock may be from this Host's.
const SKEW: i64 = 2 * 60 * 1000;
const ID_CHARS: usize = 256;

pub enum Found {
    Login { id: String, name: String },
    Nobody,
    /// It didn't say which sign-in it found.
    Unclear,
}

pub fn found(data: &Value) -> Found {
    let login = &data["login"];
    if login.is_null() && data.get("login").is_some() { return Found::Nobody; }
    match (login["id"].as_str(), login["name"].as_str()) {
        (Some(id), Some(name)) if !id.trim().is_empty() && id.chars().count() <= ID_CHARS => Found::Login { id: id.to_owned(), name: name.to_owned() },
        _ => Found::Unclear,
    }
}

/// When a server says it did what was asked of it for `login` between `asked` and `now`, if it says so at all.
pub fn proof(role: Role, data: &Value, login: &str, asked: i64, now: i64) -> Option<i64> {
    let at = match role {
        Role::Read | Role::Find => return None,
        Role::Warn => &data["displayed_at"],
        Role::SignOut => &data["signed_out_at"],
    };
    let at = at.as_str()?.parse::<Timestamp>().ok()?.as_millisecond();
    (data["login"]["id"] == login && (asked - SKEW..=now + SKEW).contains(&at)).then_some(at)
}

pub fn receipt(role: Role, data: &Value, login: &str, id: &str, asked: i64, now: i64) -> Option<i64> {
    data["receipts"].as_array()?.iter().filter(|receipt| receipt["receipt"] == id).find_map(|receipt| proof(role, receipt, login, asked, now))
}
