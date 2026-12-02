//! The polygon parts of a reference geometry, and whether the edges of two
//! of them meet.
//!
//! A store judges a reference as `ST_MakeValid` repairs it, and the repair
//! nodes the rings of every part together. Parts whose edges never meet are
//! noded apart, and a ring encloses nothing outside its own box, so whatever
//! the repair keeps lies in one part's box. Edges that meet can be merged:
//! two parts sharing an edge lose it as a boundary, and the faces the repair
//! keeps are no longer those of any one part. A ring of tiles around a missing
//! tile keeps the missing tile and drops the tiles beside it. The repair still
//! never leaves the box of all the parts' rings, since it builds its faces
//! from their noded edges alone.

use crate::cover_budget::union;
use geo::{Coord, Intersections, Line, Polygon, Rect, sweep::Cross};
use std::{borrow::Cow, iter::once};

/// The most edges the parts of a reference may hold for the sweep to tell
/// whether two of them meet. Parts holding more are read as meeting, which
/// only widens what a cover reaches and drops an exclusion.
const SWEPT_EDGES_AT_MOST: usize = 65_536;

/// How the polygon parts of a reference lie towards one another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PartLayout {
    /// No edge of one part meets an edge of another: the repair keeps each
    /// face inside the box of a part it was built from.
    Apart,
    /// An edge of one part crosses, touches or runs along an edge of another,
    /// or the parts hold more than [`SWEPT_EDGES_AT_MOST`] edges: what the
    /// repair keeps is bounded only by the box of every part together.
    Meeting,
}

/// One edge of a polygon part, with the part it belongs to.
#[derive(Debug, Clone, Copy)]
struct PartEdge {
    /// The edge.
    line: Line<f64>,
    /// The position of its part among the reference's parts.
    part: usize,
}

impl Cross for PartEdge {
    type Scalar = f64;

    fn line(&self) -> Line<f64> {
        self.line
    }
}

impl PartLayout {
    /// How `parts` lie, by one sweep over the edges of all their rings, which
    /// costs `O(n log n)` plus the pairs of edges that meet.
    pub(crate) fn of(parts: &[Cow<'_, Polygon<f64>>]) -> PartLayout {
        if parts.len() < 2 {
            return PartLayout::Apart;
        }
        let edges = parts
            .iter()
            .enumerate()
            .flat_map(|(part, polygon)| edges(polygon).map(move |line| PartEdge { line, part }));
        if edges.clone().nth(SWEPT_EDGES_AT_MOST).is_some() {
            return PartLayout::Meeting;
        }
        if Intersections::from_iter(edges).any(|(left, right, _)| left.part != right.part) {
            PartLayout::Meeting
        } else {
            PartLayout::Apart
        }
    }
}

/// The polygon parts of a geometry, in the order they are written.
pub(crate) fn parts_of(geometry: &geo::Geometry<f64>) -> Vec<Cow<'_, Polygon<f64>>> {
    match geometry {
        geo::Geometry::Point(_) | geo::Geometry::MultiPoint(_) | geo::Geometry::Line(_) | geo::Geometry::LineString(_) | geo::Geometry::MultiLineString(_) => {
            Vec::new()
        }
        geo::Geometry::Polygon(polygon) => vec![Cow::Borrowed(polygon)],
        geo::Geometry::MultiPolygon(polygons) => polygons.iter().map(Cow::Borrowed).collect(),
        geo::Geometry::Rect(rect) => vec![Cow::Owned(rect.to_polygon())],
        geo::Geometry::Triangle(triangle) => vec![Cow::Owned(triangle.to_polygon())],
        geo::Geometry::GeometryCollection(members) => members.iter().flat_map(parts_of).collect(),
    }
}

/// The box of every position of a part's rings, its holes included: a hole
/// written outside its shell is a part of the repaired polygon. `None` for a
/// part with no ring.
pub(crate) fn rings_bounds(part: &Polygon<f64>) -> Option<Rect<f64>> {
    rings(part)
        .flat_map(|ring| ring.iter())
        .map(|position| Rect::new(*position, *position))
        .reduce(union)
}

/// The positions of each ring of a part, its shell first.
pub(crate) fn rings(part: &Polygon<f64>) -> impl Iterator<Item = &[Coord<f64>]> + Clone {
    once(part.exterior()).chain(part.interiors()).map(|ring| ring.0.as_slice())
}

/// The edges of every ring of a part.
pub(crate) fn edges(part: &Polygon<f64>) -> impl Iterator<Item = Line<f64>> + Clone + '_ {
    rings(part).flat_map(|ring| ring.iter().zip(ring.iter().skip(1)).map(|(start, end)| Line::new(*start, *end)))
}

#[cfg(test)]
mod tests {
    use crate::polygon_parts::{PartLayout, parts_of};
    use geo::{LineString, MultiPolygon, Polygon};
    use pretty_assertions::assert_eq;
    use std::{f64::consts::TAU, iter::once};

    fn square(west: f64, south: f64, side: f64) -> Polygon<f64> {
        Polygon::new(
            LineString::from(vec![
                (west, south),
                (west + side, south),
                (west + side, south + side),
                (west, south + side),
                (west, south),
            ]),
            Vec::new(),
        )
    }

    fn layout(parts: Vec<Polygon<f64>>) -> PartLayout {
        let reference = geo::Geometry::MultiPolygon(MultiPolygon::new(parts));
        PartLayout::of(&parts_of(&reference))
    }

    #[test]
    fn parts_far_apart_or_nested_without_touching_lie_apart() {
        assert_eq!(layout(vec![square(0.0, 0.0, 1.0), square(10.0, 10.0, 1.0)]), PartLayout::Apart);
        assert_eq!(layout(vec![square(0.0, 0.0, 4.0), square(1.0, 1.0, 1.0)]), PartLayout::Apart);
        assert_eq!(layout(vec![square(0.0, 0.0, 1.0)]), PartLayout::Apart);
    }

    #[test]
    fn parts_sharing_an_edge_touching_at_a_corner_or_crossing_meet() {
        assert_eq!(layout(vec![square(0.0, 0.0, 1.0), square(1.0, 0.0, 1.0)]), PartLayout::Meeting);
        assert_eq!(layout(vec![square(0.0, 0.0, 1.0), square(1.0, 1.0, 1.0)]), PartLayout::Meeting);
        assert_eq!(layout(vec![square(0.0, 0.0, 2.0), square(1.0, 1.0, 2.0)]), PartLayout::Meeting);
        assert_eq!(layout(vec![square(0.0, 0.0, 1.0), square(0.0, 0.0, 1.0)]), PartLayout::Meeting);
    }

    /// The parts share only a stretch of an edge: the first's east edge runs
    /// from 0 to 2 and the second's west edge from 1 to 3 along it.
    #[test]
    fn parts_sharing_part_of_an_edge_meet() {
        assert_eq!(layout(vec![square(0.0, 0.0, 2.0), square(2.0, 1.0, 2.0)]), PartLayout::Meeting);
    }

    #[test]
    fn parts_holding_more_edges_than_the_sweep_reads_are_read_as_meeting() {
        let ring: Vec<(f64, f64)> = (0..40_000_u32)
            .map(|step| {
                let angle = TAU * f64::from(step) / 40_000.0;
                (angle.cos(), angle.sin())
            })
            .chain(once((1.0, 0.0)))
            .collect();
        let circle = |east: f64| Polygon::new(LineString::from(ring.iter().map(|(x, y)| (x + east, *y)).collect::<Vec<_>>()), Vec::new());
        assert_eq!(layout(vec![circle(0.0), circle(10.0)]), PartLayout::Meeting);
    }
}
