//! A chat's Mermaid or Graphviz DOT fence as an SVG, drawn by the same
//! Moonframe crate as the desktop chat (`sheprd-gpui`'s `chat::diagram`),
//! so a phone shows the diagram the desktop shows rather than its code.
//!
//! The phone has no text shaper here, so labels are measured with
//! Moonframe's average-width guess; the page that shows the SVG draws them
//! in the system font. The caps are the desktop's: a fence past them stays
//! code on every screen.

use crate::{Error, Result};
use moonframe_diagram::{
    Diagram, Measure, Options,
    export::{Colors, svg},
    layout::{self, Approx},
    parse,
};
use serde_json::{Value, json};

/// Bytes of a fence drawn, as on the desktop.
pub const MAX_SOURCE: usize = 16 * 1024;
/// Nodes and groups of a diagram drawn, as on the desktop.
const MAX_NODES: usize = 300;
/// Edges, messages, and notes of a diagram drawn, as on the desktop.
const MAX_LINES: usize = 600;
/// Items its layout may place, as on the desktop.
const MAX_COST: usize = 3_000;

/// `source`, a fence of `language`, as `{"svg", "width", "height"}`, in the
/// dark or light palette on a clear background, so it sits on the card the
/// app draws behind it. [`Error::Diagram`] when it is not a diagram the
/// parser reads, does not parse, or is past the caps: the app shows code.
pub(crate) fn render(language: &str, source: &str, dark: bool) -> Result<Value> {
    if source.len() > MAX_SOURCE {
        return Err(Error::Bounds);
    }
    let diagram = parse::fenced(language, source)
        .and_then(std::result::Result::ok)
        .and_then(within_caps)
        .ok_or(Error::Diagram)?;
    let options = Options::default();
    let laid = layout::layout(&diagram, &Approx, &options, None);
    let mut colors = if dark {
        Colors::dark()
    } else {
        Colors::light()
    };
    colors.background = "none".into();
    let mut measure = |text: &str, size: f32| Approx.width(text, size);
    let drawn = svg(&diagram, &laid, &colors, "", &[], &mut measure);
    let (width, height) = size(&drawn).ok_or(Error::Diagram)?;
    Ok(json!({ "svg": drawn, "width": width, "height": height }))
}

/// `diagram`, unless it has nothing to draw or is past the caps.
fn within_caps(diagram: Diagram) -> Option<Diagram> {
    let nodes = diagram.nodes.len() + diagram.groups.len();
    let lines = diagram.edges.len() + diagram.messages.len() + diagram.notes.len();
    let over = nodes > MAX_NODES || lines > MAX_LINES || layout::cost(&diagram, None) > MAX_COST;
    (!over && nodes + lines > 0).then_some(diagram)
}

/// The width and height the export wrote on its root element, so the app
/// sizes the picture before it draws.
fn size(drawn: &str) -> Option<(f32, f32)> {
    let root = &drawn[..drawn.find('>')?];
    let attribute = |name: &str| -> Option<f32> {
        let start = root.find(&format!(" {name}=\""))? + name.len() + 3;
        let rest = &root[start..];
        rest[..rest.find('"')?].parse().ok()
    };
    Some((attribute("width")?, attribute("height")?)).filter(|(w, h)| *w > 0.0 && *h > 0.0)
}
