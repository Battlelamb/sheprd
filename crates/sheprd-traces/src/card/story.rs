//! The common portrait story background, masthead and footer.
use super::mark;
use std::fmt::Write;

const W: f32 = 1080.;
const H: f32 = 1920.;
pub(crate) const LEFT: f32 = 84.;

pub(crate) fn start(december: bool) -> String {
    let mut out = String::with_capacity(16 * 1024);
    let _ = write!(
        out,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" viewBox="0 0 {W} {H}" font-family="sans-serif">
<defs>
<linearGradient id="sky" x1="0" y1="0" x2="0.6" y2="1"><stop offset="0" stop-color="#ff5f6d"/><stop offset="0.38" stop-color="#c2185b"/><stop offset="0.78" stop-color="#3b1d8f"/><stop offset="1" stop-color="#140b33"/></linearGradient>
<radialGradient id="sun" cx="0.5" cy="0.5" r="0.5"><stop offset="0" stop-color="#ffd27a" stop-opacity="0.55"/><stop offset="1" stop-color="#ffd27a" stop-opacity="0"/></radialGradient>
</defs>
<rect width="{W}" height="{H}" fill="url(#sky)"/>
<circle cx="980" cy="260" r="520" fill="url(#sun)"/>
"##
    );
    if december {
        snow(&mut out);
    }
    for index in 0..5 {
        let width = (W - 2. * 60. - 4. * 12.) / 5.;
        let opacity = if index < 2 { 1. } else { 0.35 };
        let _ = write!(
            out,
            r#"<rect x="{:.1}" y="64" width="{width:.1}" height="6" rx="3" fill="white" fill-opacity="{opacity}"/>"#,
            60. + index as f32 * (width + 12.)
        );
    }
    mark(&mut out, (LEFT + 22., 170., 22.), "white", 5.);
    let _ = write!(
        out,
        r#"<text x="{}" y="184" font-size="38" font-weight="800" fill="white">Sheprd</text>"#,
        LEFT + 64.
    );
    out
}

pub(crate) fn finish(mut out: String) -> String {
    let _ = write!(
        out,
        r#"<rect x="{}" y="1752" width="360" height="84" rx="42" fill="white" fill-opacity="0.16"/><text x="{}" y="1806" font-size="34" font-weight="700" fill="white" text-anchor="middle">sheprd.org</text></svg>"#,
        W / 2. - 180.,
        W / 2.
    );
    out
}

/// Flakes at fixed places, so the same span always draws the same card.
fn snow(out: &mut String) {
    let mut seed: u32 = 0x5eed;
    let mut next = move || {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 8) as f32 / (1u32 << 24) as f32
    };
    for _ in 0..70 {
        let (x, y, r, opacity) = (
            next() * W,
            next() * H,
            2. + next() * 6.,
            0.2 + next() * 0.45,
        );
        let _ = write!(
            out,
            r#"<circle cx="{x:.0}" cy="{y:.0}" r="{r:.1}" fill="white" fill-opacity="{opacity:.2}"/>"#
        );
    }
}
