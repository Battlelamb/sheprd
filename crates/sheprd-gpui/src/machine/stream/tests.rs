#![allow(clippy::expect_used)]
use super::*;

#[test]
fn merges_viewer_specs_using_maximum_demand() {
    let desktop = StreamSpec::new(960, 65, 20);
    let phone = StreamSpec::new(480, 45, 2);
    let merged = StreamSpec::merge([phone, desktop]);
    assert_eq!(merged, Some(StreamSpec::new(960, 65, 20)));
}

#[test]
fn encodes_shcf_config_and_clamps_bounds() {
    let packet = encode_config(StreamSpec {
        width: 5000,
        quality: 5,
        max_fps: 99,
    });
    assert_eq!(&packet[0..4], b"SHCF");
    assert_eq!(
        u32::from_be_bytes([packet[4], packet[5], packet[6], packet[7]]),
        2560
    );
    assert_eq!(packet[8], 20);
    assert_eq!(packet[9], 60);
    assert_eq!(&packet[10..12], &[0, 0]);
}

#[test]
fn decodes_valid_shfm_frame_and_heartbeat_headers() {
    let mut raw = [0u8; HEADER_LEN];
    raw[0..4].copy_from_slice(&FRAME_MAGIC);
    raw[4..8].copy_from_slice(&1440u32.to_be_bytes());
    raw[8..12].copy_from_slice(&900u32.to_be_bytes());
    raw[12..20].copy_from_slice(&0x0123_4567_89ab_cdefu64.to_be_bytes());
    raw[20..24].copy_from_slice(&0u32.to_be_bytes());
    raw[24..28].copy_from_slice(&4096u32.to_be_bytes());

    let parsed = decode_header(&raw).expect("valid frame header");
    assert_eq!(
        parsed,
        FrameHeader {
            screen_w: 1440,
            screen_h: 900,
            hash: 0x0123_4567_89ab_cdef,
            flags: 0,
            jpeg_len: 4096,
        }
    );

    // Heartbeat with 0 JPEG bytes is valid.
    raw[20..24].copy_from_slice(&FLAG_HEARTBEAT.to_be_bytes());
    raw[24..28].copy_from_slice(&0u32.to_be_bytes());
    let hb = decode_header(&raw).expect("valid heartbeat header");
    assert_eq!(hb.flags, FLAG_HEARTBEAT);
    assert_eq!(hb.jpeg_len, 0);

    // Heartbeat carrying a non-zero payload is rejected.
    raw[24..28].copy_from_slice(&16u32.to_be_bytes());
    assert!(decode_header(&raw).is_err());

    // Bad magic is rejected.
    raw[0..4].copy_from_slice(b"NOPE");
    assert!(decode_header(&raw).is_err());

    // Oversized payload is rejected.
    raw[0..4].copy_from_slice(&FRAME_MAGIC);
    raw[20..24].copy_from_slice(&0u32.to_be_bytes());
    raw[24..28].copy_from_slice(&(MAX_STREAM_JPEG_BYTES as u32 + 1).to_be_bytes());
    assert!(decode_header(&raw).is_err());

    // Oversized screen dimensions are rejected.
    raw[4..8].copy_from_slice(&(MAX_SCREEN_DIMENSION + 1).to_be_bytes());
    raw[24..28].copy_from_slice(&128u32.to_be_bytes());
    assert!(decode_header(&raw).is_err());
}

#[test]
fn rejects_stream_jpegs_exceeding_screen_or_decoder_bounds() {
    use image::{RgbImage, codecs::jpeg::JpegEncoder};

    let mut base = Vec::new();
    JpegEncoder::new_with_quality(&mut base, 50)
        .encode_image(&RgbImage::new(320, 200))
        .expect("encode base jpeg");
    assert_eq!(
        validate_jpeg_dimensions(&base, (1440, 900)),
        Some((320, 200))
    );

    // Patch the real SOF0 marker dimensions to test oversized JPEGs without allocating pixels.
    let sof_pos = base
        .windows(2)
        .position(|w| w == [0xff, 0xc0])
        .expect("SOF0 marker");
    let patched = |w: u16, h: u16| -> Vec<u8> {
        let mut buf = base.clone();
        buf[sof_pos + 5..sof_pos + 7].copy_from_slice(&h.to_be_bytes());
        buf[sof_pos + 7..sof_pos + 9].copy_from_slice(&w.to_be_bytes());
        buf
    };

    assert_eq!(
        validate_jpeg_dimensions(&patched(960, 600), (1440, 900)),
        Some((960, 600))
    );
    // Exceeds announced screen dimensions.
    assert_eq!(
        validate_jpeg_dimensions(&patched(1600, 900), (1440, 900)),
        None
    );
    // Decompression bomb exceeding host cap even if screen claims large size.
    assert_eq!(
        validate_jpeg_dimensions(&patched(8000, 8000), (16000, 16000)),
        None
    );
    // Exceeds total pixel budget (4096 * 4096 > 4096 * 2560).
    assert_eq!(
        validate_jpeg_dimensions(&patched(4096, 4096), (5120, 5120)),
        None
    );
}

#[test]
fn rate_limiter_defers_excess_fps_handles_eco_switch_and_closes_on_flood() {
    let mut limiter = StreamRateLimiter::new(Duration::ZERO, 20);

    // First frame accepted; immediate follow-up inside 1/20s window deferred (not dropped).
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

    // Switching from Live (20 fps) to Eco (2 fps) after 15 valid frames in the
    // same second must NOT falsely disconnect with Flood.
    let mut switch_limiter = StreamRateLimiter::new(Duration::ZERO, 20);
    for i in 0..15u64 {
        assert_eq!(
            switch_limiter.check(Duration::from_millis(i * 50), 50_000, 20),
            RateVerdict::Accept
        );
    }
    assert_ne!(
        switch_limiter.check(Duration::from_millis(800), 50_000, 2),
        RateVerdict::Flood
    );

    // Flooding 4 MiB frames rapidly trips the byte-rate flood guard.
    let mut flood_limiter = StreamRateLimiter::new(Duration::ZERO, 20);
    let mut flooded = false;
    for step in 0..12u64 {
        if flood_limiter.check(Duration::from_millis(step * 50), MAX_STREAM_JPEG_BYTES, 20)
            == RateVerdict::Flood
        {
            flooded = true;
            break;
        }
    }
    assert!(flooded);

    // Flooding 0-payload heartbeats rapidly also trips the frame-rate flood guard.
    let mut hb_limiter = StreamRateLimiter::new(Duration::ZERO, 2);
    let mut hb_flooded = false;
    for step in 0..20u64 {
        if !hb_limiter.record_budget(Duration::from_millis(step * 10), HEADER_LEN, 2) {
            hb_flooded = true;
            break;
        }
    }
    assert!(hb_flooded);
}

#[test]
fn only_a_linux_stream_still_waiting_for_its_first_frame_falls_back_on_timeout() {
    assert!(poll_after_timeout(Some(GuestOs::Linux), 0, 0));
    // A reconnect can inherit the last stream's frame.
    assert!(poll_after_timeout(Some(GuestOs::Linux), 7, 7));
    assert!(!poll_after_timeout(Some(GuestOs::Linux), 7, 8));
    assert!(!poll_after_timeout(Some(GuestOs::Macos), 0, 0));
    assert!(!poll_after_timeout(None, 0, 0));
}

#[test]
fn slow_linux_streams_can_recover_without_a_vm_restart() {
    let mut hub = StreamHub::default();
    let now = Instant::now();
    hub.remember_fallback("ubuntu", Some(GuestOs::Linux), now);
    hub.remember_fallback("mac", Some(GuestOs::Macos), now);
    assert!(hub.use_polling("ubuntu", now));
    assert!(!hub.use_polling("other", now));
    let later = now + Duration::from_secs(61);
    assert!(!hub.use_polling("ubuntu", later));
    assert!(hub.use_polling("mac", later));
}
