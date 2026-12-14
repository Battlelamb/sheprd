#![allow(clippy::unwrap_used)]
use super::*;

fn frame(w: u32, h: u32) -> Frame {
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut bytes)
        .encode_image(&image::RgbImage::new(w, h))
        .unwrap();
    Frame::Jpeg(bytes.into(), (w, h))
}

fn session() -> (Session, Receiver<Sample>) {
    let (tx, rx) = mpsc::sync_channel(4);
    (
        Session {
            started: Instant::now(),
            end: OnceLock::new(),
            tx: Mutex::new(Some(tx)),
        },
        rx,
    )
}

fn table<'a>(bytes: &'a [u8], kind: &[u8; 4]) -> &'a [u8] {
    let offset = bytes.windows(4).position(|v| v == kind).unwrap();
    &bytes[offset + 4..]
}

fn word(bytes: &[u8], index: usize) -> u32 {
    u32::from_be_bytes(bytes[index * 4..][..4].try_into().unwrap())
}

#[cfg(target_os = "linux")]
#[test]
fn kvm_converts_bgra_to_jpeg_in_rgb_order() {
    let bgra = image::RgbaImage::from_pixel(32, 24, image::Rgba([0, 0, 255, 255]));
    let frame = Frame::Bgra(Arc::new(RenderImage::new(vec![image::Frame::new(bgra)])));
    let rgb = image::load_from_memory(&frame.jpeg().unwrap())
        .unwrap()
        .into_rgb8();
    assert_eq!(rgb.dimensions(), (32, 24));
    let pixel = rgb.get_pixel(0, 0);
    assert!(pixel[0] > 245 && pixel[2] < 10);
}

#[test]
fn queue_drops_overflow_and_stop_closes_even_when_full() {
    let (session, rx) = session();
    let jpeg = frame(32, 48);
    for _ in 0..100 {
        session.send(jpeg.clone());
    }
    session.stop();
    session.send(jpeg);
    assert!(!session.active());
    assert_eq!(rx.iter().count(), 4);
}

#[test]
fn recording_keeps_sixty_hz_timing_idle_gaps_and_a_static_tail() {
    let folder = tempfile::tempdir().unwrap();
    let (session, rx) = session();
    for at in [1, 1, 90] {
        session
            .tx
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .send((at, frame(32, 48)))
            .unwrap();
    }
    session.end.set(120).unwrap();
    session.stop();
    let path = write(folder.path(), frame(32, 48), &session, rx).unwrap();
    let bytes = std::fs::read(path).unwrap();
    let stts = table(&bytes, b"stts");
    assert_eq!(word(stts, 1), 3);
    assert_eq!(
        [word(stts, 3), word(stts, 5), word(stts, 7)],
        [1000, 89_000, 30_000]
    );
    assert_eq!(word(table(&bytes, b"mvhd"), 4), 120_000);
    assert_eq!(word(table(&bytes, b"stsz"), 2), 3);
    assert_eq!(ticks(Duration::from_micros(16_667)), 1);
}

#[test]
fn eco_upgrade_after_six_seconds_still_starts_at_full_size() {
    let folder = tempfile::tempdir().unwrap();
    let (session, rx) = session();
    let initial = Frame::Preview(frame(16, 32).jpeg().unwrap(), (32, 64));
    for (at, w, h) in [(361, 32, 64), (370, 32, 64), (380, 64, 32)] {
        session
            .tx
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .send((at, frame(w, h)))
            .unwrap();
    }
    session.stop();
    let path = write(folder.path(), initial, &session, rx).unwrap();
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(word(table(&bytes, b"mp4v"), 6), 32 << 16 | 64);
    assert_eq!(word(table(&bytes, b"stsz"), 2), 2);
}

#[test]
fn idle_stream_saves_one_sample_and_failed_writes_leave_no_partial_file() {
    let folder = tempfile::tempdir().unwrap();
    let (session, rx) = session();
    session.stop();
    let path = write(folder.path(), frame(32, 48), &session, rx).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(word(table(&bytes, b"stsz"), 2), 1);
    let (_, rx) = self::session();
    assert!(matches!(
        write(&path, frame(32, 48), &session, rx),
        Err(Error::Io(_))
    ));
    let (_, rx) = self::session();
    assert!(matches!(
        write(
            folder.path(),
            Frame::Jpeg(Arc::from([]), (32, 48)),
            &session,
            rx
        ),
        Err(Error::Frame)
    ));
    assert_eq!(folder.path().read_dir().unwrap().count(), 1);
}

#[test]
fn byte_limit_finalizes_the_last_complete_sample() {
    let folder = tempfile::tempdir().unwrap();
    let (session, rx) = session();
    let first = frame(32, 48);
    let len = first.clone().jpeg().unwrap().len() as u64;
    for at in 1..=3 {
        session
            .tx
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .send((at, first.clone()))
            .unwrap();
    }
    // Leave the sender connected. The writer must stop by itself.
    let path = write_limited(folder.path(), first, &session, rx, 3 * len - 1).unwrap();
    assert!(!session.active());
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(word(table(&bytes, b"stsz"), 2), 2);
    assert_eq!(
        table(&bytes, b"moov").len() + 8 + 40 + 2 * len as usize,
        bytes.len()
    );
}

#[test]
fn a_larger_native_screen_finishes_instead_of_replacing_the_clip() {
    let folder = tempfile::tempdir().unwrap();
    let (session, rx) = session();
    session.send(frame(64, 96));
    session.stop();
    let path = write(folder.path(), frame(32, 48), &session, rx).unwrap();
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(word(table(&bytes, b"mp4v"), 6), 32 << 16 | 48);
}

#[test]
fn outstanding_preview_sizes_do_not_end_a_stream_before_its_recording_profile() {
    let folder = tempfile::tempdir().unwrap();
    let (session, rx) = session();
    // Use a thin image to keep the real recording bound cheap to exercise.
    let target = stream_spec().width;
    let streamed = |width| Frame::Jpeg(frame(width, width / 32).jpeg().unwrap(), (4096, 128));
    for (at, width) in [(1, 480), (2, 1280), (3, target), (5, target)] {
        session
            .tx
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .send((at, streamed(width)))
            .unwrap();
    }
    session.stop();
    let path = write(folder.path(), streamed(960), &session, rx).unwrap();
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(
        word(table(&bytes, b"mp4v"), 6),
        target << 16 | (target / 32)
    );
    assert_eq!(word(table(&bytes, b"stsz"), 2), 2);
}

#[test]
fn native_preview_can_have_a_compact_frame_in_flight() {
    let folder = tempfile::tempdir().unwrap();
    let (session, rx) = session();
    let smaller = Frame::Jpeg(frame(16, 32).jpeg().unwrap(), (32, 64));
    for sample in [(1, smaller), (2, frame(32, 64))] {
        session
            .tx
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .send(sample)
            .unwrap();
    }
    session.stop();
    let path = write(folder.path(), frame(32, 64), &session, rx).unwrap();
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(word(table(&bytes, b"stsz"), 2), 2);
}
