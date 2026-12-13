#![allow(clippy::expect_used)]

use super::*;
use std::io::Cursor;

#[test]
fn merges_specs_and_scales_portrait_longest_edge() {
    let desktop = StreamSpec::new(960, 65, 20);
    let phone = StreamSpec::new(480, 45, 2);
    assert_eq!(StreamSpec::merge([phone, desktop]), Some(desktop));

    // Portrait 1080x2400 capped to max_dim=960 -> longest edge 960, even dims.
    let (pw, ph) = desktop.scaled_dimensions(1080, 2400);
    assert_eq!((pw, ph), (432, 960));
    assert_eq!(pw % 2, 0);
    assert_eq!(ph % 2, 0);

    // Landscape 1920x1080 capped to 960 -> 960x540.
    assert_eq!(desktop.scaled_dimensions(1920, 1080), (960, 540));

    // Smaller than cap -> unchanged.
    assert_eq!(desktop.scaled_dimensions(640, 480), (640, 480));
}

#[test]
fn encodes_and_decodes_shcf_and_shfm_headers() {
    let packet = encode_config(StreamSpec {
        width: 5000,
        quality: 5,
        max_fps: 99,
    });
    assert_eq!(&packet[0..4], b"SHCF");
    assert_eq!(
        decode_config(&packet).expect("valid config"),
        StreamSpec::new(2560, 20, 60)
    );

    let mut bad_cfg = packet;
    bad_cfg[0..4].copy_from_slice(b"NOPE");
    assert_eq!(decode_config(&bad_cfg), Err(ScreenError::BadConfigMagic));

    let hdr = FrameHeader {
        screen_w: 1080,
        screen_h: 2400,
        hash: 0x0123_4567_89ab_cdef,
        flags: 0,
        jpeg_len: 4096,
    };
    let raw = encode_header(hdr);
    assert_eq!(decode_header(&raw), Ok(hdr));

    let hb = FrameHeader {
        screen_w: 1080,
        screen_h: 2400,
        hash: 42,
        flags: FLAG_HEARTBEAT,
        jpeg_len: 0,
    };
    let hb_raw = encode_header(hb);
    assert_eq!(decode_header(&hb_raw), Ok(hb));
    assert!(hb.is_heartbeat());

    let bad_hb = FrameHeader { jpeg_len: 8, ..hb };
    assert_eq!(
        decode_header(&encode_header(bad_hb)),
        Err(ScreenError::HeartbeatPayload)
    );

    let huge = FrameHeader {
        jpeg_len: MAX_STREAM_JPEG_BYTES + 1,
        ..hdr
    };
    assert_eq!(
        decode_header(&encode_header(huge)),
        Err(ScreenError::FrameTooLarge)
    );
}

#[test]
fn parses_and_bounds_jpeg_sof_dimensions() {
    // Minimal synthetic SOI + APP0 + SOF0 + EOI.
    let make_jpeg = |w: u16, h: u16| -> Vec<u8> {
        let mut out = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00];
        out.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x0B, 0x08]);
        out.extend_from_slice(&h.to_be_bytes());
        out.extend_from_slice(&w.to_be_bytes());
        out.extend_from_slice(&[0x01, 0x01, 0x11, 0x00, 0xFF, 0xD9]);
        out
    };

    assert_eq!(
        validate_jpeg_dimensions(&make_jpeg(432, 960), (1080, 2400)),
        Some((432, 960))
    );
    // Exceeds announced screen bounds.
    assert_eq!(
        validate_jpeg_dimensions(&make_jpeg(1600, 900), (1440, 900)),
        None
    );
    // Decompression bomb exceeding MAX_STREAM_DIMENSION.
    assert_eq!(
        validate_jpeg_dimensions(&make_jpeg(8000, 8000), (16000, 16000)),
        None
    );
    // Exceeds MAX_STREAM_PIXELS.
    assert_eq!(
        validate_jpeg_dimensions(&make_jpeg(4096, 4096), (5120, 5120)),
        None
    );
    // Truncated / non-JPEG bytes.
    assert_eq!(validate_jpeg_dimensions(b"not a jpeg", (1000, 1000)), None);
}

#[test]
fn rate_limiter_defers_handles_eco_switch_and_catches_floods() {
    let mut limiter = StreamRateLimiter::new(Duration::ZERO, 20);
    assert_eq!(
        limiter.check(Duration::ZERO, 100_000, 20),
        RateVerdict::Accept
    );
    assert_eq!(
        limiter.check(Duration::from_millis(5), 100_000, 20),
        RateVerdict::Defer
    );
    assert!(limiter.time_until_ready(Duration::from_millis(5), 20) > Duration::ZERO);
    assert_eq!(
        limiter.time_until_ready(Duration::from_millis(55), 20),
        Duration::ZERO
    );

    // Eco switch mid-second must not trip flood guard.
    let mut eco = StreamRateLimiter::new(Duration::ZERO, 20);
    for i in 0..15u64 {
        assert_eq!(
            eco.check(Duration::from_millis(i * 50), 50_000, 20),
            RateVerdict::Accept
        );
    }
    assert_ne!(
        eco.check(Duration::from_millis(800), 50_000, 2),
        RateVerdict::Flood
    );

    // Heartbeat flood must trip record_budget.
    let mut hb = StreamRateLimiter::new(Duration::ZERO, 2);
    let mut flooded = false;
    for step in 0..20u64 {
        if !hb.record_budget(Duration::from_millis(step * 10), HEADER_LEN, 2) {
            flooded = true;
            break;
        }
    }
    assert!(flooded);
}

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
fn recording_delivers_portrait_frames_at_sixty_with_the_same_byte_budget() {
    let spec = StreamSpec::new(2560, 85, 60);
    assert_eq!(spec.scaled_dimensions(1080, 2400), (1080, 2400));
    assert_eq!(
        decode_config(&encode_config(spec)).expect("record config"),
        spec
    );
    let mut limiter = StreamRateLimiter::new(Duration::ZERO, spec.max_fps);
    for i in 0..60 {
        assert_eq!(
            limiter.check(Duration::from_micros(i * 16_667), 100_000, spec.max_fps),
            RateVerdict::Accept
        );
    }
    assert_eq!(
        limiter.check(Duration::from_millis(999), MAX_STREAM_BYTES_PER_SEC, 60),
        RateVerdict::Flood
    );
}
