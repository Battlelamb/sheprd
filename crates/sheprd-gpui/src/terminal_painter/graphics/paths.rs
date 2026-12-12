//! Curved cell graphics cannot use font baselines: rounded box corners must
//! meet the same device-pixel stroke bands as the adjacent straight lines.
use super::*;
use gpui::Window;

pub(in super::super) enum CellPath {
    Separator(CellSeparator),
    Corner { right: bool, down: bool },
}

impl CellPath {
    pub(in super::super) fn from_symbol(symbol: &str) -> Option<Self> {
        match symbol {
            "╭" => Some(Self::Corner {
                right: true,
                down: true,
            }),
            "╮" => Some(Self::Corner {
                right: false,
                down: true,
            }),
            "╯" => Some(Self::Corner {
                right: false,
                down: false,
            }),
            "╰" => Some(Self::Corner {
                right: true,
                down: false,
            }),
            _ => CellSeparator::from_symbol(symbol).map(Self::Separator),
        }
    }

    pub(in super::super) fn path(
        self,
        near: Point<Pixels>,
        far: Point<Pixels>,
        window: &Window,
    ) -> gpui::Result<Path> {
        match self {
            Self::Separator(separator) => {
                separator.path(window.pixel_snap_point(near), window.pixel_snap_point(far))
            }
            Self::Corner { right, down } => rounded_path(
                Bounds::from_corners(near, far),
                window.scale_factor(),
                right,
                down,
            ),
        }
    }
}

fn rounded_path(cell: Bounds<Pixels>, scale: f32, right: bool, down: bool) -> gpui::Result<Path> {
    RoundedCorner::new(cell, scale, right, down).path()
}

/// A rounded corner's stroke, in device pixels from its center and toward the
/// edges it meets.
struct RoundedCorner {
    scale: f32,
    center: (f32, f32),
    sign: (f32, f32),
    /// How far each arm runs from the center to the cell's edge.
    horizontal: f32,
    vertical: f32,
    /// Half the stroke's width.
    half: f32,
}

impl RoundedCorner {
    fn new(cell: Bounds<Pixels>, scale: f32, right: bool, down: bool) -> Self {
        let x = f32::from(cell.left()) * scale;
        let y = f32::from(cell.top()) * scale;
        let w = f32::from(cell.size.width) * scale;
        let h = f32::from(cell.size.height) * scale;
        // Match Graphic::Lines, including the half-pixel center of odd strokes.
        let half = (w / 8.).round().max(1.) / 2.;
        let cx = (x + w / 2. - half).floor() + half;
        let cy = (y + h / 2. - half).floor() + half;
        Self {
            scale,
            center: (cx, cy),
            sign: (if right { 1. } else { -1. }, if down { 1. } else { -1. }),
            horizontal: if right {
                (x + w).round() - cx
            } else {
                cx - x.round()
            },
            vertical: if down {
                (y + h).round() - cy
            } else {
                cy - y.round()
            },
            half,
        }
    }

    fn point(&self, dx: f32, dy: f32) -> Point<Pixels> {
        point(
            px((self.center.0 + self.sign.0 * dx) / self.scale),
            px((self.center.1 + self.sign.1 * dy) / self.scale),
        )
    }

    /// The stroke's two corners on the side edge it meets, then the two on
    /// the top or bottom one.
    fn ends(&self) -> [[Point<Pixels>; 2]; 2] {
        [
            [-self.half, self.half].map(|dy| self.point(self.horizontal, dy)),
            [-self.half, self.half].map(|dx| self.point(dx, self.vertical)),
        ]
    }

    fn path(&self) -> gpui::Result<Path> {
        let half = self.half;
        let radius = (self.horizontal.min(self.vertical) - half).max(0.);
        let outer = radius + half;
        let inner = (radius - half).max(0.);
        let p = |dx, dy| self.point(dx, dy);
        let [[side_start, side_end], [arm_start, arm_end]] = self.ends();
        let k = 0.552_284_8;
        let mut path = PathBuilder::fill();
        path.move_to(side_start);
        path.line_to(p(radius, -half));
        path.cubic_bezier_to(
            p(-half, radius),
            p(radius - outer * k, -half),
            p(-half, radius - outer * k),
        );
        path.line_to(arm_start);
        path.line_to(arm_end);
        path.line_to(p(half, radius));
        path.cubic_bezier_to(
            p(radius, half),
            p(half, radius - inner * k),
            p(radius - inner * k, half),
        );
        path.line_to(side_end);
        path.close();
        path.build()
    }
}

#[cfg(test)]
mod tests;
