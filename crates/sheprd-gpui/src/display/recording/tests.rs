#![allow(clippy::unwrap_used)]
use super::{Arc, Duration, Error, Feed, Recorder, RecordingStatus, StreamSpec};

/// Saving flushes the file to disk, which can take seconds on a busy machine.
/// This only bounds a recorder that never finishes.
const SAVED: Duration = Duration::from_secs(60);

fn feed() -> Feed {
    let feed = Feed::default();
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut bytes)
        .encode_image(&image::RgbImage::new(32, 48))
        .unwrap();
    feed.jpeg(bytes.into(), (32, 48));
    feed
}

#[test]
fn one_owner_and_no_recording_across_disconnect_close_or_switch() {
    let folder = tempfile::tempdir().unwrap();
    for event in 0..3 {
        let view = Recorder::default();
        let other = Recorder::default();
        let source = feed();
        let path = folder.path().to_owned();
        view.bind(Some(&source));
        other.bind(Some(&source));
        let (_, done) = view.begin(move || Ok(path)).unwrap();
        assert_eq!(view.status(), RecordingStatus::Recording { seconds: 0 });
        let preview = StreamSpec::new(960, 62, 20);
        assert_eq!(view.spec(preview), StreamSpec::new(2560, 85, 60));
        assert!(matches!(
            other.begin(|| Err(Error::NoHome)),
            Err(Error::Busy)
        ));
        other.bind(None);
        assert!(view.active());
        match event {
            0 => source.end(),
            1 => view.bind(None),
            _ => view.bind(Some(&feed())),
        }
        assert_eq!(view.status(), RecordingStatus::Saving);
        assert_eq!(view.spec(preview), preview);
        assert!(done.recv_timeout(SAVED).unwrap().unwrap().is_file());
    }
}

#[test]
fn fails_closed_before_frames_or_after_disconnect() {
    let view = Recorder::default();
    let source = Feed::default();
    view.bind(Some(&source));
    assert!(matches!(
        view.begin(|| Err(Error::NoHome)),
        Err(Error::Unavailable)
    ));
    source.end();
    source.jpeg(Arc::from([1, 2]), (32, 48));
    assert!(matches!(
        view.begin(|| Err(Error::NoHome)),
        Err(Error::Unavailable)
    ));
    assert_eq!(view.status(), RecordingStatus::Idle);
}

#[test]
fn a_save_failure_clears_pending_and_allows_retry() {
    let view = Recorder::default();
    view.bind(Some(&feed()));
    let (_, done) = view.begin(|| Err(Error::NoHome)).unwrap();
    let result = done.recv_timeout(SAVED).unwrap();
    assert!(matches!(result, Err(Error::NoHome)));
    view.0.borrow_mut().finish(super::completion(result).0);
    assert!(matches!(view.status(), RecordingStatus::Failed { .. }));
    assert!(view.begin(|| Err(Error::NoHome)).is_ok());
}

#[test]
fn a_static_viewer_can_start_even_after_a_long_gap_between_paints() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().to_owned();
    let view = Recorder::default();
    view.bind(Some(&feed()));
    view.0.borrow_mut().drawn = Some(std::time::Instant::now() - Duration::from_secs(10));
    let (writer, done) = view.begin(move || Ok(path)).unwrap();
    assert!(view.0.borrow().visible());
    writer.stop();
    assert!(done.recv_timeout(SAVED).unwrap().is_ok());
}

#[test]
fn stale_polled_previews_cannot_end_a_new_recording() {
    let folder = tempfile::tempdir().unwrap();
    let source = Feed::default();
    let view = Recorder::default();
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut bytes)
        .encode_image(&image::RgbImage::new(32, 48))
        .unwrap();
    let jpeg: Arc<[u8]> = bytes.into();
    source.polled(jpeg.clone(), (64, 96), false);
    view.bind(Some(&source));
    let path = folder.path().to_owned();
    let (writer, done) = view.begin(move || Ok(path)).unwrap();
    // If the outstanding preview reaches the worker this invalid JPEG fails it.
    source.polled(Arc::from([0]), (64, 96), false);
    assert!(source.needs_upgrade());
    source.polled(jpeg, (64, 96), true);
    assert!(!source.needs_upgrade());
    writer.stop();
    assert!(done.recv_timeout(SAVED).unwrap().is_ok());
}

#[gpui::test]
fn the_stop_button_builds_with_a_single_hover_style(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(crate::sidebar::layout_tests::fixture_window);
    let recorder = Recorder::default();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().to_owned();
    recorder.bind(Some(&feed()));
    let (writer, done) = recorder.begin(move || Ok(path)).unwrap();
    view.update(cx, |view, cx| {
        let _ = recorder.controls("synthetic".into(), view, cx);
    });
    writer.stop();
    assert!(done.recv_timeout(SAVED).unwrap().is_ok());
}
