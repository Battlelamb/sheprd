//! Adjacent panes in Herdr's current surface. Context-menu moves swap with
//! these panes, so each direction works even when the clicked pane is focused.
use sheprd_client::protocol::{PaneSurfaceFrame, SurfaceRect};
use std::cmp::Reverse;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Neighbors {
    pub(super) left: Option<String>,
    pub(super) right: Option<String>,
    pub(super) up: Option<String>,
    pub(super) down: Option<String>,
}

#[derive(Clone, Copy)]
enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl Neighbors {
    pub(super) fn of(surface: &PaneSurfaceFrame, pane_id: &str) -> Self {
        let Some(source) = surface.panes.iter().find(|pane| pane.pane_id == pane_id) else {
            return Self::default();
        };
        let neighbor = |direction| {
            adjacent(
                source.rect,
                surface
                    .panes
                    .iter()
                    .filter(|pane| pane.pane_id != pane_id)
                    .map(|pane| (pane.pane_id.as_str(), pane.rect)),
                direction,
            )
        };
        Self {
            left: neighbor(Direction::Left),
            right: neighbor(Direction::Right),
            up: neighbor(Direction::Up),
            down: neighbor(Direction::Down),
        }
    }
}

fn adjacent<'a>(
    source: SurfaceRect,
    candidates: impl Iterator<Item = (&'a str, SurfaceRect)>,
    direction: Direction,
) -> Option<String> {
    candidates
        .filter_map(|(id, rect)| {
            let (gap, overlap) = match direction {
                Direction::Left if rect.x.saturating_add(rect.width) <= source.x => (
                    source.x - rect.x.saturating_add(rect.width),
                    overlap(source.y, source.height, rect.y, rect.height),
                ),
                Direction::Right if rect.x >= source.x.saturating_add(source.width) => (
                    rect.x - source.x.saturating_add(source.width),
                    overlap(source.y, source.height, rect.y, rect.height),
                ),
                Direction::Up if rect.y.saturating_add(rect.height) <= source.y => (
                    source.y - rect.y.saturating_add(rect.height),
                    overlap(source.x, source.width, rect.x, rect.width),
                ),
                Direction::Down if rect.y >= source.y.saturating_add(source.height) => (
                    rect.y - source.y.saturating_add(source.height),
                    overlap(source.x, source.width, rect.x, rect.width),
                ),
                _ => return None,
            };
            (overlap > 0).then_some((gap, Reverse(overlap), id))
        })
        .min()
        .map(|(_, _, id)| id.to_owned())
}

fn overlap(a: u16, a_size: u16, b: u16, b_size: u16) -> u16 {
    a.saturating_add(a_size)
        .min(b.saturating_add(b_size))
        .saturating_sub(a.max(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: u16, y: u16, width: u16, height: u16) -> SurfaceRect {
        SurfaceRect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn chooses_the_nearest_overlapping_pane_in_each_direction() {
        let source = rect(10, 10, 10, 10);
        let candidates = [
            ("left", rect(0, 10, 10, 10)),
            ("right", rect(20, 10, 10, 10)),
            ("up", rect(10, 0, 10, 10)),
            ("down", rect(10, 20, 10, 10)),
            ("far-right", rect(45, 10, 10, 10)),
        ];
        assert_eq!(
            adjacent(source, candidates.iter().copied(), Direction::Left).as_deref(),
            Some("left")
        );
        assert_eq!(
            adjacent(source, candidates.iter().copied(), Direction::Right).as_deref(),
            Some("right")
        );
        assert_eq!(
            adjacent(source, candidates.iter().copied(), Direction::Up).as_deref(),
            Some("up")
        );
        assert_eq!(
            adjacent(source, candidates.iter().copied(), Direction::Down).as_deref(),
            Some("down")
        );
    }

    #[test]
    fn ignores_panes_that_do_not_share_an_edge_axis() {
        let source = rect(10, 10, 10, 10);
        let candidates = [("diagonal", rect(20, 30, 10, 10))];
        assert_eq!(
            adjacent(source, candidates.iter().copied(), Direction::Right),
            None
        );
        assert_eq!(
            adjacent(source, candidates.iter().copied(), Direction::Down),
            None
        );
    }
}
