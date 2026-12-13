//! Active remote host displays and ADB-connected Android devices shared between
//! Sheprd and `sheprd-remote-control` for paired phones.
//!
//! Reuses [`FrameAnswer`], [`FrameFailure`], and size/quality normalization
//! from [`super::machines`] so VMs, remote host displays, and Android devices
//! share one wire contract and one set of bounds.

use super::{
    changes::AskId,
    machines::{
        MAX_ACTION_CHARS, MAX_FRAME_QUALITY, MAX_FRAME_WIDTH, MAX_HASH_BYTES, MAX_ID_BYTES,
        MAX_LINKS_PER_MACHINE, MAX_NAME_CHARS, MIN_FRAME_QUALITY, MIN_FRAME_WIDTH,
    },
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Most active remote/Android display sessions published in one snapshot.
pub const MAX_DISPLAY_SESSIONS: usize = 32;

/// Active remote host displays and Android devices, fenced by the daemon's
/// current layout boot ID.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct DisplaySessions {
    pub boot_id: String,
    #[serde(default)]
    pub displays: Vec<DisplaySession>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub simulators: Vec<super::device_live::Session>,
}

/// One streamable remote host display or Android device advertised to phones.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DisplaySession {
    /// Stable URL-safe identifier (`dsp-...`) used in `/api/v2/displays/{id}/frame`.
    pub id: String,
    /// Target spec (`"host"`, `"host:<id>"`, or `"android:<serial>"`).
    pub target: String,
    /// `"host_display"` or `"android_device"`.
    pub kind: String,
    /// Human-readable label (e.g. `"Pixel 9 Pro"` or `"Host Display (DP-1)"`).
    pub label: String,
    /// Lifecycle / ADB state (`"ready"`, `"device"`, `"unauthorized"`, `"offline"`).
    pub state: String,
    /// Remote host display label; absent when attached to this computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// Stable route key (`"ssh:..."` / `"remote:..."`); absent when local.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
    /// Device model or display server hint (`"Pixel 9 Pro"`, `"Wayland"`, `"X11"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Chat pane IDs currently bound to this display.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub panes: Vec<String>,
    /// Monotonic count of agent actions on this display for mobile "On action" mode.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub action_seq: u64,
    /// Brief privacy-safe description of the most recent agent action.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_action: Option<String>,
}

fn is_zero(v: &u64) -> bool {
    *v == 0
}

impl DisplaySessions {
    pub fn valid(&self) -> bool {
        !self.boot_id.is_empty()
            && self.boot_id.len() <= 128
            && self.simulators.len() <= 8
            && self
                .simulators
                .iter()
                .all(super::device_live::Session::valid)
            && self
                .simulators
                .iter()
                .map(|s| &s.id)
                .collect::<HashSet<_>>()
                .len()
                == self.simulators.len()
            && self.displays.len() <= MAX_DISPLAY_SESSIONS
            && self.displays.iter().all(DisplaySession::valid)
            && self
                .displays
                .iter()
                .map(|d| d.id.as_str())
                .collect::<HashSet<_>>()
                .len()
                == self.displays.len()
    }

    pub fn find(&self, id: &str) -> Option<&DisplaySession> {
        self.displays.iter().find(|d| d.id == id)
    }
}

impl DisplaySession {
    pub fn valid(&self) -> bool {
        valid_id(&self.id)
            && valid_label(&self.target)
            && matches!(self.kind.as_str(), "host_display" | "android_device")
            && valid_label(&self.label)
            && valid_label(&self.state)
            && self.host.as_deref().is_none_or(valid_label)
            && self.host_id.as_deref().is_none_or(valid_id)
            && self.model.as_deref().is_none_or(valid_label)
            && self.panes.len() <= MAX_LINKS_PER_MACHINE
            && self.panes.iter().all(|p| valid_id(p))
            && self.last_action.as_deref().is_none_or(valid_action)
    }
}

/// One phone's pending request for a live display JPEG frame.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DisplayFrameAsk {
    pub id: AskId,
    pub session_id: String,
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub width: u32,
    pub quality: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
}

impl DisplayFrameAsk {
    pub fn valid(&self) -> bool {
        self.id.0 > 0
            && valid_id(&self.session_id)
            && valid_label(&self.target)
            && self.host.as_deref().is_none_or(valid_id)
            && (MIN_FRAME_WIDTH..=MAX_FRAME_WIDTH).contains(&self.width)
            && (MIN_FRAME_QUALITY..=MAX_FRAME_QUALITY).contains(&self.quality)
            && self.since.as_deref().is_none_or(valid_hash)
    }
}

fn valid_label(text: &str) -> bool {
    !text.is_empty()
        && text.chars().count() <= MAX_NAME_CHARS
        && !text.chars().any(char::is_control)
}

fn valid_id(text: &str) -> bool {
    !text.is_empty() && text.len() <= MAX_ID_BYTES && !text.chars().any(char::is_control)
}

fn valid_hash(text: &str) -> bool {
    !text.is_empty() && text.len() <= MAX_HASH_BYTES && !text.chars().any(char::is_control)
}

fn valid_action(text: &str) -> bool {
    !text.is_empty()
        && text.chars().count() <= MAX_ACTION_CHARS
        && !text.chars().any(char::is_control)
}
