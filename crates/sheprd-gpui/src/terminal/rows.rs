//! Which rows of a box hold terminal cells.
//!
//! A box rarely stands a whole number of rows tall. The remainder is under one
//! row, and where it falls decides what the eye sees: below the last row, it
//! looks like a gap under the prompt; above the first, it is a thin margin
//! that reads as the window's own edge. [`bottom_rows`] puts it above.

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, ContentMask, Element, ElementId, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, Pixels, Point, Size, Style, Window, point, px,
    relative, size,
};

/// Fractions of a row a box may fall short of a whole row and still count as
/// holding it. A box sized to N rows comes back through float and device-pixel
/// rounding a hair under N rows tall, and must not lose one.
const SLACK: f32 = 1e-3;

/// Device pixels within which a row edge counts as half a pixel off.
const TIE: f32 = 1e-3;

/// How many whole rows of `cell_height` fit in `height`.
pub(crate) fn whole_rows(height: f32, cell_height: f32) -> f32 {
    (height / cell_height.max(1.) + SLACK).floor()
}

/// The box the bottom-aligned whole rows of `bounds` are laid out in, at
/// `scale` device pixels per logical pixel. A box under one row tall is left
/// as it is.
///
/// GPUI puts the box's origin on a whole device pixel and the painter rounds
/// each row edge to one, half toward zero, so the top is chosen for the last
/// row's edge to round onto `bounds`' bottom. The height is rounded up rather
/// than to that edge, so the content never reads back a row short; it can
/// reach up to one device pixel past the bottom, which [`bottom_rows`] clips.
/// A last row ending half a device pixel from the bottom rounds either way
/// through float error, so it is put past the bottom, where the clip hides
/// the extra pixel, rather than short of it, where a gap would show.
pub(crate) fn bottom_aligned(
    bounds: Bounds<Pixels>,
    cell_height: f32,
    scale: f32,
) -> Bounds<Pixels> {
    let height = f32::from(bounds.size.height);
    let rows = whole_rows(height, cell_height);
    if rows < 1. {
        return bounds;
    }
    let grid = rows * cell_height.max(1.) * scale;
    let lift = (grid - 0.5 - TIE).ceil().min(height * scale);
    Bounds::new(
        point(bounds.left(), bounds.bottom() - px(lift / scale)),
        size(bounds.size.width, px(grid.ceil() / scale)),
    )
}

/// One overlay drawn over the terminal grid, positioned in grid coordinates.
/// When `flush_top` is set, the overlay extends upward into [`bottom_rows`]'s
/// sub-row remainder above the first row so top-edge panes meet the terminal's
/// top edge while keeping their bottom edge aligned with splits and terminal
/// rows below.
pub(crate) struct GridOverlay {
    bounds: Bounds<Pixels>,
    flush_top: bool,
    auto_height: bool,
    element: AnyElement,
}

impl GridOverlay {
    /// An overlay filling `bounds` in grid coordinates.
    pub(crate) fn fill(bounds: Bounds<Pixels>, flush_top: bool, element: impl IntoElement) -> Self {
        Self {
            bounds,
            flush_top,
            auto_height: false,
            element: element.into_any_element(),
        }
    }

    /// An overlay anchored at `bounds`' top edge and width, sizing itself to
    /// its content height (such as the button over a pane turned back to its
    /// terminal).
    pub(crate) fn top_bar(
        bounds: Bounds<Pixels>,
        flush_top: bool,
        element: impl IntoElement,
    ) -> Self {
        Self {
            bounds,
            flush_top,
            auto_height: true,
            element: element.into_any_element(),
        }
    }

    /// Where `rect` (in grid coordinates) lands inside outer padded box `bounds`
    /// whose terminal cells start at `grid`.
    pub(crate) fn placed(
        bounds: Bounds<Pixels>,
        grid: Bounds<Pixels>,
        rect: Bounds<Pixels>,
        flush_top: bool,
    ) -> Bounds<Pixels> {
        if flush_top {
            let top_gap = (grid.origin.y - bounds.origin.y).max(px(0.));
            Bounds::new(
                point(
                    grid.origin.x + rect.origin.x,
                    bounds.origin.y + rect.origin.y,
                ),
                size(rect.size.width, rect.size.height + top_gap),
            )
        } else {
            Bounds::new(grid.origin + rect.origin, rect.size)
        }
    }

    fn layout(
        &self,
        bounds: Bounds<Pixels>,
        grid: Bounds<Pixels>,
    ) -> (Point<Pixels>, Size<AvailableSpace>) {
        let placed = Self::placed(bounds, grid, self.bounds, self.flush_top);
        let height = if self.auto_height {
            AvailableSpace::MinContent
        } else {
            AvailableSpace::Definite(placed.size.height)
        };
        (
            placed.origin,
            size(AvailableSpace::Definite(placed.size.width), height),
        )
    }
}

/// Lays `content` out in the whole rows at the bottom of the box it sits in,
/// so the sub-row remainder is above its first row. The cells' origin, hit
/// testing, painting, and the rows the daemon is asked for all read the
/// content's bounds, so they agree. Nothing the content draws reaches below
/// the box.
pub(crate) fn bottom_rows(cell_height: f32, content: impl IntoElement) -> BottomRows {
    BottomRows {
        cell_height,
        content: content.into_any_element(),
        overlays: Vec::new(),
        above: None,
    }
}

pub(crate) struct BottomRows {
    cell_height: f32,
    content: AnyElement,
    overlays: Vec<GridOverlay>,
    above: Option<AnyElement>,
}

impl BottomRows {
    /// Overlays drawn above `content` (such as chat panes), clipped to the
    /// outer box so top-edge overlays may fill the sub-row remainder above the
    /// first row.
    pub(crate) fn with_overlays(mut self, overlays: Vec<GridOverlay>) -> Self {
        self.overlays = overlays;
        self
    }

    /// Grid-aligned chrome drawn above both `content` and `overlays` (such as
    /// toasts, find bars, and reconnect banners).
    pub(crate) fn with_above(mut self, above: impl IntoElement) -> Self {
        self.above = Some(above.into_any_element());
        self
    }
}

impl Element for BottomRows {
    type RequestLayoutState = ();
    type PrepaintState = Bounds<Pixels>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        // The box the content is fitted into. The content is laid out on its
        // own once this box's size is known, so it is no child of this node.
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Bounds<Pixels> {
        let grid = bottom_aligned(bounds, self.cell_height, window.scale_factor());
        window.with_content_mask(Some(above(bounds, window)), |window| {
            self.content.prepaint_as_root(
                grid.origin,
                grid.size.map(AvailableSpace::Definite),
                window,
                cx,
            );
        });
        if !self.overlays.is_empty() {
            window.with_content_mask(Some(within(bounds, window)), |window| {
                for overlay in &mut self.overlays {
                    let (origin, space) = overlay.layout(bounds, grid);
                    overlay.element.prepaint_as_root(origin, space, window, cx);
                }
            });
        }
        if let Some(above_layer) = &mut self.above {
            window.with_content_mask(Some(within(grid.intersect(&bounds), window)), |window| {
                above_layer.prepaint_as_root(
                    grid.origin,
                    grid.size.map(AvailableSpace::Definite),
                    window,
                    cx,
                );
            });
        }
        grid
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        grid: &mut Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_content_mask(Some(above(bounds, window)), |window| {
            self.content.paint(window, cx);
        });
        if !self.overlays.is_empty() {
            window.with_content_mask(Some(within(bounds, window)), |window| {
                for overlay in &mut self.overlays {
                    overlay.element.paint(window, cx);
                }
            });
        }
        if let Some(above_layer) = &mut self.above {
            window.with_content_mask(Some(within(grid.intersect(&bounds), window)), |window| {
                above_layer.paint(window, cx);
            });
        }
    }
}

/// The window's current content mask, intersected with `bounds`.
fn within(bounds: Bounds<Pixels>, window: &Window) -> ContentMask<Pixels> {
    ContentMask {
        bounds: bounds.intersect(&window.content_mask().bounds),
    }
}

/// The window's current content mask, cut off at the bottom of `bounds`.
fn above(bounds: Bounds<Pixels>, window: &Window) -> ContentMask<Pixels> {
    let mask = window.content_mask().bounds;
    ContentMask {
        bounds: Bounds::from_corners(
            mask.origin,
            point(mask.right(), mask.bottom().min(bounds.bottom())),
        ),
    }
}
