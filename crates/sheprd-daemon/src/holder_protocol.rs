//! Binary/length-prefixed framing between `sheprd-acp daemon` and detached
//! `sheprd-acp pty-holder` processes over `private_endpoint`.
//!
//! Each wire frame is:
//! `[4-byte LE body_len][1-byte tag][payload...]`
//! where `1 <= body_len <= MAX_FRAME_SIZE` (16 MiB).
//!
//! Hot byte-carrying frames (`Output`, `ScrollbackChunk`, `Input`) and compact
//! control frames (`Resize`, `ReadScrollback`, `Signal`, `Shutdown`) use direct
//! binary encoding to avoid JSON/base64 overhead on high-throughput PTY output.
//! Structured metadata frames (`HolderHello`, `Meta`, `Exited`) use JSON payloads.

use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize};
pub use sheprd_backend::{AgentStatus, Process, PromptMark, ResumeReport, TerminalId};

use crate::{Error, Result, boot::BootId};

/// Maximum frame body size (16 MiB), matching `sheprd_chat_protocol`.
pub const MAX_FRAME_SIZE: usize = sheprd_chat_protocol::MAX_FRAME_SIZE;

const TAG_HELLO: u8 = 0x00;

const TAG_H2D_OUTPUT: u8 = 0x01;
const TAG_H2D_META: u8 = 0x02;
const TAG_H2D_EXITED: u8 = 0x03;
const TAG_H2D_SCROLLBACK_CHUNK: u8 = 0x04;

const TAG_D2H_INPUT: u8 = 0x01;
const TAG_D2H_RESIZE: u8 = 0x02;
const TAG_D2H_READ_SCROLLBACK: u8 = 0x03;
const TAG_D2H_SIGNAL: u8 = 0x04;
const TAG_D2H_SHUTDOWN: u8 = 0x05;

/// Initial greeting sent by a `pty-holder` when the daemon connects or reattaches.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HolderHello {
    pub terminal_id: TerminalId,
    pub boot_id: BootId,
    pub pid: u32,
    pub cols: u16,
    pub rows: u16,
    pub cwd: String,
    pub ring_seq: u64,
}

/// Program status reported via OSC 7501 inside a terminal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgramStatusUpdate {
    pub state: AgentStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reporter: Option<String>,
}

/// Incremental terminal metadata extracted by `pty-holder` (OSC 7/2/133/7501/7577
/// and foreground process inspection).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalMetaUpdate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub osc7577: Option<ResumeReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub osc133: Option<PromptMark>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fg_process: Option<Process>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program_status: Option<ProgramStatusUpdate>,
}

/// Messages sent from `pty-holder` to `sheprd-acp daemon`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum HolderToDaemon {
    Output {
        seq: u64,
        bytes: Vec<u8>,
    },
    Meta(Box<TerminalMetaUpdate>),
    Exited {
        code: Option<i32>,
        signal: Option<i32>,
    },
    ScrollbackChunk {
        offset: u64,
        bytes: Vec<u8>,
        eof: bool,
    },
}

/// Messages sent from `sheprd-acp daemon` to `pty-holder`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum DaemonToHolder {
    Input {
        bytes: Vec<u8>,
    },
    Resize {
        cols: u16,
        rows: u16,
        pixel_w: u16,
        pixel_h: u16,
    },
    ReadScrollback {
        max_bytes: usize,
    },
    Signal {
        sig: i32,
    },
    Shutdown {
        preserve_shell: bool,
    },
}

#[derive(Serialize, Deserialize)]
struct ExitedPayload {
    code: Option<i32>,
    signal: Option<i32>,
}

/// Writes [`HolderHello`] as a length-prefixed frame and flushes `writer`.
pub fn write_hello<W: Write>(writer: &mut W, hello: &HolderHello) -> Result<()> {
    let payload = serde_json::to_vec(hello)?;
    write_tagged_frame(writer, TAG_HELLO, &payload)?;
    writer.flush()?;
    Ok(())
}

/// Reads [`HolderHello`] from `reader`, returning `Ok(None)` on clean EOF.
pub fn read_hello<R: Read>(reader: &mut R) -> Result<Option<HolderHello>> {
    let Some((tag, payload)) = read_tagged_frame(reader)? else {
        return Ok(None);
    };
    if tag != TAG_HELLO {
        return Err(Error::InvalidFrameTag(tag));
    }
    Ok(Some(serde_json::from_slice(&payload)?))
}

/// Encodes one [`HolderToDaemon`] frame into wire bytes (including 4-byte length prefix).
pub fn encode_to_daemon(message: &HolderToDaemon) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    write_to_daemon_unflushed(&mut out, message)?;
    Ok(out)
}

/// Writes one [`HolderToDaemon`] frame and flushes `writer`.
pub fn write_to_daemon<W: Write>(writer: &mut W, message: &HolderToDaemon) -> Result<()> {
    write_to_daemon_unflushed(writer, message)?;
    writer.flush()?;
    Ok(())
}

/// Writes one [`HolderToDaemon`] frame without flushing (for coalescing bursts).
pub fn write_to_daemon_unflushed<W: Write>(writer: &mut W, message: &HolderToDaemon) -> Result<()> {
    match message {
        HolderToDaemon::Output { seq, bytes } => {
            let body_len = 1usize
                .checked_add(8)
                .and_then(|n| n.checked_add(bytes.len()))
                .ok_or(Error::FrameLimit { len: usize::MAX })?;
            let prefix = checked_frame_prefix(body_len)?;
            writer.write_all(&prefix)?;
            writer.write_all(&[TAG_H2D_OUTPUT])?;
            writer.write_all(&seq.to_le_bytes())?;
            writer.write_all(bytes)?;
            Ok(())
        }
        HolderToDaemon::Meta(meta) => {
            let payload = serde_json::to_vec(meta)?;
            write_tagged_frame(writer, TAG_H2D_META, &payload)
        }
        HolderToDaemon::Exited { code, signal } => {
            let payload = serde_json::to_vec(&ExitedPayload {
                code: *code,
                signal: *signal,
            })?;
            write_tagged_frame(writer, TAG_H2D_EXITED, &payload)
        }
        HolderToDaemon::ScrollbackChunk { offset, bytes, eof } => {
            let body_len = 1usize
                .checked_add(8 + 1)
                .and_then(|n| n.checked_add(bytes.len()))
                .ok_or(Error::FrameLimit { len: usize::MAX })?;
            let prefix = checked_frame_prefix(body_len)?;
            writer.write_all(&prefix)?;
            writer.write_all(&[TAG_H2D_SCROLLBACK_CHUNK])?;
            writer.write_all(&offset.to_le_bytes())?;
            writer.write_all(&[u8::from(*eof)])?;
            writer.write_all(bytes)?;
            Ok(())
        }
    }
}

/// Reads one [`HolderToDaemon`] frame, returning `Ok(None)` on clean EOF.
pub fn read_from_holder<R: Read>(reader: &mut R) -> Result<Option<HolderToDaemon>> {
    let Some((tag, payload)) = read_tagged_frame(reader)? else {
        return Ok(None);
    };
    let message = match tag {
        TAG_H2D_OUTPUT => {
            if payload.len() < 8 {
                return Err(Error::TruncatedFrame);
            }
            let seq = read_u64_le(&payload[..8])?;
            HolderToDaemon::Output {
                seq,
                bytes: payload[8..].to_vec(),
            }
        }
        TAG_H2D_META => HolderToDaemon::Meta(Box::new(serde_json::from_slice(&payload)?)),
        TAG_H2D_EXITED => {
            let parsed: ExitedPayload = serde_json::from_slice(&payload)?;
            HolderToDaemon::Exited {
                code: parsed.code,
                signal: parsed.signal,
            }
        }
        TAG_H2D_SCROLLBACK_CHUNK => {
            if payload.len() < 9 {
                return Err(Error::TruncatedFrame);
            }
            let offset = read_u64_le(&payload[..8])?;
            let eof = decode_bool(payload[8])?;
            HolderToDaemon::ScrollbackChunk {
                offset,
                bytes: payload[9..].to_vec(),
                eof,
            }
        }
        other => return Err(Error::InvalidFrameTag(other)),
    };
    Ok(Some(message))
}

/// Encodes one [`DaemonToHolder`] frame into wire bytes (including 4-byte length prefix).
pub fn encode_to_holder(message: &DaemonToHolder) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    write_to_holder_unflushed(&mut out, message)?;
    Ok(out)
}

/// Writes one [`DaemonToHolder`] frame and flushes `writer`.
pub fn write_to_holder<W: Write>(writer: &mut W, message: &DaemonToHolder) -> Result<()> {
    write_to_holder_unflushed(writer, message)?;
    writer.flush()?;
    Ok(())
}

/// Writes one [`DaemonToHolder`] frame without flushing.
pub fn write_to_holder_unflushed<W: Write>(writer: &mut W, message: &DaemonToHolder) -> Result<()> {
    match message {
        DaemonToHolder::Input { bytes } => write_tagged_frame(writer, TAG_D2H_INPUT, bytes),
        DaemonToHolder::Resize {
            cols,
            rows,
            pixel_w,
            pixel_h,
        } => {
            let mut payload = [0u8; 8];
            payload[0..2].copy_from_slice(&cols.to_le_bytes());
            payload[2..4].copy_from_slice(&rows.to_le_bytes());
            payload[4..6].copy_from_slice(&pixel_w.to_le_bytes());
            payload[6..8].copy_from_slice(&pixel_h.to_le_bytes());
            write_tagged_frame(writer, TAG_D2H_RESIZE, &payload)
        }
        DaemonToHolder::ReadScrollback { max_bytes } => {
            let payload = (*max_bytes as u64).to_le_bytes();
            write_tagged_frame(writer, TAG_D2H_READ_SCROLLBACK, &payload)
        }
        DaemonToHolder::Signal { sig } => {
            let payload = sig.to_le_bytes();
            write_tagged_frame(writer, TAG_D2H_SIGNAL, &payload)
        }
        DaemonToHolder::Shutdown { preserve_shell } => {
            write_tagged_frame(writer, TAG_D2H_SHUTDOWN, &[u8::from(*preserve_shell)])
        }
    }
}

/// Reads one [`DaemonToHolder`] frame, returning `Ok(None)` on clean EOF.
pub fn read_from_daemon<R: Read>(reader: &mut R) -> Result<Option<DaemonToHolder>> {
    let Some((tag, payload)) = read_tagged_frame(reader)? else {
        return Ok(None);
    };
    let message = match tag {
        TAG_D2H_INPUT => DaemonToHolder::Input { bytes: payload },
        TAG_D2H_RESIZE => {
            if payload.len() != 8 {
                return Err(Error::TruncatedFrame);
            }
            DaemonToHolder::Resize {
                cols: read_u16_le(&payload[0..2])?,
                rows: read_u16_le(&payload[2..4])?,
                pixel_w: read_u16_le(&payload[4..6])?,
                pixel_h: read_u16_le(&payload[6..8])?,
            }
        }
        TAG_D2H_READ_SCROLLBACK => {
            if payload.len() != 8 {
                return Err(Error::TruncatedFrame);
            }
            let raw = read_u64_le(&payload[..8])?;
            let max_bytes = usize::try_from(raw).unwrap_or(usize::MAX);
            DaemonToHolder::ReadScrollback { max_bytes }
        }
        TAG_D2H_SIGNAL => {
            if payload.len() != 4 {
                return Err(Error::TruncatedFrame);
            }
            let sig = read_i32_le(&payload[..4])?;
            DaemonToHolder::Signal { sig }
        }
        TAG_D2H_SHUTDOWN => {
            if payload.len() != 1 {
                return Err(Error::TruncatedFrame);
            }
            DaemonToHolder::Shutdown {
                preserve_shell: decode_bool(payload[0])?,
            }
        }
        other => return Err(Error::InvalidFrameTag(other)),
    };
    Ok(Some(message))
}

fn checked_frame_prefix(body_len: usize) -> Result<[u8; 4]> {
    if body_len == 0 {
        return Err(Error::EmptyFrame);
    }
    if body_len > MAX_FRAME_SIZE {
        return Err(Error::FrameLimit { len: body_len });
    }
    let len = u32::try_from(body_len).map_err(|_| Error::FrameLimit { len: body_len })?;
    Ok(len.to_le_bytes())
}

fn write_tagged_frame<W: Write>(writer: &mut W, tag: u8, payload: &[u8]) -> Result<()> {
    let body_len = 1usize
        .checked_add(payload.len())
        .ok_or(Error::FrameLimit { len: usize::MAX })?;
    let prefix = checked_frame_prefix(body_len)?;
    writer.write_all(&prefix)?;
    writer.write_all(&[tag])?;
    writer.write_all(payload)?;
    Ok(())
}

fn read_tagged_frame<R: Read>(reader: &mut R) -> Result<Option<(u8, Vec<u8>)>> {
    let mut prefix = [0u8; 4];
    let mut filled = 0;
    while filled < prefix.len() {
        match reader.read(&mut prefix[filled..]) {
            Ok(0) if filled == 0 => return Ok(None),
            Ok(0) => return Err(Error::TruncatedFrame),
            Ok(n) => filled += n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error.into()),
        }
    }
    let len = u32::from_le_bytes(prefix) as usize;
    if len == 0 {
        return Err(Error::EmptyFrame);
    }
    if len > MAX_FRAME_SIZE {
        return Err(Error::FrameLimit { len });
    }
    let mut body = vec![0u8; len];
    if let Err(error) = reader.read_exact(&mut body) {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            return Err(Error::TruncatedFrame);
        }
        return Err(error.into());
    }
    let tag = body[0];
    let payload = body[1..].to_vec();
    Ok(Some((tag, payload)))
}

fn decode_bool(byte: u8) -> Result<bool> {
    match byte {
        0 => Ok(false),
        1 => Ok(true),
        other => Err(Error::InvalidState {
            field: "holder_bool",
            value: other.to_string(),
        }),
    }
}

fn read_u16_le(bytes: &[u8]) -> Result<u16> {
    let arr: [u8; 2] = bytes.try_into().map_err(|_| Error::TruncatedFrame)?;
    Ok(u16::from_le_bytes(arr))
}

fn read_i32_le(bytes: &[u8]) -> Result<i32> {
    let arr: [u8; 4] = bytes.try_into().map_err(|_| Error::TruncatedFrame)?;
    Ok(i32::from_le_bytes(arr))
}

fn read_u64_le(bytes: &[u8]) -> Result<u64> {
    let arr: [u8; 8] = bytes.try_into().map_err(|_| Error::TruncatedFrame)?;
    Ok(u64::from_le_bytes(arr))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
