use std::path::PathBuf;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use sha2::{Digest as _, Sha256};
use sheprd_terminal::{
    BlockedKind, ProgramState, ProgramStatus, PromptMark, ResumeCommand, ResumeReport,
};

use crate::pty::osc::{OscEvent, OscScanner};

const TEST_TOKEN: &str = "0123456789abcdefABCDEF_-01234567";

fn sign_osc7577(body: &str, token: &str) -> String {
    let digest = Sha256::digest(format!("{body}:{token}"));
    let mac = digest.iter().fold(String::new(), |mut out, byte| {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
        out
    });
    format!("\x1b]7577;{body}:mac={mac}\x1b\\")
}

#[test]
fn parses_osc2_title_osc7_cwd_and_osc133_prompt_marks() {
    let mut scanner = OscScanner::new(Some(TEST_TOKEN.to_owned()));
    let stream = concat!(
        "\x1b]2;my shell title\x07",
        "\x1b]7;file://localhost/tmp/hello%20world\x1b\\",
        "\x1b]133;A\x07",
        "\x1b]133;B\x1b\\",
        "\x1b]133;C\x07",
        "\x1b]133;D;42\x07",
    );

    let out = scanner.feed(stream.as_bytes());
    assert!(out.replies.is_empty());
    assert_eq!(
        out.events,
        vec![
            OscEvent::Title("my shell title".to_owned()),
            OscEvent::Cwd(PathBuf::from("/tmp/hello world")),
            OscEvent::Prompt(PromptMark::PromptStart),
            OscEvent::Prompt(PromptMark::CommandStart),
            OscEvent::Prompt(PromptMark::CommandExecuted),
            OscEvent::Prompt(PromptMark::CommandFinished {
                exit_code: Some(42)
            }),
        ]
    );

    let updates = out.meta_updates();
    assert_eq!(updates.len(), 6);
    assert_eq!(updates[0].title.as_deref(), Some("my shell title"));
    assert_eq!(updates[1].cwd.as_deref(), Some("/tmp/hello world"));
    assert_eq!(
        updates[5].osc133,
        Some(PromptMark::CommandFinished {
            exit_code: Some(42)
        })
    );
}

#[test]
fn verifies_osc7577_mac_and_rejects_forged_or_replayed_reports() {
    let mut scanner = OscScanner::new(Some(TEST_TOKEN.to_owned()));

    let argv = format!(
        "{},{}",
        STANDARD.encode("claude"),
        STANDARD.encode("--resume")
    );
    let cwd = STANDARD.encode("/work/repo");

    // Forged token must be ignored.
    let forged = sign_osc7577(
        &format!("pid=42:time=100:argv={argv}:cwd={cwd}"),
        "wrong_token_0123456789abcdef",
    );
    assert!(scanner.feed(forged.as_bytes()).events.is_empty());

    // Valid report is accepted.
    let valid = sign_osc7577(
        &format!("pid=42:time=100:argv={argv}:cwd={cwd}"),
        TEST_TOKEN,
    );
    let out = scanner.feed(valid.as_bytes());
    assert_eq!(
        out.events,
        vec![OscEvent::Resume(ResumeReport::Set(ResumeCommand {
            argv: vec!["claude".to_owned(), "--resume".to_owned()],
            cwd: Some("/work/repo".to_owned()),
            pid: 42,
            time: 100,
        }))]
    );

    // Replayed or older timestamp must be rejected.
    let replay = sign_osc7577(&format!("pid=42:time=100:argv={argv}"), TEST_TOKEN);
    assert!(scanner.feed(replay.as_bytes()).events.is_empty());
    let older = sign_osc7577(&format!("pid=42:time=99:argv={argv}"), TEST_TOKEN);
    assert!(scanner.feed(older.as_bytes()).events.is_empty());

    // Newer clear report is accepted.
    let clear = sign_osc7577("pid=42:time=101:clear=1", TEST_TOKEN);
    let out = scanner.feed(clear.as_bytes());
    assert_eq!(
        out.events,
        vec![OscEvent::Resume(ResumeReport::Clear { pid: 42, time: 101 })]
    );
}

#[test]
fn parses_osc7501_status_and_answers_capability_queries() {
    let mut scanner = OscScanner::new(None);
    let title = STANDARD.encode("Building");
    let msg = STANDARD.encode("Approve tool?");
    let input = format!(
        "\x1b]7501;?\x07\x1b]7501;state=blocked:kind=permission:app=claude:progress=50:title={title}:msg={msg}\x1b\\"
    );

    let out = scanner.feed(input.as_bytes());
    assert_eq!(out.replies.len(), 1);
    assert!(out.replies[0].starts_with(b"\x1b]7501;?:states="));
    assert!(out.replies[0].ends_with(b"\x07"));
    assert_eq!(
        out.events,
        vec![OscEvent::ProgramStatus(ProgramStatus {
            app: Some("claude".to_owned()),
            id: None,
            kind: Some(BlockedKind::Permission),
            msg: Some("Approve tool?".to_owned()),
            progress: Some(50),
            state: ProgramState::Blocked,
            title: Some("Building".to_owned()),
        })]
    );
}

#[test]
fn handles_single_byte_streaming_and_oversized_osc_recovery() {
    let mut scanner = OscScanner::new(Some(TEST_TOKEN.to_owned()));
    let mut stream = Vec::new();
    stream.extend_from_slice(b"\x1b]2;");
    stream.extend(std::iter::repeat_n(b'x', 10_000));
    stream.push(0x07);
    stream.extend_from_slice(b"normal text\x1b]0;recovered\x1b\\\x1b]7;file://host/var/tmp\x07");

    let mut events = Vec::new();
    for byte in &stream {
        events.extend(scanner.feed(std::slice::from_ref(byte)).events);
    }
    assert_eq!(
        events,
        vec![
            OscEvent::Title("recovered".to_owned()),
            OscEvent::Cwd(PathBuf::from("/var/tmp")),
        ]
    );
}
