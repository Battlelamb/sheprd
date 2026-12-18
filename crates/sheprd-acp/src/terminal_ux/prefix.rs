//! Configurable terminal prefix key parser and chord state machine shared by
//! raw PTY passthrough (`attach_pty`) and attached chat TUI (`attach_chat`).

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

/// Environment variable overriding the default `Ctrl+Space` prefix key.
pub(crate) const PREFIX_ENV: &str = "SHEPRD_PREFIX";

/// One parsed control prefix key (default: `Ctrl+Space`, raw byte `0x00`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PrefixKey {
    raw_byte: u8,
}

impl Default for PrefixKey {
    fn default() -> Self {
        Self::CTRL_SPACE
    }
}

impl PrefixKey {
    /// Default prefix key: `Ctrl+Space` (NUL, `0x00`).
    pub(crate) const CTRL_SPACE: Self = Self { raw_byte: 0x00 };

    /// Resolves the active prefix key from `SHEPRD_PREFIX`, falling back to
    /// [`Self::CTRL_SPACE`] if unset or unrecognized.
    pub(crate) fn from_env() -> Self {
        std::env::var(PREFIX_ENV)
            .ok()
            .and_then(|raw| Self::parse(&raw))
            .unwrap_or(Self::CTRL_SPACE)
    }

    /// Parses a prefix specification such as `ctrl+space`, `ctrl+b`, `ctrl+a`,
    /// `ctrl+]`, `c-b`, or `^b`.
    pub(crate) fn parse(spec: &str) -> Option<Self> {
        let trimmed = spec.trim().to_ascii_lowercase();
        let rest = trimmed
            .strip_prefix("ctrl+")
            .or_else(|| trimmed.strip_prefix("ctrl-"))
            .or_else(|| trimmed.strip_prefix("c-"))
            .or_else(|| trimmed.strip_prefix('^'))?;

        let raw_byte = match rest {
            "space" | "spc" | "@" | " " => 0x00,
            "[" | "esc" => 0x1b,
            "\\" => 0x1c,
            "]" => 0x1d,
            "^" => 0x1e,
            "_" => 0x1f,
            single if single.len() == 1 => {
                let b = single.as_bytes()[0];
                if b.is_ascii_lowercase() {
                    b - b'a' + 1
                } else {
                    return None;
                }
            }
            _ => return None,
        };
        Some(Self { raw_byte })
    }

    /// The single raw byte produced by this prefix key in a terminal stream.
    pub(crate) const fn raw_byte(self) -> u8 {
        self.raw_byte
    }

    /// Human-readable label shown in status bars and help hints.
    pub(crate) fn label(self) -> String {
        match self.raw_byte {
            0x00 => "Ctrl+Space".to_owned(),
            0x01..=0x1a => {
                let ch = char::from(b'A' + (self.raw_byte - 1));
                format!("Ctrl+{ch}")
            }
            0x1b => "Ctrl+[".to_owned(),
            0x1c => "Ctrl+\\".to_owned(),
            0x1d => "Ctrl+]".to_owned(),
            0x1e => "Ctrl+^".to_owned(),
            0x1f => "Ctrl+_".to_owned(),
            other => format!("0x{other:02x}"),
        }
    }

    /// Returns `true` if `event` corresponds to this prefix key.
    pub(crate) fn matches_key_event(self, event: &KeyEvent) -> bool {
        if !event.modifiers.contains(KeyModifiers::CONTROL) {
            return false;
        }
        match self.raw_byte {
            0x00 => matches!(
                event.code,
                KeyCode::Char(' ') | KeyCode::Char('@') | KeyCode::Null
            ),
            0x01..=0x1a => {
                let expected = char::from(b'a' + (self.raw_byte - 1));
                matches!(
                    event.code,
                    KeyCode::Char(ch) if ch.to_ascii_lowercase() == expected
                )
            }
            0x1b => matches!(event.code, KeyCode::Char('[')),
            0x1c => matches!(event.code, KeyCode::Char('\\')),
            0x1d => matches!(event.code, KeyCode::Char(']')),
            0x1e => matches!(event.code, KeyCode::Char('^')),
            0x1f => matches!(event.code, KeyCode::Char('_')),
            _ => false,
        }
    }

    /// Returns `true` if a CSI-u (`ESC [ code ; mods u`) or xterm
    /// `modifyOtherKeys` (`ESC [ 27 ; mods ; code ~`) key event matches this
    /// prefix key.
    pub(crate) fn matches_encoded_key(self, codepoint: u32, mods: u16) -> bool {
        let bits = mods.saturating_sub(1);
        // Require Ctrl (bit 2) and forbid Alt (bit 1) / Super (bit 3); ignore
        // CapsLock / NumLock / Shift where appropriate.
        if (bits & 4) == 0 || (bits & (2 | 8)) != 0 {
            return false;
        }
        match self.raw_byte {
            0x00 => matches!(codepoint, 32 | 64),
            0x01..=0x1a => {
                let lower = u32::from(b'a' + (self.raw_byte - 1));
                let upper = u32::from(b'A' + (self.raw_byte - 1));
                codepoint == lower || codepoint == upper
            }
            0x1b => codepoint == u32::from(b'['),
            0x1c => codepoint == u32::from(b'\\'),
            0x1d => codepoint == u32::from(b']'),
            0x1e => codepoint == u32::from(b'^'),
            0x1f => codepoint == u32::from(b'_'),
            _ => false,
        }
    }
}

/// High-level action triggered by a `Prefix + <key>` chord.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PrefixAction {
    /// `Prefix + d`: detach cleanly (session keeps running).
    Detach,
    /// `Prefix + s`: open the interactive fuzzy switcher.
    OpenSwitcher,
    /// `Prefix + c`: create a new shell or chat in the current workspace.
    NewSession,
    /// `Prefix + n`: switch to the next session in the current workspace.
    NextSession,
    /// `Prefix + p`: switch to the previous session in the current workspace.
    PrevSession,
    /// `Prefix + [`: open local scrollback/copy mode.
    ScrollbackMode,
    /// `Prefix + f`: claim driving viewport size (send current terminal dimensions).
    ClaimSize,
}

/// One output item produced by feeding raw terminal bytes into [`PrefixStateMachine`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PrefixOutput {
    /// Raw bytes to forward untouched to the attached PTY.
    Forward(Vec<u8>),
    /// Intercepted prefix chord action.
    Action(PrefixAction),
}

/// Outcome of feeding a `crossterm` [`KeyEvent`] into [`PrefixStateMachine`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyOutcome {
    /// Forward the key event to the inner TUI (e.g. chat view).
    Forward(KeyEvent),
    /// Key was consumed (prefix armed, cancelled, or unrecognized chord).
    Consumed,
    /// Intercepted prefix chord action.
    Action(PrefixAction),
}

/// Maximum CSI key sequence length buffered before flushing as ordinary input.
const MAX_PENDING_CSI_BYTES: usize = 48;

/// Stateful interceptor handling raw-byte passthrough (including kitty
/// keyboard `CSI ... u` and xterm `modifyOtherKeys` sequences) and `KeyEvent`
/// prefix chords.
#[derive(Clone, Debug)]
pub(crate) struct PrefixStateMachine {
    key: PrefixKey,
    armed: bool,
    pending_csi: Vec<u8>,
}

impl Default for PrefixStateMachine {
    fn default() -> Self {
        Self::new(PrefixKey::default())
    }
}

impl PrefixStateMachine {
    pub(crate) const fn new(key: PrefixKey) -> Self {
        Self {
            key,
            armed: false,
            pending_csi: Vec::new(),
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) const fn is_armed(&self) -> bool {
        self.armed
    }

    /// Feeds raw stdin bytes during PTY passthrough and returns ordered
    /// forwarded byte slices and/or intercepted [`PrefixAction`]s.
    ///
    /// Recognizes both single raw control bytes (`0x00`, `0x02`, …) and
    /// enhanced CSI-encoded key sequences emitted when a fullscreen app enables
    /// kitty keyboard mode (`ESC [ 32 ; 5 u`, `ESC [ 32 ; 5 : 1 u`) or xterm
    /// `modifyOtherKeys` (`ESC [ 27 ; 5 ; 32 ~`), while preserving all other
    /// input bytes and zero-latency bare `Esc` presses.
    pub(crate) fn feed_bytes(&mut self, bytes: &[u8]) -> Vec<PrefixOutput> {
        let mut out = Vec::new();
        let mut forward = Vec::new();
        let prefix = self.key.raw_byte();
        let mut i = 0;

        while i < bytes.len() {
            let byte = bytes[i];

            if !self.pending_csi.is_empty() {
                if (byte.is_ascii_digit() || byte == b';' || byte == b':')
                    && self.pending_csi.len() < MAX_PENDING_CSI_BYTES
                {
                    self.pending_csi.push(byte);
                    i += 1;
                    continue;
                }
                if byte == b'u' || byte == b'~' {
                    self.pending_csi.push(byte);
                    let seq = std::mem::take(&mut self.pending_csi);
                    self.handle_csi_sequence(seq, &mut forward, &mut out);
                    i += 1;
                    continue;
                }
                // Not an encoded CSI key (e.g. SGR, arrow key, mouse report):
                // flush buffered CSI prefix, then process `byte` normally.
                let seq = std::mem::take(&mut self.pending_csi);
                if self.armed {
                    self.armed = false;
                    if byte != 0x1b && byte != prefix {
                        i += 1;
                    }
                } else {
                    forward.extend_from_slice(&seq);
                }
                continue;
            }

            if byte == 0x1b && bytes.get(i + 1) == Some(&b'[') {
                self.pending_csi.extend_from_slice(&[0x1b, b'[']);
                i += 2;
                continue;
            }

            if self.armed {
                self.armed = false;
                if byte == prefix {
                    // Double-prefix sends one literal prefix byte to the shell.
                    forward.push(byte);
                } else if let Some(action) = action_for_byte(byte) {
                    flush_forward(&mut forward, &mut out);
                    out.push(PrefixOutput::Action(action));
                }
                // Unrecognized chord byte or Esc (0x1b) cancels prefix cleanly.
            } else if byte == prefix {
                flush_forward(&mut forward, &mut out);
                self.armed = true;
            } else {
                forward.push(byte);
            }
            i += 1;
        }
        flush_forward(&mut forward, &mut out);
        out
    }

    fn handle_csi_sequence(
        &mut self,
        seq: Vec<u8>,
        forward: &mut Vec<u8>,
        out: &mut Vec<PrefixOutput>,
    ) {
        let Some(encoded) = parse_encoded_csi_key(&seq) else {
            if self.armed {
                self.armed = false;
            } else {
                forward.extend_from_slice(&seq);
            }
            return;
        };

        if self.armed {
            // Key releases and standalone modifier events (e.g. releasing Ctrl
            // right after pressing Ctrl+Space under kitty event-type reporting)
            // must not disarm the prefix before the chord key arrives.
            if encoded.is_release || is_kitty_modifier_key(encoded.codepoint) {
                return;
            }
            self.armed = false;
            if self
                .key
                .matches_encoded_key(encoded.codepoint, encoded.mods)
            {
                // Double-prefix forwards the exact encoded sequence to the app.
                forward.extend_from_slice(&seq);
            } else if let Some(action) = action_for_encoded_key(encoded.codepoint, encoded.mods) {
                flush_forward(forward, out);
                out.push(PrefixOutput::Action(action));
            }
            // Any other encoded key (including encoded Esc `27`) cancels prefix.
        } else if !encoded.is_release
            && self
                .key
                .matches_encoded_key(encoded.codepoint, encoded.mods)
        {
            flush_forward(forward, out);
            self.armed = true;
        } else {
            forward.extend_from_slice(&seq);
        }
    }

    /// Feeds a `crossterm` [`KeyEvent`] during attached chat TUI rendering.
    pub(crate) fn feed_key(&mut self, event: KeyEvent) -> KeyOutcome {
        if event.kind == KeyEventKind::Release {
            return KeyOutcome::Forward(event);
        }
        if self.armed {
            self.armed = false;
            if self.key.matches_key_event(&event) {
                return KeyOutcome::Forward(event);
            }
            if let Some(action) = action_for_key(&event) {
                return KeyOutcome::Action(action);
            }
            return KeyOutcome::Consumed;
        }
        if self.key.matches_key_event(&event) {
            self.armed = true;
            return KeyOutcome::Consumed;
        }
        KeyOutcome::Forward(event)
    }
}

fn flush_forward(forward: &mut Vec<u8>, out: &mut Vec<PrefixOutput>) {
    if !forward.is_empty() {
        out.push(PrefixOutput::Forward(std::mem::take(forward)));
    }
}

fn action_for_byte(byte: u8) -> Option<PrefixAction> {
    match byte {
        b'd' | b'D' => Some(PrefixAction::Detach),
        b's' | b'S' => Some(PrefixAction::OpenSwitcher),
        b'c' | b'C' => Some(PrefixAction::NewSession),
        b'n' | b'N' => Some(PrefixAction::NextSession),
        b'p' | b'P' => Some(PrefixAction::PrevSession),
        b'[' => Some(PrefixAction::ScrollbackMode),
        b'f' | b'F' => Some(PrefixAction::ClaimSize),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EncodedCsiKey {
    codepoint: u32,
    mods: u16,
    is_release: bool,
}

/// Parses kitty keyboard (`CSI code[:shifted[:base]] [; mods[:event]] [; text] u`)
/// and xterm `modifyOtherKeys` (`CSI 27 ; mods ; code ~`) key sequences.
fn parse_encoded_csi_key(seq: &[u8]) -> Option<EncodedCsiKey> {
    if seq.len() < 4 || !seq.starts_with(b"\x1b[") {
        return None;
    }
    let final_byte = *seq.last()?;
    let body = std::str::from_utf8(&seq[2..seq.len() - 1]).ok()?;
    let mut parts = body.split(';');
    match final_byte {
        b'u' => {
            let key_part = parts.next()?;
            let codepoint = key_part.split(':').next()?.parse::<u32>().ok()?;
            let (mods, is_release) = match parts.next() {
                Some(mod_part) if !mod_part.is_empty() => {
                    let mut sub = mod_part.split(':');
                    let mods = sub.next()?.parse::<u16>().ok()?;
                    let event_type = match sub.next() {
                        Some(ev) if !ev.is_empty() => Some(ev.parse::<u8>().ok()?),
                        _ => None,
                    };
                    (mods, event_type == Some(3))
                }
                _ => (1, false),
            };
            Some(EncodedCsiKey {
                codepoint,
                mods,
                is_release,
            })
        }
        b'~' => {
            let p0 = parts.next()?;
            if p0 != "27" {
                return None;
            }
            let mods = parts.next()?.parse::<u16>().ok()?;
            let codepoint = parts.next()?.parse::<u32>().ok()?;
            if parts.next().is_some() {
                return None;
            }
            Some(EncodedCsiKey {
                codepoint,
                mods,
                is_release: false,
            })
        }
        _ => None,
    }
}

fn action_for_encoded_key(codepoint: u32, mods: u16) -> Option<PrefixAction> {
    let bits = mods.saturating_sub(1);
    if (bits & (2 | 4 | 8)) != 0 {
        return None;
    }
    u8::try_from(codepoint).ok().and_then(action_for_byte)
}

fn is_kitty_modifier_key(codepoint: u32) -> bool {
    // Kitty keyboard functional key codes for Left/Right Shift, Ctrl, Alt,
    // Super, Hyper, Meta, ISO Level 3/5 Shift.
    (57441..=57454).contains(&codepoint)
}

fn action_for_key(event: &KeyEvent) -> Option<PrefixAction> {
    if event.modifiers.contains(KeyModifiers::ALT)
        || event.modifiers.contains(KeyModifiers::CONTROL)
    {
        return None;
    }
    match event.code {
        KeyCode::Char('d' | 'D') => Some(PrefixAction::Detach),
        KeyCode::Char('s' | 'S') => Some(PrefixAction::OpenSwitcher),
        KeyCode::Char('c' | 'C') => Some(PrefixAction::NewSession),
        KeyCode::Char('n' | 'N') => Some(PrefixAction::NextSession),
        KeyCode::Char('p' | 'P') => Some(PrefixAction::PrevSession),
        KeyCode::Char('[') => Some(PrefixAction::ScrollbackMode),
        KeyCode::Char('f' | 'F') => Some(PrefixAction::ClaimSize),
        _ => None,
    }
}
