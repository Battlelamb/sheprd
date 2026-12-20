use super::*;
use core::prelude::v1::test;

#[test]
fn the_thumb_widens_and_reverses_from_its_current_width() {
    let width = ScrollbarWidth::default();
    let mut expansion = motion::Toggle::default();
    let start = motion::now();
    expansion.set(true, start, false);
    let mid = start + motion::ENTER / 4;
    let (thickness, opacity) = look(width, expansion.shown(mid), false);
    assert!(thickness > width.rest() && thickness < width.hover());
    assert!(opacity > ALPHA as f32 / 255. && opacity < HOVER_ALPHA as f32 / 255.);

    expansion.set(false, mid, false);
    let (reversed, _) = look(width, expansion.shown(mid), false);
    assert!((reversed - thickness).abs() < 0.001);
    let end = mid + motion::LEAVE;
    assert_eq!(look(width, expansion.shown(end), false).0, width.rest());
    assert!(!expansion.moving(end));
}
