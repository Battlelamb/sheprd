//! Streaming, bounded OSC 52 clipboard escape filter for raw PTY passthrough.
//!
//! Strips untrusted OSC 52 clipboard writes (`ESC ] 52 ; ... BEL/ST`,
//! leading-zero variants like `ESC ] 052 ; ...`, raw C1 `0x9d 52 ; ...`, and
//! UTF-8-encoded C1 `0xc2 0x9d 52 ; ...`) while leaving truecolor, kitty
//! graphics, mouse reporting, valid UTF-8, and all other escapes untouched.
//!
//! Consecutive `ESC` bytes are held until the following byte proves whether an
//! OSC 52 introducer begins, and any previously emitted unterminated OSC prefix
//! interrupted by a dropped OSC 52 is cancelled with `CAN` (`0x18`) so stray
//! bytes can never splice across a stripped sequence into a new OSC 52.

/// Environment variable that opts into passing session OSC 52 clipboard writes
/// straight through to the outer terminal (`SHEPRD_ALLOW_OSC52=1`).
pub(crate) const ALLOW_OSC52_ENV: &str = "SHEPRD_ALLOW_OSC52";

const MAX_OSC52_DROP_BYTES: usize = 4 * 1024 * 1024;
const MAX_HELD_ESCS: usize = 64;
const MAX_OSC_RAW_DIGITS: usize = 32;
const CAN_BYTE: u8 = 0x18;

#[derive(Clone, Copy, Debug)]
enum OscIntro {
    EscBracket,
    C1Raw,
    C1Utf8,
}

impl OscIntro {
    fn write_to(self, out: &mut Vec<u8>) {
        match self {
            Self::EscBracket => out.extend_from_slice(&[0x1b, b']']),
            Self::C1Raw => out.push(0x9d),
            Self::C1Utf8 => out.extend_from_slice(&[0xc2, 0x9d]),
        }
    }
}

/// Streaming, bounded filter stripping untrusted OSC 52 clipboard escape
/// sequences while leaving all other terminal escapes untouched.
#[derive(Debug)]
pub(crate) struct Osc52Filter {
    allow: bool,
    state: Osc52State,
}

#[derive(Debug)]
enum Osc52State {
    Ground {
        utf8_remaining: u8,
    },
    /// Saw UTF-8 lead byte `0xC2`; check whether the continuation byte forms
    /// U+009D (`0xC2 0x9D`, UTF-8-encoded C1 OSC introducer).
    Utf8C2 {
        leading_escs: usize,
        had_prior_osc: bool,
    },
    /// Saw one or more consecutive `0x1b` bytes; hold them until a non-ESC
    /// byte arrives so a lone `0x1b` can never splice across a dropped OSC 52.
    Esc {
        count: usize,
        had_prior_osc: bool,
    },
    /// Parsing the numeric OSC code parameter after an OSC introducer.
    OscPrefix {
        leading_escs: usize,
        intro: OscIntro,
        code: Option<u32>,
        saw_digit: bool,
        raw: Vec<u8>,
        had_prior_osc: bool,
    },
    DropOsc52 {
        esc_seen: bool,
        c2_seen: bool,
        dropped: usize,
    },
}

impl Osc52Filter {
    pub(crate) fn from_env() -> Self {
        let allow = std::env::var(ALLOW_OSC52_ENV)
            .ok()
            .is_some_and(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "yes" | "YES"));
        Self::new(allow)
    }

    pub(crate) const fn new(allow: bool) -> Self {
        Self {
            allow,
            state: Osc52State::Ground { utf8_remaining: 0 },
        }
    }

    pub(crate) fn filter(&mut self, input: &[u8]) -> Vec<u8> {
        if self.allow || input.is_empty() {
            return input.to_vec();
        }
        let mut out = Vec::with_capacity(input.len());
        for &byte in input {
            let state =
                std::mem::replace(&mut self.state, Osc52State::Ground { utf8_remaining: 0 });
            self.state = match state {
                Osc52State::Ground { utf8_remaining } => {
                    if utf8_remaining > 0 && (byte & 0xC0) == 0x80 {
                        // Valid UTF-8 continuation byte inside a 3/4-byte char
                        // (e.g. `0x9d` inside `”` = `e2 80 9d`): pass through.
                        out.push(byte);
                        Osc52State::Ground {
                            utf8_remaining: utf8_remaining - 1,
                        }
                    } else {
                        ground_byte(byte, &mut out, false)
                    }
                }
                Osc52State::Utf8C2 {
                    leading_escs,
                    had_prior_osc,
                } => match byte {
                    // `0xC2 0x9D` is UTF-8 for U+009D (C1 OSC introducer).
                    0x9d => Osc52State::OscPrefix {
                        leading_escs,
                        intro: OscIntro::C1Utf8,
                        code: Some(0),
                        saw_digit: false,
                        raw: Vec::new(),
                        had_prior_osc,
                    },
                    b if (b & 0xC0) == 0x80 => {
                        push_escs(&mut out, leading_escs);
                        out.push(0xc2);
                        out.push(b);
                        Osc52State::Ground { utf8_remaining: 0 }
                    }
                    other => {
                        push_escs(&mut out, leading_escs);
                        out.push(0xc2);
                        ground_byte(other, &mut out, had_prior_osc)
                    }
                },
                Osc52State::Esc {
                    count,
                    had_prior_osc,
                } => match byte {
                    0x1b => Osc52State::Esc {
                        count: count.saturating_add(1).min(MAX_HELD_ESCS),
                        had_prior_osc,
                    },
                    // Per VT500, C0 controls (except CAN/SUB/ESC) execute and
                    // DEL is ignored without leaving the `Escape` state, so
                    // hold pending ESCs across them to block `\x1b\x00]52;...`.
                    0x00 | 0x7f => Osc52State::Esc {
                        count,
                        had_prior_osc,
                    },
                    0x01..=0x17 | 0x19 | 0x1c..=0x1f => {
                        out.push(byte);
                        Osc52State::Esc {
                            count,
                            had_prior_osc,
                        }
                    }
                    0x18 | 0x1a => {
                        out.push(byte);
                        Osc52State::Ground { utf8_remaining: 0 }
                    }
                    b']' => Osc52State::OscPrefix {
                        leading_escs: count.saturating_sub(1),
                        intro: OscIntro::EscBracket,
                        code: Some(0),
                        saw_digit: false,
                        raw: Vec::new(),
                        had_prior_osc,
                    },
                    0x9d => Osc52State::OscPrefix {
                        leading_escs: count,
                        intro: OscIntro::C1Raw,
                        code: Some(0),
                        saw_digit: false,
                        raw: Vec::new(),
                        had_prior_osc,
                    },
                    0xc2 => Osc52State::Utf8C2 {
                        leading_escs: count,
                        had_prior_osc,
                    },
                    other => {
                        push_escs(&mut out, count);
                        ground_byte(other, &mut out, false)
                    }
                },
                Osc52State::OscPrefix {
                    leading_escs,
                    intro,
                    code,
                    saw_digit,
                    mut raw,
                    had_prior_osc,
                } => handle_osc_prefix(
                    byte,
                    leading_escs,
                    intro,
                    code,
                    saw_digit,
                    &mut raw,
                    had_prior_osc,
                    &mut out,
                ),
                Osc52State::DropOsc52 {
                    esc_seen,
                    c2_seen,
                    dropped,
                } => {
                    if byte == 0x07
                        || byte == 0x9c
                        || byte == 0x18
                        || byte == 0x1a
                        || (esc_seen && byte == b'\\')
                        || (c2_seen && byte == 0x9c)
                        || dropped >= MAX_OSC52_DROP_BYTES
                    {
                        Osc52State::Ground { utf8_remaining: 0 }
                    } else if esc_seen && matches!(byte, 0x00..=0x17 | 0x19 | 0x1c..=0x1f | 0x7f) {
                        Osc52State::DropOsc52 {
                            esc_seen: true,
                            c2_seen: false,
                            dropped: dropped.saturating_add(1),
                        }
                    } else {
                        Osc52State::DropOsc52 {
                            esc_seen: byte == 0x1b,
                            c2_seen: byte == 0xc2,
                            dropped: dropped.saturating_add(1),
                        }
                    }
                }
            };
        }
        out
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_osc_prefix(
    byte: u8,
    leading_escs: usize,
    intro: OscIntro,
    code: Option<u32>,
    saw_digit: bool,
    raw: &mut Vec<u8>,
    had_prior_osc: bool,
    out: &mut Vec<u8>,
) -> Osc52State {
    if byte.is_ascii_digit() {
        let digit = u32::from(byte - b'0');
        let next_code = code.and_then(|c| c.checked_mul(10)?.checked_add(digit));
        // Keep exact numeric value across arbitrarily many leading zeros while
        // keeping the replay buffer bounded in O(1) memory.
        let redundant_zero = byte == b'0' && code == Some(0) && !raw.is_empty();
        if !redundant_zero && raw.len() < MAX_OSC_RAW_DIGITS {
            raw.push(byte);
        }
        return Osc52State::OscPrefix {
            leading_escs,
            intro,
            code: next_code,
            saw_digit: true,
            raw: std::mem::take(raw),
            had_prior_osc,
        };
    }

    // Per VT500, `OscString` ignores C0 controls (except BEL/CAN/SUB/ESC) and
    // DEL without leaving OSC parsing; keep accumulating the OSC code so
    // `\x1b]5\x002;...` or `\x1b]5\x7f2;...` cannot bypass the filter.
    if matches!(byte, 0x00..=0x06 | 0x08..=0x17 | 0x19 | 0x1c..=0x1f | 0x7f) {
        return Osc52State::OscPrefix {
            leading_escs,
            intro,
            code,
            saw_digit,
            raw: std::mem::take(raw),
            had_prior_osc,
        };
    }

    // Leading whitespace or `+` before the OSC code can be accepted by C
    // `atoi`/`strtol` parsers (`\x1b] 52;...`, `\x1b]+52;...`): keep parsing
    // digits rather than bailing early.
    if !saw_digit && matches!(byte, b' ' | b'\t' | b'+') {
        if raw.len() < MAX_OSC_RAW_DIGITS {
            raw.push(byte);
        }
        return Osc52State::OscPrefix {
            leading_escs,
            intro,
            code,
            saw_digit,
            raw: std::mem::take(raw),
            had_prior_osc,
        };
    }

    // Treat both explicit OSC 52 (`52`, `052`, `52 `, etc.) and overflowing
    // numeric OSC codes (e.g. `4294967348 == 2^32 + 52` that wrap back to 52 in
    // 32/64-bit terminal parsers) as unsafe clipboard sequences and drop them.
    let drop_osc = saw_digit && matches!(code, Some(52) | None);
    match byte {
        0x07 | 0x9c | 0x18 | 0x1a if drop_osc => {
            if had_prior_osc {
                out.push(CAN_BYTE);
            }
            Osc52State::Ground { utf8_remaining: 0 }
        }
        0x1b if drop_osc => {
            if had_prior_osc {
                out.push(CAN_BYTE);
            }
            Osc52State::DropOsc52 {
                esc_seen: true,
                c2_seen: false,
                dropped: 0,
            }
        }
        0x9d if drop_osc => {
            if had_prior_osc {
                out.push(CAN_BYTE);
            }
            Osc52State::OscPrefix {
                leading_escs: 0,
                intro: OscIntro::C1Raw,
                code: Some(0),
                saw_digit: false,
                raw: Vec::new(),
                had_prior_osc: false,
            }
        }
        0xc2 if drop_osc => {
            if had_prior_osc {
                out.push(CAN_BYTE);
            }
            Osc52State::Utf8C2 {
                leading_escs: 0,
                had_prior_osc: false,
            }
        }
        _ if drop_osc => {
            // Drop any non-digit separator/payload (`;`, ` `, etc.) through the
            // OSC terminator so `atoi`-style parsers cannot honor `\x1b]52 ;...`
            // or overflowing codes like `\x1b]4294967348;...`.
            if had_prior_osc {
                out.push(CAN_BYTE);
            }
            Osc52State::DropOsc52 {
                esc_seen: false,
                c2_seen: false,
                dropped: 0,
            }
        }
        b';' | 0x07 | 0x9c => {
            flush_osc_prefix(out, leading_escs, intro, raw);
            out.push(byte);
            Osc52State::Ground { utf8_remaining: 0 }
        }
        0x1b | 0x9d | 0xc2 => {
            flush_osc_prefix(out, leading_escs, intro, raw);
            ground_byte(byte, out, true)
        }
        other => {
            flush_osc_prefix(out, leading_escs, intro, raw);
            ground_byte(other, out, false)
        }
    }
}

fn flush_osc_prefix(out: &mut Vec<u8>, leading_escs: usize, intro: OscIntro, raw: &[u8]) {
    push_escs(out, leading_escs);
    intro.write_to(out);
    out.extend_from_slice(raw);
}

fn push_escs(out: &mut Vec<u8>, count: usize) {
    out.resize(out.len() + count, 0x1b);
}

fn ground_byte(byte: u8, out: &mut Vec<u8>, had_prior_osc: bool) -> Osc52State {
    match byte {
        0x1b => Osc52State::Esc {
            count: 1,
            had_prior_osc,
        },
        0x9d => Osc52State::OscPrefix {
            leading_escs: 0,
            intro: OscIntro::C1Raw,
            code: Some(0),
            saw_digit: false,
            raw: Vec::new(),
            had_prior_osc,
        },
        0xC2 => Osc52State::Utf8C2 {
            leading_escs: 0,
            had_prior_osc,
        },
        0xC3..=0xDF => {
            out.push(byte);
            Osc52State::Ground { utf8_remaining: 1 }
        }
        0xE0..=0xEF => {
            out.push(byte);
            Osc52State::Ground { utf8_remaining: 2 }
        }
        0xF0..=0xF4 => {
            out.push(byte);
            Osc52State::Ground { utf8_remaining: 3 }
        }
        _ => {
            out.push(byte);
            Osc52State::Ground { utf8_remaining: 0 }
        }
    }
}
