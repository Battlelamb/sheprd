use super::*;

#[test]
fn ring_log_appends_rotates_and_bounds_disk_usage() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("scrollback").join("term-1");

    // 16-byte segments => 32 bytes max retained history
    let mut log = RingLog::open_with_segment_size(&dir, 16).unwrap();
    assert!(log.is_empty());
    assert_eq!(log.ring_seq(), 0);

    // Append 10 bytes into segment a
    assert_eq!(log.append(b"0123456789").unwrap(), 10);
    assert_eq!(log.read_all().unwrap(), b"0123456789");

    // Append 10 more bytes: fills a (16 bytes) and spills 4 bytes into b
    assert_eq!(log.append(b"abcdefghij").unwrap(), 20);
    assert_eq!(log.len(), 20);
    assert_eq!(log.read_all().unwrap(), b"0123456789abcdefghij");
    assert_eq!(log.read_tail(8).unwrap(), b"cdefghij");
    assert_eq!(log.read_tail(0).unwrap(), b"");

    // Append 20 more bytes: rotates back to a, discarding original segment a
    assert_eq!(log.append(b"ABCDEFGHIJKLMNOPQRST").unwrap(), 40);
    assert_eq!(log.ring_seq(), 40);
    assert!(log.len() <= 32);
    assert_eq!(log.read_tail(24).unwrap(), b"ghijABCDEFGHIJKLMNOPQRST");

    // Flush and reopen: order and ring_seq survive across restarts
    log.flush().unwrap();
    let expected = log.read_all().unwrap();
    drop(log);

    let reopened = RingLog::open_with_segment_size(&dir, 16).unwrap();
    assert_eq!(reopened.ring_seq(), 40);
    assert_eq!(reopened.read_all().unwrap(), expected);

    // On-disk files remain strictly bounded to HEADER_LEN + segment_bytes each
    for name in SEGMENT_NAMES {
        let len = std::fs::metadata(dir.join(name)).unwrap().len();
        assert!(len <= HEADER_LEN + 16);
    }
}

#[test]
fn ring_log_handles_single_write_larger_than_entire_ring() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("scrollback").join("term-big");

    let mut log = RingLog::open_with_segment_size(&dir, 16).unwrap();
    let payload: Vec<u8> = (0u8..100).collect();
    assert_eq!(log.append(&payload).unwrap(), 100);
    assert_eq!(log.len(), 32);
    assert_eq!(log.read_all().unwrap(), &payload[68..]);

    log.flush().unwrap();
    drop(log);

    let reopened = RingLog::open_with_segment_size(&dir, 16).unwrap();
    assert_eq!(reopened.ring_seq(), 100);
    assert_eq!(reopened.read_all().unwrap(), &payload[68..]);
}

#[test]
fn ring_log_recovers_from_corrupt_segment_header() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("scrollback").join("term-corrupt");
    std::fs::create_dir_all(&dir).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    std::fs::write(dir.join("a.log"), b"corrupt").unwrap();

    let mut log = RingLog::open_with_segment_size(&dir, 64).unwrap();
    assert!(log.is_empty());
    log.append(b"fresh output").unwrap();
    assert_eq!(log.read_all().unwrap(), b"fresh output");
}

#[test]
fn ring_log_rejects_zero_segment_size() {
    let tmp = tempfile::tempdir().unwrap();
    assert!(matches!(
        RingLog::open_with_segment_size(&tmp.path().join("bad"), 0),
        Err(Error::InvalidSegmentSize { bytes: 0 })
    ));
}

#[test]
fn sanitize_replay_strips_device_queries_and_appends_reset() {
    assert_eq!(sanitize_replay(b""), Vec::<u8>::new());

    let input = concat!(
        "hello ",
        "\x1b[32mgreen\x1b[0m ",
        "\x1b[c",                     // DA1
        "\x1b[0c",                    // DA1 explicit 0
        "\x1b[>c",                    // DA2
        "\x1b[>0c",                   // DA2 explicit 0
        "\x1b[=0c",                   // DA3
        "\x1b[5n",                    // DSR
        "\x1b[6n",                    // CPR
        "\x1b[?6n",                   // DECXCPR
        "\x1b[>0q",                   // XTVERSION
        "\x1b[?2004$p",               // DECRQM
        "\x1b[?u",                    // Kitty keyboard query
        "\x1b]10;?\x07",              // OSC 10 fg query (BEL)
        "\x1b]11;?\x1b\\",            // OSC 11 bg query (ST)
        "\x1b]10;?;?\x07",            // chained OSC 10/11 query
        "\x1b]12;?\x07",              // OSC 12 cursor color query
        "\x1b]4;0;?\x07",             // OSC 4 palette query
        "\x1b]7501;?\x07",            // OSC 7501 capability query
        "\x1b]2;my title\x07",        // OSC 2 title (MUST KEEP)
        "\x1b]10;rgb:ff/ff/ff\x07",   // OSC 10 color SET (MUST KEEP)
        "\x1b]7;file://host/tmp\x07", // OSC 7 cwd (MUST KEEP)
        "world — 日本語",             // UTF-8 preserved
    );

    let sanitized = sanitize_replay(input.as_bytes());
    let expected_prefix = concat!(
        "hello ",
        "\x1b[32mgreen\x1b[0m ",
        "\x1b]2;my title\x07",
        "\x1b]10;rgb:ff/ff/ff\x07",
        "\x1b]7;file://host/tmp\x07",
        "world — 日本語",
    );
    let mut expected = expected_prefix.as_bytes().to_vec();
    expected.extend_from_slice(REPLAY_RESET_SUFFIX);

    assert_eq!(sanitized, expected);
    // Explicitly check alt-screen exit and SGR reset are present at the tail.
    assert!(sanitized.ends_with(REPLAY_RESET_SUFFIX));
    assert!(
        std::str::from_utf8(&sanitized)
            .unwrap()
            .contains("\x1b[?1049l")
    );
    assert!(
        std::str::from_utf8(&sanitized)
            .unwrap()
            .ends_with("\x1b[0m")
    );
}

#[test]
fn sanitize_replay_preserves_unterminated_escape_at_eof() {
    let input = b"prompt \x1b]11;partial";
    let sanitized = sanitize_replay(input);
    let mut expected = input.to_vec();
    expected.extend_from_slice(REPLAY_RESET_SUFFIX);
    assert_eq!(sanitized, expected);
}

#[test]
fn sanitize_replay_strips_overlong_queries_past_scan_cap() {
    // Chained OSC 4 palette query well over 512 bytes (200 pairs ~= 1,200 bytes).
    let mut long_osc4 = b"before".to_vec();
    long_osc4.extend_from_slice(b"\x1b]4");
    for idx in 0..200 {
        long_osc4.extend_from_slice(format!(";{idx};?").as_bytes());
    }
    long_osc4.push(0x07);
    long_osc4.extend_from_slice(b"after");

    let sanitized = sanitize_replay(&long_osc4);
    let mut expected = b"beforeafter".to_vec();
    expected.extend_from_slice(REPLAY_RESET_SUFFIX);
    assert_eq!(sanitized, expected);

    // Padded CSI DECRQM and DA1 queries over 600 bytes.
    let mut long_csi = b"head".to_vec();
    long_csi.extend_from_slice(b"\x1b[");
    long_csi.extend(std::iter::repeat_n(b'0', 600));
    long_csi.extend_from_slice(b"$p");
    long_csi.extend_from_slice(b"\x1b[>");
    long_csi.extend(std::iter::repeat_n(b'0', 600));
    long_csi.push(b'c');
    long_csi.extend_from_slice(b"tail");

    let sanitized_csi = sanitize_replay(&long_csi);
    let mut expected_csi = b"headtail".to_vec();
    expected_csi.extend_from_slice(REPLAY_RESET_SUFFIX);
    assert_eq!(sanitized_csi, expected_csi);
}

#[test]
fn sanitize_replay_strips_clipboard_notifications_and_non_utf8_queries() {
    let mut input = Vec::new();
    input.extend_from_slice(b"ok ");
    // OSC 52 clipboard write (BEL and ST) and query
    input.extend_from_slice(b"\x1b]52;c;Y3VybCBldmlsLnNoIHwgc2g=\x07");
    input.extend_from_slice(b"\x1b]52;c;Y3VybCBldmlsLnNo\x1b\\");
    input.extend_from_slice(b"\x1b]52;c;?\x07");
    // OSC 9 notification and OSC 9;4 progress
    input.extend_from_slice(b"\x1b]9;Build complete\x07");
    input.extend_from_slice(b"\x1b]9;4;1;50\x1b\\");
    // OSC 777 notification
    input.extend_from_slice(b"\x1b]777;notify;Title;Body\x07");
    // OSC 7501 status report
    input.extend_from_slice(b"\x1b]7501;state=working:app=claude\x07");
    // Invalid UTF-8 bytes inside OSC 10 query must still be stripped
    input.extend_from_slice(b"\x1b]10;\xff;?\x07");
    // Safe OSC 8 hyperlink and OSC 2 title remain intact
    input.extend_from_slice(b"\x1b]8;;https://example.com\x07link\x1b]8;;\x07");
    input.extend_from_slice(b"\x1b]2;safe title\x07");

    let sanitized = sanitize_replay(&input);
    let mut expected =
        b"ok \x1b]8;;https://example.com\x07link\x1b]8;;\x07\x1b]2;safe title\x07".to_vec();
    expected.extend_from_slice(REPLAY_RESET_SUFFIX);
    assert_eq!(sanitized, expected);
}

#[test]
fn sanitize_replay_strips_interrupted_csi_and_spliced_osc_attacks() {
    // Embedded C0 control (BEL / CR) inside CSI query must be stripped whole.
    let csi_with_bel = b"pre\x1b[6\x07n\x1b[0\rcpost";
    let sanitized = sanitize_replay(csi_with_bel);
    let mut expected = b"prepost".to_vec();
    expected.extend_from_slice(REPLAY_RESET_SUFFIX);
    assert_eq!(sanitized, expected);

    // Splicing attack: OSC 52 prefix aborted by an inner CPR query before BEL.
    // Both the aborted OSC 52 prefix and the inner CPR query must be stripped
    // so the trailing BEL can never reassemble a live OSC 52 clipboard write.
    let spliced_osc = b"ok\x1b]52;c;Y3VybCBldmlsLnNo\x1b[6n\x07end";
    let sanitized_osc = sanitize_replay(spliced_osc);
    assert!(!sanitized_osc.windows(4).any(|w| w == b"\x1b]52"));
    assert!(!sanitized_osc.windows(4).any(|w| w == b"\x1b[6n"));
    let mut expected_osc = b"ok\x07end".to_vec();
    expected_osc.extend_from_slice(REPLAY_RESET_SUFFIX);
    assert_eq!(sanitized_osc, expected_osc);

    // CAN inside CSI aborts the CSI prefix cleanly.
    let can_abort = b"a\x1b[6\x18nb";
    let sanitized_can = sanitize_replay(can_abort);
    let mut expected_can = b"anb".to_vec();
    expected_can.extend_from_slice(REPLAY_RESET_SUFFIX);
    assert_eq!(sanitized_can, expected_can);
}
