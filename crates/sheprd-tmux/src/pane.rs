//! One-shot reads and writes of a managed terminal's pane, for a view that
//! holds no control client of its own, such as a phone reading a screen
//! between changes. Each runs one `tmux` command and returns.

use super::{Error, HostCommand, Result, Tmux};
use sheprd_backend::TerminalId;
use std::time::Duration;

/// The most history lines one capture reads back.
pub const MAX_CAPTURE_LINES: usize = 10_000;
/// The most keys one [`Tmux::send_keys`] sends.
pub const MAX_KEYS: usize = 64;
/// The longest text one [`Tmux::paste`] sends.
pub const MAX_PASTE: usize = 1 << 20;

/// Which lines of a pane a capture reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Capture {
    /// The screen as a view scrolled `up` lines into its history sees it.
    /// A view that last read when the history held `since` lines (the
    /// [`Captured::history`] it was given) stays on the lines it read as
    /// output pushes more into the history: `up` grows by as many. tmux
    /// counts no lines pushed past its history limit, where it drops the
    /// oldest tenth at once; there a view keeps its distance instead.
    Screen { up: usize, since: Option<usize> },
    /// The last `lines` lines, history and screen together.
    Recent { lines: usize },
}

/// A pane's lines, as [`Tmux::capture`] reads them.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Captured {
    pub text: String,
    /// History lines above the screen, which the view's next read passes
    /// back as its `since`.
    pub history: usize,
    /// How far up the screen read is, within the history.
    pub up: usize,
}

/// How many times a scrolled view is read again while output keeps coming.
const CAPTURE_RETRIES: usize = 3;
const DIMENSIONS: &str = "#{history_size} #{pane_height}";

impl Tmux {
    /// Reads `capture` of `id`'s pane, with its colors and attributes as
    /// SGR escapes when `colors` is set.
    ///
    /// A scrolled view's lines and the history size they were read at come
    /// from one `tmux` command, so output cannot land between the two and
    /// shift the view. When the history grew since the view's last read, the
    /// lines are read again that much further up.
    pub fn capture(&self, id: &TerminalId, capture: Capture, colors: bool) -> Result<Captured> {
        let pane = format!("{}:", Self::target(id)?);
        let mut read = self.capture_once(&pane, capture, colors)?;
        let Capture::Screen {
            up,
            since: Some(since),
        } = capture
        else {
            return Ok(read);
        };
        if up == 0 {
            return Ok(read);
        }
        let mut known = since;
        for _ in 0..CAPTURE_RETRIES {
            if read.history <= known {
                return Ok(read);
            }
            known = read.history;
            let capture = Capture::Screen {
                up: up.saturating_add(known - since),
                since: None,
            };
            read = self.capture_once(&pane, capture, colors)?;
        }
        // Output outran every read. The size this one aimed for, not the one
        // it met, lets the next read find the view's lines again.
        read.history = read.history.min(known);
        Ok(read)
    }

    fn capture_once(&self, pane: &str, capture: Capture, colors: bool) -> Result<Captured> {
        let start = match capture {
            Capture::Screen { up, .. } => up,
            Capture::Recent { lines } => lines,
        }
        .min(MAX_CAPTURE_LINES);
        let mut cmd = self.command();
        cmd.args(["display-message", "-p", "-t", pane, DIMENSIONS, ";"]);
        cmd.args(["capture-pane", "-p", "-t", pane]);
        if colors {
            cmd.arg("-e");
        }
        if start > 0 {
            cmd.args(["-S", &format!("-{start}"), "-E", "-"]);
        }
        let output = self.run(cmd)?;
        parse_capture(&String::from_utf8_lossy(&output), capture)
    }

    /// Sends `keys`, each a tmux key name such as `Enter`, `C-c`, or one
    /// character, to `id`'s pane: tmux encodes them for the program's modes.
    pub fn send_keys(&self, id: &TerminalId, keys: &[String]) -> Result<()> {
        if keys.is_empty() || keys.len() > MAX_KEYS || keys.iter().any(|key| !valid_key(key)) {
            return Err(Error::Invalid);
        }
        let pane = format!("{}:", Self::target(id)?);
        let mut cmd = self.command();
        // Past `--`, a key such as `-t` is a key, never an option.
        cmd.args(["send-keys", "-t", &pane, "--"]);
        cmd.args(keys.iter().map(|key| escape_separator(key)));
        self.run(cmd).map(drop)
    }

    /// Pastes `text` into `id`'s pane as a whole, bracketed when its program
    /// asked for bracketed pastes. The text goes through standard input, so
    /// none of it reads as tmux syntax.
    pub fn paste(&self, id: &TerminalId, text: &str) -> Result<()> {
        if text.is_empty() || text.len() > MAX_PASTE {
            return Err(Error::Invalid);
        }
        let pane = format!("{}:", Self::target(id)?);
        let buffer = format!("sheprd-paste-{}", uuid::Uuid::new_v4());
        let mut cmd = self.command();
        cmd.args(["load-buffer", "-b", &buffer, "-", ";"]);
        cmd.args(["paste-buffer", "-p", "-d", "-b", &buffer, "-t", &pane]);
        self.with_command(cmd, false, |command| {
            run_with_input(command, text.as_bytes())
        })
    }
}

impl Tmux {
    /// Types `line` into `id`'s pane key by key, then presses Enter, as a
    /// person at a shell prompt would: never as a bracketed paste, which a
    /// shell would hold for editing rather than run.
    pub fn type_line(&self, id: &TerminalId, line: &str) -> Result<()> {
        if line.is_empty() || line.len() > MAX_PASTE || line.chars().any(char::is_control) {
            return Err(Error::Invalid);
        }
        let pane = format!("{}:", Self::target(id)?);
        let mut cmd = self.command();
        cmd.args(["send-keys", "-t", &pane, "-l", "--"]);
        cmd.arg(escape_separator(line));
        cmd.args([";", "send-keys", "-t", &pane, "Enter"]);
        self.run(cmd).map(drop)
    }
}

fn run_with_input(host_command: HostCommand, input: &[u8]) -> Result<()> {
    let (command, _lease) = host_command.into_parts();
    sheprd_client::run_script_command(
        command,
        input,
        std::io::sink(),
        sheprd_client::ScriptLimits {
            output: 64 << 10,
            idle: Duration::from_secs(5),
        },
        &false.into(),
    )?;
    Ok(())
}

/// A key name tmux reads as one key: printable, without spaces, short.
fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= 32 && key.chars().all(|c| !c.is_control() && !c.is_whitespace())
}

/// tmux splits its arguments into commands at a trailing `;`, even in argv:
/// a key ending in one is escaped so it stays a key.
fn escape_separator(key: &str) -> String {
    match key.strip_suffix(';') {
        Some(head) => format!("{head}\\;"),
        None => key.to_owned(),
    }
}

/// The first line holds the pane's dimensions; the rest is the capture.
fn parse_capture(output: &str, capture: Capture) -> Result<Captured> {
    let (dimensions, text) = output.split_once('\n').ok_or(Error::Invalid)?;
    let mut numbers = dimensions
        .split_whitespace()
        .map(|number| number.parse::<usize>().map_err(|_| Error::Invalid));
    let history = numbers.next().ok_or(Error::Invalid)??;
    let height = numbers.next().ok_or(Error::Invalid)??;
    let lines: Vec<&str> = text
        .strip_suffix('\n')
        .unwrap_or(text)
        .split('\n')
        .collect();
    let (kept, up) = match capture {
        Capture::Screen { up, .. } => {
            let up = up.min(history).min(MAX_CAPTURE_LINES);
            (&lines[..height.min(lines.len())], up)
        }
        Capture::Recent { lines: wanted } => {
            let wanted = wanted.min(MAX_CAPTURE_LINES).max(height);
            (&lines[lines.len().saturating_sub(wanted)..], 0)
        }
    };
    Ok(Captured {
        text: kept.join("\n"),
        history,
        up,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A pane two rows high that prints a line after each of its first
    /// `prints` reads.
    #[cfg(unix)]
    struct Printing(std::sync::Mutex<(usize, usize)>);

    #[cfg(unix)]
    impl crate::CommandHost for Printing {
        fn with_command(
            &self,
            script: &str,
            _persistent: bool,
            run: crate::CommandTask<'_>,
        ) -> Result<()> {
            let script = script.replace('\'', "");
            let mut state = self.0.lock().unwrap();
            let (history, prints) = *state;
            let up = script
                .split_once("-S -")
                .and_then(|(_, rest)| rest.split(' ').next()?.parse().ok())
                .unwrap_or(0);
            let lines: Vec<String> = (history.saturating_sub(up)..history + 2)
                .map(|line| format!("line {line}"))
                .collect();
            if prints > 0 {
                *state = (history + 1, prints - 1);
            }
            let mut command = sheprd_client::new_command("printf");
            command.args(["%s", &format!("{history} 2\n{}\n", lines.join("\n"))]);
            run(command.into())
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_scrolled_view_stays_on_its_lines_while_output_lands_between_reads() {
        let id = TerminalId::new("tmux-00000000-0000-4000-8000-000000000001").unwrap();
        // Three lines up from a history of 10: lines 7 and 8.
        for prints in [0, 1, 2, 3, 9] {
            let host = Printing(std::sync::Mutex::new((11, prints)));
            let tmux = Tmux::new(0).on_host(host);
            let mut at = (3, 10);
            // Output that outran the first read has the next one catch up.
            for _ in 0..4 {
                let capture = Capture::Screen {
                    up: at.0,
                    since: Some(at.1),
                };
                let read = tmux.capture(&id, capture, false).unwrap();
                at = (read.up, read.history);
                if prints < 3 {
                    assert_eq!(read.text, "line 7\nline 8", "{prints} prints");
                }
            }
            let capture = Capture::Screen {
                up: at.0,
                since: Some(at.1),
            };
            let read = tmux.capture(&id, capture, false).unwrap();
            assert_eq!(read.text, "line 7\nline 8", "{prints} prints");
        }
    }

    #[test]
    fn a_scrolled_capture_keeps_the_screen_height_from_its_top() {
        let output = "5 2\nh3\nh4\nscreen1\nscreen2\n";
        let read = parse_capture(output, Capture::Screen { up: 2, since: None }).unwrap();
        assert_eq!(read.text, "h3\nh4");
        assert_eq!((read.history, read.up), (5, 2));
        let live = parse_capture(
            "5 2\nscreen1\nscreen2\n",
            Capture::Screen { up: 0, since: None },
        )
        .unwrap();
        assert_eq!(live.text, "screen1\nscreen2");
        // A view scrolled past the history reads its top.
        let past = parse_capture(
            output,
            Capture::Screen {
                up: 99,
                since: None,
            },
        )
        .unwrap();
        assert_eq!(past.up, 5);
    }

    #[test]
    fn a_recent_capture_keeps_its_last_lines_and_never_less_than_the_screen() {
        let output = "3 2\nh1\nh2\nh3\ns1\ns2\n";
        let read = parse_capture(output, Capture::Recent { lines: 3 }).unwrap();
        assert_eq!(read.text, "h3\ns1\ns2");
        let screen = parse_capture(output, Capture::Recent { lines: 1 }).unwrap();
        assert_eq!(screen.text, "s1\ns2");
        assert!(parse_capture("", Capture::Recent { lines: 1 }).is_err());
        assert!(parse_capture("x y\n", Capture::Recent { lines: 1 }).is_err());
    }

    #[test]
    fn keys_ending_in_a_separator_stay_keys_and_odd_keys_are_refused() {
        assert_eq!(escape_separator(";"), "\\;");
        assert_eq!(escape_separator("C-;"), "C-\\;");
        assert_eq!(escape_separator("Enter"), "Enter");
        assert!(valid_key("C-c") && valid_key(";"));
        assert!(!valid_key("") && !valid_key("a b") && !valid_key("\u{1b}"));
        let id = TerminalId::new("tmux-00000000-0000-4000-8000-000000000001").unwrap();
        let tmux = Tmux::new(0);
        assert!(matches!(tmux.send_keys(&id, &[]), Err(Error::Invalid)));
        assert!(matches!(tmux.paste(&id, ""), Err(Error::Invalid)));
    }
}
