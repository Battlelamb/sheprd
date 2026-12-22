//! Making a new machine from a pinned Linux desktop image, and how far it has got.

use serde::{Deserialize, Serialize};

/// Catalog image a Linux machine is made from when a request names none.
pub const DEFAULT_LINUX_IMAGE: &str = "ubuntu-wayland";

/// The broker's one machine install: which machine, from which image, and
/// where it has got to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallInfo {
    pub machine: String,
    pub image: String,
    pub phase: InstallPhase,
}

impl InstallInfo {
    /// Whether the install still runs, so another must wait.
    pub fn running(&self) -> bool {
        !matches!(self.phase, InstallPhase::Failed { .. })
    }
}

/// Where an install has got to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InstallPhase {
    /// Fetching the image; `total_bytes` is zero until the server says.
    Downloading { done_bytes: u64, total_bytes: u64 },
    /// Checking the image's SHA-256 digest.
    Verifying,
    /// Converting the image and laying out the machine's files.
    Preparing,
    /// Stopped or failed; no machine was made. The download is kept.
    Failed { message: String },
}
