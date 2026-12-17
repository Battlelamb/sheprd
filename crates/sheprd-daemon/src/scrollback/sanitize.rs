//! Replay sanitization for raw terminal scrollback bytes.
//!
//! Strips terminal device queries (DA1, DA2, DA3, DSR/CPR, XTVERSION, DECRQM,
//! Kitty keyboard query, OSC 4/10/11/12/17/19 color queries, OSC 7501
//! capability/status sequences) AND side-effecting escapes that must never
//! re-fire from historical scrollback (OSC 52 clipboard reads/writes, OSC 9
//! and OSC 777 notifications/progress), regardless of sequence length,
//! invalid UTF-8 bytes, embedded C0 controls, or aborted/nested escapes.
//!
//! Appends an idempotent reset trailer (exit alt-screen, show cursor, disable
//! mouse/bracketed-paste tracking, reset SGR) so crashed fullscreen apps never
//! corrupt a restored terminal.

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;

/// Maximum byte length of a complete CSI sequence allowed to pass through into
/// replay output. Legitimate display CSI sequences (SGR, cursor positioning,
/// erase) are tiny; any complete CSI sequence longer than this is dropped so
/// padded or malformed queries can never bypass the filter.
const MAX_PASSTHROUGH_CSI_BYTES: usize = 512;

/// Reset trailer appended to non-empty sanitized scrollback replays:
/// - `ESC [ ? 1049 l`: exit alternate screen buffer
/// - `ESC [ ? 25 h`: show cursor
/// - `ESC [ ? 1000 l`, `1002 l`, `1003 l`, `1006 l`: disable mouse tracking
/// - `ESC [ ? 2004 l`: disable bracketed paste mode
/// - `ESC [ 0 m`: reset SGR attributes/colors
pub const REPLAY_RESET_SUFFIX: &[u8] =
    b"\x1b[?1049l\x1b[?25h\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?2004l\x1b[0m";

/// Sanitizes raw terminal scrollback bytes for attaching to a **live** running
/// terminal: strips device queries and side-effecting OSC escapes without
/// appending [`REPLAY_RESET_SUFFIX`], so active terminal modes such as
/// bracketed paste (`?2004h`), alternate screen (`?1049h`), or mouse tracking
/// remain intact for the newly attached client.
pub fn sanitize_live_scrollback(input: &[u8]) -> Vec<u8> {
    if input.is_empty() {
        return Vec::new();
    }

    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;

    while i < input.len() {
        if input[i] == ESC && i + 1 < input.len() {
            match input[i + 1] {
                b'[' => {
                    if let Some((end, strip)) = parse_csi(input, i) {
                        if !strip {
                            out.extend_from_slice(&input[i..end]);
                        }
                        i = end;
                        continue;
                    }
                }
                b']' => {
                    if let Some((end, strip)) = parse_osc(input, i) {
                        if !strip {
                            out.extend_from_slice(&input[i..end]);
                        }
                        i = end;
                        continue;
                    }
                }
                _ => {}
            }
        }
        out.push(input[i]);
        i += 1;
    }

    out
}

/// Sanitizes raw terminal bytes before replaying them into a restored
/// (post-reboot) terminal emulator, appending [`REPLAY_RESET_SUFFIX`] so
/// crashed fullscreen programs never corrupt the fresh shell.
///
/// Returns an empty `Vec` when `input` is empty.
pub fn sanitize_replay(input: &[u8]) -> Vec<u8> {
    let mut out = sanitize_live_scrollback(input);
    if !out.is_empty() {
        out.extend_from_slice(REPLAY_RESET_SUFFIX);
    }
    out
}

/// Parses a 7-bit CSI sequence starting at `start` (`ESC [`) following the
/// DEC/VT500 state machine so embedded C0 controls (`ESC [ 6 BEL n`),
/// aborted CSI prefixes (`ESC [ ... ESC ...` or `CAN`/`SUB`), and overlong
/// padded queries are stripped rather than passed through.
///
/// Returns `Some((end_exclusive, should_strip))` when the sequence terminates
/// or is aborted before EOF, or `None` when truncated at EOF.
fn parse_csi(input: &[u8], start: usize) -> Option<(usize, bool)> {
    let mut idx = start + 2;
    let mut in_intermediates = false;
    let mut dirty = false;
    let mut params = Vec::new();
    let mut intermediates = Vec::new();

    while idx < input.len() {
        let byte = input[idx];
        match byte {
            // Parameter bytes (0x30..=0x3F).
            0x30..=0x3f => {
                if in_intermediates {
                    // VT500 CsiIgnore: malformed parameter after intermediate.
                    dirty = true;
                } else if params.len() < MAX_PASSTHROUGH_CSI_BYTES {
                    params.push(byte);
                }
                idx += 1;
            }
            // Intermediate bytes (0x20..=0x2F).
            0x20..=0x2f => {
                in_intermediates = true;
                if intermediates.len() < MAX_PASSTHROUGH_CSI_BYTES {
                    intermediates.push(byte);
                }
                idx += 1;
            }
            // Final byte (0x40..=0x7E): dispatches CSI.
            0x40..=0x7e => {
                let end = idx + 1;
                let overlong = end - start > MAX_PASSTHROUGH_CSI_BYTES;
                let strip = overlong || dirty || is_csi_query(&params, &intermediates, byte);
                return Some((end, strip));
            }
            // CAN / SUB abort the CSI sequence back to ground.
            CAN | SUB => return Some((idx + 1, true)),
            // ESC aborts this CSI and starts a new escape sequence at `idx`;
            // drop the aborted prefix so the outer loop parses the new escape.
            ESC => return Some((idx, true)),
            // Embedded C0 controls (e.g. BEL, CR, LF) and DEL are executed or
            // ignored inside CSI by VT500 parsers without leaving CSI state;
            // keep scanning to the final byte and strip the tainted sequence.
            0x00..=0x17 | 0x19 | 0x1c..=0x1f | 0x7f => {
                dirty = true;
                idx += 1;
            }
            // High bytes (0x80..=0xFF): unexpected inside a 7-bit CSI.
            0x80..=0xff => {
                dirty = true;
                idx += 1;
            }
        }
    }

    None
}

fn is_csi_query(params: &[u8], intermediates: &[u8], final_byte: u8) -> bool {
    match final_byte {
        // DA1 (`ESC [ c`, `ESC [ 0 c`, ...), DA2 (`ESC [ > c`, `ESC [ > 0 c`, ...),
        // DA3 (`ESC [ = c`, `ESC [ = 0 c`, ...).
        b'c' if intermediates.is_empty() => {
            let digits = match params.first() {
                Some(b'>' | b'=') => &params[1..],
                _ => params,
            };
            digits.iter().all(|b| b.is_ascii_digit() || *b == b';')
        }
        // DSR / CPR / DECXCPR (`ESC [ 5 n`, `ESC [ 6 n`, `ESC [ ? 6 n`, ...).
        b'n' if intermediates.is_empty() => {
            !params.is_empty()
                && params
                    .iter()
                    .all(|b| b.is_ascii_digit() || matches!(*b, b';' | b'?'))
        }
        // XTVERSION (`ESC [ > q`, `ESC [ > 0 q`, ...).
        b'q' if intermediates.is_empty() => params.starts_with(b">"),
        // DECRQM (`ESC [ ... $ p`).
        b'p' if intermediates == b"$" => true,
        // Kitty keyboard protocol query (`ESC [ ? u`).
        b'u' if intermediates.is_empty() => params.starts_with(b"?"),
        _ => false,
    }
}

/// Parses a 7-bit OSC sequence starting at `start` (`ESC ]`), scanning
/// directly over `input` (zero extra allocation) until BEL (`0x07`) or ST
/// (`ESC \`).
///
/// If an inner non-ST `ESC` or `CAN`/`SUB` aborts the OSC before its
/// terminator, the aborted OSC prefix is stripped rather than passed through
/// so removing an inner sequence can never splice an outer OSC together with
/// a trailing `BEL`.
fn parse_osc(input: &[u8], start: usize) -> Option<(usize, bool)> {
    let body_start = start + 2;
    let mut idx = body_start;

    let (body_end, seq_end) = loop {
        if idx >= input.len() {
            return None;
        }
        match input[idx] {
            BEL => break (idx, idx + 1),
            ESC if idx + 1 < input.len() && input[idx + 1] == b'\\' => break (idx, idx + 2),
            // Non-ST ESC aborts the OSC and starts a new escape at `idx`.
            ESC => return Some((idx, true)),
            // CAN / SUB abort the OSC back to ground.
            CAN | SUB => return Some((idx + 1, true)),
            _ => idx += 1,
        }
    };

    let body = &input[body_start..body_end];
    Some((seq_end, should_strip_osc(body)))
}

/// Classifies an OSC payload on raw bytes (immune to invalid UTF-8 bypasses
/// and unbounded payload length).
fn should_strip_osc(body: &[u8]) -> bool {
    let Some(semi) = body.iter().position(|&b| b == b';') else {
        return false;
    };
    let code = &body[..semi];
    let rest = &body[semi + 1..];

    match code {
        // Dynamic color queries: OSC 10 (fg), 11 (bg), 12 (cursor),
        // 17 (highlight bg), 19 (highlight fg).
        b"10" | b"11" | b"12" | b"17" | b"19" => {
            rest.split(|&b| b == b';').any(|part| part == b"?")
        }
        // OSC 4 palette color query: `4;<index>;?` (including chained pairs of
        // arbitrary length).
        b"4" => rest
            .split(|&b| b == b';')
            .skip(1)
            .step_by(2)
            .any(|part| part == b"?"),
        // Side-effecting sequences that must never re-fire during replay:
        // - OSC 52: clipboard read/write
        // - OSC 9 / OSC 777: desktop notifications and stale taskbar progress
        // - OSC 7501: capability queries and stale program status reports
        b"9" | b"52" | b"777" | b"7501" => true,
        _ => false,
    }
}
