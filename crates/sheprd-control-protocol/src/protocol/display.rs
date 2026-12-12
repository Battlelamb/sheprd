//! Control-socket operations for live remote host displays and ADB-connected
//! Android devices (`sheprd display list|open|close|screenshot`).

use serde::{Deserialize, Serialize};

/// Wait budget for remote SSH discovery or single-frame capture.
pub const DISPLAY_WAIT_SECONDS: u64 = 20;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum DisplayOp {
    Device {
        target: String,
        pane: Option<String>,
        mode: DeviceMode,
    },
    /// List streamable displays on this computer (Android devices) or a connected remote host.
    List {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
    },
    /// Open the inline live display viewer in a chat pane.
    Open {
        target: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pane: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
    },
    /// Close the inline live display viewer in a chat pane.
    Close {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pane: Option<String>,
    },
    /// Capture one scaled JPEG frame and save it to `path`.
    Screenshot {
        target: String,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<u32>,
    },
}

impl DisplayOp {
    pub fn wait_seconds(&self) -> u64 {
        match self {
            Self::Device { .. } | Self::List { .. } | Self::Screenshot { .. } => {
                DISPLAY_WAIT_SECONDS
            }
            Self::Open { .. } | Self::Close { .. } => 0,
        }
    }
}

/// One streamable display reported by `sheprd display list`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayItem {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub state: String,
    pub online: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serial: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reply {
    Device {
        id: String,
        managed: bool,
        phone_controlled: bool,
    },
    Displays {
        host: String,
        displays: Vec<DisplayItem>,
    },
    Opened {
        pane: String,
        target: String,
    },
    Closed {
        pane: String,
    },
    Screenshot {
        target: String,
        path: String,
        width: u32,
        height: u32,
        bytes: usize,
    },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceMode {
    Attach,
    Status,
    Detach,
    Input(String),
}
impl std::fmt::Debug for DeviceMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Attach => "Attach",
            Self::Status => "Status",
            Self::Detach => "Detach",
            Self::Input(_) => "Input(private)",
        })
    }
}
