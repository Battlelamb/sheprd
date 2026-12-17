//! Lightweight streaming OSC scanner for `pty-holder`.
//!
//! Extracts terminal metadata directly from raw PTY output chunks without
//! allocating a full cell grid, reusing `sheprd-terminal`'s domain types:
//!
//! - **OSC 0 / OSC 2**: window/pane title
//! - **OSC 7**: working directory (`file://host/path`)
//! - **OSC 133**: semantic shell prompt boundaries (`A` / `B` / `C` / `D`)
//! - **OSC 7501**: program status reports and `?` capability queries
//! - **OSC 7577**: authenticated program resume commands (SHA-256 MAC checked
//!   against the terminal's `OSC7577_TOKEN` with strictly monotonic timestamps)

use std::path::PathBuf;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use percent_encoding::percent_decode_str;
use sha2::{Digest as _, Sha256};
use sheprd_daemon::holder_protocol::{ProgramStatusUpdate, TerminalMetaUpdate};
use sheprd_terminal::{
    BlockedKind, MAX_OSC_BYTES, ProgramState, ProgramStatus, PromptMark, ResumeCommand,
    ResumeReport, WorkingDirectory,
};

use super::host::osc7577_token_is_valid;

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;

const MAX_TITLE_BYTES: usize = 512;
const MAX_CWD_BYTES: usize = 4096;
const MAX_OSC_7501_BYTES: usize = 4096;
const MAX_OSC_7577_BYTES: usize = 2048;
const MAX_STATUS_APP_BYTES: usize = 32;
const MAX_STATUS_ID_BYTES: usize = 128;
const MAX_STATUS_ID_SEGMENTS: usize = 8;
const MAX_STATUS_ID_SEGMENT_BYTES: usize = 32;
const MAX_STATUS_TITLE_BYTES: usize = 192;
const MAX_STATUS_MSG_BYTES: usize = 2048;
const MAX_RESUME_ARGV: usize = 64;
const MAX_PENDING_REPLIES: usize = 32;

/// One parsed OSC metadata event from the PTY output stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum OscEvent {
    Cwd(WorkingDirectory),
    ProgramStatus(ProgramStatus),
    Prompt(PromptMark),
    Resume(ResumeReport),
    Title(String),
}

/// Output produced by scanning one chunk of PTY bytes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct OscScanOutput {
    pub events: Vec<OscEvent>,
    /// Bounded OSC 7501 `?` capability replies to write back to the PTY.
    pub replies: Vec<Vec<u8>>,
}

impl OscScanOutput {
    /// Projects OSC events onto wire [`TerminalMetaUpdate`] messages in stream order.
    pub(crate) fn meta_updates(&self) -> Vec<TerminalMetaUpdate> {
        let mut updates = Vec::new();
        for event in &self.events {
            match event {
                OscEvent::Cwd(path) => updates.push(TerminalMetaUpdate {
                    cwd: Some(path.to_string_lossy().into_owned()),
                    ..TerminalMetaUpdate::default()
                }),
                OscEvent::Title(title) => updates.push(TerminalMetaUpdate {
                    title: Some(title.clone()),
                    ..TerminalMetaUpdate::default()
                }),
                OscEvent::Prompt(mark) => updates.push(TerminalMetaUpdate {
                    osc133: Some(*mark),
                    ..TerminalMetaUpdate::default()
                }),
                OscEvent::Resume(report) => updates.push(TerminalMetaUpdate {
                    osc7577: Some(report.clone()),
                    ..TerminalMetaUpdate::default()
                }),
                OscEvent::ProgramStatus(status) => updates.push(TerminalMetaUpdate {
                    program_status: Some(ProgramStatusUpdate {
                        state: status.state.to_agent_status(),
                        reporter: status.app.clone(),
                    }),
                    ..TerminalMetaUpdate::default()
                }),
            }
        }
        updates
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ScanState {
    #[default]
    Ground,
    Escape,
    Osc,
    OscEscape,
    Overflow,
    OverflowEscape,
}

/// Stateful, bounded streaming OSC scanner that handles sequences split across
/// arbitrary byte boundaries.
#[derive(Debug)]
pub(crate) struct OscScanner {
    answer_status_queries: bool,
    buf: Vec<u8>,
    last_resume_time: u64,
    resume_token: Option<String>,
    state: ScanState,
}

impl Default for OscScanner {
    fn default() -> Self {
        Self::new(None)
    }
}

impl OscScanner {
    /// Creates a scanner configured with an optional `OSC7577_TOKEN` secret.
    /// Invalid tokens (outside 22..=64 URL-safe ASCII chars) are ignored.
    pub(crate) fn new(resume_token: Option<String>) -> Self {
        let resume_token = resume_token.filter(|token| osc7577_token_is_valid(token));
        Self {
            answer_status_queries: true,
            buf: Vec::new(),
            last_resume_time: 0,
            resume_token,
            state: ScanState::Ground,
        }
    }

    /// Feeds one raw chunk of PTY output bytes and returns any parsed OSC
    /// events and capability query replies in stream order.
    pub(crate) fn feed(&mut self, bytes: &[u8]) -> OscScanOutput {
        let mut out = OscScanOutput::default();
        let mut idx = 0;

        while idx < bytes.len() {
            let byte = bytes[idx];
            match self.state {
                ScanState::Ground => {
                    if byte == ESC {
                        self.state = ScanState::Escape;
                    }
                }
                ScanState::Escape => match byte {
                    b']' => {
                        self.buf.clear();
                        self.state = ScanState::Osc;
                    }
                    ESC => self.state = ScanState::Escape,
                    _ => self.state = ScanState::Ground,
                },
                ScanState::Osc => match byte {
                    BEL => {
                        let wire_len = 2 + self.buf.len() + 1;
                        self.dispatch(true, wire_len, &mut out);
                        self.reset_buf();
                    }
                    CAN | SUB => self.reset_buf(),
                    ESC => self.state = ScanState::OscEscape,
                    _ if self.buf.len() >= MAX_OSC_BYTES => {
                        self.buf = Vec::new();
                        self.state = ScanState::Overflow;
                    }
                    _ => self.buf.push(byte),
                },
                ScanState::OscEscape => {
                    if byte == b'\\' {
                        let wire_len = 2 + self.buf.len() + 2;
                        self.dispatch(false, wire_len, &mut out);
                        self.reset_buf();
                    } else {
                        // ESC aborted this OSC and started a new escape sequence.
                        self.reset_buf();
                        self.state = ScanState::Escape;
                        continue;
                    }
                }
                ScanState::Overflow => match byte {
                    ESC => self.state = ScanState::OverflowEscape,
                    BEL | CAN | SUB => self.state = ScanState::Ground,
                    _ => {}
                },
                ScanState::OverflowEscape => {
                    if byte == b'\\' {
                        self.state = ScanState::Ground;
                    } else {
                        self.state = ScanState::Escape;
                        continue;
                    }
                }
            }
            idx += 1;
        }

        out
    }

    fn reset_buf(&mut self) {
        if self.buf.capacity() > MAX_OSC_BYTES {
            self.buf = Vec::new();
        } else {
            self.buf.clear();
        }
        self.state = ScanState::Ground;
    }

    fn dispatch(&mut self, bel: bool, wire_len: usize, out: &mut OscScanOutput) {
        let Ok(text) = std::str::from_utf8(&self.buf) else {
            return;
        };
        let Some((code, rest)) = text.split_once(';') else {
            return;
        };
        match code {
            "0" | "2" => {
                if let Some(title) = parse_osc_title(rest) {
                    out.events.push(OscEvent::Title(title));
                }
            }
            "7" => {
                if let Some(path) = parse_osc_7(rest) {
                    out.events.push(OscEvent::Cwd(path));
                }
            }
            "133" => {
                if let Some(mark) = parse_osc_133(rest) {
                    out.events.push(OscEvent::Prompt(mark));
                }
            }
            "7501" => {
                if wire_len > MAX_OSC_7501_BYTES {
                    return;
                }
                if rest == "?" {
                    if self.answer_status_queries && out.replies.len() < MAX_PENDING_REPLIES {
                        out.replies.push(status_query_reply(bel));
                    }
                    return;
                }
                if let Some(status) = parse_osc_7501(rest) {
                    out.events.push(OscEvent::ProgramStatus(status));
                }
            }
            "7577" => {
                if wire_len > MAX_OSC_7577_BYTES {
                    return;
                }
                let Some(token) = self.resume_token.as_deref() else {
                    return;
                };
                let Some(report) = parse_osc_7577(rest, token, self.last_resume_time) else {
                    return;
                };
                let time = match &report {
                    ResumeReport::Clear { time, .. } => *time,
                    ResumeReport::Set(cmd) => cmd.time,
                };
                self.last_resume_time = time;
                out.events.push(OscEvent::Resume(report));
            }
            _ => {}
        }
    }
}

fn parse_osc_title(rest: &str) -> Option<String> {
    if rest.len() > MAX_TITLE_BYTES || rest.chars().any(char::is_control) {
        return None;
    }
    Some(rest.to_owned())
}

fn parse_osc_7(rest: &str) -> Option<PathBuf> {
    if rest.len() > MAX_CWD_BYTES * 3 {
        return None;
    }
    let _scheme = rest
        .get(..7)
        .filter(|prefix| prefix.eq_ignore_ascii_case("file://"))?;
    let remainder = &rest[7..];
    let slash = remainder.find('/')?;
    let raw_path = &remainder[slash..];
    let decoded = percent_decode_str(raw_path).decode_utf8().ok()?;
    if decoded.is_empty() || decoded.len() > MAX_CWD_BYTES || decoded.chars().any(char::is_control)
    {
        return None;
    }
    Some(PathBuf::from(decoded.into_owned()))
}

fn parse_osc_133(rest: &str) -> Option<PromptMark> {
    let mut parts = rest.split(';');
    match parts.next()? {
        "A" => Some(PromptMark::PromptStart),
        "B" => Some(PromptMark::CommandStart),
        "C" => Some(PromptMark::CommandExecuted),
        "D" => {
            let exit_code = parts.next().and_then(|token| {
                (!token.is_empty() && !token.contains('=')).then(|| token.parse::<i32>().ok())?
            });
            Some(PromptMark::CommandFinished { exit_code })
        }
        _ => None,
    }
}

fn status_query_reply(bel: bool) -> Vec<u8> {
    let mut reply =
        b"\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth"
            .to_vec();
    if bel {
        reply.push(BEL);
    } else {
        reply.extend_from_slice(b"\x1b\\");
    }
    reply
}

fn parse_osc_7501(rest: &str) -> Option<ProgramStatus> {
    let mut state: Option<ProgramState> = None;
    let mut id: Option<String> = None;
    let mut kind: Option<BlockedKind> = None;
    let mut progress: Option<u8> = None;
    let mut app: Option<String> = None;
    let mut title: Option<String> = None;
    let mut msg: Option<String> = None;

    for pair in rest.split(':') {
        let (key, value) = pair.split_once('=')?;
        if key.is_empty() {
            return None;
        }
        match key {
            "state" => {
                if state.is_some() {
                    return None;
                }
                state = Some(match value {
                    "blocked" => ProgramState::Blocked,
                    "clear" => ProgramState::Clear,
                    "done" => ProgramState::Done,
                    "error" => ProgramState::Error,
                    "idle" => ProgramState::Idle,
                    "working" => ProgramState::Working,
                    _ => return None,
                });
            }
            "id" => {
                if id.is_some() || !valid_status_id(value) {
                    return None;
                }
                id = Some(value.to_owned());
            }
            "kind" => {
                if kind.is_some() {
                    return None;
                }
                kind = Some(match value {
                    "auth" => BlockedKind::Auth,
                    "permission" => BlockedKind::Permission,
                    "question" => BlockedKind::Question,
                    _ => return None,
                });
            }
            "progress" => {
                if progress.is_some() {
                    return None;
                }
                let n: u8 = value.parse().ok()?;
                if n > 100 {
                    return None;
                }
                progress = Some(n);
            }
            "app" => {
                if app.is_some()
                    || value.is_empty()
                    || value.len() > MAX_STATUS_APP_BYTES
                    || !value.bytes().all(|b| (0x21..=0x7e).contains(&b))
                {
                    return None;
                }
                app = Some(value.to_owned());
            }
            "title" => {
                if title.is_some() {
                    return None;
                }
                title = Some(decode_base64_text(value, MAX_STATUS_TITLE_BYTES, false)?);
            }
            "msg" => {
                if msg.is_some() {
                    return None;
                }
                msg = Some(decode_base64_text(value, MAX_STATUS_MSG_BYTES, true)?);
            }
            _ => {}
        }
    }

    let state = state?;
    if kind.is_some() && state != ProgramState::Blocked {
        kind = None;
    }
    if progress.is_some() && !matches!(state, ProgramState::Working | ProgramState::Blocked) {
        progress = None;
    }
    Some(ProgramStatus {
        app,
        id,
        kind,
        msg,
        progress,
        state,
        title,
    })
}

fn valid_status_id(value: &str) -> bool {
    if value.is_empty() || value.len() > MAX_STATUS_ID_BYTES {
        return false;
    }
    let mut segments = 0usize;
    for seg in value.split('/') {
        segments += 1;
        if segments > MAX_STATUS_ID_SEGMENTS
            || seg.is_empty()
            || seg.len() > MAX_STATUS_ID_SEGMENT_BYTES
            || !seg.bytes().all(|b| (0x21..=0x7e).contains(&b))
        {
            return false;
        }
    }
    true
}

fn parse_osc_7577(rest: &str, token: &str, last_time: u64) -> Option<ResumeReport> {
    let (body, mac_hex) = rest.rsplit_once(":mac=")?;
    if mac_hex.len() != 64 || !verify_mac(body, token, mac_hex) {
        return None;
    }

    let mut pid: Option<u32> = None;
    let mut time: Option<u64> = None;
    let mut argv: Option<Vec<String>> = None;
    let mut cwd: Option<String> = None;
    let mut clear = false;

    for pair in body.split(':') {
        let (key, value) = pair.split_once('=')?;
        match key {
            "pid" => {
                if pid.is_some() {
                    return None;
                }
                let parsed: u32 = value.parse().ok()?;
                if parsed == 0 {
                    return None;
                }
                pid = Some(parsed);
            }
            "time" => {
                if time.is_some() {
                    return None;
                }
                time = Some(value.parse().ok()?);
            }
            "clear" => {
                if clear || value != "1" {
                    return None;
                }
                clear = true;
            }
            "argv" => {
                if argv.is_some() || value.is_empty() {
                    return None;
                }
                let mut decoded = Vec::new();
                for item in value.split(',') {
                    if decoded.len() >= MAX_RESUME_ARGV {
                        return None;
                    }
                    decoded.push(decode_base64_text(item, MAX_OSC_7577_BYTES, false)?);
                }
                if decoded.is_empty() || decoded[0].is_empty() {
                    return None;
                }
                argv = Some(decoded);
            }
            "cwd" => {
                if cwd.is_some() {
                    return None;
                }
                let path = decode_base64_text(value, MAX_OSC_7577_BYTES, false)?;
                if path.is_empty() {
                    return None;
                }
                cwd = Some(path);
            }
            _ => {}
        }
    }

    let pid = pid?;
    let time = time?;
    if time <= last_time {
        return None;
    }
    if clear {
        if argv.is_some() || cwd.is_some() {
            return None;
        }
        return Some(ResumeReport::Clear { pid, time });
    }
    let argv = argv?;
    Some(ResumeReport::Set(ResumeCommand {
        argv,
        cwd,
        pid,
        time,
    }))
}

fn verify_mac(body: &str, token: &str, mac_hex: &str) -> bool {
    let mut expected = [0u8; 32];
    let mut hasher = Sha256::new();
    hasher.update(body.as_bytes());
    hasher.update(b":");
    hasher.update(token.as_bytes());
    expected.copy_from_slice(&hasher.finalize());

    let Some(provided) = decode_hex_32(mac_hex) else {
        return false;
    };
    let mut diff = 0u8;
    for (a, b) in expected.iter().zip(provided.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

fn decode_hex_32(hex: &str) -> Option<[u8; 32]> {
    let bytes = hex.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (index, slot) in out.iter_mut().enumerate() {
        let hi = hex_nibble(bytes[index * 2])?;
        let lo = hex_nibble(bytes[index * 2 + 1])?;
        *slot = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn decode_base64_text(encoded: &str, max_bytes: usize, allow_newlines: bool) -> Option<String> {
    if encoded.len() > max_bytes.div_ceil(3) * 4 + 4 {
        return None;
    }
    let bytes = STANDARD.decode(encoded).ok()?;
    if bytes.len() > max_bytes {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    if text
        .chars()
        .any(|c| char::is_control(c) && (!allow_newlines || !matches!(c, '\n' | '\t')))
    {
        return None;
    }
    Some(text)
}
