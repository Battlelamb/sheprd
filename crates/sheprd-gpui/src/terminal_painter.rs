mod area;
mod composition;
mod decorations;
mod glyphs;
mod graphics;
mod grid;
mod images;

use self::area::whole;
pub(crate) use self::area::{Layer, Part, Span, cell_ranges, clip, covers};
#[cfg(test)]
use self::composition::{byte_index, composition_origin};
#[cfg(test)]
use self::decorations::decoration_offsets;
pub(crate) use self::decorations::decoration_spans;
use self::decorations::underline_offset;
use self::glyphs::GlyphCache;
pub(crate) use self::graphics::CellSeparator;
use self::graphics::{CellPath, Graphic};
pub(crate) use self::grid::Ground;
use self::grid::{background_extent, grid_rect, last_row_has_separator};
use self::images::{ImageCache, ImageGeometry, below_text};
pub(crate) use self::images::{ImageTarget, PlacedImages};
pub(crate) use self::images::{fit_bgra, texture};
use crate::config::Theme;
use crate::scrollbar;
use crate::terminal::*;
use gpui::*;
use sheprd_client::protocol::{CellData, FrameData, PaneSurfacePane, SurfaceRect};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use unicode_width::UnicodeWidthStr;

/// The selection tints the cells it covers instead of replacing their colors:
/// a terminal's own background is meaningful, and the glyphs above it stay
/// readable on every theme.
const SELECTION_ALPHA: u32 = 0x59;
/// Search matches tint like the selection, the current one strongly enough to
/// find at a glance among the others.
const MATCH_ALPHA: u32 = 0x4d;
const CURRENT_MATCH_ALPHA: u32 = 0xa6;
const REPORT_INTERVAL: Duration = Duration::from_secs(5);
const SLOW_PAINT: Duration = Duration::from_millis(16);
const SCROLLBAR_INSET: f32 = 1.;

/// Why a span of cells is tinted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tint {
    Selection,
    Match,
    CurrentMatch,
    /// The copy-mode cursor, drawn as a block over its cell.
    CopyCursor,
}

impl Tint {
    fn color(self, theme: &Theme) -> Rgba {
        match self {
            Self::Selection => rgba((theme.primary() << 8) | SELECTION_ALPHA),
            Self::Match => rgba((theme.palette[3] << 8) | MATCH_ALPHA),
            Self::CurrentMatch => rgba((theme.palette[3] << 8) | CURRENT_MATCH_ALPHA),
            Self::CopyCursor => rgba((theme.cursor << 8) | CURRENT_MATCH_ALPHA),
        }
    }
}

/// Tinted cells of one row, in the grid of the frame that paints them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Highlight {
    pub(crate) row: u16,
    pub(crate) columns: std::ops::Range<u16>,
    pub(crate) tint: Tint,
}

#[derive(Default)]
struct PaintTiming {
    count: u64,
    total: Duration,
    max: Duration,
    slow_count: u64,
}

struct PaintDiagnostics {
    since: Instant,
    timing: PaintTiming,
    last_error: Option<Instant>,
    errors: u64,
}

impl PaintDiagnostics {
    fn new(now: Instant) -> Self {
        Self {
            since: now,
            timing: PaintTiming::default(),
            last_error: None,
            errors: 0,
        }
    }

    fn record(&mut self, now: Instant, elapsed: Duration) -> Option<PaintTiming> {
        self.timing.count += 1;
        self.timing.total += elapsed;
        self.timing.max = self.timing.max.max(elapsed);
        self.timing.slow_count += u64::from(elapsed > SLOW_PAINT);
        if now.duration_since(self.since) < REPORT_INTERVAL {
            return None;
        }
        self.since = now;
        Some(std::mem::take(&mut self.timing))
    }

    fn take_errors(&mut self, now: Instant, errors: u64) -> Option<u64> {
        self.errors = self.errors.saturating_add(errors);
        if self.errors == 0
            || self
                .last_error
                .is_some_and(|last| now.duration_since(last) < REPORT_INTERVAL)
        {
            return None;
        }
        self.last_error = Some(now);
        Some(std::mem::take(&mut self.errors))
    }
}

pub(crate) struct TerminalPainter {
    font_size: f32,
    cell_height: f32,
    theme: Theme,
    config: Option<Font>,
    // Resolved foreground includes reverse, dim and hidden; only bold/italic
    // affect shaping. Decorations remain at exact cell-grid coordinates.
    glyphs: GlyphCache,
    cell_width: Option<f32>,
    diagnostics: PaintDiagnostics,
    images: ImageCache,
    /// The track of the pane scrollbar the pointer is over or holds, whose
    /// thumb draws wide, as every scrollbar's does near the pointer.
    pub(crate) hot_scrollbar: Option<SurfaceRect>,
    /// Each image painted, with its z, in paint order.
    #[cfg(test)]
    painted_images: Vec<(i32, Bounds<Pixels>)>,
    #[cfg(test)]
    painted_separators: Vec<(Bounds<Pixels>, Rgba)>,
    #[cfg(feature = "integration-test")]
    pub uncached: bool,
}

impl Default for TerminalPainter {
    fn default() -> Self {
        Self {
            font_size: FONT_SIZE,
            cell_height: CELL_HEIGHT,
            theme: Theme::default(),
            config: None,
            glyphs: GlyphCache::default(),
            cell_width: None,
            diagnostics: PaintDiagnostics::new(Instant::now()),
            images: ImageCache::default(),
            hot_scrollbar: None,
            #[cfg(test)]
            painted_images: Vec::new(),
            #[cfg(test)]
            painted_separators: Vec::new(),
            #[cfg(feature = "integration-test")]
            uncached: false,
        }
    }
}

/// `ShapedLine::paint` without its per-call layer, whose BoundsTree insert
/// would otherwise run once per cell. Glyph placement matches GPUI's.
fn paint_glyphs(
    line: &ShapedLine,
    origin: Point<Pixels>,
    line_height: Pixels,
    color: Rgba,
    window: &mut Window,
) -> Result<()> {
    let baseline = origin
        + point(
            px(0.),
            (line_height - line.ascent - line.descent) / 2. + line.ascent,
        );
    for run in &line.runs {
        for glyph in &run.glyphs {
            let position = baseline + point(glyph.position.x, px(0.));
            if glyph.is_emoji {
                window.paint_emoji(position, run.font_id, glyph.id, line.font_size)?;
            } else {
                window.paint_glyph(
                    position,
                    run.font_id,
                    glyph.id,
                    line.font_size,
                    color.into(),
                )?;
            }
        }
    }
    Ok(())
}

/// Runs of one background in `columns`: start, end, color, and whether it is
/// the theme's default rather than a color the program chose.
fn background_spans<'a>(
    row: &'a [CellData],
    columns: std::ops::Range<usize>,
    theme: &'a Theme,
) -> impl Iterator<Item = (usize, usize, u32, bool)> + 'a {
    // A wide glyph's continuation cell shows the glyph's background, as a host
    // terminal does: Herdr's ANSI renderer never draws that cell, so its own
    // background is not meant to be seen. Like that renderer, a halfwidth
    // katakana with a (semi-)voiced mark counts as two columns.
    let wide = |symbol: &str| {
        if symbol.len() <= 1 && symbol.as_bytes().first().copied().unwrap_or(0) < 0x80 {
            return false;
        }
        let mut chars = symbol.chars();
        symbol.width() > 1
            || matches!(
                (chars.next(), chars.next(), chars.next()),
                (
                    Some('\u{ff66}'..='\u{ff9d}'),
                    Some('\u{ff9e}' | '\u{ff9f}'),
                    None
                )
            )
    };
    let bg = move |x: usize| {
        let x = if x > 0 && wide(&row[x - 1].symbol) {
            x - 1
        } else {
            x
        };
        (
            cell_colors(&row[x], theme).1,
            on_default_background(&row[x]),
        )
    };
    let mut start = columns.start;
    let stop = columns.end.min(row.len());
    std::iter::from_fn(move || {
        (start < stop).then_some(())?;
        let (color, default) = bg(start);
        let mut end = start + 1;
        while end < stop && bg(end) == (color, default) {
            end += 1;
        }
        let span = (start, end, color, default);
        start = end;
        Some(span)
    })
}

impl TerminalPainter {
    pub fn set_appearance(&mut self, font_size: f32, cell_height: f32, theme: Theme) {
        if self.font_size != font_size || self.cell_height != cell_height || self.theme != theme {
            self.font_size = font_size;
            self.cell_height = cell_height;
            self.theme = theme;
            self.glyphs.clear();
            self.cell_width = None;
        }
    }

    #[cfg(feature = "integration-test")]
    pub fn reset_cache(&mut self) {
        self.config = None;
        self.glyphs.clear();
        self.cell_width = None;
    }

    #[cfg(feature = "integration-test")]
    pub fn verify_native_cache(&self, window: &Window) -> Result<usize> {
        let Some(base) = &self.config else {
            anyhow::bail!("missing font config");
        };
        for (style, symbol, cached) in self.glyphs.iter() {
            let fresh = self.shape(base, style, &symbol, window);
            // Includes native glyph IDs/positions, font IDs and metrics.
            if format!("{fresh:?}") != format!("{cached:?}") {
                anyhow::bail!("cached glyph/style mismatch: {symbol:?}");
            }
        }
        Ok(self.glyphs.len())
    }

    /// Glyphs for one cell symbol. Color is left to `paint_glyphs`, so one
    /// shape serves every color the symbol is drawn in.
    fn shape(&self, font: &Font, style: usize, symbol: &str, window: &Window) -> ShapedLine {
        window.text_system().shape_line(
            SharedString::from(symbol.to_owned()),
            px(self.font_size),
            &[TextRun {
                len: symbol.len(),
                font: glyphs::styled_font(font, style),
                color: Hsla::default(),
                background_color: None,
                underline: None,
                strikethrough: None,
            }],
            None,
        )
    }

    fn configure(&mut self, font: &Font) {
        if self.config.as_ref() != Some(font) {
            self.glyphs.clear();
            self.cell_width = None;
            self.config = Some(font.clone());
        }
    }

    pub fn cell_width(&mut self, font: &Font, window: &Window, cx: &mut App) -> f32 {
        self.configure(font);
        if let Some(width) = self.cell_width {
            return width;
        }
        let width = window
            .text_system()
            .shape_line(
                "M".into(),
                px(self.font_size),
                &[TextRun {
                    len: 1,
                    font: font.clone(),
                    color: rgb(self.theme.foreground).into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }],
                None,
            )
            .width
            .to_f64() as f32;
        #[cfg(feature = "integration-test")]
        {
            cx.default_global::<crate::performance::Counts>()
                .metric_shapes += 1;
        }
        #[cfg(not(feature = "integration-test"))]
        let _ = cx;
        self.cell_width = Some(width);
        width
    }

    /// Underlines the cells of a hovered link, painted after `paint_frame`
    /// for the same frame and origin. Each cell takes its own text color, as
    /// an SGR underline would, and spaces along the link are underlined too.
    pub fn paint_link(
        &self,
        frame: &FrameData,
        origin: Point<Pixels>,
        cell_width: f32,
        rows: &[(u16, std::ops::Range<u16>)],
        window: &mut Window,
    ) {
        window.paint_layer(|window| {
            for (row, columns) in rows {
                if *row >= frame.height {
                    continue;
                }
                for column in columns.start..columns.end.min(frame.width) {
                    let index = usize::from(*row) * usize::from(frame.width) + usize::from(column);
                    let Some(data) = frame.cells.get(index) else {
                        continue;
                    };
                    // The same snapped corners as the dashes this line replaces.
                    let top =
                        f32::from(*row) * self.cell_height + underline_offset(self.cell_height);
                    window.paint_quad(fill(
                        grid_rect(
                            window,
                            origin,
                            point(px(f32::from(column) * cell_width), px(top)),
                            point(px(f32::from(column + 1) * cell_width), px(top + 1.)),
                        ),
                        rgb(cell_colors(data, &self.theme).0),
                    ));
                }
            }
        });
    }

    /// Releases the textures of images no paint has placed for a while, for
    /// frames that paint without placing any.
    pub(crate) fn release_idle_images(&mut self, window: &mut Window) {
        self.images.release_idle(window);
    }

    /// Paints one layer of the cells of one frame that `part` covers, or
    /// every layer of all of them, tinting the cells `highlights` name in that frame's own grid. Rows
    /// outside the frame are ignored: a selection or search was made against
    /// the live surface, which a repaint may already have replaced.
    #[allow(clippy::too_many_arguments)]
    pub fn paint_frame(
        &mut self,
        frame: &FrameData,
        origin: Point<Pixels>,
        available: Option<Size<Pixels>>,
        ground: Ground,
        cell_width: f32,
        font: &Font,
        highlights: &[Highlight],
        panes: &[PaneSurfacePane],
        part: Option<Part<'_>>,
        images: Option<PlacedImages<'_>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if frame.width == 0 {
            return;
        }
        // CPU scene construction only: this does not measure GPU completion.
        let started = Instant::now();
        let mut paint_errors = 0_u64;
        self.configure(font);
        let cached = true;
        #[cfg(feature = "integration-test")]
        let cached = cached && !self.uncached;
        #[cfg(feature = "integration-test")]
        let mut counts = crate::performance::Counts::default();
        let grid = Bounds::new(
            origin,
            size(
                px(f32::from(frame.width) * cell_width),
                px(f32::from(frame.height) * self.cell_height),
            ),
        );
        // Only fill a sub-cell remainder. Retained frames during resize and
        // mirrored groups must not stretch across whole missing rows/columns.
        // Popups have no remainder; their background stays inside their grid.
        let background = available.map_or(grid.size, |available| {
            background_extent(
                grid.size,
                available,
                size(px(cell_width), px(self.cell_height)),
            )
        });
        let extend_last_row =
            background.height > grid.size.height && !last_row_has_separator(frame);
        let whole_area;
        let area = match part {
            Some(part) => part.area,
            None => {
                whole_area = whole(frame);
                &whole_area
            }
        };
        let draws = |layer| part.is_none_or(|part| part.layer == layer);
        // Over a backdrop a hidden cell's background is not painted, so its
        // glyphs, graphics, and decorations, drawn in that color, would show.
        let shows_through =
            |cell: &CellData| ground == Ground::Backdrop && cell.modifier & HIDDEN != 0;
        // The daemon's cell scrollbar is replaced by the pixel thumb painted below.
        let bars: Vec<SurfaceRect> = panes.iter().filter_map(|p| p.scrollbar_rect).collect();
        let in_bar = |index: usize| {
            let width = usize::from(frame.width);
            bars.iter()
                .any(|r| in_rect(*r, (index % width) as u16, (index / width) as u16))
        };
        let placed = images.map_or_else(Vec::new, |images| {
            self.images.prepare(
                images,
                origin,
                (cell_width, self.cell_height),
                grid,
                window,
                cx,
            )
        });
        let (below, above): (Vec<_>, Vec<_>) =
            placed.into_iter().partition(|(z, ..)| below_text(*z));
        // Text shares the backgrounds' layer unless something must come
        // between them: images below the text, or another region's cells.
        let text_with_backgrounds = part.is_none() && below.is_empty();
        // A layer gives all its primitives one draw order, skipping GPUI's
        // per-primitive BoundsTree insert that dominates large grids. Within a
        // layer quads draw before glyphs, so decorations and the cursor take a
        // second layer above the text.
        if draws(Layer::Backgrounds) {
            window.paint_layer(|window| {
                // Backgrounds precede all glyphs, including wide graphemes' skip cells.
                let width = usize::from(frame.width);
                for range in cell_ranges(frame, area) {
                    let y = range.start / width;
                    let row = &frame.cells[y * width..((y + 1) * width).min(frame.cells.len())];
                    let columns = range.start - y * width..range.end - y * width;
                    let mut paint = |start: usize, end: usize, color| {
                        let right = if end == usize::from(frame.width) {
                            background.width
                        } else {
                            px(end as f32 * cell_width)
                        };
                        let bottom = if extend_last_row && y + 1 == usize::from(frame.height) {
                            background.height
                        } else {
                            px((y + 1) as f32 * self.cell_height)
                        };
                        let bounds = grid_rect(
                            window,
                            origin,
                            point(
                                px(start as f32 * cell_width),
                                px(y as f32 * self.cell_height),
                            ),
                            point(right, bottom),
                        );
                        window.paint_quad(fill(bounds, rgb(color)));
                        #[cfg(feature = "integration-test")]
                        {
                            counts.quads += 1;
                        }
                    };
                    // Over a backdrop the ground is the theme's default; a
                    // color the program chose stays solid, even that one.
                    let shown = |default: bool| ground == Ground::Opaque || !default;
                    if cached {
                        for (start, end, color, default) in
                            background_spans(row, columns, &self.theme)
                        {
                            if shown(default) {
                                paint(start, end, color);
                            }
                        }
                    } else {
                        for x in columns {
                            if shown(on_default_background(&row[x])) {
                                paint(x, x + 1, cell_colors(&row[x], &self.theme).1);
                            }
                        }
                    }
                }
                // Between the backgrounds and the glyphs, so the tint reads as chosen
                // without hiding either.
                for Highlight { row, columns, tint } in &clip(highlights, area) {
                    let (start, end) =
                        (columns.start.min(frame.width), columns.end.min(frame.width));
                    if *row >= frame.height || start >= end {
                        continue;
                    }
                    let (top, bottom) = (f32::from(*row), f32::from(*row) + 1.);
                    window.paint_quad(fill(
                        grid_rect(
                            window,
                            origin,
                            point(
                                px(f32::from(start) * cell_width),
                                px(top * self.cell_height),
                            ),
                            point(
                                px(f32::from(end) * cell_width),
                                px(bottom * self.cell_height),
                            ),
                        ),
                        tint.color(&self.theme),
                    ));
                    #[cfg(feature = "integration-test")]
                    {
                        counts.quads += 1;
                    }
                }
                if text_with_backgrounds {
                    paint_errors += self.paint_text(
                        frame,
                        area,
                        origin,
                        cell_width,
                        font,
                        cached,
                        &in_bar,
                        &shows_through,
                        window,
                        #[cfg(feature = "integration-test")]
                        &mut counts,
                    );
                }
            });
        }
        if !text_with_backgrounds && draws(Layer::Text) {
            paint_errors += self.paint_images(&below, window);
            window.paint_layer(|window| {
                paint_errors += self.paint_text(
                    frame,
                    area,
                    origin,
                    cell_width,
                    font,
                    cached,
                    &in_bar,
                    &shows_through,
                    window,
                    #[cfg(feature = "integration-test")]
                    &mut counts,
                );
            });
        }
        if draws(Layer::Decorations) {
            window.paint_layer(|window| {
                // Box and block graphics are quads, so they share this layer to stay
                // above the backgrounds. Decorations cover the grid, including spaces
                // and wide-glyph continuation cells.
                let width = usize::from(frame.width);
                let has_links = !frame.hyperlinks.is_empty();
                let has_bars = !bars.is_empty();
                for range in cell_ranges(frame, area) {
                    let row = range.start / width;
                    let mut col = range.start - row * width;
                    let row_y = row as f32 * self.cell_height;
                    for index in range {
                        let cell = &frame.cells[index];
                        let non_ascii = !cell.skip
                            && cell.symbol.as_bytes().first().is_some_and(|&b| b >= 0x80);
                        let decorated = cell.modifier & (UNDERLINE | STRIKETHROUGH) != 0
                            || (has_links && (cell.hyperlink.is_some() || cell.skip));
                        if (!non_ascii && !decorated)
                            || shows_through(cell)
                            || (has_bars && in_bar(index))
                        {
                            col += 1;
                            continue;
                        }
                        if non_ascii && let Some(graphic) = Graphic::from_symbol(&cell.symbol) {
                            let position = origin + point(px(col as f32 * cell_width), px(row_y));
                            let color = rgb(cell_colors(cell, &self.theme).0);
                            graphic.rectangles(
                                Bounds::new(position, size(px(cell_width), px(self.cell_height))),
                                window.scale_factor(),
                                |bounds| {
                                    window.paint_quad(fill(bounds, color));
                                    #[cfg(feature = "integration-test")]
                                    {
                                        counts.quads += 1;
                                    }
                                },
                            );
                        }
                        if decorated {
                            for (y, left, right) in
                                decoration_spans(frame, index, cell_width, self.cell_height)
                            {
                                // Absolute corners keep a run of underlined cells one unbroken line.
                                let top = row_y + y;
                                window.paint_quad(fill(
                                    grid_rect(
                                        window,
                                        origin,
                                        point(px(left), px(top)),
                                        point(px(right), px(top + 1.)),
                                    ),
                                    rgb(cell_colors(cell, &self.theme).0),
                                ));
                                #[cfg(feature = "integration-test")]
                                {
                                    counts.decorations += 1;
                                }
                            }
                        }
                        col += 1;
                    }
                }
                if let Some(cursor) = frame.cursor.as_ref().filter(|c| {
                    c.visible && c.x < frame.width && c.y < frame.height && covers(area, c.x, c.y)
                }) {
                    let position = origin + cursor_offset(cursor, cell_width, self.cell_height);
                    let (offset, dimensions) = match cursor.shape {
                        3 | 4 => (
                            point(px(0.), px(self.cell_height - 2.)),
                            size(px(cell_width), px(2.)),
                        ),
                        5 | 6 => (point(px(0.), px(0.)), size(px(2.), px(self.cell_height))),
                        _ => (
                            point(px(0.), px(0.)),
                            size(px(cell_width), px(self.cell_height)),
                        ),
                    };
                    window.paint_quad(fill(
                        Bounds::new(position + offset, dimensions),
                        rgba((self.theme.cursor << 8) | 0x80),
                    ));
                    #[cfg(feature = "integration-test")]
                    {
                        counts.decorations += 1;
                    }
                }
                let scrollbar_width = scrollbar::width(cx);
                // A scrollbar paints with the cells at its top, so one paint owns it.
                for pane in panes {
                    let Some(rect) = pane.scrollbar_rect.filter(|r| covers(area, r.x, r.y)) else {
                        continue;
                    };
                    let Some(bar) = Scrollbar::new(pane, cell_width, self.cell_height) else {
                        continue;
                    };
                    // At rest it keeps to the scrollbar's column; near the
                    // pointer it widens over the text beside it.
                    let (width, alpha) = match self.hot_scrollbar == Some(rect) {
                        true => (scrollbar_width.hover(), scrollbar::HOVER_ALPHA),
                        false => (
                            (f32::from(bar.track.size.width) - 2. * SCROLLBAR_INSET)
                                .clamp(2., scrollbar_width.rest()),
                            scrollbar::ALPHA,
                        ),
                    };
                    window.paint_quad(
                        fill(
                            Bounds::new(
                                origin
                                    + point(
                                        bar.track.right() - px(width + SCROLLBAR_INSET),
                                        bar.thumb.top(),
                                    ),
                                size(px(width), bar.thumb.size.height),
                            ),
                            rgba((self.theme.muted << 8) | alpha),
                        )
                        .corner_radii(px(width / 2.)),
                    );
                }
            });
        }
        // Kitty draws `z >= 0` over the text, decorations and cursor included.
        paint_errors += self.paint_images(&above, window);
        #[cfg(feature = "integration-test")]
        {
            let total = cx.default_global::<crate::performance::Counts>();
            total.shapes += counts.shapes;
            total.quads += counts.quads;
            total.glyphs += counts.glyphs;
            total.paths += counts.paths;
            total.decorations += counts.decorations;
            total.paint_errors += counts.paint_errors;
            // A region paints its three layers as three calls; count the
            // region once, on its backgrounds, so `paints` stays a grid paint.
            total.paints += usize::from(draws(Layer::Backgrounds));
        }
        #[cfg(not(feature = "integration-test"))]
        let _ = cx;
        let now = Instant::now();
        if let Some(timing) = self.diagnostics.record(now, now.duration_since(started)) {
            let mean_ms = timing.total.as_secs_f64() * 1000. / timing.count as f64;
            let max_ms = timing.max.as_secs_f64() * 1000.;
            if timing.slow_count > 0 {
                tracing::warn!(
                    count = timing.count,
                    mean_ms,
                    max_ms,
                    slow_count = timing.slow_count,
                    "Terminal CPU paint timing"
                );
            } else {
                tracing::debug!(
                    count = timing.count,
                    mean_ms,
                    max_ms,
                    slow_count = timing.slow_count,
                    "Terminal CPU paint timing"
                );
            }
        }
        if let Some(count) = self.diagnostics.take_errors(now, paint_errors) {
            tracing::warn!(category = "glyph_paint", count, "Terminal paint failed");
        }
    }

    /// Paints images in order, returning how many failed.
    fn paint_images(
        &mut self,
        placed: &[(i32, ImageGeometry, Arc<RenderImage>)],
        window: &mut Window,
    ) -> u64 {
        let mut failed = 0;
        for (_z, geometry, texture) in placed {
            let painted = window.paint_image(
                geometry.visible,
                geometry.image,
                Corners::default(),
                texture.clone(),
                0,
                false,
            );
            failed += u64::from(painted.is_err());
            #[cfg(test)]
            self.painted_images.push((*_z, geometry.visible));
        }
        failed
    }

    /// Shapes and paints every visible glyph `area` covers, returning failures.
    #[allow(clippy::too_many_arguments)]
    fn paint_text(
        &mut self,
        frame: &FrameData,
        area: &[Span],
        origin: Point<Pixels>,
        cell_width: f32,
        font: &Font,
        cached: bool,
        in_bar: &impl Fn(usize) -> bool,
        shows_through: &impl Fn(&CellData) -> bool,
        window: &mut Window,
        #[cfg(feature = "integration-test")] counts: &mut crate::performance::Counts,
    ) -> u64 {
        let mut paint_errors = 0;
        let width = usize::from(frame.width);
        for range in cell_ranges(frame, area) {
            let row = range.start / width;
            let mut column = range.start - row * width;
            let row_y = row as f32 * self.cell_height;
            for index in range {
                let cell = &frame.cells[index];
                let first = cell.symbol.as_bytes().first().copied();
                if cell.skip
                    || first.is_none()
                    || (cell.symbol.len() == 1 && first == Some(b' '))
                    || shows_through(cell)
                    || in_bar(index)
                {
                    column += 1;
                    continue;
                }
                if first.is_some_and(|b| b >= 0x80) {
                    if Graphic::from_symbol(&cell.symbol).is_some() {
                        column += 1;
                        continue;
                    }
                    if let Some(shape) = CellPath::from_symbol(&cell.symbol) {
                        // A separator the daemon measures as wide spans its continuation cell,
                        // as the font glyph would.
                        let wide = column + 1 < width
                            && frame.cells.get(index + 1).is_some_and(|next| next.skip);
                        let cells = if wide { 2 } else { 1 };
                        let (near, far) = (
                            origin + point(px(column as f32 * cell_width), px(row_y)),
                            origin
                                + point(
                                    px((column + cells) as f32 * cell_width),
                                    px(row_y + self.cell_height),
                                ),
                        );
                        // A degenerate cell whose path cannot tessellate keeps the font glyph.
                        if let Ok(path) = shape.path(near, far, window) {
                            let color = rgb(cell_colors(cell, &self.theme).0);
                            #[cfg(test)]
                            self.painted_separators
                                .push((crate::path_extent::path_extent(&path), color));
                            window.paint_path(path, color);
                            #[cfg(feature = "integration-test")]
                            {
                                counts.paths += 1;
                            }
                            column += 1;
                            continue;
                        }
                    }
                }
                let style = glyphs::style(cell.modifier);
                let newly_shaped;
                let shaped = match cached
                    .then(|| self.glyphs.get(style, &cell.symbol))
                    .flatten()
                {
                    Some(line) => line,
                    None => {
                        #[cfg(feature = "integration-test")]
                        {
                            counts.shapes += 1;
                        }
                        let line = self.shape(font, style, &cell.symbol, window);
                        if cached && self.glyphs.has_room() {
                            self.glyphs.insert(style, &cell.symbol, line)
                        } else {
                            newly_shaped = line;
                            &newly_shaped
                        }
                    }
                };
                let position = origin + point(px(column as f32 * cell_width), px(row_y));
                let color = rgb(cell_colors(cell, &self.theme).0);
                let result = paint_glyphs(shaped, position, px(self.cell_height), color, window);
                paint_errors += u64::from(result.is_err());
                #[cfg(feature = "integration-test")]
                {
                    counts.glyphs += shaped.runs.iter().map(|r| r.glyphs.len()).sum::<usize>();
                    counts.paint_errors += usize::from(result.is_err());
                }
                column += 1;
            }
        }
        paint_errors
    }
}

#[cfg(test)]
mod tests;
