//! The look every vertical scrollbar in the app shares: a thumb along the
//! end edge, slim at rest, that widens as the pointer nears the edge or holds
//! it, so it is easy to see and to hit without crowding the content. The
//! scrollbars keep their own thumb math and drags; this draws them alike.
//! A terminal pane paints its thumb itself, at the same widths.
use crate::{browser::Thumb, direction::Logical, panel_resize::GripHold};
use gpui::{prelude::*, *};

/// The app publishes its validated appearance at startup and on config reload.
pub(crate) fn width(cx: &App) -> crate::config::ScrollbarWidth {
    cx.try_global::<crate::app::InitialAppearance>()
        .map(|appearance| appearance.config.scrollbar_width)
        .unwrap_or_default()
}

/// How wide the band along the edge is that widens the thumb, and how wide
/// the thumb can be grabbed.
pub(crate) const EDGE: f32 = 16.;
/// The thumb's margin from the edge.
pub(crate) const INSET: f32 = 2.;
/// How opaque the thumb draws over the muted color: at rest, near, held.
pub(crate) const ALPHA: u32 = 0x80;
pub(crate) const HOVER_ALPHA: u32 = 0xc0;
const HELD_ALPHA: u32 = 0xe0;

/// The scrollbar over the end edge of a `relative()` parent: a band `EDGE`
/// wide along the whole track that widens the thumb while the pointer is in
/// it, holding `grip`, the thumb's grabbable box at `thumb`. The caller
/// gives `grip` its id, selector, and handlers; `name` keys the hover groups
/// and must be unique in the window. `top` and `height` place the track in
/// the parent, its whole height when `height` is `None`.
pub(crate) fn vertical(
    name: &str,
    top: f32,
    height: Option<f32>,
    end: f32,
    thumb: Thumb,
    muted: u32,
    grip: Stateful<Div>,
) -> Div {
    let band = SharedString::from(name.to_owned());
    let grip = grip
        .absolute()
        .inset_e(px(0.))
        .top(px(thumb.left))
        .w(px(EDGE))
        .h(px(thumb.width))
        // The wheel still scrolls the content over the thumb.
        .block_mouse_except_scroll();
    div()
        .absolute()
        .top(px(top))
        .map(|track| match height {
            Some(height) => track.h(px(height)),
            None => track.bottom_0(),
        })
        .inset_e(px(end))
        .w(px(EDGE))
        // A group alone neither blocks nor takes the pointer: clicks and the
        // wheel reach the content beneath the band.
        .group(band.clone())
        .child(ScrollGrip { band, muted, grip })
}

/// The grip blocks the track's hitbox under the thumb. Listen for hover
/// on both and track the press across GPUI clearing active styles on drag.
#[derive(IntoElement)]
struct ScrollGrip {
    band: SharedString,
    muted: u32,
    grip: Stateful<Div>,
}

impl RenderOnce for ScrollGrip {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { band, muted, grip } = self;
        let hold = GripHold::keyed(SharedString::from(format!("{band}-hold")), window, cx);
        let pressed = hold.pressed(cx);
        let width = width(cx);
        let wide = |s: StyleRefinement| {
            s.ps(px(EDGE - INSET - width.hover()))
                .opacity(HOVER_ALPHA as f32 / 255.)
        };
        let grip = hold.listen(0, grip).pe(px(INSET));
        let grip = if pressed {
            grip.ps(px(EDGE - INSET - width.hover()))
                .opacity(HELD_ALPHA as f32 / 255.)
        } else {
            grip.ps(px(EDGE - INSET - width.rest()))
                .opacity(ALPHA as f32 / 255.)
                .group_hover(band.clone(), wide)
                .hover(wide)
        };
        grip.child(
            div()
                .debug_selector(move || format!("{band}-pill"))
                .size_full()
                .rounded_full()
                .bg(rgb(muted)),
        )
    }
}
