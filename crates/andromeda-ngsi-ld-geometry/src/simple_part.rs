//! Whether a polygon part is one whose inside the store reads as written.
//!
//! A store judges a reference as `ST_MakeValid` repairs it, and the repair
//! returns a valid polygon unchanged. A part whose rings neither cross nor
//! touch, each ring meeting itself only where one edge ends and the next
//! begins, and whose holes lie inside its shell, is such a polygon, and its
//! inside is the inside of its shell outside every hole. The rings are
//! checked by one sweep over their edges, so a part of `n` edges costs
//! `O(n log n)` plus the pairs of edges that overlap in longitude.

use geo::{Coord, Intersections, Line, LineIntersection, Polygon, sweep::Cross};
use std::iter::once;

/// One edge of a polygon part, with where it sits in its ring.
#[derive(Debug, Clone, Copy)]
struct RingEdge {
    /// The edge.
    line: Line<f64>,
    /// Which ring it belongs to: 0 the shell, then each hole.
    ring: usize,
    /// Its position along the ring.
    index: usize,
    /// How many edges its ring holds.
    ring_edges: usize,
}

impl Cross for RingEdge {
    type Scalar = f64;

    fn line(&self) -> Line<f64> {
        self.line
    }
}

/// Whether `part`'s rings are simple and apart, and every hole lies inside
/// its shell.
pub(crate) fn is_simple_part(part: &Polygon<f64>) -> bool {
    let rings: Vec<&[Coord<f64>]> = once(part.exterior()).chain(part.interiors()).map(|ring| ring.0.as_slice()).collect();
    if rings.iter().any(|ring| ring.len() < 4) {
        return false;
    }
    let edges = rings.iter().enumerate().flat_map(|(ring, positions)| {
        let ring_edges = positions.len() - 1;
        positions
            .iter()
            .zip(positions.iter().skip(1))
            .enumerate()
            .map(move |(index, (start, end))| RingEdge {
                line: Line::new(*start, *end),
                ring,
                index,
                ring_edges,
            })
    });
    let crossings_apart = Intersections::from_iter(edges).all(|(left, right, meeting)| consecutive_meeting(&left, &right, &meeting));
    crossings_apart
        && rings
            .iter()
            .skip(1)
            .all(|hole| hole.first().is_some_and(|position| encloses(part.exterior().0.as_slice(), *position)))
}

/// Whether two edges meet only as consecutive edges of one ring do: at the
/// one position one ends and the other begins.
fn consecutive_meeting(left: &RingEdge, right: &RingEdge, meeting: &LineIntersection<f64>) -> bool {
    if left.ring != right.ring {
        return false;
    }
    let (first, second) = if left.index < right.index { (left, right) } else { (right, left) };
    let shared = if second.index == first.index + 1 {
        first.line.end
    } else if first.index == 0 && second.index + 1 == second.ring_edges {
        first.line.start
    } else {
        return false;
    };
    match meeting {
        LineIntersection::SinglePoint { intersection, is_proper } => !is_proper && *intersection == shared,
        LineIntersection::Collinear { .. } => false,
    }
}

/// Whether `position` lies inside the closed ring `ring`, by the parity of
/// the ring's crossings of the ray running east from it.
///
/// An edge counts when its ends lie either side of the position's latitude,
/// one strictly above and one not, so a vertex on that latitude counts once.
pub(crate) fn encloses(ring: &[Coord<f64>], position: Coord<f64>) -> bool {
    ring.iter()
        .zip(ring.iter().skip(1))
        .filter(|(start, end)| (start.y > position.y) != (end.y > position.y) && crossing_x(**start, **end, position.y) > position.x)
        .count()
        % 2
        == 1
}

/// The longitude at which the edge from `start` to `end` crosses the
/// latitude `y`, which lies between its ends' latitudes.
pub(crate) fn crossing_x(start: Coord<f64>, end: Coord<f64>, y: f64) -> f64 {
    start.x + (y - start.y) / (end.y - start.y) * (end.x - start.x)
}
