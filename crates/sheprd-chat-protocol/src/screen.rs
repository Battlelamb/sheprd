//! Display inventory and ACP handshake with the portable screen wire API.
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};

pub use sheprd_machine_screen::{
    CONFIG_LEN, CONFIG_MAGIC, FLAG_HEARTBEAT, FRAME_MAGIC, FrameHeader, HEADER_LEN,
    MAX_SCREEN_DIMENSION, MAX_STREAM_BYTES_PER_SEC, MAX_STREAM_DIMENSION, MAX_STREAM_JPEG_BYTES,
    MAX_STREAM_PIXELS, RateVerdict, ScreenError, StreamRateLimiter, StreamSpec, decode_config,
    decode_header, encode_config, encode_header, jpeg_sof_dimensions, validate_jpeg_dimensions,
};

/// Hard cap on the initial JSON handshake envelope.
pub const MAX_HANDSHAKE_BYTES: usize = 16 * 1024;
/// Maximum displays advertised by one host in an inventory reply.
pub const MAX_DISPLAYS: usize = 32;
/// Maximum characters in an ADB serial or display identifier.
pub const MAX_TARGET_ID_LEN: usize = 64;

/// Initial length-prefixed JSON handshake sent by `sheprd-acp display stream`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct StreamHandshake {
    pub ok: bool,
    #[serde(default)]
    pub stream: bool,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Writes a 4-byte big-endian length-prefixed JSON handshake.
pub fn write_handshake(writer: &mut impl Write, handshake: &StreamHandshake) -> io::Result<()> {
    let bytes = serde_json::to_vec(handshake).map_err(io::Error::other)?;
    if bytes.len() > MAX_HANDSHAKE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "stream handshake exceeds size limit",
        ));
    }
    let len = u32::try_from(bytes.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "stream handshake too large"))?;
    writer.write_all(&len.to_be_bytes())?;
    writer.write_all(&bytes)?;
    writer.flush()
}

/// Reads a 4-byte big-endian length-prefixed JSON handshake.
pub fn read_handshake(reader: &mut impl Read) -> io::Result<StreamHandshake> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf)?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_HANDSHAKE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid stream handshake length",
        ));
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload)?;
    serde_json::from_slice(&payload).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Kind of streamable display advertised by a host.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayKind {
    HostDisplay,
    AndroidDevice,
}

/// How an Android device is connected to its host's ADB server.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AndroidTransport {
    Usb,
    Emulator,
    Tcp,
}

/// One streamable display reported by `sheprd-acp display list --json`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DisplayDescriptor {
    /// Target spec accepted by `--target`: `"host"`, `"host:<id>"`, or `"android:<serial>"`.
    pub id: String,
    pub kind: DisplayKind,
    pub label: String,
    /// Lifecycle / ADB state (`"ready"`, `"device"`, `"unauthorized"`, `"offline"`).
    pub state: String,
    pub online: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serial: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<AndroidTransport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
}

/// Inventory reply from `sheprd-acp display list --json`.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct DisplayInventory {
    #[serde(default)]
    pub displays: Vec<DisplayDescriptor>,
}

/// Parsed `--target` specification for `sheprd-acp display`.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum DisplayTargetSpec {
    Host { display_id: Option<String> },
    Android { serial: String },
}

impl DisplayTargetSpec {
    pub fn parse(raw: &str) -> Result<Self, ScreenError> {
        if raw == "host" {
            return Ok(Self::Host { display_id: None });
        }
        if let Some(id) = raw.strip_prefix("host:") {
            if !valid_target_id(id) {
                return Err(ScreenError::InvalidTargetId);
            }
            return Ok(Self::Host {
                display_id: Some(id.to_owned()),
            });
        }
        if let Some(serial) = raw.strip_prefix("android:") {
            if !valid_target_id(serial) {
                return Err(ScreenError::InvalidTargetId);
            }
            return Ok(Self::Android {
                serial: serial.to_owned(),
            });
        }
        Err(ScreenError::InvalidTargetSpec)
    }

    pub fn as_arg(&self) -> String {
        match self {
            Self::Host { display_id: None } => "host".to_owned(),
            Self::Host {
                display_id: Some(id),
            } => format!("host:{id}"),
            Self::Android { serial } => format!("android:{serial}"),
        }
    }
}

/// Validates an ADB serial or host display identifier: 1..=64 safe ASCII
/// characters, never starting with `-` (blocks CLI option injection).
pub fn valid_target_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_TARGET_ID_LEN
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
}

#[cfg(test)]
mod tests;
