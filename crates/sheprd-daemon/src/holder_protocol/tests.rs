use std::io::Cursor;

use sheprd_backend::ResumeCommand;

use super::*;

#[test]
fn holder_hello_roundtrips() {
    let hello = HolderHello {
        terminal_id: TerminalId::new("term-9").unwrap(),
        boot_id: BootId::new("boot-xyz").unwrap(),
        pid: 4321,
        cols: 120,
        rows: 40,
        cwd: "/home/alice/project".into(),
        ring_seq: 98_765,
    };

    let mut buf = Vec::new();
    write_hello(&mut buf, &hello).unwrap();
    let mut reader = Cursor::new(buf);
    assert_eq!(read_hello(&mut reader).unwrap(), Some(hello));
    assert_eq!(read_hello(&mut reader).unwrap(), None);
}

#[test]
fn holder_to_daemon_frames_roundtrip() {
    let messages = vec![
        HolderToDaemon::Output {
            seq: 1234,
            bytes: b"\x1b[32mhello world\x1b[0m\r\n".to_vec(),
        },
        HolderToDaemon::Meta(Box::new(TerminalMetaUpdate {
            cwd: Some("/work/app".into()),
            title: Some("cargo test".into()),
            osc7577: Some(ResumeReport::Set(ResumeCommand {
                argv: vec!["nvim".into(), "README.md".into()],
                cwd: Some("/work/app".into()),
                pid: 888,
                time: 1_700_000_010,
            })),
            osc133: Some(PromptMark::CommandFinished { exit_code: Some(0) }),
            fg_process: Some(Process {
                argv: vec!["cargo".into(), "test".into()],
                name: "cargo".into(),
                pid: 889,
            }),
            program_status: Some(ProgramStatusUpdate {
                state: AgentStatus::Working,
                reporter: Some("claude-code".into()),
            }),
        })),
        HolderToDaemon::ScrollbackChunk {
            offset: 4096,
            bytes: vec![0x00, 0xff, 0x1b, b'['],
            eof: false,
        },
        HolderToDaemon::ScrollbackChunk {
            offset: 4100,
            bytes: Vec::new(),
            eof: true,
        },
        HolderToDaemon::Exited {
            code: Some(0),
            signal: None,
        },
        HolderToDaemon::Exited {
            code: None,
            signal: Some(15),
        },
    ];

    let mut buf = Vec::new();
    for msg in &messages {
        write_to_daemon(&mut buf, msg).unwrap();
    }

    let mut reader = Cursor::new(buf);
    for expected in &messages {
        let actual = read_from_holder(&mut reader).unwrap().unwrap();
        assert_eq!(&actual, expected);
    }
    assert_eq!(read_from_holder(&mut reader).unwrap(), None);
}

#[test]
fn daemon_to_holder_frames_roundtrip() {
    let messages = vec![
        DaemonToHolder::Input {
            bytes: b"ls -la\n".to_vec(),
        },
        DaemonToHolder::Resize {
            cols: 160,
            rows: 48,
            pixel_w: 1600,
            pixel_h: 960,
        },
        DaemonToHolder::ReadScrollback {
            max_bytes: 2 * 1024 * 1024,
        },
        DaemonToHolder::Signal { sig: 15 },
        DaemonToHolder::Shutdown {
            preserve_shell: true,
        },
        DaemonToHolder::Shutdown {
            preserve_shell: false,
        },
    ];

    let mut buf = Vec::new();
    for msg in &messages {
        write_to_holder(&mut buf, msg).unwrap();
    }

    let mut reader = Cursor::new(buf);
    for expected in &messages {
        let actual = read_from_daemon(&mut reader).unwrap().unwrap();
        assert_eq!(&actual, expected);
    }
    assert_eq!(read_from_daemon(&mut reader).unwrap(), None);
}

#[test]
fn malformed_and_oversized_holder_frames_are_rejected() {
    // Empty frame
    let mut empty = Cursor::new(0u32.to_le_bytes());
    assert!(matches!(
        read_from_holder(&mut empty),
        Err(Error::EmptyFrame)
    ));

    // Oversize frame
    let oversize_prefix = (MAX_FRAME_SIZE as u32 + 1).to_le_bytes();
    let mut oversize = Cursor::new(oversize_prefix);
    assert!(matches!(
        read_from_daemon(&mut oversize),
        Err(Error::FrameLimit { .. })
    ));

    // Truncated body
    let mut truncated = Cursor::new([10u8, 0, 0, 0, TAG_D2H_INPUT, 1, 2]);
    assert!(matches!(
        read_from_daemon(&mut truncated),
        Err(Error::TruncatedFrame)
    ));

    // Unknown tag
    let mut bad_tag = Cursor::new([1u8, 0, 0, 0, 0x99]);
    assert!(matches!(
        read_from_holder(&mut bad_tag),
        Err(Error::InvalidFrameTag(0x99))
    ));

    // Bad boolean byte in Shutdown
    let mut bad_bool = Cursor::new([2u8, 0, 0, 0, TAG_D2H_SHUTDOWN, 2]);
    assert!(matches!(
        read_from_daemon(&mut bad_bool),
        Err(Error::InvalidState {
            field: "holder_bool",
            ..
        })
    ));

    // Output payload shorter than 8-byte seq
    let mut short_out = Cursor::new([4u8, 0, 0, 0, TAG_H2D_OUTPUT, 1, 2, 3]);
    assert!(matches!(
        read_from_holder(&mut short_out),
        Err(Error::TruncatedFrame)
    ));

    // Encoding a message past MAX_FRAME_SIZE fails cleanly
    let huge = DaemonToHolder::Input {
        bytes: vec![0u8; MAX_FRAME_SIZE],
    };
    assert!(matches!(
        encode_to_holder(&huge),
        Err(Error::FrameLimit { .. })
    ));
}
