//! Replay sanitization for raw terminal scrollback bytes.
//!
//! Strips terminal device queries that would cause a reattaching terminal
//! emulator to synthesize unsolicited input back into the restored shell
//! (DA1, DA2, DA3, DSR/CPR, XTVERSION, DECRQM, Kitty keyboard query,
//! OSC 4/10/11/12/17/19 color queries, OSC 7501 capability queries), and
//! appends an idempotent reset trailer (exit alt-screen, show cursor, disable
//! mouse/bracketed-paste tracking, reset SGR) so crashed fullscreen apps never
//! corrupt a restored terminal.

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;

/// Maximum length of a single CSI or OSC sequence inspected during replay
/// sanitization. Sequences longer than this are passed through untouched so
/// an unterminated escape cannot swallow the rest of the stream.
const MAX_SCAN_SEQ_BYTES: usize = 512;

/// Reset trailer appended to non-empty sanitized scrollback replays:
/// - `ESC [ ? 1049 l`: exit alternate screen buffer
/// - `ESC [ ? 25 h`: show cursor
/// - `ESC [ ? 1000 l`, `1002 l`, `1003 l`, `1006 l`: disable mouse tracking
/// - `ESC [ ? 2004 l`: disable bracketed paste mode
/// - `ESC [ 0 m`: reset SGR attributes/colors
pub const REPLAY_RESET_SUFFIX: &[u8] =
    b"\x1b[?1049l\x1b[?25h\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?2004l\x1b[0m";

/// Sanitizes raw terminal bytes before replaying them into a restored or
/// newly attached terminal emulator.
///
/// Returns an empty `Vec` when `input` is empty.
pub fn sanitize_replay(input: &[u8]) -> Vec<u8> {
    if input.is_empty() {
        return Vec::new();
    }

    let mut out = Vec::with_capacity(input.len() + REPLAY_RESET_SUFFIX.len());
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

    out.extend_from_slice(REPLAY_RESET_SUFFIX);
    out
}

/// Parses a 7-bit CSI sequence starting at `start` (`ESC [`).
/// Returns `Some((end_exclusive, should_strip))` if a complete CSI sequence is
/// found within [`MAX_SCAN_SEQ_BYTES`].
fn parse_csi(input: &[u8], start: usize) -> Option<(usize, bool)> {
    let limit = input.len().min(start + MAX_SCAN_SEQ_BYTES);
    let mut idx = start + 2;

    // Parameter bytes: 0x30..=0x3F
    let params_start = idx;
    while idx < limit && (0x30..=0x3f).contains(&input[idx]) {
        idx += 1;
    }
    let params = &input[params_start..idx];

    // Intermediate bytes: 0x20..=0x2F
    let inter_start = idx;
    while idx < limit && (0x20..=0x2f).contains(&input[idx]) {
        idx += 1;
    }
    let intermediates = &input[inter_start..idx];

    // Final byte: 0x40..=0x7E
    if idx >= limit || !(0x40..=0x7e).contains(&input[idx]) {
        return None;
    }
    let final_byte = input[idx];
    let end = idx + 1;

    Some((end, is_csi_query(params, intermediates, final_byte)))
}

fn is_csi_query(params: &[u8], intermediates: &[u8], final_byte: u8) -> bool {
    match final_byte {
        // DA1 (`ESC [ c`, `ESC [ 0 c`), DA2 (`ESC [ > c`, `ESC [ > 0 c`),
        // DA3 (`ESC [ = c`, `ESC [ = 0 c`).
        b'c' if intermediates.is_empty() => {
            matches!(params, b"" | b"0" | b">" | b">0" | b"=" | b"=0")
        }
        // DSR / CPR / DECXCPR (`ESC [ 5 n`, `ESC [ 6 n`, `ESC [ ? 6 n`, ...).
        b'n' if intermediates.is_empty() => {
            !params.is_empty()
                && params
                    .iter()
                    .all(|b| b.is_ascii_digit() || matches!(*b, b';' | b'?'))
        }
        // XTVERSION (`ESC [ > q`, `ESC [ > 0 q`).
        b'q' if intermediates.is_empty() => matches!(params, b">" | b">0"),
        // DECRQM (`ESC [ ... $ p`).
        b'p' if intermediates == b"$" => true,
        // Kitty keyboard protocol query (`ESC [ ? u`).
        b'u' if intermediates.is_empty() => params == b"?",
        _ => false,
    }
}

/// Parses a 7-bit OSC sequence starting at `start` (`ESC ]`), terminated by
/// BEL (`0x07`) or ST (`ESC \`).
fn parse_osc(input: &[u8], start: usize) -> Option<(usize, bool)> {
    let limit = input.len().min(start + MAX_SCAN_SEQ_BYTES);
    let body_start = start + 2;
    let mut idx = body_start;

    let (body_end, seq_end) = loop {
        if idx >= limit {
            return None;
        }
        match input[idx] {
            BEL => break (idx, idx + 1),
            ESC if idx + 1 < input.len() && input[idx + 1] == b'\\' => break (idx, idx + 2),
            // Another ESC that is not ST aborts this OSC sequence cleanly.
            ESC => return None,
            _ => idx += 1,
        }
    };

    let body = &input[body_start..body_end];
    Some((seq_end, is_osc_query(body)))
}

fn is_osc_query(body: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(body) else {
        return false;
    };
    let Some((code, rest)) = text.split_once(';') else {
        return false;
    };
    match code {
        // OSC 10 (fg), 11 (bg), 12 (cursor), 17 (highlight bg), 19 (highlight fg)
        // color queries: any semicolon-separated argument equal to "?".
        "10" | "11" | "12" | "17" | "19" => rest.split(';').any(|part| part == "?"),
        // OSC 4 palette color query: `4;<index>;?` (or chained pairs).
        "4" => rest.split(';').skip(1).step_by(2).any(|part| part == "?"),
        // OSC 7501 capability query: `7501;?`
        "7501" => rest == "?",
        _ => false,
    }
}
