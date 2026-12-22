//! A computer's virtual machines on disk, and the host pieces that make and
//! run them without an app: machine folders, images, settings, guest
//! metadata, boot configuration, installers, and the hypervisor backends'
//! configuration (Virtualization.framework on macOS, QEMU/KVM on Linux).
//!
//! The app that runs a machine owns its lifetime, picture, and agent
//! connection; this crate holds what any such host shares.

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod agent;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod backend;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod configuration;
mod error;
pub mod guide;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod image;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod install;
pub mod metadata;
pub mod progress;
pub mod remote;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod settings;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod store;

pub use error::{Error, Result};
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use settings::{Display, Limits, Patch, Settings};

/// The most pixels on a side of a machine's screen.
pub const MAX_DISPLAY_SIDE: u16 = 8192;

use serde::{Deserialize, Serialize};
use std::fmt;

/// The longest name a machine takes.
const MAX_NAME_BYTES: usize = 64;

/// A machine's name, which is the name of its folder. It comes from the
/// command line and from saved tabs, so it is checked whenever it is read.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Name(String);

impl Name {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Name {
    type Error = Error;

    /// ASCII letters, digits, `-`, and `_`, starting with a letter or digit,
    /// so a name can neither leave the machines' folder nor look like an
    /// option.
    fn try_from(name: String) -> Result<Self> {
        let valid = !name.is_empty()
            && name.len() <= MAX_NAME_BYTES
            && name.starts_with(|first: char| first.is_ascii_alphanumeric())
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
        if valid {
            Ok(Self(name))
        } else {
            Err(Error::InvalidName)
        }
    }
}

impl From<Name> for String {
    fn from(name: Name) -> Self {
        name.0
    }
}

impl fmt::Display for Name {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests;
