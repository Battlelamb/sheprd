use super::{defaults::yes, hosts};
use serde::{Deserialize, Serialize};

/// A paired device, named by the daemon.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DeviceId(pub String);

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Device {
    pub id: DeviceId,
    pub name: String,
    /// Milliseconds since the Unix epoch.
    pub created_ms: u64,
    pub last_seen_ms: Option<u64>,
    /// Whether it receives push notifications.
    pub push: bool,
    /// Whether it has a stream open now.
    pub connected: bool,
    /// Whether it may borrow this computer's GitHub sign-in (`github`).
    #[serde(default = "yes")]
    pub share_github: bool,
    /// The computer that vouched for it, when another computer's user
    /// allowed it (`hosts`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    /// The other hosts it was paired with from here, or may be.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<hosts::HostLink>,
}
