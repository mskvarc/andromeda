//! The rectangles that cover a reference geometry piece by piece, for the
//! relations whose matches share a point with it and for `near` up to a
//! distance.
//!
//! The area relations (`within`, `contains`, `intersects`, `equals` and
//! `overlaps`) each need the subject and the reference to share a point, read
//! on the plane, and a subject's indexed box holds its planar geometry, so a
//! box test against rectangles that cover the reference loses no match. A
//! position is covered by its own box, a polygon part by the box of all its
//! rings, and a line segment by the boxes of the pieces it is cut into, which
//! follow a diagonal far more closely than one box around the line. The
//! cover keeps the segments themselves beside its rectangles, and the boxes
//! of the positions and parts apart from them, for a test that can afford
//! them ([`ReachCover::meets`]): a box meeting a rectangle cut along a
//! segment but not the segment shares no point with it.
//!
//! `near` measures along great-circle edges on the spheroid. Each segment is
//! cut into sub-arcs by great-circle interpolation, and every point within the
//! distance of a sub-arc lies in the [`NearEnvelope`] around its great-circle
//! bounds; the neighbourhood of a union is the union of the neighbourhoods. A
//! polygon part is covered whole, around its repaired bounds, since its inside
//! lies at no distance from it.
//!
//! A store judges the reference as `ST_MakeValid` repairs it. The repair
//! returns a valid geometry unchanged, and a line with two distinct positions
//! is valid, so the pieces of a line cover its repair. The repair of polygon
//! parts whose edges never meet one another ([`PartLayout::Apart`]) keeps
//! every face inside the box of a part it was built from, so the box of each
//! part's rings, holes included, holds what the repair makes of the parts.
//! Parts whose edges meet are repaired by their merged linework, which can
//! keep a face inside no part, though never outside the box of all their
//! rings: such parts are covered by that one box, and for `near` around their
//! repaired bounds together.

use crate::{
    cover_budget::{allotted, fitted, padded, union},
    great_circle::arc_bounds,
    great_circle_reach::repaired_part_bounds,
    near_envelope::NearEnvelope,
    planar::PlanarGeometry,
    polygon_parts::{PartLayout, rings_bounds},
    reach_cover::ReachCover,
};
use geo::{Coord, Covers, Haversine, InterpolatePoint, Line, LineString, Point, Polygon, Rect};
use std::borrow::Cow;

/// One piece of a reference a cover holds rectangles for.
enum Piece<'g> {
    /// A position, covered by its own box.
    Position(Coord<f64>),
    /// A polygon part apart from every other, covered whole.
    Part(Cow<'g, Polygon<f64>>),
    /// Polygon parts whose edges meet, covered whole and together.
    Meeting(Vec<Cow<'g, Polygon<f64>>>),
    /// A segment of a line, cut into as many pieces as the budget allots it.
    Segment(Line<f64>),
}

/// The cover of every point of `reference` on the plane, for a relation
/// whose matches share a point with it: rectangles each pushed out by the
/// reach tolerance, at most [`crate::cover_budget::COVER_RECTS_AT_MOST`] of
/// them, beside the boxes of its positions and polygon parts and its
/// segments. Empty for a reference with no coordinates.
pub(crate) fn area_cover(reference: &PlanarGeometry) -> ReachCover {
    let pieces = pieces_of(reference.as_geo());
    let allotments = allotted(&lengths(&pieces, planar_length));
    let mut boxes = Vec::new();
    let mut whole = Vec::new();
    for (piece, allotment) in pieces.iter().zip(&allotments) {
        match piece {
            Piece::Segment(segment) => boxes.extend(planar_pieces(*segment, *allotment).map(padded)),
            Piece::Position(_) | Piece::Part(_) | Piece::Meeting(_) => {
                let held = planar_box(piece).map(padded);
                boxes.extend(held);
                whole.extend(held);
            }
        }
    }
    let rects = fitted(boxes);
    let near = segments_held(&rects, &pieces, &allotments);
    ReachCover::pieced(rects, fitted(whole), near)
}

/// For each of `rects`, the segments among `pieces` one of whose padded
/// pieces, cut as `allotments` allots, it is the first to hold.
///
/// Every padded piece is one of the boxes `rects` were fitted from, and
/// fitting only merges, so one of `rects` holds it: each segment is kept by
/// at least one rectangle, and by no more than it has pieces.
fn segments_held(rects: &[Rect<f64>], pieces: &[Piece<'_>], allotments: &[u32]) -> Vec<Vec<Line<f64>>> {
    let mut near = vec![Vec::new(); rects.len()];
    for (piece, allotment) in pieces.iter().zip(allotments) {
        match piece {
            Piece::Segment(segment) => {
                for held in planar_pieces(*segment, *allotment).map(padded) {
                    if let Some(kept) = rects.iter().position(|rect| rect.covers(&held)).and_then(|index| near.get_mut(index))
                        && kept.last() != Some(segment)
                    {
                        kept.push(*segment);
                    }
                }
            }
            Piece::Position(_) | Piece::Part(_) | Piece::Meeting(_) => {}
        }
    }
    near
}

/// The box on the plane holding a position or polygon parts, `None` for a
/// segment, which its pieces cover, and for parts with no ring.
fn planar_box(piece: &Piece<'_>) -> Option<Rect<f64>> {
    match piece {
        Piece::Position(position) => Some(Rect::new(*position, *position)),
        Piece::Part(part) => rings_bounds(part),
        Piece::Meeting(parts) => parts.iter().filter_map(|part| rings_bounds(part)).reduce(union),
        Piece::Segment(_) => None,
    }
}

/// The cover of every point within `metres` of `reference` on the WGS 84
/// spheroid, its edges read as great-circle arcs, read by its rectangles
/// alone, at most [`crate::cover_budget::COVER_RECTS_AT_MOST`] of them. Empty
/// for a reference with no coordinates.
pub(crate) fn near_cover(reference: &PlanarGeometry, metres: f64) -> ReachCover {
    let pieces = pieces_of(reference.as_geo());
    let allotments = allotted(&lengths(&pieces, angular_length));
    let mut bounds = Vec::new();
    for (piece, allotment) in pieces.iter().zip(allotments) {
        match piece {
            Piece::Position(position) => bounds.push(Rect::new(*position, *position)),
            Piece::Part(part) => bounds.extend(repaired_part_bounds(part)),
            Piece::Meeting(parts) => bounds.extend(parts.iter().filter_map(|part| repaired_part_bounds(part)).reduce(union)),
            Piece::Segment(segment) => bounds.extend(sub_arc_bounds(*segment, allotment)),
        }
    }
    let envelopes = bounds
        .into_iter()
        .flat_map(|reached| NearEnvelope::around_metres(reached, metres).rects().to_vec())
        .collect();
    ReachCover::rectangles(fitted(envelopes))
}

/// The length `measure` gives each segment among `pieces`, `None` for every
/// other piece, which one rectangle covers whole.
fn lengths(pieces: &[Piece<'_>], measure: fn(&Line<f64>) -> f64) -> Vec<Option<f64>> {
    pieces
        .iter()
        .map(|piece| match piece {
            Piece::Segment(segment) => Some(measure(segment)),
            Piece::Position(_) | Piece::Part(_) | Piece::Meeting(_) => None,
        })
        .collect()
}

/// The pieces of a geometry, in the order its coordinates are written, its
/// polygon parts after its other pieces as one [`Piece::Meeting`] when their
/// edges meet.
fn pieces_of(geometry: &geo::Geometry<f64>) -> Vec<Piece<'_>> {
    let mut collected = Vec::new();
    collect_pieces(geometry, &mut collected);
    let (parts, mut pieces): (Vec<Piece<'_>>, Vec<Piece<'_>>) = collected.into_iter().partition(|piece| matches!(piece, Piece::Part(_)));
    let parts: Vec<Cow<'_, Polygon<f64>>> = parts
        .into_iter()
        .filter_map(|piece| match piece {
            Piece::Part(part) => Some(part),
            Piece::Position(_) | Piece::Segment(_) | Piece::Meeting(_) => None,
        })
        .collect();
    match PartLayout::of(&parts) {
        PartLayout::Apart => pieces.extend(parts.into_iter().map(Piece::Part)),
        PartLayout::Meeting => pieces.push(Piece::Meeting(parts)),
    }
    pieces
}

/// Append the pieces of `geometry` to `collected`.
fn collect_pieces<'g>(geometry: &'g geo::Geometry<f64>, collected: &mut Vec<Piece<'g>>) {
    match geometry {
        geo::Geometry::Point(point) => collected.push(Piece::Position(point.0)),
        geo::Geometry::MultiPoint(points) => collected.extend(points.iter().map(|point| Piece::Position(point.0))),
        geo::Geometry::Line(line) => collected.push(Piece::Segment(*line)),
        geo::Geometry::LineString(line_string) => collect_line_string(line_string, collected),
        geo::Geometry::MultiLineString(line_strings) => line_strings.iter().for_each(|line_string| collect_line_string(line_string, collected)),
        geo::Geometry::Polygon(polygon) => collect_part(Cow::Borrowed(polygon), collected),
        geo::Geometry::MultiPolygon(polygons) => polygons.iter().for_each(|polygon| collect_part(Cow::Borrowed(polygon), collected)),
        geo::Geometry::Rect(rect) => collect_part(Cow::Owned(rect.to_polygon()), collected),
        geo::Geometry::Triangle(triangle) => collect_part(Cow::Owned(triangle.to_polygon()), collected),
        geo::Geometry::GeometryCollection(members) => members.iter().for_each(|member| collect_pieces(member, collected)),
    }
}

/// Append the segments of one line string, or its one position when it has
/// a single one.
fn collect_line_string<'g>(line_string: &'g LineString<f64>, collected: &mut Vec<Piece<'g>>) {
    match line_string.0.as_slice() {
        [only] => collected.push(Piece::Position(*only)),
        _ => collected.extend(line_string.lines().map(Piece::Segment)),
    }
}

/// Append one polygon part, unless it has no ring and covers nothing.
fn collect_part<'g>(part: Cow<'g, Polygon<f64>>, collected: &mut Vec<Piece<'g>>) {
    if !part.exterior().0.is_empty() {
        collected.push(Piece::Part(part));
    }
}

/// The boxes of the `pieces` equal stretches of `segment` on the plane.
fn planar_pieces(segment: Line<f64>, pieces: u32) -> impl Iterator<Item = Rect<f64>> {
    let at = move |step: u32| match step {
        0 => segment.start,
        step if step >= pieces => segment.end,
        step => {
            let ratio = f64::from(step) / f64::from(pieces);
            Coord {
                x: segment.start.x + (segment.end.x - segment.start.x) * ratio,
                y: segment.start.y + (segment.end.y - segment.start.y) * ratio,
            }
        }
    };
    (0..pieces).map(move |step| Rect::new(at(step), at(step + 1)))
}

/// The great-circle bounds of the `pieces` sub-arcs the great-circle arc of
/// `segment` is cut into by interpolation along it, a sub-arc across the
/// antimeridian as its two halves.
fn sub_arc_bounds(segment: Line<f64>, pieces: u32) -> Vec<Rect<f64>> {
    let at = |step: u32| match step {
        0 => segment.start,
        step if step >= pieces => segment.end,
        step => {
            Haversine
                .point_at_ratio_between(Point(segment.start), Point(segment.end), f64::from(step) / f64::from(pieces))
                .0
        }
    };
    (0..pieces).flat_map(|step| arc_halves(Line::new(at(step), at(step + 1)))).collect()
}

/// The great-circle bounds of one minor arc, as the two stretches either side
/// of the antimeridian when its ends lie more than half the globe apart in
/// longitude: such an arc runs the short way, across it.
fn arc_halves(arc: Line<f64>) -> Vec<Rect<f64>> {
    let bounds = arc_bounds(arc);
    if (arc.end.x - arc.start.x).abs() > 180.0 {
        let (west, east) = (arc.start.x.min(arc.end.x), arc.start.x.max(arc.end.x));
        vec![
            Rect::new(Coord { x: east, y: bounds.min().y }, Coord { x: 180.0, y: bounds.max().y }),
            Rect::new(Coord { x: -180.0, y: bounds.min().y }, Coord { x: west, y: bounds.max().y }),
        ]
    } else {
        vec![bounds]
    }
}

/// The length of a segment on the plane, in degrees.
fn planar_length(segment: &Line<f64>) -> f64 {
    segment.dx().hypot(segment.dy())
}

/// The length of a segment read the short way round in longitude, in
/// degrees: a proxy for its great-circle length that shares the spare
/// rectangles between segments.
fn angular_length(segment: &Line<f64>) -> f64 {
    let across = segment.dx().abs();
    across.min(360.0 - across).hypot(segment.dy())
}
