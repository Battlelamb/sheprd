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
