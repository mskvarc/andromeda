//! The entity half of the spatial index: which entities a `georel` can
//! match, named in identifier order from where a page starts.

use crate::{
    entity::{
        entry::SpatialEntry,
        ordered_read::{CandidateChunk, OrderedAnswer, OrderedRead, sparse_at_most},
        reach::Reach,
    },
    key::SpatialKey,
    partitioned_rtree::{PartitionedRTree, WriteTracking, id_order::KeptIdOrder},
};
use andromeda_ngsi_ld_geometry::{form::GeometryForm, geo_rel::GeoRel, planar::PlanarGeometry};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier, identifier_spelling::IdentifierSpelling};
use andromeda_tenancy::tenant_ref::TenantRef;
use dashmap::DashSet;
use std::collections::{HashMap, HashSet};

/// The set of partitions one rebuild covers: every entity type of one tenant
/// under one `GeoProperty`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct SeedScope {
    /// The tenant the partitions belong to.
    tenant: TenantRef,
    /// The `GeoProperty` the partitions index.
    geoproperty: AttributeName,
}

/// Thread-safe R-tree cache of entity geometries.
///
/// A thin reading over the shared [`PartitionedRTree`]: the storage,
/// back-index, and rebuild machinery all live there, and this type adds the
/// things that are entity-specific (the region of a partition a
/// caller-supplied `georel` can reach, the candidates within it in identifier
/// order, and knowing which partitions are complete enough to answer one).
/// Each partition keeps its entries in identifier order beside its R-tree
/// ([`KeptIdOrder`]).
///
/// A partition answers only once a [`SpatialEntityIndex::rebuild`] has seeded
/// its `(tenant, geoproperty)` scope from the store. Live mutations keep a
/// seeded scope current, but live mutations alone never make a scope complete:
/// an entity stored before the broker started, or written by another broker
/// sharing the store, reaches the index only through a rebuild. Until then
/// [`SpatialEntityIndex::ordered`] declines, and the store evaluates the
/// relation.
#[derive(Debug)]
pub struct SpatialEntityIndex {
    /// Entity geometries, partitioned by `(tenant, type, geoproperty)`, each
    /// partition in identifier order as well.
    tree: PartitionedRTree<SpatialEntry, KeptIdOrder<IdentifierSpelling>>,
    /// The `(tenant, geoproperty)` scopes a rebuild has seeded.
    seeded: DashSet<SeedScope>,
}

// Manual because the partitioned tree must be told to record live mutations for
// a rebuild to respect, which no derived default could choose.
impl Default for SpatialEntityIndex {
    fn default() -> SpatialEntityIndex {
        SpatialEntityIndex::new()
    }
}

/// The entities a query of the index may name.
#[derive(Debug, Clone, Copy)]
pub enum Admitted<'a> {
    /// Every entity of the partition.
    Every,
    /// Only the entities among these, for a request that names its entities
    /// and so is answered by no other.
    Among(&'a HashSet<IdentifierSpelling>),
}

impl SpatialEntityIndex {
    /// An empty index with no seeded scope.
    #[must_use]
    pub fn new() -> SpatialEntityIndex {
        SpatialEntityIndex {
            tree: PartitionedRTree::new(WriteTracking::Recorded),
            seeded: DashSet::new(),
        }
    }

    /// The current clock value, to be captured by a rebuild worker *before* it
    /// reads its source snapshot so that any write applied during the read is
    /// stamped with a later generation and survives the rebuild.
    pub fn current_generation(&self) -> u64 {
        self.tree.current_generation()
    }

    /// The first `chunk.size` entities of one partition, past where `chunk`
    /// starts and in the order it reads, that `chunk` admits and whose
    /// envelope meets the region a `georel` filter can reach, for the store
    /// to decide, and whether they are every such entity.
    ///
    /// The index never decides the relation itself: every entity whose
    /// envelope meets the region is a candidate, and the store applies the
    /// relation to each, so the index cannot leave out an entity the store
    /// would answer. `None` means the index declines to narrow, which is not
    /// the same answer as no candidate: the caller falls through to the store
    /// rather than reporting that nothing matched. It declines when the
    /// partition's scope has not been seeded, and when no box bounds the
    /// region the relation reaches
    /// ([`ReachRegion::Whole`](andromeda_ngsi_ld_geometry::reach_region::ReachRegion::Whole)): a `disjoint`
    /// whose reference has no inside to exclude. An entity `chunk` leaves out is
    /// neither named nor counted. A seeded scope with no partition for the key
    /// answers with no candidate, because its rebuild found no entity of that
    /// type conveying the `GeoProperty`. An entity is named once, by the
    /// spelling the store tells it apart by, and the spellings order by their
    /// bytes, as the store collates identifiers.
    pub fn ordered(&self, key: &SpatialKey, georel: &GeoRel, reference: &GeometryForm, chunk: CandidateChunk<'_>) -> Option<OrderedAnswer> {
        let scope = SeedScope {
            tenant: key.tenant.clone(),
            geoproperty: key.geoproperty.clone(),
        };
        if !self.seeded.contains(&scope) {
            return None;
        }
        let read = OrderedRead {
            reach: Reach::of(georel, &PlanarGeometry::project(reference))?,
            chunk,
        };
        let answer = self
            .tree
            .read_partition(key, |tree, order| read.answer(tree, order, sparse_at_most(chunk.size, order.len())));
        Some(answer.unwrap_or_else(OrderedAnswer::none))
    }

    /// Replace every entry of one entity with the geometries it now conveys,
    /// one per partition it now belongs to.
    ///
    /// The entity leaves the partitions it no longer belongs to and swaps its
    /// entry in the ones it stays in under that partition's lock, so a reader
    /// never finds it missing from a partition it belongs to throughout. A
    /// geometry with no bounding rectangle cannot be indexed and is dropped.
    /// Each geometry is borrowed: the tree keeps only its envelope.
    pub fn replace_entity<'g>(&self, entity_id: IdentifierSpelling, placements: impl IntoIterator<Item = (SpatialKey, &'g GeometryForm)>) {
        let entries = entries_of(&entity_id, placements);
        self.tree.replace(entity_id, entries);
    }

    /// Add geometries an entity may be about to convey, keeping every entry it
    /// already has.
    ///
    /// The entity stays reachable under its current geometries and becomes
    /// reachable under the new ones, so a query that runs while the change is
    /// pending sees it wherever the change may leave it. A later
    /// [`SpatialEntityIndex::replace_entity`] or [`SpatialEntityIndex::remove`]
    /// settles it.
    pub fn anticipate_entity<'g>(&self, entity_id: IdentifierSpelling, placements: impl IntoIterator<Item = (SpatialKey, &'g GeometryForm)>) {
        let entries = entries_of(&entity_id, placements);
        self.tree.augment(entity_id, entries);
    }

    /// Remove every entry belonging to an entity, across every partition,
    /// found by the spelling the store tells it apart by.
    pub fn remove(&self, entity_id: &Identifier) {
        self.tree.remove(entity_id.as_str());
    }

    /// Rebuild every partition of one `(tenant, geoproperty)` scope from a
    /// snapshot of the store, and mark the scope seeded.
    ///
    /// `entries` holds the snapshot's entries by partition; a partition of the
    /// scope it does not mention is emptied. A live mutation applied after
    /// `snapshot_generation` was captured is kept over the snapshot. See
    /// [`PartitionedRTree::rebuild`].
    pub fn rebuild(&self, tenant: &TenantRef, geoproperty: &AttributeName, entries: HashMap<SpatialKey, Vec<SpatialEntry>>, snapshot_generation: u64) {
        self.tree
            .rebuild(|key| &key.tenant == tenant && &key.geoproperty == geoproperty, entries, snapshot_generation);
        self.seeded.insert(SeedScope {
            tenant: tenant.clone(),           // clone: the seeded set owns its tenant
            geoproperty: geoproperty.clone(), // clone: the seeded set owns its geoproperty
        });
    }
}

/// The tree entries of one entity's placements, grouped by partition.
fn entries_of<'g>(
    entity_id: &IdentifierSpelling,
    placements: impl IntoIterator<Item = (SpatialKey, &'g GeometryForm)>,
) -> Vec<(SpatialKey, Vec<SpatialEntry>)> {
    placements
        .into_iter()
        .filter_map(|(key, geometry)| SpatialEntry::new(entity_id.clone(), geometry).map(|entry| (key, vec![entry])))
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::{
        entity::{
            entry::SpatialEntry,
            index::{Admitted, SpatialEntityIndex},
            ordered_read::{CandidateChunk, CandidateDensity, OrderedAnswer, OrderedFrom},
        },
        key::SpatialKey,
        partitioned_rtree::Indexed,
    };
    use andromeda_ngsi_ld_geometry::{
        form::{GeometryForm, PolygonRings},
        geo_rel::GeoRel,
        line_string_coordinates::LineStringCoordinates,
        linear_ring::LinearRing,
        planar::PlanarGeometry,
        position::Position,
        positive_distance::PositiveDistance,
        reach_region::ReachRegion,
    };
    use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier, identifier_spelling::IdentifierSpelling};
    use andromeda_ngsi_ld_query::geo::default_location_narrowing::CandidateExtent;
    use andromeda_tenancy::tenant_ref::TenantRef;
    use iri_rs::{IriBuf, iri};
    use pretty_assertions::assert_eq;
    use proptest::{collection::vec, prelude::*};
    use rstar::{AABB, RTreeObject};
    use std::{
        collections::{HashMap, HashSet},
        str::FromStr,
    };

    fn location() -> AttributeName {
        "https://uri.etsi.org/ngsi-ld/location".parse().expect("valid attribute name")
    }

    fn key() -> SpatialKey {
        SpatialKey::new(TenantRef::UnnamedDefault, IriBuf::from(iri!("https://example.org/Vehicle")), location())
    }

    fn identifier(raw: &str) -> Identifier {
        raw.parse().expect("a well-formed URI")
    }

    fn uri(raw: &str) -> IdentifierSpelling {
        IdentifierSpelling::from(&identifier(raw))
    }

    /// The answer naming exactly these entities, in identifier order, and
    /// every candidate.
    fn complete<const N: usize>(ids: [IdentifierSpelling; N]) -> OrderedAnswer {
        OrderedAnswer {
            ids: Vec::from(ids),
            extent: CandidateExtent::Complete,
            density: CandidateDensity::Sparse,
        }
    }

    /// Every candidate of the partition `key` names under `georel` against
    /// `reference`, from the first identifier.
    fn found_under(index: &SpatialEntityIndex, key: &SpatialKey, georel: &GeoRel, reference: &GeometryForm) -> Option<OrderedAnswer> {
        let chunk = CandidateChunk {
            admitted: Admitted::Every,
            from: OrderedFrom::First,
            size: usize::MAX,
        };
        index.ordered(key, georel, reference, chunk)
    }

    /// Every candidate of the `Vehicle` partition under `georel` against
    /// `reference`.
    fn found(index: &SpatialEntityIndex, georel: &GeoRel, reference: &GeometryForm) -> Option<OrderedAnswer> {
        found_under(index, &key(), georel, reference)
    }

    fn point(x: f64, y: f64) -> GeometryForm {
        GeometryForm::Point(Position::try_new(x, y, None).expect("a test position lies on the CRS84 axes"))
    }

    fn square(cx: f64, cy: f64, half: f64) -> GeometryForm {
        GeometryForm::Polygon(PolygonRings::new(vec![
            LinearRing::try_new(vec![
                Position::try_new(cx - half, cy - half, None).expect("a test position lies on the CRS84 axes"),
                Position::try_new(cx + half, cy - half, None).expect("a test position lies on the CRS84 axes"),
                Position::try_new(cx + half, cy + half, None).expect("a test position lies on the CRS84 axes"),
                Position::try_new(cx - half, cy + half, None).expect("a test position lies on the CRS84 axes"),
                Position::try_new(cx - half, cy - half, None).expect("a test position lies on the CRS84 axes"),
            ])
            .expect("a test square is a closed ring"),
        ]))
    }

    /// An index whose `location` scope a rebuild over an empty store seeded.
    fn seeded() -> SpatialEntityIndex {
        let index = SpatialEntityIndex::new();
        index.rebuild(&TenantRef::UnnamedDefault, &location(), HashMap::new(), index.current_generation());
        index
    }

    #[test]
    fn an_unseeded_scope_declines_to_answer_even_with_live_entries() {
        let index = SpatialEntityIndex::new();
        index.replace_entity(uri("urn:ngsi-ld:Vehicle:A"), [(key(), &point(0.0, 0.0))]);
        assert_eq!(found(&index, &GeoRel::Intersects, &square(0.0, 0.0, 1.0)), None);
    }

    #[test]
    fn a_seeded_scope_answers_empty_for_a_type_it_holds_nothing_of() {
        assert_eq!(found(&seeded(), &GeoRel::Intersects, &point(0.0, 0.0)), Some(OrderedAnswer::none()));
    }

    #[test]
    fn a_seed_covers_only_its_own_geoproperty() {
        let index = seeded();
        let other = SpatialKey::new(
            TenantRef::UnnamedDefault,
            IriBuf::from(iri!("https://example.org/Vehicle")),
            "https://example.org/area".parse().expect("valid attribute name"),
        );
        assert_eq!(found_under(&index, &other, &GeoRel::Intersects, &point(0.0, 0.0)), None);
    }

    #[test]
    fn an_entity_identified_by_an_http_iri_is_indexed() {
        let index = seeded();
        let id = uri("https://example.org/vehicles/1");
        index.replace_entity(id.clone(), [(key(), &point(0.0, 0.0))]);
        assert_eq!(found(&index, &GeoRel::Within, &square(0.0, 0.0, 1.0)), Some(complete([id])));
    }

    #[test]
    fn an_entity_inside_the_reference_matches_within() {
        let index = seeded();
        let id = uri("urn:ngsi-ld:Vehicle:A");
        index.replace_entity(id.clone(), [(key(), &point(0.0, 0.0))]);
        assert_eq!(found(&index, &GeoRel::Within, &square(0.0, 0.0, 1.0)), Some(complete([id])));
    }

    /// `disjoint` leaves out the Entities whose box lies inside the
    /// reference, and a point reference has no inside to leave out.
    #[test]
    fn disjoint_narrows_to_the_entities_outside_the_reference_inside() {
        let index = seeded();
        let around = uri("urn:ngsi-ld:Vehicle:A");
        let far = uri("urn:ngsi-ld:Vehicle:B");
        index.replace_entity(around.clone(), [(key(), &square(0.0, 0.0, 2.0))]);
        index.replace_entity(far.clone(), [(key(), &square(50.0, 50.0, 1.0))]);
        index.replace_entity(uri("urn:ngsi-ld:Vehicle:C"), [(key(), &point(0.1, 0.1))]);
        assert_eq!(found(&index, &GeoRel::Disjoint, &square(0.0, 0.0, 1.0)), Some(complete([around, far])));
        assert_eq!(found(&index, &GeoRel::Disjoint, &point(0.0, 0.0)), None);
    }

    /// A triangle whose box holds points the triangle does not.
    fn triangle() -> GeometryForm {
        GeometryForm::Polygon(PolygonRings::new(vec![
            LinearRing::try_new(
                [(0.0, 0.0), (2.0, 0.0), (0.0, 2.0), (0.0, 0.0)]
                    .into_iter()
                    .map(|(x, y)| Position::try_new(x, y, None).expect("a test position lies on the CRS84 axes"))
                    .collect(),
            )
            .expect("a test triangle is a closed ring"),
        ]))
    }

    /// The store applies the relation to every candidate, so the index hands
    /// it every entity whose envelope meets the reference's, whether or not
    /// the entity stands in the relation.
    #[test]
    fn every_relation_it_narrows_hands_the_store_each_entity_whose_envelope_meets_the_reference() {
        let index = seeded();
        let beside = uri("urn:ngsi-ld:Vehicle:beside-the-triangle");
        index.replace_entity(beside.clone(), [(key(), &point(1.8, 1.8))]);
        index.replace_entity(uri("urn:ngsi-ld:Vehicle:far"), [(key(), &point(30.0, 30.0))]);
        for georel in [GeoRel::Within, GeoRel::Contains, GeoRel::Intersects, GeoRel::Equals, GeoRel::Overlaps] {
            assert_eq!(found(&index, &georel, &triangle()), Some(complete([beside.clone()])), "{georel:?}");
        }
    }

    fn line(positions: &[(f64, f64)]) -> GeometryForm {
        GeometryForm::LineString(
            LineStringCoordinates::try_new(
                positions
                    .iter()
                    .map(|&(x, y)| Position::try_new(x, y, None).expect("a test position lies on the CRS84 axes"))
                    .collect(),
            )
            .expect("a test line has two positions or more"),
        )
    }

    /// Both lines share the reference's second segment, so clause 4.10
    /// `overlaps` holds for both, the second one crossing back over the
    /// shared segment included.
    #[test]
    fn overlaps_hands_the_store_a_line_crossing_back_over_a_segment_it_shares() {
        let index = seeded();
        let crossing_back = uri("urn:ngsi-ld:Shape:crossing-back");
        let control = uri("urn:ngsi-ld:Shape:control");
        index.replace_entity(
            crossing_back.clone(),
            [(
                key(),
                &line(&[
                    (17.044_538_497_924_8, 48.199_306_488_037_1),
                    (17.049_634_933_471_7, 48.196_449_279_785_2),
                    (17.048_576_354_980_5, 48.197_162_628_173_8),
                    (17.046_571_731_567_4, 48.193_210_601_806_6),
                ]),
            )],
        );
        index.replace_entity(
            control.clone(),
            [(
                key(),
                &line(&[
                    (17.044_538_497_924_8, 48.199_306_488_037_1),
                    (17.049_634_933_471_7, 48.196_449_279_785_2),
                    (17.05, 48.19),
                ]),
            )],
        );
        let reference = line(&[
            (17.041_112_899_780_3, 48.208_068_847_656_3),
            (17.044_538_497_924_8, 48.199_306_488_037_1),
            (17.049_634_933_471_7, 48.196_449_279_785_2),
            (17.052_634_9, 48.198_449_3),
        ]);
        assert_eq!(found(&index, &GeoRel::Overlaps, &reference), Some(complete([control, crossing_back])));
    }

    #[test]
    fn near_respects_the_maximum_distance() {
        let index = seeded();
        let id = uri("urn:ngsi-ld:Vehicle:A");
        // 2 km east at the equator is ~0.01797 degrees of longitude.
        index.replace_entity(id.clone(), [(key(), &point(0.01797, 0.0))]);

        assert_eq!(found(&index, &near(Some("1000"), None), &point(0.0, 0.0)), Some(OrderedAnswer::none()));
        assert_eq!(found(&index, &near(Some("3000"), None), &point(0.0, 0.0)), Some(complete([id])));
    }

    fn near(max_distance: Option<&str>, min_distance: Option<&str>) -> GeoRel {
        GeoRel::Near {
            max_distance: max_distance.map(|metres| PositiveDistance::from_str(metres).expect("positive distance")),
            min_distance: min_distance.map(|metres| PositiveDistance::from_str(metres).expect("positive distance")),
        }
    }

    /// A polygon whose rings are the given longitude/latitude boxes.
    fn boxes(rings: &[(f64, f64, f64, f64)]) -> Vec<PolygonRings> {
        rings
            .iter()
            .map(|&(west, south, east, north)| {
                PolygonRings::new(vec![
                    LinearRing::try_new(
                        [(west, south), (east, south), (east, north), (west, north), (west, south)]
                            .into_iter()
                            .map(|(x, y)| Position::try_new(x, y, None).expect("a test position lies on the CRS84 axes"))
                            .collect(),
                    )
                    .expect("a test box is a closed ring"),
                ])
            })
            .collect()
    }

    /// Bremen, the reference point the minimum-distance fixtures sit around.
    fn bremen() -> GeometryForm {
        point(8.8072, 53.0758)
    }

    /// The `minDistance` half of a band is the store's to decide: the index
    /// hands it every entry within the `maxDistance` envelope.
    #[test]
    fn near_with_both_bounds_returns_the_max_distance_envelope_candidates() {
        let index = seeded();
        let close = uri("urn:ngsi-ld:Vehicle:100m");
        let inside = uri("urn:ngsi-ld:Vehicle:500m");
        // ~0.001 degrees is ~111 m at the equator.
        index.replace_entity(close.clone(), [(key(), &point(0.0009, 0.0))]);
        index.replace_entity(inside.clone(), [(key(), &point(0.0045, 0.0))]);
        index.replace_entity(uri("urn:ngsi-ld:Vehicle:2000m"), [(key(), &point(0.018, 0.0))]);

        assert_eq!(
            found(&index, &near(Some("1000"), Some("300")), &point(0.0, 0.0)),
            Some(complete([close, inside]))
        );
    }

    /// Clause 4.10 `near` measures the minimum distance: a building whose
    /// nearest wall is 100.06 m away is within 150 m, though its centroid is
    /// 170.10 m away.
    #[test]
    fn near_finds_a_polygon_whose_nearest_wall_is_in_range() {
        let index = seeded();
        let id = uri("urn:ngsi-ld:Building:east");
        let east_square = GeometryForm::Polygon(boxes(&[(8.808_693, 53.075_171, 8.810_783, 53.076_429)]).remove(0));
        index.replace_entity(id.clone(), [(key(), &east_square)]);
        assert_eq!(found(&index, &near(Some("150"), None), &bremen()), Some(complete([id])));
    }

    /// Whether an envelope candidate is within the distance is the store's
    /// decision, so a point inside the box but outside the circle is handed on.
    #[test]
    fn near_hands_the_store_every_envelope_candidate() {
        let index = seeded();
        // About 184 m from Bremen, in the corner of the 150 m box.
        let id = uri("urn:ngsi-ld:Building:corner");
        index.replace_entity(id.clone(), [(key(), &point(8.8091, 53.0770))]);
        assert_eq!(found(&index, &near(Some("150"), None), &bremen()), Some(complete([id])));
    }

    /// About 184 m from Bremen lies beyond 150 m; Bremen itself does not.
    #[test]
    fn a_min_distance_only_near_leaves_out_the_entities_closer_than_it() {
        let index = seeded();
        let corner = uri("urn:ngsi-ld:Building:corner");
        index.replace_entity(uri("urn:ngsi-ld:Building:at"), [(key(), &bremen())]);
        index.replace_entity(corner.clone(), [(key(), &point(8.8091, 53.0770))]);
        assert_eq!(found(&index, &near(None, Some("150")), &bremen()), Some(complete([corner])));
    }

    #[test]
    fn near_across_the_antimeridian_finds_entries_on_both_sides() {
        let index = seeded();
        let east = uri("urn:ngsi-ld:Building:east-of-180");
        let west = uri("urn:ngsi-ld:Building:west-of-180");
        index.replace_entity(east.clone(), [(key(), &point(179.9995, -17.0))]);
        index.replace_entity(west.clone(), [(key(), &point(-179.9995, -17.0))]);
        assert_eq!(found(&index, &near(Some("300"), None), &point(179.999, -17.0)), Some(complete([east, west])));
    }

    /// The two points on the seam are 106 m from the `near` reference, one
    /// each side of it, and the polar reference is 111 m from the pole.
    #[test]
    fn points_on_the_seam_and_at_a_pole_are_found_where_they_lie() {
        let index = seeded();
        let east = uri("urn:ngsi-ld:Buoy:east-of-seam");
        let west = uri("urn:ngsi-ld:Buoy:west-of-seam");
        let pole = uri("urn:ngsi-ld:Buoy:pole");
        index.replace_entity(east.clone(), [(key(), &point(180.0, -17.0))]);
        index.replace_entity(west.clone(), [(key(), &point(-180.0, -17.0))]);
        index.replace_entity(pole.clone(), [(key(), &point(45.0, 90.0))]);

        let against_the_seam = GeometryForm::Polygon(boxes(&[(179.0, -18.0, 180.0, -16.0)]).remove(0));
        assert_eq!(found(&index, &GeoRel::Intersects, &against_the_seam), Some(complete([east.clone()])));
        assert_eq!(found(&index, &near(Some("300"), None), &point(179.999, -17.0)), Some(complete([east, west])));
        assert_eq!(found(&index, &near(Some("300"), None), &point(-135.0, 89.999)), Some(complete([pole])));
    }

    /// The bowtie's written edges stay between -70 and -50 degrees of
    /// latitude. Its repair adds a vertex at (0, -60), where its edges cross
    /// on the plane, and the arc from there to (-170, -50) passes
    /// (-86.142, -87.772), at no distance from the reference.
    #[test]
    fn a_self_crossing_entity_is_found_near_the_arc_of_its_repair() {
        let index = seeded();
        let id = uri("urn:ngsi-ld:Area:bowtie");
        let bowtie = GeometryForm::Polygon(PolygonRings::new(vec![
            LinearRing::try_new(
                [(-170.0, -50.0), (170.0, -70.0), (170.0, -50.0), (-170.0, -70.0), (-170.0, -50.0)]
                    .into_iter()
                    .map(|(x, y)| Position::try_new(x, y, None).expect("a test position lies on the CRS84 axes"))
                    .collect(),
            )
            .expect("a test bowtie is a closed ring"),
        ]));
        index.replace_entity(id.clone(), [(key(), &bowtie)]);
        assert_eq!(found(&index, &near(Some("1000"), None), &point(-86.142, -87.772)), Some(complete([id])));
    }

    #[test]
    fn a_seam_straddling_entry_is_reported_once() {
        let index = seeded();
        let id = uri("urn:ngsi-ld:Building:straddling");
        let cut = GeometryForm::MultiPolygon(boxes(&[(179.9990, -17.0005, 180.0, -16.9995), (-180.0, -17.0005, -179.9990, -16.9995)]));
        index.replace_entity(id.clone(), [(key(), &cut)]);
        assert_eq!(found(&index, &near(Some("300"), None), &point(179.999, -17.0)), Some(complete([id])));
    }

    /// The chunk of `size` past the first identifier, among `admitted`.
    fn chunk_of(admitted: Admitted<'_>, size: usize) -> CandidateChunk<'_> {
        CandidateChunk {
            admitted,
            from: OrderedFrom::First,
            size,
        }
    }

    #[test]
    fn a_chunk_names_the_first_candidates_and_whether_more_follow() {
        let index = seeded();
        let ids = [uri("urn:ngsi-ld:Vehicle:A"), uri("urn:ngsi-ld:Vehicle:B"), uri("urn:ngsi-ld:Vehicle:C")];
        for (offset, id) in [0.1, 0.2, 0.3].into_iter().zip(&ids) {
            index.replace_entity(id.clone(), [(key(), &point(offset, offset))]);
        }
        assert_eq!(
            index.ordered(&key(), &GeoRel::Within, &square(0.0, 0.0, 1.0), chunk_of(Admitted::Every, 2)),
            Some(OrderedAnswer {
                ids: ids[..2].to_vec(),
                extent: CandidateExtent::Prefix,
                density: CandidateDensity::Dense,
            })
        );
        assert_eq!(
            index.ordered(&key(), &GeoRel::Within, &square(0.0, 0.0, 1.0), chunk_of(Admitted::Every, 3)),
            Some(complete(ids))
        );
    }

    /// A request naming its entities is answered by no other, so the chunk
    /// names and counts the named ones alone.
    #[test]
    fn a_query_among_named_entities_names_and_counts_only_them() {
        let index = seeded();
        let ids = [uri("urn:ngsi-ld:Vehicle:A"), uri("urn:ngsi-ld:Vehicle:B"), uri("urn:ngsi-ld:Vehicle:C")];
        for (offset, id) in [0.1, 0.2, 0.3].into_iter().zip(&ids) {
            index.replace_entity(id.clone(), [(key(), &point(offset, offset))]);
        }
        let named = HashSet::from([ids[2].clone()]);
        assert_eq!(
            index.ordered(&key(), &GeoRel::Within, &square(0.0, 0.0, 1.0), chunk_of(Admitted::Every, 1)),
            Some(OrderedAnswer {
                ids: vec![ids[0].clone()],
                extent: CandidateExtent::Prefix,
                density: CandidateDensity::Dense,
            })
        );
        assert_eq!(
            index.ordered(&key(), &GeoRel::Within, &square(0.0, 0.0, 1.0), chunk_of(Admitted::Among(&named), 1)),
            Some(complete([ids[2].clone()]))
        );
    }

    #[test]
    fn an_entry_meeting_both_halves_of_a_split_envelope_fills_a_chunk_of_one() {
        let index = seeded();
        let id = uri("urn:ngsi-ld:Building:straddling");
        let cut = GeometryForm::MultiPolygon(boxes(&[(179.9990, -17.0005, 180.0, -16.9995), (-180.0, -17.0005, -179.9990, -16.9995)]));
        index.replace_entity(id.clone(), [(key(), &cut)]);
        assert_eq!(
            index.ordered(&key(), &near(Some("300"), None), &point(179.999, -17.0), chunk_of(Admitted::Every, 1)),
            Some(complete([id]))
        );
    }

    #[test]
    fn a_removed_entity_stops_matching() {
        let index = seeded();
        let id = identifier("urn:ngsi-ld:Vehicle:A");
        index.replace_entity(IdentifierSpelling::from(&id), [(key(), &point(0.0, 0.0))]);
        index.remove(&id);
        assert_eq!(found(&index, &GeoRel::Intersects, &square(-10.0, -10.0, 20.0)), Some(OrderedAnswer::none()));
    }

    /// IETF RFC 8141 section 3 makes two URNs that differ only in an
    /// f-component equivalent, but the store holds them as two entities, so
    /// the index keeps, names and removes them apart.
    #[test]
    fn urns_differing_only_in_an_f_component_are_two_entities() {
        let index = seeded();
        let plain = identifier("urn:ngsi-ld:Vehicle:A");
        let fragment = identifier("urn:ngsi-ld:Vehicle:A#front");
        index.replace_entity(IdentifierSpelling::from(&plain), [(key(), &point(0.0, 0.0))]);
        index.replace_entity(IdentifierSpelling::from(&fragment), [(key(), &point(0.5, 0.5))]);
        assert_eq!(
            found(&index, &GeoRel::Within, &square(0.0, 0.0, 1.0)),
            Some(complete([IdentifierSpelling::from(&plain), IdentifierSpelling::from(&fragment)]))
        );

        index.remove(&plain);
        assert_eq!(
            found(&index, &GeoRel::Within, &square(0.0, 0.0, 1.0)),
            Some(complete([IdentifierSpelling::from(&fragment)]))
        );
    }

    #[test]
    fn a_rebuilt_scope_answers_the_same_as_one_built_by_replacements() {
        let replaced = seeded();
        let rebuilt = SpatialEntityIndex::new();
        let mut entries = Vec::new();
        for step in 0..50 {
            let id = uri(&format!("urn:ngsi-ld:V:{step}"));
            let geometry = point(f64::from(step) * 0.001, 0.0);
            entries.extend(SpatialEntry::new(id.clone(), &geometry));
            replaced.replace_entity(id, [(key(), &geometry)]);
        }
        rebuilt.rebuild(
            &TenantRef::UnnamedDefault,
            &location(),
            HashMap::from([(key(), entries)]),
            rebuilt.current_generation(),
        );

        let reference = square(0.01, 0.0, 0.005);
        assert_eq!(
            found(&replaced, &GeoRel::Intersects, &reference),
            found(&rebuilt, &GeoRel::Intersects, &reference)
        );
    }

    #[test]
    fn a_stale_rebuild_snapshot_does_not_clobber_a_newer_replacement() {
        // The rebuild captures its snapshot generation, then a live write lands
        // before the (empty) snapshot is applied. The rebuild must keep the
        // newer state, or the write is lost.
        let index = SpatialEntityIndex::new();
        let snapshot = index.current_generation();
        let id = uri("urn:ngsi-ld:Vehicle:new");
        index.replace_entity(id.clone(), [(key(), &point(0.0, 0.0))]);

        index.rebuild(&TenantRef::UnnamedDefault, &location(), HashMap::new(), snapshot);

        assert_eq!(found(&index, &GeoRel::Intersects, &square(0.0, 0.0, 0.5)), Some(complete([id])));
    }

    #[test]
    fn an_anticipated_geometry_widens_the_candidates_until_the_change_settles() {
        let index = seeded();
        let id = uri("urn:ngsi-ld:Vehicle:A");
        index.replace_entity(id.clone(), [(key(), &point(0.0, 0.0))]);
        index.anticipate_entity(id.clone(), [(key(), &point(10.0, 10.0))]);

        assert_eq!(found(&index, &GeoRel::Intersects, &square(0.0, 0.0, 0.5)), Some(complete([id.clone()])));
        assert_eq!(found(&index, &GeoRel::Intersects, &square(10.0, 10.0, 0.5)), Some(complete([id.clone()])));

        index.replace_entity(id.clone(), [(key(), &point(10.0, 10.0))]);
        assert_eq!(found(&index, &GeoRel::Intersects, &square(0.0, 0.0, 0.5)), Some(OrderedAnswer::none()));
        assert_eq!(found(&index, &GeoRel::Intersects, &square(10.0, 10.0, 0.5)), Some(complete([id])));
    }

    #[test]
    fn a_polygon_entity_contains_a_point_reference() {
        let index = seeded();
        let id = uri("urn:ngsi-ld:Building:Hall");
        index.replace_entity(id.clone(), [(key(), &square(0.0, 0.0, 1.0))]);
        assert_eq!(found(&index, &GeoRel::Contains, &point(0.5, 0.5)), Some(complete([id])));
    }

    /// `equals` is the store's to decide: the index keeps every entry whose
    /// envelope meets the reference's, because handing back fewer candidates
    /// than match is the one thing an optimisation may not do.
    #[test]
    fn equals_admits_every_envelope_intersecting_candidate_and_leaves_the_decision_to_the_store() {
        let index = seeded();
        let id = uri("urn:ngsi-ld:Region:A");
        index.replace_entity(id.clone(), [(key(), &square(0.0, 0.0, 1.0))]);

        assert_eq!(found(&index, &GeoRel::Equals, &square(0.0, 0.0, 1.0)), Some(complete([id.clone()])));
        assert_eq!(found(&index, &GeoRel::Equals, &square(0.0, 0.0, 2.0)), Some(complete([id])));
        assert_eq!(found(&index, &GeoRel::Equals, &square(50.0, 50.0, 1.0)), Some(OrderedAnswer::none()));
    }

    /// Clause 4.10: an entity matches when any instance of the target
    /// `GeoProperty` meets the restriction, so a partition may hold one entry
    /// per instance and reports the entity once however many match.
    #[test]
    fn every_placement_of_an_entity_in_one_partition_is_indexed_and_reported_once() {
        let index = seeded();
        let id = uri("urn:ngsi-ld:Region:A");
        index.replace_entity(id.clone(), [(key(), &square(0.0, 0.0, 1.0)), (key(), &square(40.0, 40.0, 1.0))]);

        assert_eq!(found(&index, &GeoRel::Within, &square(0.0, 0.0, 5.0)), Some(complete([id.clone()])));
        assert_eq!(found(&index, &GeoRel::Within, &square(40.0, 40.0, 5.0)), Some(complete([id.clone()])));
        assert_eq!(found(&index, &GeoRel::Intersects, &square(0.0, 0.0, 80.0)), Some(complete([id])));
    }

    #[test]
    fn replacing_an_entity_drops_the_placements_it_no_longer_has() {
        let index = seeded();
        let id = uri("urn:ngsi-ld:Region:A");
        index.replace_entity(id.clone(), [(key(), &square(0.0, 0.0, 1.0)), (key(), &square(40.0, 40.0, 1.0))]);
        index.replace_entity(id.clone(), [(key(), &square(0.0, 0.0, 1.0))]);

        assert_eq!(found(&index, &GeoRel::Within, &square(40.0, 40.0, 5.0)), Some(OrderedAnswer::none()));
        assert_eq!(found(&index, &GeoRel::Within, &square(0.0, 0.0, 5.0)), Some(complete([id])));
    }

    #[test]
    fn overlaps_matches_a_partial_intersection() {
        let index = seeded();
        let id = uri("urn:ngsi-ld:Region:A");
        index.replace_entity(id.clone(), [(key(), &square(0.0, 0.0, 1.0))]);
        assert_eq!(found(&index, &GeoRel::Overlaps, &square(0.5, 0.5, 1.0)), Some(complete([id])));
    }

    /// The partitions the mutation sequences write to: two types under
    /// `location`.
    fn keys() -> [SpatialKey; 2] {
        [
            key(),
            SpatialKey::new(TenantRef::UnnamedDefault, IriBuf::from(iri!("https://example.org/Building")), location()),
        ]
    }

    /// One mutation of a property test's sequence, on entities and partitions
    /// named by their index.
    #[derive(Debug, Clone)]
    enum Step {
        /// Replace every entry of an entity with points in partitions.
        Replace(usize, Vec<(usize, f64, f64)>),
        /// Add points an entity may be about to convey.
        Anticipate(usize, Vec<(usize, f64, f64)>),
        /// Remove every entry of an entity.
        Remove(usize),
        /// Capture the generation the next rebuild's snapshot is read at.
        Capture,
        /// Rebuild the scope from a snapshot of entity points by partition.
        Rebuild(Vec<(usize, usize, f64, f64)>),
    }

    fn steps() -> impl Strategy<Value = Vec<Step>> {
        let entity = 0..6_usize;
        let placed = || vec((0..2_usize, -5.0..5.0_f64, -5.0..5.0_f64), 0..3);
        let step = prop_oneof![
            (entity.clone(), placed()).prop_map(|(entity, placements)| Step::Replace(entity, placements)),
            (entity.clone(), placed()).prop_map(|(entity, placements)| Step::Anticipate(entity, placements)),
            entity.clone().prop_map(Step::Remove),
            Just(Step::Capture),
            vec((entity, 0..2_usize, -5.0..5.0_f64, -5.0..5.0_f64), 0..8).prop_map(Step::Rebuild),
        ];
        vec(step, 1..30)
    }

    fn entity_of(entity: usize) -> IdentifierSpelling {
        uri(&format!("urn:ngsi-ld:V:{entity}"))
    }

    /// The points of `placements`, each in the partition it names.
    fn placed(placements: &[(usize, f64, f64)]) -> Vec<(SpatialKey, GeometryForm)> {
        placements.iter().map(|&(partition, x, y)| (keys()[partition].clone(), point(x, y))).collect()
    }

    /// Apply `step` to `index`, `generation` holding the last captured one.
    fn apply(index: &SpatialEntityIndex, step: &Step, generation: &mut u64) {
        match step {
            Step::Replace(entity, placements) => {
                let placed = placed(placements);
                index.replace_entity(entity_of(*entity), placed.iter().map(|(key, geometry)| (key.clone(), geometry)));
            }
            Step::Anticipate(entity, placements) => {
                let placed = placed(placements);
                index.anticipate_entity(entity_of(*entity), placed.iter().map(|(key, geometry)| (key.clone(), geometry)));
            }
            Step::Remove(entity) => index.remove(&identifier(entity_of(*entity).as_str())),
            Step::Capture => *generation = index.current_generation(),
            Step::Rebuild(snapshot) => {
                let mut entries: HashMap<SpatialKey, Vec<SpatialEntry>> = HashMap::new();
                for &(entity, partition, x, y) in snapshot {
                    entries
                        .entry(keys()[partition].clone())
                        .or_default()
                        .extend(SpatialEntry::new(entity_of(entity), &point(x, y)));
                }
                index.rebuild(&TenantRef::UnnamedDefault, &location(), entries, *generation);
            }
        }
    }

    /// The identifier and the box of every entry, as the tree yields them
    /// and as its identifier order holds them, each sorted.
    type Held = Vec<(String, [f64; 2], [f64; 2])>;

    fn held(index: &SpatialEntityIndex, key: &SpatialKey) -> (Held, Held) {
        let sorted = |mut held: Held| {
            held.sort_by(|left, right| {
                left.0
                    .cmp(&right.0)
                    .then(left.1[0].total_cmp(&right.1[0]))
                    .then(left.1[1].total_cmp(&right.1[1]))
            });
            held
        };
        index
            .tree
            .read_partition(key, |tree, order| {
                let in_tree = tree
                    .iter()
                    .map(|entry| (entry.id().to_string(), entry.envelope().lower(), entry.envelope().upper()));
                let in_order = order
                    .range::<str>(..)
                    .flat_map(|(id, boxes)| boxes.iter().map(move |envelope| (id.to_string(), envelope.lower(), envelope.upper())));
                (sorted(in_tree.collect()), sorted(in_order.collect()))
            })
            .unwrap_or_default()
    }

    proptest! {
        #[test]
        fn the_ordered_view_holds_every_entry_the_tree_holds(steps in steps()) {
            let index = SpatialEntityIndex::new();
            let mut generation = index.current_generation();
            for step in &steps {
                apply(&index, step, &mut generation);
                for key in keys() {
                    let (in_tree, in_order) = held(&index, &key);
                    assert_eq!(in_order, in_tree, "{step:?} in {key:?}");
                }
            }
        }
    }

    #[test]
    fn an_answer_names_an_entity_held_under_its_old_and_new_box_once() {
        let index = seeded();
        let id = uri("urn:ngsi-ld:Vehicle:A");
        index.replace_entity(id.clone(), [(key(), &point(0.0, 0.0))]);
        index.anticipate_entity(id.clone(), [(key(), &point(0.1, 0.1))]);
        assert_eq!(found(&index, &GeoRel::Intersects, &square(0.0, 0.0, 1.0)), Some(complete([id])));
        let boxes = index
            .tree
            .read_partition(&key(), |_, order| order.boxes_of("urn:ngsi-ld:Vehicle:A").map(<[AABB<[f64; 2]>]>::len));
        assert_eq!(boxes, Some(Some(2)));
    }

    /// The grid of 10 000 points, 0.001 degrees apart from the origin.
    fn grid() -> SpatialEntityIndex {
        let index = seeded();
        for column in 0..100_u32 {
            for row in 0..100_u32 {
                let id = uri(&format!("urn:ngsi-ld:Vehicle:{column:03}-{row:03}"));
                index.replace_entity(id, [(key(), &point(f64::from(column) * 0.001, f64::from(row) * 0.001))]);
            }
        }
        index
    }

    /// One box around the diagonal holds the whole grid, and the 32 boxes
    /// along it the points beside it too; the segment holds the 100 points
    /// on it alone.
    #[test]
    fn a_diagonal_line_names_only_the_entities_on_it() {
        let answer = found(&grid(), &GeoRel::Intersects, &line(&[(0.0, 0.0), (0.1, 0.1)])).expect("a line has a reach");
        let diagonal: Vec<IdentifierSpelling> = (0..100_u32).map(|step| uri(&format!("urn:ngsi-ld:Vehicle:{step:03}-{step:03}"))).collect();
        assert_eq!(answer.extent, CandidateExtent::Complete);
        assert_eq!(answer.ids, diagonal);
    }

    /// The grid points a route of three segments passes through, by column
    /// and row: along row 10 from column 10 to 50, up column 50 to row 60,
    /// then down to (90, 20), where column and row add up to 110.
    fn on_route(column: u32, row: u32) -> bool {
        (row == 10 && (10..=50).contains(&column)) || (column == 50 && (10..=60).contains(&row)) || ((50..=90).contains(&column) && column + row == 110)
    }

    /// The rectangles along the route hold the grid points beside it; the
    /// index names the points on it alone, read from the R-tree and walked
    /// in identifier order alike.
    #[test]
    fn a_route_names_no_point_beside_it() {
        let index = grid();
        let route = line(&[(0.010, 0.010), (0.050, 0.010), (0.050, 0.060), (0.090, 0.020)]);
        let expected: Vec<IdentifierSpelling> = (0..100_u32)
            .flat_map(|column| (0..100_u32).map(move |row| (column, row)))
            .filter(|(column, row)| on_route(*column, *row))
            .map(|(column, row)| uri(&format!("urn:ngsi-ld:Vehicle:{column:03}-{row:03}")))
            .collect();
        let answer = found(&index, &GeoRel::Intersects, &route).expect("a line has a reach");
        assert_eq!(answer.extent, CandidateExtent::Complete);
        assert_eq!(answer.ids, expected);
        let chunk = CandidateChunk {
            admitted: Admitted::Every,
            from: OrderedFrom::First,
            size: 10,
        };
        let walked = index.ordered(&key(), &GeoRel::Intersects, &route, chunk).expect("a seeded scope answers");
        assert_eq!(walked.extent, CandidateExtent::Prefix);
        assert_eq!(walked.ids, expected[..10]);
    }

    /// The route runs between the grid points, 0.0005 degrees from the
    /// nearest along its first two segments and 0.00022 along its third.
    #[test]
    fn a_route_between_the_points_names_none() {
        let route = line(&[(0.0105, 0.0105), (0.0505, 0.0105), (0.0505, 0.0605), (0.0905, 0.0405)]);
        let answer = found(&grid(), &GeoRel::Intersects, &route).expect("a line has a reach");
        assert_eq!(answer.extent, CandidateExtent::Complete);
        assert_eq!(answer.ids, Vec::<IdentifierSpelling>::new());
    }

    /// 4 000 m from the centre of the grid leaves out the points of the box
    /// around it, and names every other.
    #[test]
    fn a_sparse_far_query_names_only_entities_outside_the_exclusion() {
        let index = grid();
        let centre = point(0.05, 0.05);
        let ReachRegion::Outside(exclusion) = ReachRegion::of(&near(None, Some("4000")), &PlanarGeometry::project(&centre)) else {
            panic!("a minimum distance alone excludes a box");
        };
        let mut outside: Vec<IdentifierSpelling> = (0..100_u32)
            .flat_map(|column| (0..100_u32).map(move |row| (column, row)))
            .filter(|(column, row)| {
                let (x, y) = (f64::from(*column) * 0.001, f64::from(*row) * 0.001);
                !(exclusion.min().x < x && x < exclusion.max().x && exclusion.min().y < y && y < exclusion.max().y)
            })
            .map(|(column, row)| uri(&format!("urn:ngsi-ld:Vehicle:{column:03}-{row:03}")))
            .collect();
        outside.sort();
        let answer = found(&index, &near(None, Some("4000")), &centre).expect("a minimum distance alone has a reach");
        assert!(outside.len() < 10_000, "the box holds some of the grid");
        assert_eq!(
            answer,
            OrderedAnswer {
                ids: outside,
                extent: CandidateExtent::Complete,
                density: CandidateDensity::Sparse,
            }
        );
    }
}
