#![allow(clippy::unwrap_used)]
use super::*;

#[test]
fn a_brief_is_written_privately_and_discarded() {
    let brief = Brief::write("# Task\nFix the relay", Some(Agent::Claude)).unwrap();
    assert_eq!(
        std::fs::read_to_string(&brief.file).unwrap(),
        "# Task\nFix the relay"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&brief.file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    brief.discard();
    assert!(!brief.file.exists());
}

#[test]
fn the_program_is_told_the_file_and_who_wrote_it() {
    let brief = Brief {
        endpoint: "00112233445566778899aabbccddeeff".parse().unwrap(),
        parent: None,
        find: false,
        no_push: false,
        copy: None,
        file: PathBuf::from("/tmp/b.md"),
        from: Some(Agent::Codex),
    };
    assert_eq!(
        brief.args(),
        ["--brief-file", "/tmp/b.md", "--brief-from", "codex"]
    );
    let mut argv = vec![
        "/opt/sheprd-acp".to_owned(),
        "--choose".to_owned(),
        "codex".to_owned(),
    ];
    brief.insert_into(&mut argv);
    assert_eq!(
        argv,
        [
            "/opt/sheprd-acp",
            "--choose",
            "--brief-file",
            "/tmp/b.md",
            "--brief-from",
            "codex",
            "codex"
        ]
    );
    let unknown = Brief {
        from: None,
        ..brief
    };
    assert_eq!(unknown.args(), ["--brief-file", "/tmp/b.md"]);
}

#[test]
fn a_typed_line_reads_the_file_from_the_environment() {
    let brief = Brief {
        endpoint: "00112233445566778899aabbccddeeff".parse().unwrap(),
        parent: None,
        find: false,
        no_push: false,
        copy: None,
        file: PathBuf::from("/a path/with 'quotes'.md"),
        from: Some(Agent::Claude),
    };
    let words = brief.line_words();
    assert!(!words.contains("quotes"), "{words}");
    if cfg!(windows) {
        assert_eq!(
            words,
            "--brief-file $env:SHEPRD_BRIEF_FILE --brief-from claude "
        );
    } else {
        assert_eq!(
            words,
            "--brief-file \"$SHEPRD_BRIEF_FILE\" --brief-from claude "
        );
    }
}

/// The host is asked whether its program lists the brief option; only the
/// probe's own word, on a line of its own, says it does.
#[test]
fn a_hosts_program_takes_briefs_only_when_its_probe_says_so() {
    let script = remote::probe_script(FILE_OPTION);
    assert!(script.contains("--help"), "{script}");
    assert!(script.contains("grep -q -e --brief-file"), "{script}");
    assert!(script.ends_with("exit 0"), "{script}");
    assert!(remote::takes_briefs(b"takes-briefs\n"));
    assert!(!remote::takes_briefs(b""));
    assert!(!remote::takes_briefs(b"sheprd-acp is not installed here\n"));
    assert!(!remote::takes_briefs(b"no takes-briefs here\n"));
}

/// A brief is copied only to another host, and only once.
#[test]
fn a_brief_is_not_copied_to_this_machine_or_twice() {
    let brief = Brief {
        endpoint: "00112233445566778899aabbccddeeff".parse().unwrap(),
        parent: None,
        find: false,
        no_push: false,
        copy: None,
        file: PathBuf::from("/tmp/b.md"),
        from: None,
    };
    let stop = std::sync::atomic::AtomicBool::new(false);
    assert!(matches!(
        stage(&brief, &sheprd_client::ConnectTarget::Local, &stop),
        Err(Error::NotRemote)
    ));
    let host = sheprd_client::ConnectTarget::Ssh {
        target: "host".into(),
        session: "default".into(),
    };
    let copied = Brief {
        copy: Some(Copy {
            target: host.clone(),
            path: "/tmp/herdr-upload.abcdefabcdef/b.md".into(),
        }),
        ..brief
    };
    assert!(matches!(
        stage(&copied, &host, &stop),
        Err(Error::NotRemote)
    ));
}

#[test]
fn a_search_rides_as_a_brief_does_under_its_own_option() {
    let find = sheprd_chat_protocol::find::Find {
        prompt: "Find “2206”".into(),
        places: String::new(),
        ask: false,
    };
    let brief = Brief::find(&find).unwrap();
    let read = std::fs::read(&brief.file).unwrap();
    assert_eq!(
        serde_json::from_slice::<sheprd_chat_protocol::find::Find>(&read).unwrap(),
        find
    );
    assert_eq!(brief.args(), ["--find-file", &brief.program_file()]);
    assert_eq!(brief.remote_words(), "--find-file \"$SHEPRD_BRIEF_FILE\" ");
    assert!(remote::probe_script(brief.option()).contains("grep -q -e --find-file"));
    brief.discard();
    assert!(!brief.file.exists());
}

#[test]
fn chat_push_mute_reaches_local_and_remote_programs() {
    let mut brief = Brief::write("task", None).unwrap();
    brief.no_push = true;
    assert_eq!(brief.args()[0], "--muted-brief-file");
    assert!(brief.remote_words().starts_with("--muted-brief-file "));
    assert!(brief.line_words().starts_with("--muted-brief-file "));
    brief.discard();
}
