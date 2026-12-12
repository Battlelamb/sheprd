use super::Watch;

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
