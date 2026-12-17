#![allow(clippy::expect_used)]

use super::*;
use std::io::Cursor;

#[test]
fn validates_target_specs_and_blocks_option_injection() {
    assert_eq!(
        DisplayTargetSpec::parse("host"),
        Ok(DisplayTargetSpec::Host { display_id: None })
    );
    assert_eq!(
        DisplayTargetSpec::parse("host:DP-1"),
        Ok(DisplayTargetSpec::Host {
            display_id: Some("DP-1".into())
        })
    );
    assert_eq!(
        DisplayTargetSpec::parse("android:emulator-5554"),
        Ok(DisplayTargetSpec::Android {
            serial: "emulator-5554".into()
        })
    );
    assert_eq!(
        DisplayTargetSpec::parse("android:192.168.1.42:5555"),
        Ok(DisplayTargetSpec::Android {
            serial: "192.168.1.42:5555".into()
        })
    );
    // Reject option injection, shell metacharacters, empty, and oversized IDs.
    assert!(DisplayTargetSpec::parse("android:-e").is_err());
    assert!(DisplayTargetSpec::parse("android:abc;rm -rf /").is_err());
    assert!(DisplayTargetSpec::parse("android:").is_err());
    assert!(DisplayTargetSpec::parse("host:../etc").is_err());
    assert!(DisplayTargetSpec::parse("unknown:1").is_err());
}

#[test]
fn round_trips_stream_handshake() {
    let hs = StreamHandshake {
        ok: true,
        stream: true,
        width: 1080,
        height: 2400,
        backend: Some("scrcpy".into()),
        code: None,
        message: None,
    };
    let mut buf = Vec::new();
    write_handshake(&mut buf, &hs).expect("write handshake");
    let decoded = read_handshake(&mut Cursor::new(buf)).expect("read handshake");
    assert_eq!(decoded, hs);
}

#[test]
fn old_paths_use_the_portable_frame_type() {
    let raw = *b"SHFM\0\0\x04\x38\0\0\x09\x60\x01\x23\x45\x67\x89\xab\xcd\xef\0\0\0\0\0\0\x10\0";
    let header: FrameHeader = decode_header(&raw).expect("Swift header");
    assert_eq!(
        (header.screen_w, header.screen_h, header.jpeg_len),
        (1080, 2400, 4096)
    );
    assert_eq!(encode_header(header), raw);
}
