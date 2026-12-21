use super::{StreamMode, StreamSpec, Watch, stream_spec};

#[core::prelude::v1::test]
fn a_new_machine_starts_counting_its_actions_afresh() {
    let mut watch = Watch::new("one".into(), None);
    watch.last_seen_action_seq = 100;
    watch.last_pill_timer_seq = 100;
    let _ = watch.reset_target("one".into(), None);
    assert_eq!(watch.last_seen_action_seq, 100);
    let _ = watch.reset_target("two".into(), None);
    assert_eq!(
        (watch.last_seen_action_seq, watch.last_pill_timer_seq),
        (0, 0)
    );
}

#[core::prelude::v1::test]
fn stream_spec_targets_retina_pixel_density_and_crisp_text_quality() {
    let compact = stream_spec(StreamMode::Live, false);
    let expanded = stream_spec(StreamMode::Live, true);
    let slow = stream_spec(StreamMode::Slow, true);

    assert_eq!(compact, StreamSpec::new(1600, 85, 20));
    assert_eq!(expanded, StreamSpec::new(2560, 88, 20));
    assert_eq!(slow, StreamSpec::new(960, 72, 2));
    assert!(expanded.width > compact.width && compact.width > slow.width);
    assert!(expanded.quality >= compact.quality && compact.quality > slow.quality);
}
