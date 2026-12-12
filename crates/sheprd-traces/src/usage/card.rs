//! The image a person posts about what their tokens cost. The command
//! line and phones draw the same four designs. Cards hold totals, the
//! series, and model and agent names, never a project or session.

mod classic;
mod grid;
mod receipt;
mod story;

use super::summary::Summary;
pub use crate::card::{Design, Error};

/// The card as SVG, for tests and tools that draw it themselves.
pub fn svg(summary: &Summary, design: Design) -> String {
    match design {
        Design::Classic => classic::draw(summary),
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

/// Each point's cost, oldest first.
fn costs(summary: &Summary) -> Vec<f64> {
    summary
        .series
        .iter()
        .map(|point| {
            point
                .agents
                .iter()
                .map(|agent| finite(agent.cost))
                .sum::<f64>()
        })
        .collect()
}

/// A cost from a posted summary, never negative or infinite.
fn finite(value: f64) -> f64 {
    if value.is_finite() { value.max(0.) } else { 0. }
}

#[cfg(test)]
mod tests;
