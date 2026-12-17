//! The look every vertical scrollbar in the app shares: a thumb along the
//! end edge, slim at rest, that widens as the pointer nears the edge or holds
//! it, so it is easy to see and to hit without crowding the content. The
//! scrollbars keep their own thumb math and drags; this draws them alike.
//! A terminal pane paints its thumb itself, at the same widths.
use crate::{
    browser::Thumb,
    config::{ScrollbarGrabWidth, ScrollbarWidth},
    direction::Logical,
    motion,
    panel_resize::GripHold,
};
use gpui::{prelude::*, *};

/// The app publishes its validated appearance at startup and on config reload.
fn widths(cx: &App) -> (ScrollbarWidth, ScrollbarGrabWidth) {
    cx.try_global::<crate::app::InitialAppearance>()
        .map(|appearance| {
            (
                appearance.config.scrollbar_width,
                appearance.config.scrollbar_grab_width,
            )
        })
        .unwrap_or_default()
}

/// Terminal panes have their own fixed, one-column hit area.
pub(crate) fn width(cx: &App) -> ScrollbarWidth {
    widths(cx).0
}

/// The thumb's margin from the edge.
pub(crate) const INSET: f32 = 2.;
/// How opaque the thumb draws over the muted color: at rest, near, held.
pub(crate) const ALPHA: u32 = 0x80;
pub(crate) const HOVER_ALPHA: u32 = 0xc0;
const HELD_ALPHA: u32 = 0xe0;

/// The scrollbar over the end edge of a `relative()` parent: a band
/// along the whole track that widens the thumb while the pointer is in
/// it, holding `grip`, the thumb's grabbable box at `thumb`. The caller
/// gives `grip` its id, selector, and handlers; `name` keys the hover state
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
) -> impl IntoElement {
    let band = SharedString::from(name.to_owned());
    let grip = grip
        .absolute()
        .inset_e(px(0.))
        .top(px(thumb.left))
        .w_full()
        .h(px(thumb.width))
        // The wheel still scrolls the content over the thumb.
        .block_mouse_except_scroll();
    let track = div()
        .absolute()
        .top(px(top))
        .map(|track| match height {
            Some(height) => track.h(px(height)),
            None => track.bottom_0(),
        })
        .inset_e(px(end));
    Vertical {
        band,
        muted,
        track,
        grip,
    }
}

/// The grip blocks the track's hitbox under the thumb. Listen for hover
/// on both and track the press across GPUI clearing active styles on drag.
#[derive(IntoElement)]
struct Vertical {
    track: Div,
    band: SharedString,
    muted: u32,
    grip: Stateful<Div>,
}

impl RenderOnce for Vertical {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            band,
            muted,
            track,
            grip,
        } = self;
        let hold = GripHold::keyed(SharedString::from(format!("{band}-hold")), window, cx);
        // Only the grip takes presses. The rest of the track lets clicks
        // and wheel events through to the content.
        let track = hold.listen_hover(1, track.id(band.clone()));
        let pressed = hold.pressed(cx);
        let wide = pressed || hold.hovered(cx);
        let now = motion::now();
        let expansion = window.use_keyed_state(band.clone(), cx, |_, _| motion::Toggle::default());
        let expansion = expansion.update(cx, |toggle, cx| {
            toggle.set(wide, now, cx.reduce_motion());
            *toggle
        });
        if expansion.moving(now) {
            window.request_animation_frame();
        }
        let (width, grab) = widths(cx);
        // Keep the full thumb clickable, even when the requested band is
        // narrower. Use the same width at rest so hover cannot move the target.
        let edge = grab.pixels().max(width.hover() + INSET);
        let (thickness, opacity) = look(width, expansion.shown(now), pressed);
        #[cfg(test)]
        LAST.with(|last| {
            last.borrow_mut()
                .push((wide, expansion.is_open(), expansion.shown(now), thickness))
        });
        let grip = hold
            .listen(0, grip)
            .pe(px(INSET))
            .ps(px(edge - INSET - thickness))
            .opacity(opacity);
        let pill_band = band.clone();
        let grip = grip.child(
            div()
                .debug_selector(move || format!("{pill_band}-pill"))
                .size_full()
                .rounded_full()
                .bg(rgb(muted)),
        );
        track
            .w(px(edge))
            .debug_selector(move || format!("{band}-track"))
            .child(grip)
    }
}

/// Only the painted thumb changes size. A press gives immediate feedback
/// even if the pointer caught the thumb while it was widening.
fn look(width: ScrollbarWidth, expansion: f32, pressed: bool) -> (f32, f32) {
    let thickness = width.rest() + (width.hover() - width.rest()) * expansion;
    let alpha = if pressed {
        HELD_ALPHA as f32
    } else {
        ALPHA as f32 + (HOVER_ALPHA - ALPHA) as f32 * expansion
    };
    (thickness, alpha / 255.)
}

#[cfg(test)]
thread_local! {
    /// Temporary CI diagnostic: each render's hover, open, shown, thickness.
    pub(crate) static LAST: std::cell::RefCell<Vec<(bool, bool, f32, f32)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
mod tests;
