use super::*;

#[test]
fn hover_spreads_neighbors_and_reverses_without_jumping() {
    let mut lens = Lens::default();
    let now = motion::now();
    lens.point(4, now);
    let end = now + motion::ENTER;
    let frame = lens.frame(end, false);
    assert!(!frame.moving);
    assert_eq!(frame.influence(4), 1.);
    assert!(frame.influence(3) > frame.influence(2));
    assert_eq!(frame.influence(3), frame.influence(5));
    assert_eq!(frame.influence(7), 0.);
    lens.point(5, end);
    let mid = end + motion::ENTER / 2;
    let focus = lens.frame(mid, false).focus;
    assert!((4.0..5.0).contains(&focus));
    lens.point(3, mid);
    assert_eq!(lens.frame(mid, false).focus, focus);
    lens.leave(mid);
    assert_eq!(lens.frame(mid, true).strength, 0.);
    assert_eq!(lens.frame(mid + motion::LEAVE, false).strength, 0.);
}

#[test]
fn wheel_scrolls_visible_ticks_until_the_reading_position_changes() {
    let mut lens = Lens::default();
    let height = SPACING * 4.;
    assert_eq!(lens.page(1000, height, Some(999)), 996..1000);
    lens.scroll(SPACING / 2., 996);
    lens.scroll(SPACING / 2., 996);
    assert_eq!(lens.page(1000, height, Some(999)), 995..999);
    assert_eq!(lens.page(1000, height, Some(10)), 8..12);
    assert_eq!(lens.page(1000, SPACING, Some(10)), 10..11);
    assert_eq!(lens.page(0, 0., None), 0..0);
}
