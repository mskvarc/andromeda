//! The part of a geo-query's reach that a page sorted nearest an `orderFrom`
//! position first reads its matches from, once it is narrowed to a horizon
//! around that position (clauses 4.10 and 4.23.1).
//!
//! A geometry such a page needs meets the geo-query's relation and has a
//! point within the horizon, so its box meets the rectangle the relation's
//! reach lies in and the rectangle the horizon's region lies in. Where the
//! geo-query's reference lies away from the position, the two rectangles meet
//! in a band across the reach, and the geometries the page needs lie in the
//! lens where the two regions themselves meet. The band is cut into a grid of
//! cells, and a cell is kept unless every point of it lies beyond the horizon
//! from the position, or, for `near` around a point with a `maxDistance`,
//! farther than that distance from the point. Both are judged by a lower
//! bound of distance ([`distance_floor`]) that holds on the sphere the
//! ordering measures on and on the spheroid `near` is measured on, taken over
//! the cell widened by the reach tolerance, the most a stored box may fall
//! short of its geometry.
//!
//! Every box a needed geometry has meets one of the lens's rectangles:
//!
//! 1. On each axis the box's interval meets the intervals of both rectangles,
//!    which meet each other, and intervals that meet pairwise share a point,
//!    so the box meets the band.
//! 2. A point is its own box. It lies in a cell of the band within the
//!    horizon and, for `near`, within the distance of the reference, so
//!    neither bound of that cell exceeds its limit and the cell is kept.
//! 3. A box meeting no kept cell meets the band in dropped cells alone. One
//!    that leaves the band crosses its edge beside a dropped cell, and every
//!    stretch of edge beside a dropped cell is kept as a thin rectangle.
//! 4. One inside the band holds a point within the reach tolerance of the
//!    geometry's point within the horizon, so in a dropped cell not beyond
//!    the horizon, one only out of reach. For `near` it holds another within
//!    the tolerance of the geometry's point within the distance, so in a
//!    cell beyond the horizon. Between the two it crosses an edge between a
//!    cell beyond the horizon and a dropped cell that is not, and each such
//!    edge is kept as a thin rectangle too. With no distance to judge, every
//!    dropped cell lies beyond the horizon and no geometry inside the band
//!    that meets no kept cell is needed.
//!
//! The rectangles number at most fourteen: one per row of cells, from its
//! first kept cell to its last, the four edges of the band and the six lines
//! between the cells. A position that is not one point, a horizon or a reach
//! held by more than one rectangle, as across the antimeridian, or by one that
//! spans every longitude, as when a pole is within reach, and rectangles that
//! do not meet, cut no lens: the reader keeps the two rectangles' own tests.

use crate::{
    cover_budget::padded,
    distance_floor::distance_floor,
    distance_horizon::DistanceHorizon,
    geo_rel::GeoRel,
    planar::PlanarGeometry,
    reach_region::ReachRegion,
    reference_cover::near_cover,
};
use geo::{Coord, Geometry, Rect};

/// How many cells each side of the band is cut into.
const CELLS_PER_SIDE: u32 = 4;

/// What a cell of the band may hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cell {
    /// A point of it may lie within the horizon and within the reach.
    Kept,
    /// Every point of it lies beyond the horizon.
    BeyondHorizon,
    /// Every point of it lies farther than the `maxDistance` from the
    /// reference, though a point of it may lie within the horizon.
    OutOfReach,
}

impl Cell {
    /// Whether no point of the cell lies within both the horizon and the
    /// reach.
    fn is_dropped(self) -> bool {
        self != Cell::Kept
    }

    /// Whether one of the two cells lies beyond the horizon and the other only
    /// out of reach, so a needed geometry's box may cross the edge between
    /// them.
    const fn is_crossed_to(self, other: Cell) -> bool {
        matches!((self, other), (Cell::BeyondHorizon, Cell::OutOfReach) | (Cell::OutOfReach, Cell::BeyondHorizon))
    }
}

/// The limits a cell is judged against.
struct LensLimits {
    /// The `orderFrom` position.
    origin: Coord<f64>,
    /// The horizon around it, in metres.
    horizon: f64,
    /// The reference point of a `near` and its `maxDistance` in metres, or
    /// `None` when the relation judges no distance from a point.
    reach: Option<(Coord<f64>, f64)>,
}

impl LensLimits {
    /// What `cell` may hold.
    fn judge(&self, cell: Rect<f64>) -> Cell {
        let widened = widened(cell);
        if distance_floor(self.origin, widened) > self.horizon {
            Cell::BeyondHorizon
        } else if self.reach.is_some_and(|(centre, metres)| distance_floor(centre, widened) > metres) {
            Cell::OutOfReach
        } else {
            Cell::Kept
        }
    }
}

/// The band cut into cells.
struct CutBand {
    /// The longitudes of the meridians between and around the columns of
    /// cells, west to east, [`CELLS_PER_SIDE`] and one of them.
    meridians: Vec<f64>,
    /// The latitudes of the parallels between and around the rows of cells,
    /// south to north, [`CELLS_PER_SIDE`] and one of them.
    parallels: Vec<f64>,
    /// What each cell may hold, row by row from the south, each row west to
    /// east.
    cells: Vec<Vec<Cell>>,
}

/// The rectangles a needed geometry's box meets one of.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct HorizonLens {
    /// The kept cells, a row's from its first to its last, rows with the same
    /// span merged.
    kept: Vec<Rect<f64>>,
    /// Thin rectangles along the edges a needed box that meets no kept cell
    /// crosses.
    crossings: Vec<Rect<f64>>,
}

impl HorizonLens {
    /// The lens of the geometries that meet `georel` against `reference` and
    /// have a point within `horizon` of `origin`, or `None` where no lens is
    /// cut.
    pub(crate) fn of(georel: &GeoRel, reference: &PlanarGeometry, origin: &PlanarGeometry, horizon: DistanceHorizon) -> Option<HorizonLens> {
        let position = sole_position(origin)?;
        let around = sole_rect(near_cover(origin, horizon.metres()).rects())?;
        let reached = match ReachRegion::of(georel, reference) {
            ReachRegion::Cover(cover) => sole_rect(cover.rects())?,
            ReachRegion::Whole | ReachRegion::Outside(_) => return None,
        };
        let limits = LensLimits {
            origin: position,
            horizon: horizon.metres(),
            reach: near_point(georel, reference),
        };
        let band = CutBand::of(meet(around, reached)?, &limits);
        Some(HorizonLens {
            kept: band.kept(),
            crossings: band.crossings(),
        })
    }

    /// Every rectangle of the lens, the kept cells first.
    pub(crate) fn rects(self) -> Vec<Rect<f64>> {
        self.kept.into_iter().chain(self.crossings).collect()
    }
}

impl CutBand {
    /// `band` cut into [`CELLS_PER_SIDE`] by [`CELLS_PER_SIDE`] cells, each
    /// judged against `limits`.
    fn of(band: Rect<f64>, limits: &LensLimits) -> CutBand {
        let meridians = steps(band.min().x, band.max().x);
        let parallels = steps(band.min().y, band.max().y);
        let cells = spans(&parallels)
            .map(|(south, north)| {
                spans(&meridians)
                    .map(|(west, east)| limits.judge(Rect::new(Coord { x: west, y: south }, Coord { x: east, y: north })))
                    .collect()
            })
            .collect();
        CutBand { meridians, parallels, cells }
    }

    /// Per row, the span from its first kept cell to its last, rows of the
    /// same span merged with the row south of them.
    fn kept(&self) -> Vec<Rect<f64>> {
        let rows = self.cells.iter().zip(spans(&self.parallels)).filter_map(|(row, latitudes)| {
            let first = row.iter().position(|cell| *cell == Cell::Kept)?;
            let last = row.iter().rposition(|cell| *cell == Cell::Kept)?;
            Some(((first, last), latitudes))
        });
        let mut merged: Vec<((usize, usize), (f64, f64))> = Vec::new();
        for (columns, (south, north)) in rows {
            match merged.last_mut() {
                Some((below, latitudes)) if *below == columns && latitudes.1.total_cmp(&south).is_eq() => latitudes.1 = north,
                Some(_) | None => merged.push((columns, (south, north))),
            }
        }
        merged
            .into_iter()
            .filter_map(|((first, last), (south, north))| {
                let west = *self.meridians.get(first)?;
                let east = *self.meridians.get(last + 1)?;
                Some(Rect::new(Coord { x: west, y: south }, Coord { x: east, y: north }))
            })
            .collect()
    }

    /// The thin rectangles along the band's edges beside dropped cells, and
    /// along the edges between a cell beyond the horizon and one only out of
    /// reach.
    fn crossings(&self) -> Vec<Rect<f64>> {
        let (Some(southern), Some(northern)) = (self.cells.first(), self.cells.last()) else {
            return Vec::new();
        };
        let (Some(&south), Some(&north), Some(&west), Some(&east)) =
            (self.parallels.first(), self.parallels.last(), self.meridians.first(), self.meridians.last())
        else {
            return Vec::new();
        };
        let edges = [
            along_parallel(south, self.dropped_columns(southern)),
            along_parallel(north, self.dropped_columns(northern)),
            along_meridian(west, self.dropped_rows(<[Cell]>::first)),
            along_meridian(east, self.dropped_rows(<[Cell]>::last)),
        ];
        let between_columns = self
            .meridians
            .iter()
            .skip(1)
            .take(self.meridians.len().saturating_sub(2))
            .enumerate()
            .map(|(west_of, &longitude)| {
                let crossed = self
                    .cells
                    .iter()
                    .zip(spans(&self.parallels))
                    .filter(|(row, _)| crossed_between(row.get(west_of), row.get(west_of + 1)))
                    .map(|(_, latitudes)| latitudes);
                along_meridian(longitude, crossed)
            });
        let between_rows = self
            .cells
            .iter()
            .zip(self.cells.iter().skip(1))
            .zip(self.parallels.iter().skip(1))
            .map(|((below, above), &latitude)| {
                let crossed = spans(&self.meridians)
                    .zip(below.iter().zip(above))
                    .filter(|(_, (south_of, north_of))| south_of.is_crossed_to(**north_of))
                    .map(|(longitudes, _)| longitudes);
                along_parallel(latitude, crossed)
            });
        edges.into_iter().chain(between_columns).chain(between_rows).flatten().collect()
    }

    /// The longitudes of the dropped cells of `row`.
    fn dropped_columns<'b>(&'b self, row: &'b [Cell]) -> impl Iterator<Item = (f64, f64)> + 'b {
        spans(&self.meridians)
            .zip(row.iter().copied())
            .filter(|(_, cell)| cell.is_dropped())
            .map(|(longitudes, _)| longitudes)
    }

    /// The latitudes of the rows whose cell `edge` picks is dropped.
    fn dropped_rows(&self, edge: fn(&[Cell]) -> Option<&Cell>) -> impl Iterator<Item = (f64, f64)> + '_ {
        self.cells
            .iter()
            .zip(spans(&self.parallels))
            .filter(move |(row, _)| edge(row).is_some_and(|cell| cell.is_dropped()))
            .map(|(_, latitudes)| latitudes)
    }
}

/// Whether the edge between two neighbouring cells may be crossed by a needed
/// box: one lies beyond the horizon and the other only out of reach.
fn crossed_between(first: Option<&Cell>, second: Option<&Cell>) -> bool {
    first.zip(second).is_some_and(|(first, second)| first.is_crossed_to(*second))
}

/// `low` to `high` in [`CELLS_PER_SIDE`] equal steps, both ends exact.
fn steps(low: f64, high: f64) -> Vec<f64> {
    (0..=CELLS_PER_SIDE)
        .map(|step| {
            if step == CELLS_PER_SIDE {
                high
            } else {
                low + (high - low) * f64::from(step) / f64::from(CELLS_PER_SIDE)
            }
        })
        .collect()
}

/// The consecutive pairs of `bounds`, each a cell's two sides.
fn spans(bounds: &[f64]) -> impl Iterator<Item = (f64, f64)> + '_ {
    bounds.iter().copied().zip(bounds.iter().copied().skip(1))
}

/// The thin rectangle along the parallel at `latitude` from the westmost of
/// `spans` to the eastmost, pushed out by the reach tolerance; `None` for no
/// span.
fn along_parallel(latitude: f64, spans: impl IntoIterator<Item = (f64, f64)>) -> Option<Rect<f64>> {
    hull(spans).map(|(west, east)| padded(Rect::new(Coord { x: west, y: latitude }, Coord { x: east, y: latitude })))
}

/// The thin rectangle along the meridian at `longitude` from the southmost of
/// `spans` to the northmost, pushed out by the reach tolerance; `None` for no
/// span.
fn along_meridian(longitude: f64, spans: impl IntoIterator<Item = (f64, f64)>) -> Option<Rect<f64>> {
    hull(spans).map(|(south, north)| padded(Rect::new(Coord { x: longitude, y: south }, Coord { x: longitude, y: north })))
}

/// The least start and the greatest end of `spans`.
fn hull(spans: impl IntoIterator<Item = (f64, f64)>) -> Option<(f64, f64)> {
    spans
        .into_iter()
        .reduce(|(start, end), (next_start, next_end)| (start.min(next_start), end.max(next_end)))
}

/// `cell` pushed out by the reach tolerance, its latitudes kept to the globe.
fn widened(cell: Rect<f64>) -> Rect<f64> {
    let padded = padded(cell);
    Rect::new(
        Coord {
            x: padded.min().x.max(-180.0),
            y: padded.min().y.max(-90.0),
        },
        Coord {
            x: padded.max().x.min(180.0),
            y: padded.max().y.min(90.0),
        },
    )
}

/// The rectangle two rectangles share, `None` when they share no point.
fn meet(first: Rect<f64>, second: Rect<f64>) -> Option<Rect<f64>> {
    let west = first.min().x.max(second.min().x);
    let south = first.min().y.max(second.min().y);
    let east = first.max().x.min(second.max().x);
    let north = first.max().y.min(second.max().y);
    (west <= east && south <= north).then(|| Rect::new(Coord { x: west, y: south }, Coord { x: east, y: north }))
}

/// The one rectangle of `rects`, unless they number another count or it
/// spans every longitude.
fn sole_rect(rects: &[Rect<f64>]) -> Option<Rect<f64>> {
    match rects {
        [rect] if rect.width() < 360.0 => Some(*rect),
        [] | [_, ..] => None,
    }
}

/// The position of a geometry that is one point.
const fn sole_position(geometry: &PlanarGeometry) -> Option<Coord<f64>> {
    if let Geometry::Point(point) = geometry.as_geo() {
        Some(point.0)
    } else {
        None
    }
}

/// The point a `near` with a `maxDistance` is measured from and that
/// distance in metres, `None` for another relation or a reference that is
/// not one point.
fn near_point(georel: &GeoRel, reference: &PlanarGeometry) -> Option<(Coord<f64>, f64)> {
    match georel {
        GeoRel::Near {
            max_distance: Some(max_distance),
            ..
        } => sole_position(reference).map(|centre| (centre, max_distance.metres())),
        GeoRel::Near { max_distance: None, .. }
        | GeoRel::Within
        | GeoRel::Contains
        | GeoRel::Intersects
        | GeoRel::Disjoint
        | GeoRel::Equals
        | GeoRel::Overlaps => None,
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        distance_horizon::DistanceHorizon,
        geo_rel::GeoRel,
        great_circle_reach::REACH_TOLERANCE_DEGREES,
        horizon_lens::{HorizonLens, meet},
        planar::PlanarGeometry,
        positive_distance::PositiveDistance,
        reference_cover::near_cover,
    };
    use geo::{Coord, Destination, Distance, Geodesic, Geometry, Haversine, Intersects, LineString, Point, Polygon, Rect};
    use pretty_assertions::assert_eq;
    use proptest::prelude::*;
    use std::str::FromStr;

    fn near(metres: f64) -> GeoRel {
        GeoRel::Near {
            max_distance: Some(PositiveDistance::from_str(&format!("{metres}")).expect("positive distance")),
            min_distance: None,
        }
    }

    fn point(at: Point<f64>) -> PlanarGeometry {
        PlanarGeometry::from(Geometry::Point(at))
    }

    fn horizon(metres: f64) -> DistanceHorizon {
        DistanceHorizon::try_from(metres).expect("a horizon")
    }

    /// The lens of the points within `metres` of `centre` on the spheroid and
    /// within `within` of `origin` on the sphere.
    fn lens(origin: Point<f64>, within: f64, centre: Point<f64>, metres: f64) -> Option<HorizonLens> {
        HorizonLens::of(&near(metres), &point(centre), &point(origin), horizon(within))
    }

    /// Whether one of `rects` holds `position`.
    fn held(rects: &[Rect<f64>], position: Coord<f64>) -> bool {
        rects
            .iter()
            .any(|rect| rect.min().x <= position.x && position.x <= rect.max().x && rect.min().y <= position.y && position.y <= rect.max().y)
    }

    /// The points within `within` of `origin` on the sphere and within
    /// `metres` of `centre` on the spheroid, sampled from both discs at every
    /// fifth degree of bearing and up to their rims.
    fn lens_points(origin: Point<f64>, within: f64, centre: Point<f64>, metres: f64) -> Vec<Coord<f64>> {
        let reaches = [0.0, 0.3, 0.6, 0.9, 0.99, 1.0];
        let bearings = (0..72_u32).map(|step| f64::from(step) * 5.0);
        let from_origin = bearings
            .clone()
            .flat_map(|bearing| reaches.map(|reach| Haversine.destination(origin, bearing, within * reach)));
        let from_centre = bearings.flat_map(|bearing| reaches.map(|reach| Geodesic.destination(centre, bearing, metres * reach)));
        from_origin
            .chain(from_centre)
            .filter(|reached| Haversine.distance(origin, *reached) <= within && Geodesic.distance(centre, *reached) <= metres)
            .map(|reached| reached.0)
            .collect()
    }

    #[test]
    fn every_point_within_the_horizon_and_the_circle_lies_in_a_kept_cell_over_a_sweep() {
        let mut cut = 0_u32;
        for latitude in [-60.0, 0.0, 46.05, 70.0] {
            for longitude in [-120.0, 14.5] {
                let origin = Point::new(longitude, latitude);
                for within in [50.0, 812.5, 5_600.0] {
                    for bearing in [0.0, 45.0, 90.0, 135.0, 180.0, 225.0, 270.0, 315.0] {
                        for (apart, radius) in [(0.6, 0.5), (1.3, 0.4), (1.0, 0.25)] {
                            let centre = Haversine.destination(origin, bearing, within * apart);
                            let Some(cells) = lens(origin, within, centre, within * radius) else {
                                continue;
                            };
                            cut += 1;
                            assert!(cells.kept.len() + cells.crossings.len() <= 14, "{cells:?}");
                            for position in lens_points(origin, within, centre, within * radius) {
                                assert!(
                                    held(&cells.kept, position),
                                    "{position:?} within {within} m of {origin:?} and {} m of {centre:?} escapes {cells:?}",
                                    within * radius
                                );
                            }
                        }
                    }
                }
            }
        }
        assert_eq!(cut, 4 * 2 * 3 * 8 * 3);
    }

    /// The 2 km circle stands 7 km east of the position and the horizon
    /// reaches 5.4 km, so the reach's box meets the horizon's in a band 4 km
    /// tall across it, while the lens is about 2 km tall: the western cells
    /// of the northern and southern rows, more than 2 km from the circle's
    /// centre, are dropped, a quarter of the band.
    #[test]
    fn a_circle_away_from_the_position_keeps_less_than_the_band() {
        let origin = Point::new(14.5, 46.05);
        let centre = Haversine.destination(origin, 90.0, 7_000.0);
        let cells = lens(origin, 5_400.0, centre, 2_000.0).expect("a lens");
        let band = near_cover(&point(origin), 5_400.0)
            .rects()
            .iter()
            .zip(near_cover(&point(centre), 2_000.0).rects())
            .find_map(|(around, reached)| meet(*around, *reached))
            .expect("the rectangles meet");
        let kept_area: f64 = cells.kept.iter().map(|rect| rect.width() * rect.height()).sum();
        assert!(kept_area < 0.8 * band.width() * band.height(), "{cells:?} in {band:?}");
        assert!(!cells.crossings.is_empty(), "{cells:?}");
        assert!(cells.kept.len() <= 4, "{cells:?}");
    }

    /// An area relation judges no distance, so every dropped cell lies
    /// beyond the horizon and only the band's edges are crossed.
    #[test]
    fn an_area_relation_keeps_the_cells_within_the_horizon_and_crosses_only_the_band_edges() {
        let origin = Point::new(14.5, 46.05);
        let square = PlanarGeometry::from(Geometry::Polygon(Polygon::new(
            LineString::from(vec![(14.52, 46.0), (14.6, 46.0), (14.6, 46.1), (14.52, 46.1), (14.52, 46.0)]),
            Vec::new(),
        )));
        let cells = HorizonLens::of(&GeoRel::Within, &square, &point(origin), horizon(3_000.0)).expect("a lens");
        assert!(cells.crossings.len() <= 4, "{cells:?}");
        let inside = Haversine.destination(origin, 90.0, 2_900.0);
        assert!(held(&cells.kept, inside.0), "{cells:?}");
    }

    /// A line 1.1 km north of the position's parallel from 5.05 km east of it,
    /// 5.17 km away, to 5.45 km east, 1.89 km from a 2 km circle's centre 7 km
    /// east: within the horizons of 5.17 to 5.30 km a page of the circle's
    /// nearest matches reads, its box meets no kept cell of the thin lens and
    /// meets the band only in the northern row, which it leaves across the
    /// band's eastern edge.
    #[test]
    fn a_line_from_the_horizon_into_the_circle_meets_a_crossing_alone() {
        let origin = Point::new(14.5, 46.05);
        let centre = Point::new(14.5906, 46.05);
        let line = Rect::new(
            (14.565_437_595_741_852, 46.059_892_524_000_965),
            (14.570_620_771_642_197, 46.059_892_524_000_965),
        );
        assert!(Haversine.distance(origin, Point(line.min())) <= 5_168.0);
        assert!(Geodesic.distance(centre, Point(line.max())) <= 2_000.0);
        for within in [5_168.0, 5_195.0, 5_218.0, 5_246.0, 5_302.0] {
            let cells = lens(origin, within, centre, 2_000.0).expect("a lens");
            assert!(!cells.kept.iter().any(|rect| rect.intersects(&line)), "{within}: {cells:?}");
            assert!(cells.crossings.iter().any(|rect| rect.intersects(&line)), "{within}: {cells:?}");
        }
    }

    #[test]
    fn a_horizon_across_the_antimeridian_or_reaching_a_pole_cuts_no_lens() {
        assert_eq!(lens(Point::new(179.999, 0.0), 400.0, Point::new(179.998, 0.0), 300.0), None);
        assert_eq!(lens(Point::new(0.0, 89.9), 25_000.0, Point::new(0.0, 89.8), 2_000.0), None);
    }

    #[test]
    fn a_circle_across_the_antimeridian_cuts_no_lens() {
        assert_eq!(lens(Point::new(179.99, -17.0), 2_000.0, Point::new(179.9999, -17.0), 300.0), None);
    }

    #[test]
    fn a_position_that_is_no_point_a_relation_bounded_by_strips_or_rectangles_apart_cut_no_lens() {
        let line = PlanarGeometry::from(Geometry::LineString(LineString::from(vec![(14.5, 46.05), (14.51, 46.05)])));
        let centre = point(Point::new(14.5, 46.06));
        assert_eq!(HorizonLens::of(&near(500.0), &centre, &line, horizon(1_000.0)), None);
        let square = PlanarGeometry::from(Geometry::Polygon(Polygon::new(
            LineString::from(vec![(14.0, 46.0), (15.0, 46.0), (15.0, 47.0), (14.0, 47.0), (14.0, 46.0)]),
            Vec::new(),
        )));
        assert_eq!(
            HorizonLens::of(&GeoRel::Disjoint, &square, &point(Point::new(14.5, 46.05)), horizon(1_000.0)),
            None
        );
        assert_eq!(lens(Point::new(14.5, 46.05), 1_000.0, Point::new(14.6, 46.05), 500.0), None);
    }

    /// A position and a horizon, a circle at a bearing and a separation from
    /// it in horizons, and its distance.
    fn position_and_circle() -> impl Strategy<Value = (Point<f64>, f64, Point<f64>, f64)> {
        (
            -170.0..170.0_f64,
            -75.0..75.0_f64,
            10.0..30_000.0_f64,
            0.0..360.0_f64,
            0.0..2.2_f64,
            0.05..1.5_f64,
        )
            .prop_map(|(longitude, latitude, within, bearing, apart, radius)| {
                let origin = Point::new(longitude, latitude);
                (origin, within, Haversine.destination(origin, bearing, within * apart), within * radius)
            })
    }

    proptest! {
        #[test]
        fn a_random_point_within_the_horizon_and_the_circle_lies_in_a_kept_cell(
            (origin, within, centre, metres) in position_and_circle(),
            bearing in 0.0..360.0_f64,
            reach in 0.0..=1.0_f64,
        ) {
            let reached = Haversine.destination(origin, bearing, within * reach);
            if let Some(cells) = lens(origin, within, centre, metres) && Geodesic.distance(centre, reached) <= metres {
                prop_assert!(held(&cells.kept, reached.0), "{reached:?} escapes {cells:?}");
            }
        }

        /// A geometry with a point within the horizon and another within the
        /// circle has a box holding both, short of each by up to the reach
        /// tolerance, and that box meets a rectangle of the lens.
        #[test]
        fn a_box_holding_a_point_within_the_horizon_and_one_within_the_circle_meets_the_lens(
            (origin, within, centre, metres) in position_and_circle(),
            (horizon_bearing, horizon_reach) in (0.0..360.0_f64, 0.0..=1.0_f64),
            (circle_bearing, circle_reach) in (0.0..360.0_f64, 0.0..=1.0_f64),
            (short_x, short_y) in (-1.0..=1.0_f64, -1.0..=1.0_f64),
            (wider_x, wider_y) in (0.0..0.01_f64, 0.0..0.01_f64),
        ) {
            let Some(cells) = lens(origin, within, centre, metres) else {
                return Ok(());
            };
            let near_origin = Haversine.destination(origin, horizon_bearing, within * horizon_reach).0;
            let near_centre = Geodesic.destination(centre, circle_bearing, metres * circle_reach).0;
            let short = Coord { x: short_x * REACH_TOLERANCE_DEGREES, y: short_y * REACH_TOLERANCE_DEGREES };
            let held_box = Rect::new(near_origin + short, near_centre);
            let stored = Rect::new(
                (held_box.min().x - wider_x, held_box.min().y - wider_y),
                (held_box.max().x, held_box.max().y),
            );
            let rects: Vec<Rect<f64>> = cells.kept.iter().chain(&cells.crossings).copied().collect();
            prop_assert!(rects.iter().any(|rect| rect.intersects(&stored)), "{stored:?} meets none of {rects:?}");
        }
    }
}
