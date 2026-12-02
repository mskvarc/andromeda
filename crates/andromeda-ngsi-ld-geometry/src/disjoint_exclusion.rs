//! The box a `disjoint` matches nothing inside (clause 4.10): one lying inside
//! a polygon part of the reference.
//!
//! A geometry whose box lies inside a part holds a point of the part, so it
//! intersects the reference and is not disjoint from it. The box is the
//! largest run of cells of a 16 by 16 grid over a part's bounds whose cells,
//! each pushed out by [`REACH_TOLERANCE_DEGREES`], meet none of the part's
//! edges and whose centres lie inside it: such a cell lies inside the part
//! whole, since no boundary crosses it.
//!
//! The store judges the reference as `ST_MakeValid` repairs it, so a box is
//! sound only where the repair keeps the part's inside. Only a part the
//! repair returns as written gives a box ([`is_simple_part`]), only when no
//! edge of another part meets an edge of it ([`PartLayout::Apart`]), and
//! only when no other part's bounds meet the box. Parts whose edges meet
//! are repaired by their merged linework, which can drop a tile from a
//! tiling whole, and a part nested in another becomes a hole in it, so
//! either gives no box. A part of more than [`EXCLUSION_EDGES_AT_MOST`]
//! edges gives none, which bounds what a request spends finding one.

use crate::{
    cover_budget::union,
    great_circle_reach::REACH_TOLERANCE_DEGREES,
    planar::PlanarGeometry,
    polygon_parts::{PartLayout, edges, parts_of, rings, rings_bounds},
    simple_part::{crossing_x, is_simple_part},
};
use geo::{Coord, Intersects, Polygon, Rect};

/// The cells along each side of the grid laid over a part.
const GRID_CELLS: u32 = 16;

/// The most edges a part may hold for a box to be looked for inside it.
pub(crate) const EXCLUSION_EDGES_AT_MOST: usize = 65_536;

/// The largest box inside one of `reference`'s polygon parts that no other
/// part's bounds meet, or `None` when the reference has no polygon part, its
/// parts' edges meet, or no part gives a box.
pub(crate) fn disjoint_exclusion(reference: &PlanarGeometry) -> Option<Rect<f64>> {
    let parts = parts_of(reference.as_geo());
    if PartLayout::of(&parts) == PartLayout::Meeting {
        return None;
    }
    let bounds: Vec<Option<Rect<f64>>> = parts.iter().map(|part| rings_bounds(part)).collect();
    parts
        .iter()
        .enumerate()
        .filter_map(|(index, part)| {
            let inner = inner_box(part)?;
            let apart = bounds
                .iter()
                .enumerate()
                .filter(|(other, _)| *other != index)
                .all(|(_, other)| other.is_none_or(|other| !other.intersects(&inner)));
            apart.then_some(inner)
        })
        .max_by(|left, right| (left.width() * left.height()).total_cmp(&(right.width() * right.height())))
}

/// The largest run of cells of the grid over `part`'s shell bounds that lie
/// inside it, as one box, or `None` when the part is not simple, holds more
/// than [`EXCLUSION_EDGES_AT_MOST`] edges, or no cell lies inside it.
fn inner_box(part: &Polygon<f64>) -> Option<Rect<f64>> {
    if edges(part).nth(EXCLUSION_EDGES_AT_MOST).is_some() || !is_simple_part(part) {
        return None;
    }
    let shell = part.exterior().0.iter().map(|position| Rect::new(*position, *position)).reduce(union)?;
    let grid = Grid { bounds: shell };
    let run = largest_run(&grid.inside_cells(part))?;
    Some(Rect::new(grid.corner(run.west, run.south), grid.corner(run.east + 1, run.north + 1)))
}

/// One flag per cell of the grid: a row of [`GRID_CELLS`] bits, column 0 the
/// lowest, for each row from the south.
type CellFlags = [u16; GRID_CELLS as usize];

/// A grid of [`GRID_CELLS`] by [`GRID_CELLS`] cells over a box.
struct Grid {
    /// The box the grid covers.
    bounds: Rect<f64>,
}

impl Grid {
    /// The corner where grid line `column` meets grid line `row`.
    fn corner(&self, column: u32, row: u32) -> Coord<f64> {
        Coord {
            x: grid_line(self.bounds.min().x, self.bounds.max().x, column),
            y: grid_line(self.bounds.min().y, self.bounds.max().y, row),
        }
    }

    /// The cell at `column` and `row`, pushed out by
    /// [`REACH_TOLERANCE_DEGREES`] on every side.
    fn padded_cell(&self, column: u32, row: u32) -> Rect<f64> {
        let low = self.corner(column, row);
        let high = self.corner(column + 1, row + 1);
        Rect::new(
            Coord {
                x: low.x - REACH_TOLERANCE_DEGREES,
                y: low.y - REACH_TOLERANCE_DEGREES,
            },
            Coord {
                x: high.x + REACH_TOLERANCE_DEGREES,
                y: high.y + REACH_TOLERANCE_DEGREES,
            },
        )
    }

    /// Whether each cell lies inside `part`: its padded cell meets none of the
    /// part's edges, and its centre lies inside the shell and inside no hole.
    fn inside_cells(&self, part: &Polygon<f64>) -> CellFlags {
        let crossed = self.crossed_cells(part);
        let mut inside: CellFlags = [0; GRID_CELLS as usize];
        for (row, (flags, crossed)) in (0..GRID_CELLS).zip(inside.iter_mut().zip(crossed)) {
            let centre_y = f64::midpoint(self.corner(0, row).y, self.corner(0, row + 1).y);
            let ring_crossings: Vec<Vec<f64>> = rings(part).map(|ring| crossings(ring, centre_y)).collect();
            for column in 0..GRID_CELLS {
                let centre_x = f64::midpoint(self.corner(column, 0).x, self.corner(column + 1, 0).x);
                let mut by_ring = ring_crossings.iter().map(|crossings| crossings.partition_point(|x| *x <= centre_x) % 2 == 1);
                let in_shell = by_ring.next().is_some_and(|inside| inside);
                if crossed & (1 << column) == 0 && in_shell && !by_ring.any(|inside| inside) {
                    *flags |= 1 << column;
                }
            }
        }
        inside
    }

    /// Whether one of `part`'s edges meets each cell's padded cell.
    fn crossed_cells(&self, part: &Polygon<f64>) -> CellFlags {
        let mut crossed: CellFlags = [0; GRID_CELLS as usize];
        for edge in edges(part) {
            let columns: Vec<u32> = (0..GRID_CELLS)
                .filter(|column| {
                    let cell = self.padded_cell(*column, 0);
                    cell.min().x <= edge.start.x.max(edge.end.x) && edge.start.x.min(edge.end.x) <= cell.max().x
                })
                .collect();
            for (row, flags) in (0..GRID_CELLS).zip(crossed.iter_mut()) {
                let band = self.padded_cell(0, row);
                if band.min().y > edge.start.y.max(edge.end.y) || edge.start.y.min(edge.end.y) > band.max().y {
                    continue;
                }
                for column in &columns {
                    if *flags & (1 << column) == 0 && edge.intersects(&self.padded_cell(*column, row)) {
                        *flags |= 1 << column;
                    }
                }
            }
        }
        crossed
    }
}

/// Grid line `step` of [`GRID_CELLS`] equal steps from `low` to `high`.
fn grid_line(low: f64, high: f64, step: u32) -> f64 {
    match step {
        0 => low,
        step if step >= GRID_CELLS => high,
        step => low + (high - low) * f64::from(step) / f64::from(GRID_CELLS),
    }
}

/// The longitudes at which `ring` crosses the latitude `y`, sorted, each edge
/// counted when one end lies strictly above `y` and the other not.
fn crossings(ring: &[Coord<f64>], y: f64) -> Vec<f64> {
    let mut crossed: Vec<f64> = ring
        .iter()
        .zip(ring.iter().skip(1))
        .filter(|(start, end)| (start.y > y) != (end.y > y))
        .map(|(start, end)| crossing_x(*start, *end, y))
        .collect();
    crossed.sort_by(f64::total_cmp);
    crossed
}

/// A rectangle of grid cells, its first and last column and row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CellRun {
    /// The westernmost column.
    west: u32,
    /// The southernmost row.
    south: u32,
    /// The easternmost column.
    east: u32,
    /// The northernmost row.
    north: u32,
}

impl CellRun {
    /// The cells the run holds.
    const fn cells(self) -> u32 {
        (self.east - self.west + 1) * (self.north - self.south + 1)
    }
}

/// The largest rectangle of cells `inside` flags, or `None` when none is
/// flagged.
///
/// Each run of rows is read once: the columns flagged in every row of it, and
/// the longest run of those columns.
fn largest_run(inside: &CellFlags) -> Option<CellRun> {
    let mut largest: Option<CellRun> = None;
    for south in 0..GRID_CELLS {
        let mut common = u16::MAX;
        for (north, row) in (south..GRID_CELLS).zip(inside.iter().skip(south as usize)) {
            common &= row;
            let Some((west, east)) = longest_bits(common) else {
                break;
            };
            let run = CellRun { west, south, east, north };
            if largest.is_none_or(|most| run.cells() > most.cells()) {
                largest = Some(run);
            }
        }
    }
    largest
}

/// The first and last column of the longest run of set bits, or `None` when
/// none is set.
fn longest_bits(bits: u16) -> Option<(u32, u32)> {
    let mut longest: Option<(u32, u32)> = None;
    let mut run: Option<u32> = None;
    for column in 0..GRID_CELLS {
        if bits & (1 << column) == 0 {
            run = None;
            continue;
        }
        let first = *run.get_or_insert(column);
        if longest.is_none_or(|(west, east)| column - first > east - west) {
            longest = Some((first, column));
        }
    }
    longest
}

#[cfg(test)]
mod tests {
    use crate::{geo_rel::GeoRel, planar::PlanarGeometry, reach_region::ReachRegion};
    use geo::{Contains, LineString, MultiPolygon, Point, Polygon, Rect};
    use pretty_assertions::assert_eq;

    fn ring(positions: &[(f64, f64)]) -> LineString<f64> {
        LineString::from(positions.to_vec())
    }

    fn square(west: f64, south: f64, side: f64) -> Polygon<f64> {
        Polygon::new(
            ring(&[
                (west, south),
                (west + side, south),
                (west + side, south + side),
                (west, south + side),
                (west, south),
            ]),
            Vec::new(),
        )
    }

    fn exclusion(reference: geo::Geometry<f64>) -> Option<Rect<f64>> {
        match ReachRegion::of(&GeoRel::Disjoint, &PlanarGeometry::from(reference)) {
            ReachRegion::Outside(exclusion) => Some(exclusion),
            ReachRegion::Whole | ReachRegion::Cover(_) => None,
        }
    }

    /// The cells along the square's sides meet its edges once pushed out, so
    /// the box is the inner 14 by 14 cells: 0.766 square degrees.
    #[test]
    fn a_disjoint_exclusion_lies_inside_its_polygon() {
        let polygon = square(0.0, 0.0, 1.0);
        let inner = exclusion(geo::Geometry::Polygon(polygon.clone())).expect("a square excludes its inside");
        for corner in [
            inner.min(),
            inner.max(),
            (inner.min().x, inner.max().y).into(),
            (inner.max().x, inner.min().y).into(),
        ] {
            assert!(polygon.contains(&Point(corner)), "{corner:?} outside the square");
        }
        assert!(inner.width() * inner.height() >= 0.75, "{inner:?}");
    }

    #[test]
    fn a_line_has_no_disjoint_exclusion() {
        let line = geo::Geometry::LineString(ring(&[(0.0, 0.0), (1.0, 1.0)]));
        assert_eq!(ReachRegion::of(&GeoRel::Disjoint, &PlanarGeometry::from(line)), ReachRegion::Whole);
        let point = geo::Geometry::Point(Point::new(1.0, 1.0));
        assert_eq!(ReachRegion::of(&GeoRel::Disjoint, &PlanarGeometry::from(point)), ReachRegion::Whole);
    }

    /// The arm along the south, 4 by 1, holds a box of 3.5 by 0.75; the arm
    /// along the west, 1 by 2, one of 0.5 by 1.75.
    #[test]
    fn an_l_shaped_polygon_excludes_its_larger_arm() {
        let l_shape = Polygon::new(
            ring(&[(0.0, 0.0), (4.0, 0.0), (4.0, 1.0), (1.0, 1.0), (1.0, 2.0), (0.0, 2.0), (0.0, 0.0)]),
            Vec::new(),
        );
        let inner = exclusion(geo::Geometry::Polygon(l_shape.clone())).expect("an L excludes an arm");
        assert!(inner.max().y <= 1.0 && inner.width() > 3.0, "{inner:?}");
        assert!(l_shape.contains(&inner.to_polygon()), "{inner:?}");
    }

    #[test]
    fn a_hole_is_left_out_of_the_exclusion() {
        let holed = Polygon::new(
            ring(&[(0.0, 0.0), (4.0, 0.0), (4.0, 4.0), (0.0, 4.0), (0.0, 0.0)]),
            vec![ring(&[(1.5, 1.5), (2.5, 1.5), (2.5, 2.5), (1.5, 2.5), (1.5, 1.5)])],
        );
        let inner = exclusion(geo::Geometry::Polygon(holed.clone())).expect("a holed square excludes part of its inside");
        assert!(holed.contains(&inner.to_polygon()), "{inner:?}");
    }

    /// `ST_MakeValid` reads a self-crossing ring and overlapping parts by their
    /// noded linework, which can leave out an area a part encloses.
    #[test]
    fn a_self_crossing_polygon_or_overlapping_parts_give_no_exclusion() {
        let bowtie = Polygon::new(ring(&[(0.0, 0.0), (2.0, 2.0), (2.0, 0.0), (0.0, 2.0), (0.0, 0.0)]), Vec::new());
        assert_eq!(exclusion(geo::Geometry::Polygon(bowtie)), None);
        let overlapping = MultiPolygon::new(vec![square(0.0, 0.0, 2.0), square(1.0, 1.0, 2.0)]);
        assert_eq!(exclusion(geo::Geometry::MultiPolygon(overlapping)), None);
    }

    /// Nine tiles with columns and rows cut at 14.00, 14.01, 14.03 and 14.04
    /// and at 46.00, 46.01, 46.03 and 46.04 share their edges. The repair
    /// merges the shared edges and drops the centre tile, so the store reads
    /// both Point(14.02 46.02) and Point(14.0105 46.02) as disjoint from the
    /// tiling, and no box may leave either out.
    #[test]
    fn tiles_sharing_their_edges_give_no_exclusion() {
        let columns = [14.00, 14.01, 14.03, 14.04];
        let rows = [46.00, 46.01, 46.03, 46.04];
        let tiles = columns
            .windows(2)
            .flat_map(|west_east| {
                rows.windows(2).map(move |south_north| {
                    Polygon::new(
                        ring(&[
                            (west_east[0], south_north[0]),
                            (west_east[1], south_north[0]),
                            (west_east[1], south_north[1]),
                            (west_east[0], south_north[1]),
                            (west_east[0], south_north[0]),
                        ]),
                        Vec::new(),
                    )
                })
            })
            .collect();
        let tiling = geo::Geometry::MultiPolygon(MultiPolygon::new(tiles));
        assert_eq!(ReachRegion::of(&GeoRel::Disjoint, &PlanarGeometry::from(tiling)), ReachRegion::Whole);
    }

    #[test]
    fn the_largest_box_of_apart_parts_is_the_exclusion() {
        let parts = MultiPolygon::new(vec![square(0.0, 0.0, 1.0), square(10.0, 10.0, 3.0)]);
        let inner = exclusion(geo::Geometry::MultiPolygon(parts)).expect("apart parts exclude their insides");
        assert!(inner.min().x > 10.0 && inner.max().x < 13.0, "{inner:?}");
    }
}
