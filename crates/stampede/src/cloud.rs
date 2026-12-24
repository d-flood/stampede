use serde::{Deserialize, Serialize};

pub(crate) const HOLDS_ONE_WORKTREE: &str = "A Cloud Host holds one worktree and nothing else.";
pub(crate) const SETTINGS_FROM_HOME: &str = "Settings come from the Home Host.";
pub(crate) const RETIRED: &str = "Cloud Hosts are retired. Create a local worktree instead; Settings › Cloud Hosts explains how to recover work left on one.";

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    Sprite,
}
