//! The `en-XA` leak check (docs/i18n.md), shared by every window's test:
//! each line a surface shows under the accented pseudo-locale must be a
//! whole translated message, so text the app writes without one, or a label
//! clipped short, fails.
//!
//! A recording text system sees the lines GPUI shapes. A surface is checked
//! by what it adds over the frames before it: a test draws the window first
//! and passes over that text with [`Recorder::baseline`], then opens the
//! surface and checks what [`Recorder::take`] returns. GPUI reuses a line
//! while it is unchanged but shapes some again when the layout around them
//! changes, so a line already in the baseline, or already checked, is not
//! returned again; that is the text the line cache of GPUI's snapshots never
//! shaped again either. The verdict is per string, so a checked string needs
//! no second look. Each window keeps its
//! own test in its module's `tests/en_xa.rs`, opening its surfaces through
//! [`under_en_xa`] and checking each with [`assert_translated`].
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::i18n::toggle_pseudo;
use gpui::{
    Bounds, DevicePixels, Font, FontId, FontMetrics, FontRun, GlyphId, LineLayout, NoopTextSystem,
    Pixels, PlatformTextSystem, RenderGlyphParams, Size, TestAppContext, TextRenderingMode,
    VisualTestContext,
};
use sheprd_i18n::Pseudo;
use std::{
    borrow::Cow,
    collections::HashSet,
    sync::{Arc, Mutex},
};

/// Passes every call to GPUI's test text system and keeps each line shaped.
pub(crate) struct Recorder {
    inner: NoopTextSystem,
    lines: Mutex<Vec<String>>,
    /// The lines drawn before each surface opened, passed over unchecked.
    background: Mutex<HashSet<String>>,
    /// The lines [`Self::take`] has returned for checking.
    checked: Mutex<HashSet<String>>,
}

impl Recorder {
    fn new() -> Self {
        Self {
            inner: NoopTextSystem,
            lines: Mutex::default(),
            background: Mutex::default(),
            checked: Mutex::default(),
        }
    }

    /// Passes over the lines shaped since the last call: what the window
    /// draws before the surface a test checks next.
    pub(crate) fn baseline(&self) {
        let lines = std::mem::take(&mut *self.lines.lock().unwrap());
        self.background.lock().unwrap().extend(lines);
    }

    /// The lines shaped since the last call that neither the baseline nor an
    /// earlier check had, and any message shaped again, which shows the
    /// surface drew one.
    pub(crate) fn take(&self) -> Vec<String> {
        let background = self.background.lock().unwrap();
        let mut checked = self.checked.lock().unwrap();
        let lines = std::mem::take(&mut *self.lines.lock().unwrap());
        let new: Vec<bool> = lines
            .iter()
            .map(|line| !background.contains(line) && checked.insert(line.clone()))
            .collect();
        // A line cut short anew, whose whole line was shaped before, keeps
        // that line beside it so `uncut` knows the cut.
        let stems: Vec<&str> = (lines.iter().zip(&new))
            .filter(|(_, new)| **new)
            .filter_map(|(line, _)| line.strip_suffix('…'))
            .collect();
        (lines.iter().zip(&new))
            .filter(|(line, new)| {
                **new
                    || sheprd_i18n::pseudo::is_marked(line.trim())
                    || stems.iter().any(|stem| line.starts_with(stem))
            })
            .map(|(line, _)| line.clone())
            .collect()
    }
}

impl PlatformTextSystem for Recorder {
    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> anyhow::Result<()> {
        self.inner.add_fonts(fonts)
    }
    fn all_font_names(&self) -> Vec<String> {
        self.inner.all_font_names()
    }
    fn font_id(&self, descriptor: &Font) -> anyhow::Result<FontId> {
        self.inner.font_id(descriptor)
    }
    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
        self.inner.font_metrics(font_id)
    }
    fn typographic_bounds(
        &self,
        font_id: FontId,
        glyph_id: GlyphId,
    ) -> anyhow::Result<Bounds<f32>> {
        self.inner.typographic_bounds(font_id, glyph_id)
    }
    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> anyhow::Result<Size<f32>> {
        self.inner.advance(font_id, glyph_id)
    }
    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        self.inner.glyph_for_char(font_id, ch)
    }
    fn glyph_raster_bounds(
        &self,
        params: &RenderGlyphParams,
    ) -> anyhow::Result<Bounds<DevicePixels>> {
        self.inner.glyph_raster_bounds(params)
    }
    fn rasterize_glyph(
        &self,
        params: &RenderGlyphParams,
        raster_bounds: Bounds<DevicePixels>,
    ) -> anyhow::Result<(Size<DevicePixels>, Vec<u8>)> {
        self.inner.rasterize_glyph(params, raster_bounds)
    }
    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
        if let Ok(mut lines) = self.lines.lock() {
            lines.push(text.to_owned());
        }
        self.inner.layout_line(text, font_size, runs)
    }
    fn recommended_rendering_mode(&self, font_id: FontId, font_size: Pixels) -> TextRenderingMode {
        self.inner.recommended_rendering_mode(font_id, font_size)
    }
}

/// Runs `test` in a headless app showing `en-XA`, whose text system
/// records every line drawn.
pub(crate) fn under_en_xa(
    name: &'static str,
    test: impl Fn(&mut TestAppContext, &Recorder) + std::panic::RefUnwindSafe,
) {
    let recorder = Arc::new(Recorder::new());
    gpui::run_test(
        1,
        &[],
        0,
        &mut |dispatcher, _| {
            let mut cx = TestAppContext::build_with_text_system(
                dispatcher.clone(),
                Some(name),
                recorder.clone(),
            );
            cx.update(|cx| toggle_pseudo(Pseudo::Accented, cx));
            test(&mut cx, &recorder);
            cx.update(|cx| cx.quit());
            cx.run_until_parked();
            drop(cx);
            dispatcher.drain_tasks();
        },
        None,
    );
}

/// Draws the window's next frame and runs what it scheduled.
pub(crate) fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();
}

/// Text with no letter in it, such as a separator or a count, is nothing
/// to translate.
fn is_text(line: &str) -> bool {
    line.chars().any(char::is_alphabetic)
}

/// Fails unless `shown`, the lines a surface added, holds a translated
/// message and nothing else but `data`: names users chose, and what the
/// daemon, the keymap or the system reports.
pub(crate) fn assert_translated(surface: &str, shown: &[String], data: &[String]) {
    assert!(
        shown
            .iter()
            .any(|line| sheprd_i18n::pseudo::is_marked(line)),
        "{surface} drew no translated text"
    );
    let leaks: Vec<_> = shown
        .iter()
        .map(|line| line.trim())
        .filter(|line| is_text(line))
        .filter(|line| !sheprd_i18n::pseudo::is_marked(line))
        .filter(|line| !data.iter().any(|data| data == line))
        .collect();
    assert!(
        leaks.is_empty(),
        "{surface} shows text that is not a message: {leaks:#?}"
    );
}

/// `shown` without the cuts GPUI shapes while it measures a truncated
/// element: a prefix ending in an ellipsis of a line also drawn whole, and
/// each lone character it measures the cut by. A label clipped short is
/// left for the eye, since its whole line is shaped first too.
pub(crate) fn uncut(shown: Vec<String>) -> Vec<String> {
    shown
        .iter()
        .filter(|line| line.chars().nth(1).is_some())
        .filter(|line| {
            line.strip_suffix('…').is_none_or(|stem| {
                !shown.iter().any(|whole| {
                    !whole.ends_with('…') && whole.len() > stem.len() && whole.starts_with(stem)
                })
            })
        })
        .cloned()
        .collect()
}

/// `text` without the isolation marks Fluent puts around each placeable,
/// for tests that compare a message with its English.
pub(crate) fn unmarked(text: &str) -> String {
    text.replace(['\u{2068}', '\u{2069}'], "")
}

#[cfg(test)]
mod tests {
    use crate::i18n::leak_tests::uncut;

    #[test]
    fn truncated_names_can_have_as_many_bytes_as_the_whole_name() {
        let lines = ["Claude", "Cla…", "shell", "sh…", "猫咪", "猫…", "a"];
        assert_eq!(
            uncut(lines.into_iter().map(str::to_owned).collect()),
            ["Claude", "shell", "猫咪"]
        );
    }

    #[test]
    fn truncated_lines_need_a_complete_longer_source() {
        let lines = ["Unknown…", "Un…", "shell", "shell…", "Untranslated label"];
        assert_eq!(
            uncut(lines.into_iter().map(str::to_owned).collect()),
            ["Unknown…", "shell", "shell…", "Untranslated label"]
        );
    }
}
