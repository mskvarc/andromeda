//! A lattice reading of `ST_MakeValid`'s linework repair, for polygon parts
//! whose rings run along the lines of an integer grid, against which the
//! region a reference reaches is checked.
//!
//! The repair nodes the edges of every ring into one set of unit edges, then
//! builds the area those edges enclose, toggles it into what it keeps and
//! takes the area's boundary out of the edges, until the edges enclose
//! nothing; the edges left are kept as lines. A cell lies in the built area
//! when an odd number of the edges' connected components enclose it.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// A point of the lattice.
type Node = (i32, i32);

/// A unit edge between two neighbouring points of the lattice, its lower end
/// first.
type UnitEdge = (Node, Node);

/// A unit cell, named by its south-west corner.
type Cell = (i32, i32);

/// What the repair keeps of a set of rings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Repaired {
    /// The cells of the areas it keeps.
    pub(crate) cells: BTreeSet<Cell>,
    /// The unit edges it keeps as lines, bounding no area it keeps.
    pub(crate) lines: BTreeSet<UnitEdge>,
}

/// The ring around the cells from `(west, south)` to `(east, north)`.
pub(crate) fn rect_ring(west: i32, south: i32, east: i32, north: i32) -> Vec<Node> {
    vec![(west, south), (east, south), (east, north), (west, north), (west, south)]
}

/// The repair of `rings`, every position of which lies in `[0, size]` on
/// both axes.
pub(crate) fn repaired(rings: &[Vec<Node>], size: i32) -> Repaired {
    let mut cut: BTreeSet<UnitEdge> = rings.iter().flat_map(|ring| ring_edges(ring)).collect();
    let mut cells = BTreeSet::new();
    while !cut.is_empty() {
        let built = built_area(&cut, size);
        if built.is_empty() {
            break;
        }
        cells = cells.symmetric_difference(&built).copied().collect();
        let walls = boundary(&built);
        cut.retain(|edge| !walls.contains(edge));
    }
    Repaired { cells, lines: cut }
}

/// The unit edges along a ring of axis-parallel edges.
fn ring_edges(ring: &[Node]) -> BTreeSet<UnitEdge> {
    ring.iter()
        .zip(ring.iter().skip(1))
        .flat_map(|(start, end)| {
            let (west, east) = (start.0.min(end.0), start.0.max(end.0));
            let (south, north) = (start.1.min(end.1), start.1.max(end.1));
            let across = (west..east).map(move |x| ((x, south), (x + 1, south)));
            let along = (south..north).map(move |y| ((west, y), (west, y + 1)));
            across.chain(along).collect::<Vec<_>>()
        })
        .collect()
}

/// The cells an odd number of the connected components of `edges` enclose.
fn built_area(edges: &BTreeSet<UnitEdge>, size: i32) -> BTreeSet<Cell> {
    let mut counts: BTreeMap<Cell, u32> = BTreeMap::new();
    for component in components(edges) {
        for cell in enclosed(&component, size) {
            *counts.entry(cell).or_default() += 1;
        }
    }
    counts.into_iter().filter(|(_, count)| count % 2 == 1).map(|(cell, _)| cell).collect()
}

/// The sets of edges joined to one another through shared ends.
fn components(edges: &BTreeSet<UnitEdge>) -> Vec<BTreeSet<UnitEdge>> {
    let mut at: BTreeMap<Node, Vec<UnitEdge>> = BTreeMap::new();
    for edge in edges {
        at.entry(edge.0).or_default().push(*edge);
        at.entry(edge.1).or_default().push(*edge);
    }
    let mut seen: BTreeSet<UnitEdge> = BTreeSet::new();
    let mut found = Vec::new();
    for edge in edges {
        if !seen.insert(*edge) {
            continue;
        }
        let mut component = BTreeSet::new();
        let mut queue = VecDeque::from([*edge]);
        while let Some(current) = queue.pop_front() {
            component.insert(current);
            for end in [current.0, current.1] {
                for next in at.get(&end).into_iter().flatten() {
                    if seen.insert(*next) {
                        queue.push_back(*next);
                    }
                }
            }
        }
        found.push(component);
    }
    found
}

/// The cells of `[0, size)` on both axes that no path between cells from
/// outside the lattice reaches without crossing one of `edges`.
fn enclosed(edges: &BTreeSet<UnitEdge>, size: i32) -> BTreeSet<Cell> {
    let mut outside = BTreeSet::from([(-1, -1)]);
    let mut queue = VecDeque::from([(-1, -1)]);
    while let Some((x, y)) = queue.pop_front() {
        let steps = [
            ((x + 1, y), ((x + 1, y), (x + 1, y + 1))),
            ((x - 1, y), ((x, y), (x, y + 1))),
            ((x, y + 1), ((x, y + 1), (x + 1, y + 1))),
            ((x, y - 1), ((x, y), (x + 1, y))),
        ];
        for (next, wall) in steps {
            let on_lattice = (-1..=size).contains(&next.0) && (-1..=size).contains(&next.1);
            if on_lattice && !edges.contains(&wall) && outside.insert(next) {
                queue.push_back(next);
            }
        }
    }
    (0..size)
        .flat_map(|x| (0..size).map(move |y| (x, y)))
        .filter(|cell| !outside.contains(cell))
        .collect()
}

/// The unit edges between a cell of `cells` and a cell outside it.
fn boundary(cells: &BTreeSet<Cell>) -> BTreeSet<UnitEdge> {
    cells
        .iter()
        .flat_map(|&(x, y)| {
            [
                (((x + 1, y), (x + 1, y + 1)), (x + 1, y)),
                (((x, y), (x, y + 1)), (x - 1, y)),
                (((x, y + 1), (x + 1, y + 1)), (x, y + 1)),
                (((x, y), (x + 1, y)), (x, y - 1)),
            ]
        })
        .filter(|(_, neighbour)| !cells.contains(neighbour))
        .map(|(wall, _)| wall)
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::{
        geo_rel::GeoRel,
        linework_lattice::{Cell, Repaired, UnitEdge, rect_ring, repaired},
        planar::PlanarGeometry,
        positive_distance::PositiveDistance,
        reach_region::ReachRegion,
    };
    use geo::{Coord, LineString, MultiPolygon, Polygon, Rect};
    use proptest::{collection::vec, prelude::*, sample::subsequence};
    use std::str::FromStr;

    /// The lattice cells are 0.01 degrees on a side, from (14, 46).
    fn degrees(node: (i32, i32)) -> Coord<f64> {
        Coord {
            x: 14.0 + f64::from(node.0) * 0.01,
            y: 46.0 + f64::from(node.1) * 0.01,
        }
    }

    fn reference(rects: &[(i32, i32, i32, i32)]) -> PlanarGeometry {
        let parts = rects
            .iter()
            .map(|&(west, south, east, north)| {
                Polygon::new(
                    LineString::from(rect_ring(west, south, east, north).into_iter().map(degrees).collect::<Vec<_>>()),
                    Vec::new(),
                )
            })
            .collect();
        PlanarGeometry::from(geo::Geometry::MultiPolygon(MultiPolygon::new(parts)))
    }

    fn lattice_repair(rects: &[(i32, i32, i32, i32)], size: i32) -> Repaired {
        let rings: Vec<Vec<(i32, i32)>> = rects.iter().map(|&(west, south, east, north)| rect_ring(west, south, east, north)).collect();
        repaired(&rings, size)
    }

    fn held(rects: &[Rect<f64>], position: Coord<f64>) -> bool {
        rects
            .iter()
            .any(|rect| rect.min().x <= position.x && position.x <= rect.max().x && rect.min().y <= position.y && position.y <= rect.max().y)
    }

    /// Whether the closed box from `low` to `high` shares a point with the
    /// inside of `exclusion`: a cell the repair leaves out that does holds a
    /// point disjoint from the reference that the exclusion drops.
    fn enters(exclusion: &Rect<f64>, low: Coord<f64>, high: Coord<f64>) -> bool {
        exclusion.min().x < high.x && low.x < exclusion.max().x && exclusion.min().y < high.y && low.y < exclusion.max().y
    }

    fn centre(cell: Cell) -> Coord<f64> {
        let low = degrees(cell);
        Coord {
            x: low.x + 0.005,
            y: low.y + 0.005,
        }
    }

    fn middle(edge: UnitEdge) -> Coord<f64> {
        let (start, end) = (degrees(edge.0), degrees(edge.1));
        Coord {
            x: f64::midpoint(start.x, end.x),
            y: f64::midpoint(start.y, end.y),
        }
    }

    fn near_100() -> GeoRel {
        GeoRel::Near {
            max_distance: Some(PositiveDistance::from_str("100").expect("positive distance")),
            min_distance: None,
        }
    }

    /// Columns and rows cut at 0, 1, 3 and 4 tile a square in nine parts
    /// whose centre part spans two cells each way; the repair merges the
    /// shared edges and keeps the outer ring alone.
    #[test]
    fn the_lattice_repair_drops_the_centre_of_a_tiling() {
        let cuts = [0, 1, 3, 4];
        let tiles: Vec<(i32, i32, i32, i32)> = cuts
            .windows(2)
            .flat_map(|columns| cuts.windows(2).map(move |rows| (columns[0], rows[0], columns[1], rows[1])))
            .collect();
        let cells = lattice_repair(&tiles, 4).cells;
        assert_eq!(cells.len(), 12);
        assert!([(1, 1), (1, 2), (2, 1), (2, 2)].iter().all(|cell| !cells.contains(cell)));
    }

    /// Of 24 unit tiles around a missing centre, the repair keeps the outer
    /// ring and the centre and drops the eight tiles beside the centre.
    #[test]
    fn the_lattice_repair_keeps_the_missing_tile_of_a_ring_of_tiles() {
        let tiles: Vec<(i32, i32, i32, i32)> = (0..5)
            .flat_map(|x| (0..5).map(move |y| (x, y)))
            .filter(|&tile| tile != (2, 2))
            .map(|(x, y)| (x, y, x + 1, y + 1))
            .collect();
        let cells = lattice_repair(&tiles, 5).cells;
        assert!(cells.contains(&(2, 2)));
        assert_eq!(cells.len(), 17);
    }

    /// The side of the lattice the random references lie on.
    const LATTICE: i32 = 12;

    /// Three to nine rectangles whose sides lie on five lines of the lattice
    /// each way, so their edges often share stretches.
    fn lattice_rects() -> impl Strategy<Value = Vec<(i32, i32, i32, i32)>> {
        let lines = || subsequence((0..=LATTICE).collect::<Vec<i32>>(), 5);
        (lines(), lines()).prop_flat_map(|(columns, rows)| {
            let side = (0..5_usize, 0..5_usize).prop_filter("a side spans a cell", |(start, end)| start != end);
            vec((side.clone(), side), 3..=9).prop_map(move |sides| {
                sides
                    .into_iter()
                    .map(|((x0, x1), (y0, y1))| (columns[x0.min(x1)], rows[y0.min(y1)], columns[x0.max(x1)], rows[y0.max(y1)]))
                    .collect()
            })
        })
    }

    /// Some of the 25 tiles between six lines of the lattice each way, which
    /// share their edges with the tiles beside them.
    fn tilings() -> impl Strategy<Value = Vec<(i32, i32, i32, i32)>> {
        let lines = || subsequence((0..=LATTICE).collect::<Vec<i32>>(), 6);
        (lines(), lines(), vec(any::<bool>(), 25)).prop_map(|(columns, rows, kept)| {
            columns
                .windows(2)
                .flat_map(|west_east| {
                    rows.windows(2)
                        .map(move |south_north| (west_east[0], south_north[0], west_east[1], south_north[1]))
                })
                .zip(kept)
                .filter_map(|(tile, kept)| kept.then_some(tile))
                .collect()
        })
    }

    proptest! {
        #[test]
        fn the_region_holds_whatever_the_linework_repair_keeps(rects in prop_oneof![lattice_rects(), tilings()]) {
            let reference = reference(&rects);
            let kept = lattice_repair(&rects, LATTICE);
            for georel in [GeoRel::Intersects, GeoRel::Within, near_100()] {
                let region = ReachRegion::of(&georel, &reference);
                let covered = region.rects().expect("a bounded region").to_vec();
                for cell in &kept.cells {
                    prop_assert!(held(&covered, centre(*cell)), "{georel}: {cell:?} of {rects:?} escapes {covered:?}");
                }
                for line in &kept.lines {
                    prop_assert!(held(&covered, middle(*line)), "{georel}: {line:?} of {rects:?} escapes {covered:?}");
                }
            }
            match ReachRegion::of(&GeoRel::Disjoint, &reference) {
                ReachRegion::Outside(exclusion) => {
                    let left = (0..LATTICE).flat_map(|x| (0..LATTICE).map(move |y| (x, y))).filter(|cell| !kept.cells.contains(cell));
                    for cell in left {
                        prop_assert!(!enters(&exclusion, degrees(cell), degrees((cell.0 + 1, cell.1 + 1))), "{cell:?} of {rects:?} in {exclusion:?}");
                    }
                }
                ReachRegion::Whole | ReachRegion::Cover(_) => {}
            }
        }
    }
}
