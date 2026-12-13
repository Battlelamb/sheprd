//! The image a person posts about their use, in one of several designs:
//! landscape cards X shows whole in a timeline, and portrait ones for
//! phone stories. One renderer draws them for the desktop, the command
//! line, and the phones. They hold only totals and the days'
//! prompt counts, never a project, model, or prompt.

mod grid;
#[cfg(feature = "mobile-card")]
pub mod multiplier;
mod receipt;
mod story;
mod svg;

use super::Summary;
pub use crate::card::{Design, Error, HEIGHT, WIDTH};

/// The card as SVG, for tests and tools that draw it themselves.
pub fn svg(summary: &Summary, design: Design) -> String {
    match design {
        Design::Classic => svg::draw(summary),
        Design::Receipt => receipt::draw(summary),
        Design::Story => story::draw(summary),
        Design::Grid => grid::draw(summary),
    }
}

/// The card as PNG. Blocking: reads the system's fonts once, then draws.
pub fn png(summary: &Summary, design: Design) -> Result<Vec<u8>, Error> {
    crate::card::png(&svg(summary, design), design.size())
}

/// The same card drawn with the mobile apps' bundled fonts. Blocking.
#[cfg(feature = "mobile-card")]
pub fn mobile_png(summary: &Summary, design: Design) -> Result<Vec<u8>, Error> {
    crate::card::mobile_png(&svg(summary, design), design.size())
}
