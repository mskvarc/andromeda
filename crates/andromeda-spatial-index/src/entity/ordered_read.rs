//! A partition's candidates in identifier order, from where a page starts.
//!
//! A geo page reads its candidates in identifier order (clause 5.5.9) and
//! stops once it is full, so the index hands it the first `chunk` of them past
//! the page's start, and whether more follow ([`CandidateExtent`]). An
//! identifier orders by the bytes of its spelling, as the store collates it.
//!
//! Two reads give the same answer at different costs. The sparse read
//! collects the R-tree's hits past the start and sorts them by identifier, 25
//! to 45 ns a hit. The dense read walks the identifier order from the start,
//! testing each entry's boxes against the reach, 1.2 to 4.4 ns an entry, and
//! stops past `chunk`. Walking `chunk × N / H` entries beats sorting `H` hits
//! once `H` passes about a quarter of `sqrt(chunk × N)`, `N` being the
//! partition's objects, so a partition reads sparse while its hits stay within
//! that and turns to the walk at the first hit past it. Among 80 000 points a
//! chunk of 404 turns at 1 422 hits: a 2 % square of 1 571 hits walks in 30 µs
//! against 51 µs sorted, and a viewport walks in 4 µs against 447 µs sorted.
//!
//! The dense read also tells how densely the candidates lie in identifier
//! order ([`CandidateDensity`]): it counts the entries it walks, and a chunk
//! that filled while at least two in three of them were candidates is dense.
//! A walk that ran out before the chunk filled named every candidate past
//! the start, and the sparse read and the named read walk nothing, so their
//! answers are sparse.
//!
//! A request that names its Entities is answered by no other, so only the
//! named ones are looked up, in order.

use crate::{
    entity::{entry::SpatialEntry, index::Admitted, reach::Reach},
    partitioned_rtree::{Indexed, id_order::KeptIdOrder, packed_rtree::PackedRTree},
};
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, identifier_spelling::IdentifierSpelling};
use andromeda_ngsi_ld_query::{cursor::PageCursor, geo::default_location_narrowing::CandidateExtent, page_window::PageStart, read_order::ReadOrder};
use rstar::{AABB, Envelope, RTreeObject};
use std::{cmp::Ordering, collections::HashSet, ops::Bound};

/// Where an ordered read starts in identifier order, and which way it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderedFrom<'a> {
    /// From the first identifier, ascending.
    First,
    /// Past this identifier, ascending.
    After(&'a Identifier),
    /// Before this identifier, descending.
    Before(&'a Identifier),
    /// From the last identifier, descending.
    Last,
}

impl<'a> OrderedFrom<'a> {
    /// Where a page starting at `start` reads its candidates from: an offset
    /// page from the first identifier, since the store skips the offset among
    /// the matches, and a cursor page from its cursor.
    #[must_use]
    pub const fn of(start: &'a PageStart) -> OrderedFrom<'a> {
        match start {
            PageStart::Offset(_) | PageStart::Cursor(None) => OrderedFrom::First,
            PageStart::Cursor(Some(PageCursor::After(boundary))) => OrderedFrom::After(boundary),
            PageStart::Cursor(Some(PageCursor::Before(boundary))) => OrderedFrom::Before(boundary),
            PageStart::Cursor(Some(PageCursor::End)) => OrderedFrom::Last,
        }
    }

    /// The order the read runs in.
    #[must_use]
    pub const fn read_order(self) -> ReadOrder {
        match self {
            OrderedFrom::First | OrderedFrom::After(_) => ReadOrder::Ascending,
            OrderedFrom::Before(_) | OrderedFrom::Last => ReadOrder::Descending,
        }
    }

    /// Whether `id` lies past where the read starts, in the order it runs.
    fn passes(self, id: &IdentifierSpelling) -> bool {
        match self {
            OrderedFrom::First | OrderedFrom::Last => true,
            OrderedFrom::After(boundary) => id.as_str() > boundary.as_str(),
            OrderedFrom::Before(boundary) => id.as_str() < boundary.as_str(),
        }
    }
}

/// The candidates an ordered read of the index asks for.
#[derive(Debug, Clone, Copy)]
pub struct CandidateChunk<'a> {
    /// The Entities the read may name.
    pub admitted: Admitted<'a>,
    /// Where the read starts.
    pub from: OrderedFrom<'a>,
    /// The most candidates it names.
    pub size: usize,
}

/// How densely a read's candidates lie among the entries it walked in
/// identifier order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateDensity {
    /// Fewer than two in three of the walked entries were candidates, the
    /// walk ran out before the chunk filled, or the read walked nothing.
    Sparse,
    /// The chunk filled while at least two in three of the walked entries
    /// were candidates.
    Dense,
}

impl CandidateDensity {
    /// The density of a walk that passed `walked` entries and stopped with
    /// `extent` for a chunk of `size`. A walk that filled the chunk found one
    /// candidate past it to tell, `size + 1` in all.
    const fn of_walk(walked: usize, size: usize, extent: CandidateExtent) -> CandidateDensity {
        match extent {
            CandidateExtent::Prefix if walked.saturating_mul(2) <= size.saturating_add(1).saturating_mul(3) => CandidateDensity::Dense,
            CandidateExtent::Prefix | CandidateExtent::Complete => CandidateDensity::Sparse,
        }
    }
}

/// The first candidates of a partition from where a read starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderedAnswer {
    /// The candidates in the read's order, each once.
    pub ids: Vec<IdentifierSpelling>,
    /// Whether they are every candidate past the start.
    pub extent: CandidateExtent,
    /// How densely they lie among the entries the read walked.
    pub density: CandidateDensity,
}

impl OrderedAnswer {
    /// The answer of a partition holding no candidate.
    #[must_use]
    pub const fn none() -> OrderedAnswer {
        OrderedAnswer {
            ids: Vec::new(),
            extent: CandidateExtent::Complete,
            density: CandidateDensity::Sparse,
        }
    }

    /// The answers of several partitions read from one start in `order`, as
    /// one: their candidates in that order, each Entity once, the first `size`
    /// of them.
    ///
    /// An Entity of two of the types sits in both their partitions. A
    /// partition that answered with a prefix holds more candidates past its
    /// last one, so the union reaches no further than the earliest such last
    /// candidate in `order`, and it is complete only when every answer was and
    /// it fits within `size`. The union is dense only when every answer is:
    /// one sparse partition already holds entries a walk would pass.
    #[must_use]
    pub fn merged(answers: Vec<OrderedAnswer>, order: ReadOrder, size: usize) -> OrderedAnswer {
        let density = if !answers.is_empty() && answers.iter().all(|answer| answer.density == CandidateDensity::Dense) {
            CandidateDensity::Dense
        } else {
            CandidateDensity::Sparse
        };
        let prefixes = || answers.iter().filter(|answer| answer.extent == CandidateExtent::Prefix);
        if prefixes().any(|answer| answer.ids.is_empty()) {
            return OrderedAnswer {
                ids: Vec::new(),
                extent: CandidateExtent::Prefix,
                density,
            };
        }
        // clone: the candidates move out of the answers the reach is read from
        let reach = prefixes()
            .filter_map(|answer| answer.ids.last())
            .min_by(|left, right| ranked(left, right, order))
            .cloned();
        let mut ids: Vec<IdentifierSpelling> = answers
            .into_iter()
            .flat_map(|answer| answer.ids)
            .filter(|id| reach.as_ref().is_none_or(|reach| ranked(id, reach, order) != Ordering::Greater))
            .collect();
        ids.sort_unstable_by(|left, right| ranked(left, right, order));
        ids.dedup();
        let extent = if reach.is_some() || ids.len() > size {
            CandidateExtent::Prefix
        } else {
            CandidateExtent::Complete
        };
        ids.truncate(size);
        OrderedAnswer { ids, extent, density }
    }
}

/// An ordered read of one partition: the chunk it asks for, among the
/// entries a relation's reach leaves.
pub(crate) struct OrderedRead<'a> {
    /// The region every candidate's box meets.
    pub(crate) reach: Reach,
    /// The candidates asked for.
    pub(crate) chunk: CandidateChunk<'a>,
}

impl OrderedRead<'_> {
    /// The chunk's candidates among the entries `tree` holds and `order`
    /// holds by identifier, read sparse while the R-tree's hits number at
    /// most `sparse_at_most` and by walking the order past them.
    pub(crate) fn answer(&self, tree: &PackedRTree<SpatialEntry>, order: &KeptIdOrder<IdentifierSpelling>, sparse_at_most: usize) -> OrderedAnswer {
        match self.chunk.admitted {
            Admitted::Among(named) => self.among(order, named),
            Admitted::Every => self.sparse(tree, sparse_at_most).unwrap_or_else(|| self.dense(order)),
        }
    }

    /// The chunk read from the R-tree's hits past the start, sorted, or `None`
    /// at the first hit past `at_most`.
    ///
    /// The boxes of a reach may overlap, so an entry is taken under the first
    /// box it meets alone and counts against `at_most` once. A hit the
    /// reach's pieces leave out counts against nothing.
    fn sparse(&self, tree: &PackedRTree<SpatialEntry>, at_most: usize) -> Option<OrderedAnswer> {
        let boxes = self.reach.boxes();
        let from = self.chunk.from;
        let mut hits = boxes
            .iter()
            .enumerate()
            .flat_map(|(index, reached)| {
                tree.intersecting(*reached)
                    .filter(move |entry| !boxes.iter().take(index).any(|earlier| earlier.intersects(&entry.envelope())))
            })
            .filter(|entry| self.reach.meets(&entry.envelope()))
            .map(Indexed::id)
            .filter(|id| from.passes(id))
            .try_fold(Vec::new(), |mut hits, id| {
                (hits.len() < at_most).then(|| {
                    hits.push(id);
                    hits
                })
            })?;
        hits.sort_unstable_by(|left, right| ranked(left, right, from.read_order()));
        hits.dedup();
        // clone: the answer outlives the partition's read lock
        Some(first(hits.into_iter().cloned(), self.chunk.size))
    }

    /// The chunk read by walking the identifier order from the start.
    fn dense(&self, order: &KeptIdOrder<IdentifierSpelling>) -> OrderedAnswer {
        match self.chunk.from {
            OrderedFrom::First => self.walk(order.range::<str>(..)),
            OrderedFrom::After(boundary) => self.walk(order.range::<str>((Bound::Excluded(boundary.as_str()), Bound::Unbounded))),
            OrderedFrom::Before(boundary) => self.walk(order.range::<str>((Bound::Unbounded, Bound::Excluded(boundary.as_str()))).rev()),
            OrderedFrom::Last => self.walk(order.range::<str>(..).rev()),
        }
    }

    /// The chunk among `entries`, each object kept when one of its boxes lies
    /// within reach, and how densely the kept ones lie among those walked.
    fn walk<'e>(&self, entries: impl Iterator<Item = (&'e IdentifierSpelling, &'e [AABB<[f64; 2]>])>) -> OrderedAnswer {
        let mut walked = 0_usize;
        let reached = entries
            .inspect(|_| walked += 1)
            .filter(|(_, boxes)| boxes.iter().any(|envelope| self.reach.meets(envelope)))
            // clone: the answer outlives the partition's read lock
            .map(|(id, _)| id.clone());
        let answer = first(reached, self.chunk.size);
        OrderedAnswer {
            density: CandidateDensity::of_walk(walked, self.chunk.size, answer.extent),
            ..answer
        }
    }

    /// The chunk among the `named` Entities alone, each looked up in order.
    fn among(&self, order: &KeptIdOrder<IdentifierSpelling>, named: &HashSet<IdentifierSpelling>) -> OrderedAnswer {
        let from = self.chunk.from;
        let mut ids: Vec<&IdentifierSpelling> = named.iter().filter(|id| from.passes(id)).collect();
        ids.sort_unstable_by(|left, right| ranked(left, right, from.read_order()));
        let reached = ids
            .into_iter()
            .filter(|id| order.boxes_of(*id).is_some_and(|boxes| boxes.iter().any(|envelope| self.reach.meets(envelope))));
        // clone: the answer outlives the partition's read lock
        first(reached.cloned(), self.chunk.size)
    }
}

/// The most R-tree hits a partition of `objects` sorts for a chunk of `size`
/// before it walks its identifier order instead: a quarter of
/// `sqrt(size × objects)`, rounded up.
pub(crate) const fn sparse_at_most(size: usize, objects: usize) -> usize {
    size.saturating_mul(objects).isqrt().div_ceil(4)
}

/// How `left` ranks against `right` in `order`.
fn ranked(left: &IdentifierSpelling, right: &IdentifierSpelling, order: ReadOrder) -> Ordering {
    match order {
        ReadOrder::Ascending => left.cmp(right),
        ReadOrder::Descending => right.cmp(left),
    }
}

/// The first `size` of `candidates`, and whether they are every one: one
/// more is read to tell. The answer is sparse, a walk judging its own.
fn first(candidates: impl Iterator<Item = IdentifierSpelling>, size: usize) -> OrderedAnswer {
    let mut ids: Vec<IdentifierSpelling> = candidates.take(size.saturating_add(1)).collect();
    let extent = if ids.len() > size {
        ids.truncate(size);
        CandidateExtent::Prefix
    } else {
        CandidateExtent::Complete
    };
    OrderedAnswer {
        ids,
        extent,
        density: CandidateDensity::Sparse,
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        entity::{
            entry::SpatialEntry,
            index::Admitted,
            ordered_read::{CandidateChunk, CandidateDensity, OrderedAnswer, OrderedFrom, OrderedRead, sparse_at_most},
            reach::Reach,
        },
        partitioned_rtree::{
            Indexed,
            id_order::{IdOrder, KeptIdOrder},
            packed_rtree::PackedRTree,
        },
    };
    use andromeda_ngsi_ld_geometry::{
        form::{GeometryForm, PolygonRings},
        geo_rel::GeoRel,
        line_string_coordinates::LineStringCoordinates,
        linear_ring::LinearRing,
        planar::PlanarGeometry,
        position::Position,
    };
    use andromeda_ngsi_ld_lexicon::{identifier::Identifier, identifier_spelling::IdentifierSpelling};
    use andromeda_ngsi_ld_query::{geo::default_location_narrowing::CandidateExtent, read_order::ReadOrder};
    use pretty_assertions::assert_eq;
    use proptest::{collection::vec, option::weighted, prelude::*, sample::select};
    use rstar::{AABB, Envelope, RTreeObject};
    use std::collections::HashSet;

    /// Spellings whose byte order differs from their character count and
    /// from any order a parser might impose: one byte, two, four, and an
    /// `https` IRI before every URN.
    const SPELLINGS: [&str; 10] = [
        "urn:ngsi-ld:V:a",
        "urn:ngsi-ld:V:b",
        "urn:ngsi-ld:V:z",
        "urn:ngsi-ld:V:\u{e9}",
        "urn:ngsi-ld:V:\u{10000}",
        "urn:ngsi-ld:V:a1",
        "urn:ngsi-ld:V:A",
        "urn:ngsi-ld:V:10",
        "urn:ngsi-ld:V:9",
        "https://a/b",
    ];

    fn identifier(raw: &str) -> Identifier {
        raw.parse().expect("a well-formed identifier")
    }

    fn spelled(raw: &str) -> IdentifierSpelling {
        IdentifierSpelling::from(&identifier(raw))
    }

    fn position(longitude: f64, latitude: f64) -> Position {
        Position::try_new(longitude, latitude, None).expect("a test position lies on the CRS84 axes")
    }

    /// The polygon of the box between two corners.
    fn rectangle(west: f64, south: f64, east: f64, north: f64) -> PolygonRings {
        let ring = [(west, south), (east, south), (east, north), (west, north), (west, south)]
            .into_iter()
            .map(|(longitude, latitude)| position(longitude, latitude))
            .collect();
        PolygonRings::new(vec![LinearRing::try_new(ring).expect("a test box is closed")])
    }

    /// A point at `(west, south)`, or the square of side `width` from there.
    fn geometry(west: f64, south: f64, width: Option<f64>) -> GeometryForm {
        width.map_or_else(
            || GeometryForm::Point(position(west, south)),
            |width| GeometryForm::Polygon(rectangle(west, south, west + width, south + width)),
        )
    }

    /// The candidates a brute force over every entry finds: those within
    /// reach, admitted and past the start, each once, in the read's order,
    /// the first `size` of them, and whether they are every one.
    fn brute_force(entries: &[SpatialEntry], read: &OrderedRead<'_>) -> (Vec<IdentifierSpelling>, CandidateExtent) {
        let CandidateChunk { admitted, from, size } = read.chunk;
        let mut found: Vec<&str> = entries
            .iter()
            .filter(|entry| read.reach.meets(&entry.envelope()))
            .map(Indexed::id)
            .filter(|id| match admitted {
                Admitted::Every => true,
                Admitted::Among(named) => named.contains(*id),
            })
            .filter(|id| match from {
                OrderedFrom::First | OrderedFrom::Last => true,
                OrderedFrom::After(boundary) => id.as_str().as_bytes() > boundary.as_str().as_bytes(),
                OrderedFrom::Before(boundary) => id.as_str().as_bytes() < boundary.as_str().as_bytes(),
            })
            .map(IdentifierSpelling::as_str)
            .collect();
        found.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
        found.dedup();
        if from.read_order() == ReadOrder::Descending {
            found.reverse();
        }
        let extent = if found.len() > size {
            CandidateExtent::Prefix
        } else {
            CandidateExtent::Complete
        };
        (found.into_iter().take(size).map(spelled).collect(), extent)
    }

    /// The candidates an answer names and whether they are every one,
    /// whichever read found them.
    fn named(answer: OrderedAnswer) -> (Vec<IdentifierSpelling>, CandidateExtent) {
        (answer.ids, answer.extent)
    }

    /// A partition of `entries`: its tree and its identifier order.
    fn partition(entries: &[SpatialEntry]) -> (PackedRTree<SpatialEntry>, KeptIdOrder<IdentifierSpelling>) {
        (PackedRTree::bulk_load(entries.to_vec()), KeptIdOrder::of(entries))
    }

    /// One test case: entries, a reach, a start, a chunk size and the named
    /// Entities when the request names some.
    #[derive(Debug, Clone)]
    struct Case {
        /// The spelling and geometry of each entry, several sharing a
        /// spelling.
        entries: Vec<(usize, f64, f64, Option<f64>)>,
        /// The reach's boxes, none meeting nothing.
        reach: Vec<(f64, f64, f64, f64)>,
        /// The start: 0 first, 1 after, 2 before, 3 last, and the boundary.
        from: (u8, usize),
        /// The chunk's size.
        size: usize,
        /// The named Entities, `None` when the request names none.
        named: Option<Vec<usize>>,
    }

    fn cases() -> impl Strategy<Value = Case> {
        let spelling = 0..SPELLINGS.len();
        let entry = (
            spelling.clone(),
            -10.0..10.0_f64,
            -10.0..10.0_f64,
            select(vec![None, None, Some(0.5), Some(3.0)]),
        );
        let reached = (-12.0..12.0_f64, -12.0..12.0_f64, 0.0..15.0_f64, 0.0..15.0_f64);
        (
            vec(entry, 0..40),
            vec(reached, 0..=3),
            (0..4_u8, spelling.clone()),
            0..15_usize,
            weighted(0.2, vec(spelling, 0..6)),
        )
            .prop_map(|(entries, reach, from, size, named)| Case {
                entries,
                reach,
                from,
                size,
                named,
            })
    }

    fn entries_of(case: &Case) -> Vec<SpatialEntry> {
        case.entries
            .iter()
            .map(|&(spelling, west, south, width)| {
                SpatialEntry::new(spelled(SPELLINGS[spelling]), &geometry(west, south, width)).expect("a test geometry has a box")
            })
            .collect()
    }

    fn reach_of(case: &Case) -> Reach {
        Reach::over(
            case.reach
                .iter()
                .map(|&(west, south, width, height)| AABB::from_corners([west, south], [west + width, south + height])),
        )
    }

    /// Run `check` on the read `case` describes.
    fn read_case(case: &Case, check: impl FnOnce(&[SpatialEntry], &OrderedRead<'_>)) {
        let boundary = identifier(SPELLINGS[case.from.1]);
        let from = match case.from.0 {
            0 => OrderedFrom::First,
            1 => OrderedFrom::After(&boundary),
            2 => OrderedFrom::Before(&boundary),
            3.. => OrderedFrom::Last,
        };
        let named: Option<HashSet<IdentifierSpelling>> = case
            .named
            .as_ref()
            .map(|named| named.iter().map(|&spelling| spelled(SPELLINGS[spelling])).collect());
        let admitted = named.as_ref().map_or(Admitted::Every, Admitted::Among);
        let read = OrderedRead {
            reach: reach_of(case),
            chunk: CandidateChunk {
                admitted,
                from,
                size: case.size,
            },
        };
        check(&entries_of(case), &read);
    }

    proptest! {
        #[test]
        fn an_ordered_answer_is_the_sorted_envelope_hits_past_the_start(case in cases()) {
            read_case(&case, |entries, read| {
                let (tree, order) = partition(entries);
                let answer = read.answer(&tree, &order, sparse_at_most(read.chunk.size, order.len()));
                assert_eq!(named(answer), brute_force(entries, read));
            });
        }

        #[test]
        fn the_sparse_and_the_dense_read_answer_alike(case in cases()) {
            read_case(&case, |entries, read| {
                let (tree, order) = partition(entries);
                assert_eq!(named(read.answer(&tree, &order, 0)), named(read.answer(&tree, &order, usize::MAX)));
            });
        }
    }

    fn chunk(from: OrderedFrom<'_>, size: usize) -> CandidateChunk<'_> {
        CandidateChunk {
            admitted: Admitted::Every,
            from,
            size,
        }
    }

    fn whole(from: OrderedFrom<'_>, size: usize) -> OrderedRead<'_> {
        OrderedRead {
            reach: Reach::over([AABB::from_corners([-180.0, -90.0], [180.0, 90.0])]),
            chunk: chunk(from, size),
        }
    }

    fn points(spellings: &[&str]) -> Vec<SpatialEntry> {
        spellings
            .iter()
            .map(|raw| SpatialEntry::new(spelled(raw), &geometry(0.0, 0.0, None)).expect("a point has a box"))
            .collect()
    }

    #[test]
    fn identifiers_order_by_their_bytes() {
        let entries = points(&["urn:a", "urn:ngsi-ld:V:\u{10000}", "https://a/b", "urn:ngsi-ld:V:\u{e9}", "urn:ngsi-ld:V:z"]);
        let (tree, order) = partition(&entries);
        let answer = whole(OrderedFrom::First, 10).answer(&tree, &order, usize::MAX);
        assert_eq!(
            answer.ids,
            ["https://a/b", "urn:a", "urn:ngsi-ld:V:z", "urn:ngsi-ld:V:\u{e9}", "urn:ngsi-ld:V:\u{10000}"].map(spelled)
        );
    }

    #[test]
    fn a_backward_cursor_reads_descending_before_its_identifier() {
        let entries = points(&["urn:ngsi-ld:V:1", "urn:ngsi-ld:V:2", "urn:ngsi-ld:V:3", "urn:ngsi-ld:V:4"]);
        let (tree, order) = partition(&entries);
        let boundary = identifier("urn:ngsi-ld:V:4");
        let read = OrderedRead {
            reach: Reach::over([AABB::from_corners([-1.0, -1.0], [1.0, 1.0])]),
            chunk: chunk(OrderedFrom::Before(&boundary), 2),
        };
        for sparse in [0, usize::MAX] {
            assert_eq!(
                named(read.answer(&tree, &order, sparse)),
                (vec![spelled("urn:ngsi-ld:V:3"), spelled("urn:ngsi-ld:V:2")], CandidateExtent::Prefix)
            );
        }
    }

    #[test]
    fn a_split_envelope_by_the_antimeridian_names_an_entry_once() {
        let cut = GeometryForm::MultiPolygon(vec![
            rectangle(179.999, -17.0005, 180.0, -16.9995),
            rectangle(-180.0, -17.0005, -179.999, -16.9995),
        ]);
        let straddling = SpatialEntry::new(spelled("urn:ngsi-ld:V:straddling"), &cut).expect("a multipolygon has a box");
        let (tree, order) = partition(&[straddling]);
        let read = OrderedRead {
            reach: Reach::over([
                AABB::from_corners([179.0, -18.0], [180.0, -16.0]),
                AABB::from_corners([-180.0, -18.0], [-179.0, -16.0]),
            ]),
            chunk: chunk(OrderedFrom::First, 1),
        };
        assert!(read.reach.meets(&AABB::from_point([179.5, -17.0])));
        for sparse in [0, usize::MAX] {
            assert_eq!(
                named(read.answer(&tree, &order, sparse)),
                (vec![spelled("urn:ngsi-ld:V:straddling")], CandidateExtent::Complete)
            );
        }
    }

    fn answer(ids: &[&str], extent: CandidateExtent) -> OrderedAnswer {
        OrderedAnswer {
            ids: ids.iter().map(|raw| spelled(raw)).collect(),
            extent,
            density: CandidateDensity::Sparse,
        }
    }

    /// The Vehicle partition holds more past `urn:ngsi-ld:V:3`, so `5` from
    /// the Building partition may not be the next candidate, and `2` sits in
    /// both.
    #[test]
    fn a_union_of_partitions_names_each_entity_once_up_to_the_earliest_prefix_end() {
        let vehicles = answer(&["urn:ngsi-ld:V:1", "urn:ngsi-ld:V:2", "urn:ngsi-ld:V:3"], CandidateExtent::Prefix);
        let buildings = answer(&["urn:ngsi-ld:V:2", "urn:ngsi-ld:V:5"], CandidateExtent::Complete);
        assert_eq!(
            OrderedAnswer::merged(vec![vehicles, buildings], ReadOrder::Ascending, 10),
            answer(&["urn:ngsi-ld:V:1", "urn:ngsi-ld:V:2", "urn:ngsi-ld:V:3"], CandidateExtent::Prefix)
        );
    }

    #[test]
    fn a_union_of_complete_answers_is_complete_while_it_fits() {
        let vehicles = || answer(&["urn:ngsi-ld:V:3", "urn:ngsi-ld:V:1"], CandidateExtent::Complete);
        let buildings = || answer(&["urn:ngsi-ld:V:4", "urn:ngsi-ld:V:3"], CandidateExtent::Complete);
        assert_eq!(
            OrderedAnswer::merged(vec![vehicles(), buildings()], ReadOrder::Descending, 3),
            answer(&["urn:ngsi-ld:V:4", "urn:ngsi-ld:V:3", "urn:ngsi-ld:V:1"], CandidateExtent::Complete)
        );
        assert_eq!(
            OrderedAnswer::merged(vec![vehicles(), buildings()], ReadOrder::Descending, 2),
            answer(&["urn:ngsi-ld:V:4", "urn:ngsi-ld:V:3"], CandidateExtent::Prefix)
        );
    }

    /// `sqrt(404 × 80 000)` is 5 685.07, and a quarter of it 1 421.27.
    #[test]
    fn a_chunk_of_404_among_80_000_turns_to_the_walk_past_1422_hits() {
        assert_eq!(sparse_at_most(404, 80_000), 1422);
        assert_eq!(sparse_at_most(0, 80_000), 0);
        assert_eq!(sparse_at_most(usize::MAX, 2), usize::MAX.isqrt().div_ceil(4));
    }

    /// One entry under three boxes that all overlap it: the sparse read counts
    /// it once against a budget of one, and names it once.
    #[test]
    fn the_sparse_budget_counts_each_entity_once() {
        let (tree, _) = partition(&points(&["urn:ngsi-ld:V:1"]));
        let read = OrderedRead {
            reach: Reach::over([
                AABB::from_corners([-1.0, -1.0], [1.0, 1.0]),
                AABB::from_corners([-0.5, -0.5], [0.5, 0.5]),
                AABB::from_corners([-2.0, -2.0], [0.0, 0.0]),
            ]),
            chunk: chunk(OrderedFrom::First, 10),
        };
        assert_eq!(read.sparse(&tree, 1), Some(answer(&["urn:ngsi-ld:V:1"], CandidateExtent::Complete)));
    }

    /// `count` points spelled by their rank, so identifier order is rank
    /// order: every `in_reach_every`-th at the origin, the rest 5° east.
    fn spaced(count: u32, in_reach_every: u32) -> Vec<SpatialEntry> {
        (0..count)
            .map(|rank| {
                let west = if rank % in_reach_every == 0 { 0.0 } else { 5.0 };
                SpatialEntry::new(spelled(&format!("urn:ngsi-ld:V:{rank:05}")), &geometry(west, 0.0, None)).expect("a point has a box")
            })
            .collect()
    }

    /// The first `size` candidates around the origin.
    fn around_origin(size: usize) -> OrderedRead<'static> {
        OrderedRead {
            reach: Reach::over([AABB::from_corners([-1.0, -1.0], [1.0, 1.0])]),
            chunk: chunk(OrderedFrom::First, size),
        }
    }

    /// `sparse_at_most(404, 1 000)` is 159, so the 1 000 hits turn the read
    /// to the walk, which fills the chunk in its first 405 entries.
    #[test]
    fn a_chunk_whose_every_walked_entry_is_in_reach_is_dense() {
        let (tree, order) = partition(&spaced(1_000, 1));
        let answer = around_origin(404).answer(&tree, &order, sparse_at_most(404, order.len()));
        assert_eq!((answer.ids.len(), answer.extent), (404, CandidateExtent::Prefix));
        assert_eq!(answer.density, CandidateDensity::Dense);
    }

    /// `sparse_at_most(404, 4 000)` is 318 against 1 000 hits, so the read
    /// walks, passing 1 617 entries to find 405 candidates.
    #[test]
    fn a_chunk_of_one_in_four_in_reach_is_sparse() {
        let (tree, order) = partition(&spaced(4_000, 4));
        let answer = around_origin(404).answer(&tree, &order, sparse_at_most(404, order.len()));
        assert_eq!((answer.ids.len(), answer.extent), (404, CandidateExtent::Prefix));
        assert_eq!(answer.density, CandidateDensity::Sparse);
    }

    #[test]
    fn a_sparse_read_is_never_dense() {
        let (tree, order) = partition(&spaced(1_000, 1));
        let answer = around_origin(404).answer(&tree, &order, usize::MAX);
        assert_eq!((answer.ids.len(), answer.extent), (404, CandidateExtent::Prefix));
        assert_eq!(answer.density, CandidateDensity::Sparse);
    }

    /// A walk filling a chunk of 403 finds 404 candidates, two in three of
    /// 606 walked entries.
    #[test]
    fn a_filled_chunk_is_dense_up_to_three_walked_entries_for_two_candidates() {
        assert_eq!(CandidateDensity::of_walk(606, 403, CandidateExtent::Prefix), CandidateDensity::Dense);
        assert_eq!(CandidateDensity::of_walk(607, 403, CandidateExtent::Prefix), CandidateDensity::Sparse);
        assert_eq!(CandidateDensity::of_walk(403, 403, CandidateExtent::Complete), CandidateDensity::Sparse);
    }

    fn dense(ids: &[&str], extent: CandidateExtent) -> OrderedAnswer {
        OrderedAnswer {
            density: CandidateDensity::Dense,
            ..answer(ids, extent)
        }
    }

    #[test]
    fn a_union_is_dense_only_when_every_partition_is() {
        let vehicles = || dense(&["urn:ngsi-ld:V:1", "urn:ngsi-ld:V:3"], CandidateExtent::Prefix);
        let dense_buildings = dense(&["urn:ngsi-ld:V:2", "urn:ngsi-ld:V:4"], CandidateExtent::Prefix);
        let sparse_buildings = answer(&["urn:ngsi-ld:V:2"], CandidateExtent::Complete);
        assert_eq!(
            OrderedAnswer::merged(vec![vehicles(), dense_buildings], ReadOrder::Ascending, 10).density,
            CandidateDensity::Dense
        );
        assert_eq!(
            OrderedAnswer::merged(vec![vehicles(), sparse_buildings], ReadOrder::Ascending, 10).density,
            CandidateDensity::Sparse
        );
    }

    /// A line or a two-part polygon a reference, with points and squares as
    /// entries.
    fn covered_references() -> impl Strategy<Value = GeometryForm> {
        let corner = (-10.0..10.0_f64, -10.0..10.0_f64);
        prop_oneof![
            vec(corner.clone(), 2..6).prop_map(|positions| GeometryForm::LineString(
                LineStringCoordinates::try_new(positions.into_iter().map(|(longitude, latitude)| position(longitude, latitude)).collect())
                    .expect("a test line has two positions or more")
            )),
            (corner.clone(), corner, 0.1..4.0_f64).prop_map(|((west, south), (other_west, other_south), side)| {
                GeometryForm::MultiPolygon(vec![
                    rectangle(west, south, west + side, south + side),
                    rectangle(other_west, other_south, other_west + side, other_south + side),
                ])
            }),
        ]
    }

    proptest! {
        #[test]
        fn an_ordered_answer_under_a_cover_is_the_brute_force(
            entries in vec((0..SPELLINGS.len(), -10.0..10.0_f64, -10.0..10.0_f64, select(vec![None, Some(0.5)])), 0..40),
            reference in covered_references(),
            from in (0..4_u8, 0..SPELLINGS.len()),
            size in 0..15_usize,
        ) {
            let reach = Reach::of(&GeoRel::Intersects, &PlanarGeometry::project(&reference)).expect("an area relation has a reach");
            let case = Case { entries, reach: Vec::new(), from, size, named: None };
            read_case(&case, |entries, read| {
                let read = OrderedRead { reach: reach.clone(), chunk: read.chunk };
                let (tree, order) = partition(entries);
                let answer = read.answer(&tree, &order, sparse_at_most(read.chunk.size, order.len()));
                let expected = brute_force(entries, &read);
                assert_eq!(named(answer), expected);
                assert!(entries.iter().filter(|entry| read.reach.meets(&entry.envelope())).all(|entry| {
                    read.reach.boxes().iter().any(|reached| reached.intersects(&entry.envelope()))
                }));
            });
        }
    }
}
