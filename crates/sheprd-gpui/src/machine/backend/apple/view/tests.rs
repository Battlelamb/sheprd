use super::*;

/// A click lands on what the guest drew there, bars left out.
#[test]
fn a_click_is_placed_on_the_guests_screen() {
    let picture = fitted(NSSize::new(2000., 1000.), NSSize::new(1000., 1000.));
    assert_eq!(picture.origin, NSPoint::new(0., 250.));
    assert_eq!(picture.size, NSSize::new(1000., 500.));
    assert_eq!(within(NSPoint::new(500., 500.), picture), (0.5, 0.5));
    assert_eq!(within(NSPoint::new(250., 250.), picture), (0.25, 0.));
    // In a bar, or dragged out of the view.
    assert_eq!(within(NSPoint::new(-40., 990.), picture), (0., 1.));
}

#[test]
fn a_view_without_a_size_places_everything_at_its_corner() {
    let picture = fitted(NSSize::ZERO, NSSize::ZERO);
    assert_eq!(within(NSPoint::new(3., 3.), picture), (0., 0.));
}

/// A tab that is resized draws the guest larger or smaller, its cursor too.
#[test]
fn the_cursor_keeps_the_pictures_scale() {
    let shape = Shape {
        // One pixel.
        picture:
            b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;"
                .to_vec(),
        size: NSSize::new(0.25, 0.5),
        hot: NSPoint::new(0.125, 0.25),
        made: RefCell::default(),
    };
    for across in [64., 128., 64.] {
        let cursor = shape.cursor(across);
        let cursor = cursor.map(|cursor| (cursor.image().size(), cursor.hotSpot()));
        let size = NSSize::new(0.25 * across, 0.5 * across);
        let hot = NSPoint::new(0.125 * across, 0.25 * across);
        assert_eq!(cursor, Some((size, hot)));
    }
    assert!(shape.cursor(0.).is_none());
}
