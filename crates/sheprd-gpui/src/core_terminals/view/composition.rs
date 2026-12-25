//! Text an input method is composing, drawn over the cells at the cursor as
//! a Herdr 1 pane's is. It is a layer of its own above the cached cells, so
//! composing repaints none of them, and nothing reaches the terminal until
//! the input method commits.

use super::CoreTerminalView;
use gpui::{prelude::*, *};
use std::{ops::Range, time::Instant};

impl CoreTerminalView {
    /// Forgets the composition; answers whether there was one.
    pub(super) fn clear_composition(&mut self) -> bool {
        self.marked_selection = None;
        !std::mem::take(&mut self.marked).is_empty()
    }

    /// Drops the composition, here and in the platform's input method.
    /// Otherwise the next keystroke would carry the dropped text on.
    pub(super) fn discard_composition(&mut self, cx: &mut Context<Self>) {
        if self.clear_composition() {
            crate::input::discard_platform_composition(cx);
            cx.notify();
        }
    }

    /// Ends a composition once the keyboard goes to another pane or field,
    /// which would otherwise leave its text painted here. Set up on the
    /// first render, as a view is made without its window.
    pub(super) fn watch_blur(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.blur.get_or_insert_with(|| {
            cx.on_blur(&self.focus, window, |view, window, cx| {
                // Switching to another app blurs too, but keeps composing.
                if window.is_window_active() && view.composing() {
                    // Focus listeners run inside the draw, where a notify
                    // schedules no frame to take the text off the screen.
                    cx.defer_in(window, |view, _, cx| view.discard_composition(cx));
                }
            })
        });
    }

    /// The cursor's cell where the cells are painted at `now`, a slide's lift
    /// included.
    pub(crate) fn composition_cursor(&self, now: Instant) -> Option<Bounds<Pixels>> {
        let mut cursor = self.landed_cursor()?;
        cursor.origin.y -= px(self.lift(now) * self.look.cell_height);
        Some(cursor)
    }

    /// The cursor's cell once any slide lands, or `None` while it is scrolled
    /// out of view. A program that hides its cursor to draw its own still
    /// leaves it where text goes in, so a hidden one counts.
    fn landed_cursor(&self) -> Option<Bounds<Pixels>> {
        let bounds = self.bounds?;
        let cursor = self.screen.frame.as_ref()?.cursor.as_ref()?;
        Some(Bounds::new(
            bounds.origin
                + point(
                    px(f32::from(cursor.x) * self.look.cell_width),
                    px(f32::from(cursor.y) * self.look.cell_height),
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
    /// window opens beside the clause being converted. The IME asks once and
    /// is not told when a slide ends, so this is where the text lands.
    pub(crate) fn composition_range(
        &self,
        range: Range<usize>,
        window: &Window,
        cx: &App,
    ) -> Option<Bounds<Pixels>> {
        let cursor = self.landed_cursor()?;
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
