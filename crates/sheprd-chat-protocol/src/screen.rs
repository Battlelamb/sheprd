//! Shared binary wire format, rate limiter, JPEG dimension guard, and display
//! inventory types for live display streaming (VMs, remote host displays, and
//! ADB-connected Android devices).
//!
//! Kept pure `std` + `serde` (no `Instant`, OS APIs, or image crate) so
//! `sheprd-acp`, `sheprd-gpui`, `sheprd-remote-control`, and WASM viewers share
//! one canonical wire contract.

use serde::{Deserialize, Serialize};
use std::{
    io::{self, Read, Write},
    time::Duration,
};
use thiserror::Error;

/// 4-byte magic prefix for producer -> viewer binary frame headers.
pub const FRAME_MAGIC: [u8; 4] = *b"SHFM";
/// 4-byte magic prefix for viewer -> producer live reconfigure packets.
pub const CONFIG_MAGIC: [u8; 4] = *b"SHCF";
/// Binary frame header byte size: magic(4) + w(4) + h(4) + hash(8) + flags(4) + len(4).
pub const HEADER_LEN: usize = 28;
/// Binary control packet byte size: magic(4) + w(4) + q(1) + fps(1) + reserved(2).
pub const CONFIG_LEN: usize = 12;
/// Frame header flag indicating an idle keep-alive heartbeat (0 JPEG bytes).
pub const FLAG_HEARTBEAT: u32 = 1;
/// Hard cap on a single streamed JPEG payload.
pub const MAX_STREAM_JPEG_BYTES: usize = 4 << 20;
/// Hard cap on announced screen pixel dimensions.
pub const MAX_SCREEN_DIMENSION: u32 = 16_384;
/// Hard cap on decoded stream JPEG pixel width/height to block decompression bombs.
pub const MAX_STREAM_DIMENSION: u32 = 4_096;
/// Hard cap on decoded stream JPEG pixel count (width * height).
pub const MAX_STREAM_PIXELS: u64 = 4_096 * 2_560;
/// Hard cap on incoming stream bytes per 1-second window.
pub const MAX_STREAM_BYTES_PER_SEC: usize = 32 << 20;
/// Hard cap on the initial JSON handshake envelope.
pub const MAX_HANDSHAKE_BYTES: usize = 16 * 1024;
/// Maximum displays advertised by one host in an inventory reply.
pub const MAX_DISPLAYS: usize = 32;
/// Maximum characters in an ADB serial or display identifier.
pub const MAX_TARGET_ID_LEN: usize = 64;

/// Errors returned by binary stream framing and target validation.
#[derive(Debug, Error, Eq, PartialEq)]
pub enum ScreenError {
    #[error("unexpected stream frame magic")]
    BadFrameMagic,
    #[error("unexpected stream config magic")]
    BadConfigMagic,
    #[error("stream frame exceeds size limit")]
    FrameTooLarge,
    #[error("heartbeat frame must not carry a payload")]
    HeartbeatPayload,
    #[error("invalid stream frame dimensions or length")]
    InvalidFrameHeader,
    #[error("invalid display target identifier")]
    InvalidTargetId,
    #[error("unsupported display target format")]
    InvalidTargetSpec,
}

/// Requested capture profile for a viewer lease.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct StreamSpec {
    /// Maximum longest-edge (or width) pixel bound (`160..=2560`).
    pub width: u32,
    /// JPEG quality (`20..=95`).
    pub quality: u8,
    /// Maximum frame rate (`1..=60`).
    pub max_fps: u8,
}

impl StreamSpec {
    pub fn new(width: u32, quality: u8, max_fps: u8) -> Self {
        Self {
            width: width.clamp(160, 2560),
            quality: quality.clamp(20, 95),
            max_fps: max_fps.clamp(1, 60),
        }
    }

    pub fn merge(specs: impl IntoIterator<Item = Self>) -> Option<Self> {
        specs.into_iter().reduce(|acc, next| Self {
            width: acc.width.max(next.width),
            quality: acc.quality.max(next.quality),
            max_fps: acc.max_fps.max(next.max_fps),
        })
    }

    /// Computes even target `(width, height)` bounding the longest edge to
    /// `self.width` so tall portrait phone screens (e.g. 9:20) never emit
    /// oversized portrait JPEGs.
    pub fn scaled_dimensions(&self, screen_w: u32, screen_h: u32) -> (u32, u32) {
        if screen_w == 0 || screen_h == 0 {
            return (0, 0);
        }
        let max_dim = self.width.clamp(160, 2560);
        let longest = screen_w.max(screen_h);
        if longest <= max_dim {
            return (screen_w, screen_h);
        }
        let scale_num = u64::from(max_dim);
        let scale_den = u64::from(longest);
        let w = ((u64::from(screen_w) * scale_num) / scale_den) as u32;
        let h = ((u64::from(screen_h) * scale_num) / scale_den) as u32;
        ((w & !1).max(2), (h & !1).max(2))
    }
}

/// Decoded 28-byte `SHFM` binary frame header.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameHeader {
    pub screen_w: u32,
    pub screen_h: u32,
    pub hash: u64,
    pub flags: u32,
    pub jpeg_len: usize,
}

impl FrameHeader {
    pub fn is_heartbeat(&self) -> bool {
        self.flags & FLAG_HEARTBEAT != 0
    }
}

/// Encodes a 28-byte `SHFM` frame header.
pub fn encode_header(header: FrameHeader) -> [u8; HEADER_LEN] {
    let mut out = [0u8; HEADER_LEN];
    out[0..4].copy_from_slice(&FRAME_MAGIC);
    out[4..8].copy_from_slice(&header.screen_w.to_be_bytes());
    out[8..12].copy_from_slice(&header.screen_h.to_be_bytes());
    out[12..20].copy_from_slice(&header.hash.to_be_bytes());
    out[20..24].copy_from_slice(&header.flags.to_be_bytes());
    let len = u32::try_from(header.jpeg_len).unwrap_or(u32::MAX);
    out[24..28].copy_from_slice(&len.to_be_bytes());
    out
}

/// Decodes and validates a 28-byte `SHFM` header.
pub fn decode_header(buf: &[u8; HEADER_LEN]) -> Result<FrameHeader, ScreenError> {
    if buf[0..4] != FRAME_MAGIC {
        return Err(ScreenError::BadFrameMagic);
    }
    let screen_w = u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]);
    let screen_h = u32::from_be_bytes([buf[8], buf[9], buf[10], buf[11]]);
    let hash = u64::from_be_bytes([
        buf[12], buf[13], buf[14], buf[15], buf[16], buf[17], buf[18], buf[19],
    ]);
    let flags = u32::from_be_bytes([buf[20], buf[21], buf[22], buf[23]]);
    let jpeg_len = u32::from_be_bytes([buf[24], buf[25], buf[26], buf[27]]) as usize;
    if jpeg_len > MAX_STREAM_JPEG_BYTES {
        return Err(ScreenError::FrameTooLarge);
    }
    if flags & FLAG_HEARTBEAT != 0 {
        if jpeg_len != 0 {
            return Err(ScreenError::HeartbeatPayload);
        }
    } else if screen_w == 0
        || screen_h == 0
        || screen_w > MAX_SCREEN_DIMENSION
        || screen_h > MAX_SCREEN_DIMENSION
        || jpeg_len < 4
    {
        return Err(ScreenError::InvalidFrameHeader);
    }
    Ok(FrameHeader {
        screen_w,
        screen_h,
        hash,
        flags,
        jpeg_len,
    })
}

/// Encodes a 12-byte `SHCF` live reconfigure control packet.
pub fn encode_config(spec: StreamSpec) -> [u8; CONFIG_LEN] {
    let spec = StreamSpec::new(spec.width, spec.quality, spec.max_fps);
    let mut out = [0u8; CONFIG_LEN];
    out[0..4].copy_from_slice(&CONFIG_MAGIC);
    out[4..8].copy_from_slice(&spec.width.to_be_bytes());
    out[8] = spec.quality;
    out[9] = spec.max_fps;
    out
}

/// Decodes and clamps a 12-byte `SHCF` control packet.
pub fn decode_config(buf: &[u8; CONFIG_LEN]) -> Result<StreamSpec, ScreenError> {
    if buf[0..4] != CONFIG_MAGIC {
        return Err(ScreenError::BadConfigMagic);
    }
    let width = u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]);
    Ok(StreamSpec::new(width, buf[8], buf[9]))
}

/// Parses a JPEG's SOF header without decoding pixels and verifies dimensions
/// are non-zero, within announced screen bounds, and below the decompression-bomb cap.
pub fn validate_jpeg_dimensions(jpeg: &[u8], screen: (u32, u32)) -> Option<(u32, u32)> {
    let (w, h) = jpeg_sof_dimensions(jpeg)?;
    let max_w = screen.0.min(MAX_STREAM_DIMENSION);
    let max_h = screen.1.min(MAX_STREAM_DIMENSION);
    if w == 0 || h == 0 || w > max_w || h > max_h || u64::from(w) * u64::from(h) > MAX_STREAM_PIXELS
    {
        return None;
    }
    Some((w, h))
}

/// Pure-Rust JPEG SOF marker scanner returning `(width, height)` without decoding pixels.
pub fn jpeg_sof_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    let mut i = 2usize;
    while i < bytes.len() {
        if bytes[i] != 0xFF {
            return None;
        }
        while i < bytes.len() && bytes[i] == 0xFF {
            i += 1;
        }
        if i >= bytes.len() {
            return None;
        }
        let marker = bytes[i];
        i += 1;
        if marker == 0x00 || marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }
        if marker == 0xD9 || marker == 0xDA {
            return None;
        }
        if i + 2 > bytes.len() {
            return None;
        }
        let seg_len = usize::from(u16::from_be_bytes([bytes[i], bytes[i + 1]]));
        if seg_len < 2 || i + seg_len > bytes.len() {
            return None;
        }
        let is_sof = matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        );
        if is_sof {
            if seg_len < 7 {
                return None;
            }
            let height = u32::from(u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]));
            let width = u32::from(u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]));
            return Some((width, height));
        }
        i += seg_len;
    }
    None
}

/// Receive-side sliding 1-second budget enforcing negotiated `max_fps` and a
/// byte-rate cap on incoming display stream frames and heartbeats.
#[derive(Debug)]
pub struct StreamRateLimiter {
    window_start: Duration,
    window_bytes: usize,
    window_frames: usize,
    window_max_fps: u8,
    last_published: Option<Duration>,
}

/// Decision returned by [`StreamRateLimiter::check`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RateVerdict {
    /// Publish this frame to viewers now.
    Accept,
    /// Frame arrived faster than negotiated `max_fps` within burst allowance;
    /// hold as the single latest deferred frame and publish once ready.
    Defer,
    /// Sustained byte or frame flood; close the stream.
    Flood,
}

impl StreamRateLimiter {
    pub fn new(now: Duration, initial_max_fps: u8) -> Self {
        Self {
            window_start: now,
            window_bytes: 0,
            window_frames: 0,
            window_max_fps: initial_max_fps.clamp(1, 60),
            last_published: None,
        }
    }

    fn jitter_gap(max_fps: u8) -> Duration {
        let min_gap = Duration::from_millis(1_000 / u64::from(max_fps.clamp(1, 60)));
        min_gap.mul_f32(0.85)
    }

    /// Charges an incoming packet's bytes and frame count against the 1-second
    /// flood budget without altering `last_published`. Returns `false` on flood.
    pub fn record_budget(&mut self, now: Duration, payload_bytes: usize, max_fps: u8) -> bool {
        let clamped_fps = max_fps.clamp(1, 60);
        if now.saturating_sub(self.window_start) >= Duration::from_secs(1) {
            self.window_start = now;
            self.window_bytes = 0;
            self.window_frames = 0;
            self.window_max_fps = clamped_fps;
        } else {
            self.window_max_fps = self.window_max_fps.max(clamped_fps);
        }
        self.window_bytes = self.window_bytes.saturating_add(payload_bytes);
        self.window_frames = self.window_frames.saturating_add(1);
        let max_burst_frames = usize::from(self.window_max_fps).saturating_mul(2).max(10);
        self.window_bytes <= MAX_STREAM_BYTES_PER_SEC && self.window_frames <= max_burst_frames
    }

    pub fn check(&mut self, now: Duration, payload_bytes: usize, max_fps: u8) -> RateVerdict {
        let clamped_fps = max_fps.clamp(1, 60);
        if !self.record_budget(now, payload_bytes, clamped_fps) {
            return RateVerdict::Flood;
        }
        let gap = Self::jitter_gap(clamped_fps);
        if self
            .last_published
            .is_some_and(|prev| now.saturating_sub(prev) < gap)
        {
            return RateVerdict::Defer;
        }
        self.last_published = Some(now);
        RateVerdict::Accept
    }

    /// Remaining wait before a deferred frame may be published.
    pub fn time_until_ready(&self, now: Duration, max_fps: u8) -> Duration {
        let Some(prev) = self.last_published else {
            return Duration::ZERO;
        };
        Self::jitter_gap(max_fps).saturating_sub(now.saturating_sub(prev))
    }

    pub fn mark_published(&mut self, now: Duration) {
        self.last_published = Some(now);
    }
}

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
