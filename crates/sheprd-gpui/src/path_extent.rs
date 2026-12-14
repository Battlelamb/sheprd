//! A path's extent, for tests: `gpui::Path` shows none of its own geometry.
use gpui::{Bounds, ContentMask, PaintedPath, Path, Pixels, point, px, size};

/// The smallest bounds holding `path`, which must not be empty.
pub(crate) fn path_extent(path: &Path) -> Bounds<Pixels> {
    let everything = Bounds::new(point(px(-1e6), px(-1e6)), size(px(2e6), px(2e6)));
    let painted = PaintedPath::new(
        path.clone(),
        1.,
        ContentMask { bounds: everything },
        gpui::black().into(),
    );
    let (mut paints, mut curves, mut tiles) = (Vec::new(), Vec::new(), Vec::new());
    painted.append_to(&mut paints, &mut curves, &mut tiles);
    assert!(!curves.is_empty(), "the path is empty");
    // Device pixels are logical ones at a scale of 1.
    paints[0].bounds.map(|value| px(value.as_f32()))
}
