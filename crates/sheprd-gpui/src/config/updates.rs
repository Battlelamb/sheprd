//! `[updates]`: how and which published releases the in-app updater installs.
pub use crate::updater::UpdateChannel;
use serde::Deserialize;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct UpdatesConfig {
    pub auto_update: bool,
    /// Keep installed coding agent CLIs (Claude, Codex, Antigravity, OpenCode,
    /// Pi, etc.) up to date in the background so new models appear right away.
    pub auto_update_clis: bool,
    pub channel: UpdateChannel,
}

impl Default for UpdatesConfig {
    fn default() -> Self {
        Self {
            auto_update: false,
            auto_update_clis: true,
            channel: UpdateChannel::default(),
        }
    }
}
