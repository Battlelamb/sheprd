#![allow(clippy::expect_used)]
use super::*;
use cadence::{LIVE_FAST_MS, LIVE_MAX_IDLE_MS, SLOW_FAST_MS};

#[test]
fn cadence_backs_off_when_idle_and_snaps_back_on_change_or_activity() {
    let mut cadence = Cadence::default();
    assert_eq!(cadence.next_delay(), Duration::from_millis(LIVE_FAST_MS));

    let d1 = cadence.on_frame(false, Duration::from_millis(80), 0, false);
    assert_eq!(d1, Duration::from_millis(LIVE_FAST_MS * 2));
    let d2 = cadence.on_frame(false, Duration::from_millis(80), 0, false);
    assert_eq!(d2, Duration::from_millis(LIVE_FAST_MS * 4));
    let d3 = cadence.on_frame(false, Duration::from_millis(80), 0, false);
    assert_eq!(d3, Duration::from_millis(LIVE_MAX_IDLE_MS));

    // Agent activity immediately resets backoff.
    let d4 = cadence.on_frame(false, Duration::from_millis(80), 1, false);
    assert_eq!(d4, Duration::from_millis(LIVE_FAST_MS));

    // Slow mode uses longer intervals and lower width/quality while staying legible.
    cadence.set_mode(StreamMode::Slow);
    assert_eq!(cadence.params(true), (960, 70));
    assert_eq!(cadence.next_delay(), Duration::from_millis(SLOW_FAST_MS));
}

#[test]
fn cadence_starts_high_res_and_recovers_above_legible_floor() {
    let mut cadence = Cadence::default();
    assert_eq!(cadence.params(false), (1280, 80));
    assert_eq!(cadence.params(true), (1920, 85));

    // Normal 500ms captures (e.g. PNG fallback or remote hop) should not shrink resolution.
    let _ = cadence.on_frame(true, Duration::from_millis(500), 0, false);
    assert_eq!(cadence.params(false), (1280, 80));
    assert_eq!(cadence.params(true), (1920, 85));

    // Repeated very slow captures shrink down to the legible floor (never 256px).
    for _ in 0..8 {
        let _ = cadence.on_frame(true, Duration::from_millis(1200), 0, false);
    }
    assert_eq!(cadence.params(false), (640, 80));

    // Moderate sub-450ms captures recover back toward full resolution.
    for _ in 0..10 {
        let _ = cadence.on_frame(true, Duration::from_millis(300), 0, true);
    }
    assert_eq!(cadence.params(true), (1920, 85));
}

#[test]
fn extracts_running_machine_name_from_shell_command() {
    let running: BTreeSet<String> = ["linux-dev".into(), "mac-1".into()].into_iter().collect();
    assert_eq!(
        extract_machine_from_command("sheprd machine exec linux-dev -- uname -a", &running),
        Some("linux-dev".into())
    );
    assert_eq!(
        extract_machine_from_command(
            "/usr/local/bin/sheprd machine screenshot mac-1 /tmp/a.png",
            &running
        ),
        Some("mac-1".into())
    );
    assert_eq!(
        extract_machine_from_command("cargo test --workspace", &running),
        None
    );
}

#[test]
fn transcode_jpeg_downscales_for_eco_and_skips_when_hash_matches() {
    use image::{Rgb, RgbImage, codecs::jpeg::JpegEncoder};
    let mut img = RgbImage::new(1280, 800);
    for (x, y, pixel) in img.enumerate_pixels_mut() {
        *pixel = Rgb([(x % 256) as u8, (y % 256) as u8, 64]);
    }
    let mut source = Vec::new();
    JpegEncoder::new_with_quality(&mut source, 75)
        .encode_image(&img)
        .expect("encode source jpeg");

    let eco = crate::machine::remote::frame::transcode_jpeg(
        &source,
        (2560, 1600),
        "feedface",
        480,
        45,
        None,
    )
    .expect("transcode eco");
    assert_eq!((eco.width, eco.height), (2560, 1600));
    let eco_bytes = eco.jpeg.expect("eco bytes");
    let dims =
        image::ImageReader::with_format(std::io::Cursor::new(&eco_bytes), image::ImageFormat::Jpeg)
            .into_dimensions()
            .expect("read eco dimensions");
    assert_eq!(dims, (480, 300));
    assert!(eco_bytes.len() < source.len());

    let unchanged = crate::machine::remote::frame::transcode_jpeg(
        &source,
        (2560, 1600),
        "feedface",
        480,
        45,
        Some(&eco.hash),
    )
    .expect("unchanged eco");
    assert!(unchanged.jpeg.is_none());
}
