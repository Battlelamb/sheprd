//! Making a new machine from a pinned Linux desktop image or from Apple's
//! macOS, and how far it has got.

use serde::{Deserialize, Serialize};

/// Catalog image a Linux machine is made from when a request names none.
pub const DEFAULT_LINUX_IMAGE: &str = "ubuntu-wayland";

/// What [`InstallInfo::image`] says of a machine made from Apple's newest
/// macOS, which no catalog image is called.
pub const MACOS_INSTALL: &str = "macos";

/// The broker's one machine install: which machine, from which image, and
/// where it has got to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallInfo {
    pub machine: String,
    pub image: String,
    pub phase: InstallPhase,
    /// How much of macOS is on the machine's disk, while it is
    /// [`InstallPhase::Preparing`]: a phase of its own would be one older
    /// clients cannot read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub percent: Option<u8>,
}

impl InstallInfo {
    /// Whether it makes a Mac.
    pub fn is_macos(&self) -> bool {
        self.image == MACOS_INSTALL
    }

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
    /// Laying out the machine's files, and putting macOS on its disk.
    Preparing,
    /// Stopped or failed; no machine was made. The download is kept.
    Failed { message: String },
}
