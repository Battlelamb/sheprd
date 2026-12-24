//! The small drawn marks of the rail's pull request status: tinted discs, a
//! ring for what waits, a wave of dots for what works, the bar of checks with
//! moving stripes for those still running, and the line a child hangs off
//! its parent by.

use crate::config::Theme;
use gpui::{prelude::*, *};
use std::{f32::consts::TAU, time::Duration};

/// A mark's box, which every row of the status lines up on.
pub(super) const MARK: f32 = 16.;
/// From a parent's mark to where its children start.
const INDENT: f32 = 25.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mark {
    /// Needs a fix.
    Bad,
    /// Left comments.
    Comment,
    /// Something works on it now.
    Busy,
    /// Nothing happened yet.
    Waiting,
}

/// `mark` in its box. `id` names its animation.
pub(super) fn mark(mark: Mark, id: impl Into<ElementId>, theme: &Theme) -> AnyElement {
    let hues = super::Hues::of(theme);
    let slot = div()
        .flex_none()
        .size(px(MARK))
        .flex()
        .items_center()
        .justify_center();
    match mark {
        Mark::Bad => slot
            .rounded_full()
            .bg(rgb(hues.red).opacity(0.2))
            .child(icon("icons/close.svg", 10., hues.red))
            .into_any_element(),
        Mark::Comment => slot
            .child(icon("icons/chat.svg", 14., theme.subtext()))
            .into_any_element(),
        Mark::Busy => dots(theme.foreground, id).into_any_element(),
        Mark::Waiting => slot
            .child(
                div()
                    .size(px(MARK - 2.))
                    .rounded_full()
                    .border_1()
                    .border_color(rgb(theme.muted)),
            )
            .into_any_element(),
    }
}

pub(super) fn icon(path: &'static str, size: f32, color: u32) -> Svg {
    svg()
        .flex_none()
        .path(path)
        .size(px(size))
        .text_color(rgb(color))
}

/// Twelve dots in a round grid, a wave of light crossing them.
fn dots(color: u32, id: impl Into<ElementId>) -> impl IntoElement {
    div().flex_none().size(px(MARK)).relative().with_animation(
        id,
        Animation::new(crate::motion::duration(Duration::from_millis(1300))).repeat(),
        move |grid, time| {
            let round = (0..16).filter(|dot| ![0, 3, 12, 15].contains(dot));
            grid.children(round.map(|dot| {
                let (x, y) = ((dot % 4) as f32, (dot / 4) as f32);
                let wave = ((time - (x + y * 0.5) / 6.) * TAU).cos();
                div()
                    .absolute()
                    .left(px(1. + x * 4.))
                    .top(px(1. + y * 4.))
                    .size(px(2.))
                    .rounded_full()
                    .bg(rgb(color).opacity(0.2 + 0.4 * (wave + 1.)))
            }))
        },
    )
}

/// The shares of the checks that failed, passed, and still run.
pub(super) fn checks_bar(
    (failed, passed, running): (usize, usize, usize),
    id: impl Into<ElementId>,
    theme: &Theme,
) -> Div {
    let hues = super::Hues::of(theme);
    let part = |count: usize| {
        div()
            .h_full()
            .min_w(px(4.))
            .flex_basis(relative(
                count as f32 / (failed + passed + running).max(1) as f32,
            ))
            .rounded(px(2.))
    };
    let solid = |count: usize, color: u32| (count > 0).then(|| part(count).bg(rgb(color)));
    div()
        .w_full()
        .h(px(4.))
        .flex()
        .gap(px(2.))
        .children(solid(failed, hues.red))
        .children(solid(passed, hues.green))
        .when(running > 0, |bar| {
            bar.child(
                part(running)
                    .overflow_hidden()
                    .bg(rgb(hues.yellow).opacity(0.35))
                    .child(
                        div().size_full().with_animation(
                            id,
                            Animation::new(crate::motion::duration(Duration::from_millis(900)))
                                .repeat(),
                            move |track, time| track.child(stripes(hues.yellow, time)),
                        ),
                    ),
            )
        })
}

/// Slanted stripes, `time` of the way to the next one's place.
fn stripes(color: u32, time: f32) -> impl IntoElement {
    const STEP: f32 = 7.;
    const THICK: f32 = 3.5;
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let height = f32::from(bounds.size.height);
            // The rail never takes more than half a screen.
            let width = f32::from(bounds.size.width).min(2048.);
            let mut x = time * STEP - height - STEP;
            while x < width {
                let at = |dx: f32, y: Pixels| point(bounds.left() + px(x + dx), y);
                let mut path = PathBuilder::fill();
                path.move_to(at(0., bounds.bottom()));
                path.line_to(at(height, bounds.top()));
                path.line_to(at(height + THICK, bounds.top()));
                path.line_to(at(THICK, bounds.bottom()));
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, rgb(color));
                }
                x += STEP;
            }
        },
    )
    .size_full()
}

/// `content` hung off the mark of the row above, its first line `row` tall.
/// Unless it is the `last`, the line carries on to the next child.
pub(super) fn child_row(last: bool, row: Pixels, content: impl IntoElement, theme: &Theme) -> Div {
    let color = crate::config::mix(theme.background, theme.muted, 55);
    div()
        .relative()
        .pl(px(INDENT))
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let x = bounds.left() + px(MARK / 2.);
                    let middle = bounds.top() + row / 2.;
                    let turn = middle - px(7.);
                    let mut path = PathBuilder::stroke(px(1.));
                    path.move_to(point(x, bounds.top()));
                    path.line_to(point(x, turn));
                    path.curve_to(
                        point(x + px(3.), middle - px(2.5)),
                        point(x, middle - px(4.)),
                    );
                    path.line_to(point(x + px(10.), middle + px(1.)));
                    if !last {
                        path.move_to(point(x, turn));
                        path.line_to(point(x, bounds.bottom()));
                    }
                    if let Ok(path) = path.build() {
                        window.paint_path(path, rgb(color));
                    }
                },
            )
            .absolute()
            .left_0()
            .top_0()
            .bottom_0()
            .w(px(INDENT)),
        )
        .child(content)
}
