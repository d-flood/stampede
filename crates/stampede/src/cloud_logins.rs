use std::{collections::BTreeMap, fs, io, path::{Path, PathBuf}, sync::OnceLock};

use serde::{Deserialize, Serialize};

const CLAUDE_TOKEN_ENV: &str = "CLAUDE_CODE_OAUTH_TOKEN";
pub const CLAUDE_LOGIN_HINT: &str = "Claude Code has no login on this Cloud Host. Add a token in Settings › Cloud Hosts.";

#[derive(Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct Logins {
    pub claude: Option<String>,
    pub gh: Option<String>,
}

fn path(data: &Path) -> PathBuf { data.join("cloud-logins.json") }

impl Logins {
    pub fn read(data: &Path) -> io::Result<Self> {
        match fs::read(path(data)) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    pub fn environment(&self) -> BTreeMap<String, String> {
        [(CLAUDE_TOKEN_ENV, &self.claude), ("GH_TOKEN", &self.gh)].into_iter()
            .filter_map(|(name, value)| value.as_ref().map(|value| (name.to_owned(), value.clone()))).collect()
    }

    pub fn has_claude(env: &BTreeMap<String, String>) -> bool {
        env.get(CLAUDE_TOKEN_ENV).is_some_and(|value| !value.is_empty())
    }

    pub fn redact(env: &BTreeMap<String, String>, mut text: String) -> String {
        for key in [CLAUDE_TOKEN_ENV, "GH_TOKEN"] {
            if let Some(secret) = env.get(key).filter(|value| !value.is_empty()) { text = text.replace(secret, "[redacted]"); }
        }
        text
    }
}

static CLOUD_DATA: OnceLock<PathBuf> = OnceLock::new();

pub fn github_environment() -> Option<(&'static str, String)> {
    let logins = Logins::read(CLOUD_DATA.get()?).ok()?;
    logins.gh.map(|token| ("GH_TOKEN", token))
}
