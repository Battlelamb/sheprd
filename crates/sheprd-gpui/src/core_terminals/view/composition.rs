//! Text an input method is composing, drawn over the cells at the cursor as
//! a Herdr 1 pane's is. It is a layer of its own above the cached cells, so
//! composing repaints none of them, and nothing reaches the terminal until
//! the input method commits.

use super::CoreTerminalView;
use gpui::{prelude::*, *};
use std::{ops::Range, time::Instant};

impl CoreTerminalView {
    /// The cursor's cell where the cells are painted at `now`, a slide's lift
    /// included, or `None` while it is scrolled out of view. A program that
    /// hides its cursor to draw its own still leaves it where text goes in,
    /// so a hidden one counts.
    pub(crate) fn composition_cursor(&self, now: Instant) -> Option<Bounds<Pixels>> {
        let bounds = self.bounds?;
        let cursor = self.screen.frame.as_ref()?.cursor.as_ref()?;
        Some(Bounds::new(
            bounds.origin
                + point(
                    px(f32::from(cursor.x) * self.look.cell_width),
                    px((f32::from(cursor.y) - self.lift(now)) * self.look.cell_height),
                ),
            size(px(self.look.cell_width), px(self.look.cell_height)),
        ))
    }

    /// The composition's layer over the cells, while there is one to draw.
    pub(super) fn render_composition(
        &self,
        now: Instant,
        cx: &App,
    ) -> Option<impl IntoElement + use<>> {
        if self.covered || self.marked.is_empty() {
            return None;
        }
        let cursor = self.composition_cursor(now)?;
        let grid = self.bounds?;
        let painter = self.cells.read(cx).painter();
        let text = self.marked.clone();
        let font = self.look.font.clone();
        Some(
            div()
                .debug_selector(|| "terminal-composition".into())
                .absolute()
                .inset_0()
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            // Placed in the bounds painted now: a resize
                            // moves them after this was built.
                            let cursor = cursor.origin - grid.origin + bounds.origin;
                            painter
                                .borrow()
                                .paint_composition(&text, cursor, bounds, &font, window);
                        },
                    )
                    .size_full(),
                ),
        )
    }

    /// Where `range` (UTF-16) of the composition is drawn, so the candidate
    /// window opens beside the clause being converted.
    pub(crate) fn composition_range(
        &self,
        range: Range<usize>,
        now: Instant,
        window: &Window,
        cx: &App,
    ) -> Option<Bounds<Pixels>> {
        let cursor = self.composition_cursor(now)?;
        Some(self.cells.read(cx).painter().borrow().composition_bounds(
            &self.marked,
            range,
            cursor,
            self.bounds?,
            &self.look.font,
            window,
        ))
    }
}
