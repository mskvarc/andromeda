//! The subscription half of the spatial index: which subscriptions' places an
//! entity change falls inside.

use crate::{
    key::SpatialKey,
    partitioned_rtree::{Indexed, PartitionedRTree, WriteTracking, id_order::UnkeptIdOrder},
    subscription::entry::SubEntry,
};
use andromeda_ngsi_ld_geometry::{great_circle_reach::repaired_great_circle_bounds, planar::PlanarGeometry};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use rstar::AABB;

/// Thread-safe R-tree cache of the boxes subscription `geoQ`s match inside.
///
/// The inverse of the entity index: one entity change reaches the O(log n)
/// subscriptions whose box it meets instead of every geo-enabled subscription
/// the broker holds. A thin reading over the shared [`PartitionedRTree`]. It
/// judges no relation: the subscription matcher holds each `geoQ` and judges
/// every box hit once, exactly.
///
/// A change is matched by place alone, so the partitions keep no identifier
/// order.
#[derive(Debug)]
pub struct SpatialSubscriptionIndex {
    /// Subscription boxes, partitioned by `(tenant, type, geoproperty)`.
    tree: PartitionedRTree<SubEntry, UnkeptIdOrder>,
}

// Manual because the partitioned tree must be told not to record live
// mutations, which no derived default could choose.
impl Default for SpatialSubscriptionIndex {
    fn default() -> SpatialSubscriptionIndex {
        SpatialSubscriptionIndex::new()
    }
}

impl SpatialSubscriptionIndex {
    /// An empty index.
    #[must_use]
    pub fn new() -> SpatialSubscriptionIndex {
        // The subscription cache mirrors the subscription store change by
        // change and is reloaded wholesale rather than rebuilt from a snapshot,
        // so nothing is recorded for a rebuild to respect.
        SpatialSubscriptionIndex {
            tree: PartitionedRTree::new(WriteTracking::Unrecorded),
        }
    }

    /// Every subscription in one partition whose box the given entity geometry
    /// meets: a superset of the subscriptions whose `geoQ` it satisfies, which
    /// the caller judges.
    ///
    /// Takes the entity's horizontal projection rather than its geometry, so a
    /// caller probing several partitions with one geometry projects it once and
    /// the index never copies the positions.
    pub fn box_hits(&self, key: &SpatialKey, entity_geometry: &PlanarGeometry) -> Vec<Identifier> {
        // Great-circle bounds, so a `near` subscription is found beside the
        // bulge of a long entity edge as well as beside its vertices, grown
        // over the arcs of the entity's repair, which the entity index and
        // the store's reach box it by too.
        let Some(rect) = repaired_great_circle_bounds(entity_geometry) else {
            return Vec::new();
        };
        let envelope = AABB::from_corners([rect.min().x, rect.min().y], [rect.max().x, rect.max().y]);
        self.tree
            .read_partition(key, |tree, _| {
                // clone: the answer outlives the partition's guard
                tree.intersecting(envelope).map(|entry| entry.subscription_id.clone()).collect()
            })
            .unwrap_or_default()
    }

    /// Insert or replace one subscription's entry under one partition.
    ///
    /// Only this partition's copy of the subscription is replaced, not every
    /// partition it appears in: a subscription with several `entities`
    /// selectors is indexed once per selector, so a global removal here would
    /// leave only the last selector's partition standing.
    pub fn insert(&self, key: SpatialKey, entry: SubEntry) {
        // A subscription carries exactly one reference geometry, so it occupies
        // a partition once (clause 5.8.1 admits a single `geoQ`).
        let id = entry.id().clone(); // clone: the back-index takes its own copy of the identifier, which the entry keeps
        self.tree.insert_all(key, id, vec![entry]);
    }

    /// Remove every entry belonging to a subscription, across every partition.
    pub fn remove(&self, subscription_id: &Identifier) {
        self.tree.remove(subscription_id);
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        key::SpatialKey,
        partitioned_rtree::{PartitionedRTree, id_order::UnkeptIdOrder},
        subscription::{
            entry::{SubEntry, SubscriptionPlacement},
            index::SpatialSubscriptionIndex,
        },
    };
    use andromeda_ngsi_ld_geometry::{
        form::{GeometryForm, PolygonRings},
        geo_rel::GeoRel,
        line_string_coordinates::LineStringCoordinates,
        linear_ring::LinearRing,
        planar::PlanarGeometry,
        position::Position,
        positive_distance::PositiveDistance,
    };
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_tenancy::tenant_ref::TenantRef;
    use iri_rs::{IriBuf, iri};
    use std::str::FromStr;

    fn uri(id: &str) -> Identifier {
        format!("urn:ngsi-ld:Subscription:{id}").parse().expect("a valid subscription URI")
    }

    /// A change is matched by place alone, so the subscription partitions
    /// hold no second copy of their boxes.
    #[test]
    fn the_subscription_index_keeps_no_order() {
        let index = SpatialSubscriptionIndex::new();
        let tree: &PartitionedRTree<SubEntry, UnkeptIdOrder> = &index.tree;
        index.insert(key(), entry("1", &square(0.0, 0.0, 1.0), &GeoRel::Within));
        pretty_assertions::assert_eq!(tree.read_partition(&key(), |_, order| *order), Some(UnkeptIdOrder));
        pretty_assertions::assert_eq!(size_of::<UnkeptIdOrder>(), 0);
    }

    fn key() -> SpatialKey {
        SpatialKey::new(
            TenantRef::UnnamedDefault,
            IriBuf::from(iri!("https://example.org/Vehicle")),
            "https://uri.etsi.org/ngsi-ld/location".parse().expect("valid attribute name"),
        )
    }

    fn observation_space_key() -> SpatialKey {
        SpatialKey::new(
            TenantRef::UnnamedDefault,
            IriBuf::from(iri!("https://example.org/Vehicle")),
            "https://uri.etsi.org/ngsi-ld/observationSpace".parse().expect("valid attribute name"),
        )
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

    fn placement(id: &str, reference: &GeometryForm, georel: &GeoRel) -> SubscriptionPlacement {
        SubscriptionPlacement::of(uri(id), &PlanarGeometry::project(reference), georel)
    }

    fn entry(id: &str, reference: &GeometryForm, georel: &GeoRel) -> SubEntry {
        match placement(id, reference, georel) {
            SubscriptionPlacement::Boxed(entry) => entry,
            SubscriptionPlacement::Unboxed => panic!("the fixture relation has a box"),
        }
    }

    fn candidates_of(index: &SpatialSubscriptionIndex, key: &SpatialKey, entity: &GeometryForm) -> Vec<Identifier> {
        index.box_hits(key, &PlanarGeometry::project(entity))
    }

    /// A triangle (0, 0), (2, 0), (0, 2): (1.9, 1.9) lies inside its box and
    /// outside the triangle, so the hit is the box's, not the relation's.
    #[test]
    fn a_box_hit_is_returned_without_judging_the_relation() {
        let index = SpatialSubscriptionIndex::new();
        let triangle = GeometryForm::Polygon(PolygonRings::new(vec![
            LinearRing::try_new(
                [(0.0, 0.0), (2.0, 0.0), (0.0, 2.0), (0.0, 0.0)]
                    .into_iter()
                    .map(|(x, y)| Position::try_new(x, y, None).expect("a test position lies on the CRS84 axes"))
                    .collect(),
            )
            .expect("a test triangle is a closed ring"),
        ]));
        index.insert(key(), entry("tri", &triangle, &GeoRel::Within));
        pretty_assertions::assert_eq!(candidates_of(&index, &key(), &point(1.9, 1.9)), vec![uri("tri")]);
    }

    /// Clause 4.10: `disjoint` and a lone `minDistance` match away from the
    /// reference, where no box reaches; a `minDistance` beside a
    /// `maxDistance` leaves the maximum's box.
    #[test]
    fn disjoint_and_a_lone_minimum_distance_are_unboxed() {
        pretty_assertions::assert_eq!(placement("d", &square(0.0, 0.0, 1.0), &GeoRel::Disjoint), SubscriptionPlacement::Unboxed);
        pretty_assertions::assert_eq!(placement("m", &point(0.0, 0.0), &near(None, Some("300"))), SubscriptionPlacement::Unboxed);
        pretty_assertions::assert_eq!(
            placement("b", &point(0.0, 0.0), &near(Some("500"), Some("10"))),
            SubscriptionPlacement::Boxed(entry("b", &point(0.0, 0.0), &near(Some("500"), None)))
        );
    }

    #[test]
    fn a_reference_without_a_bounding_rectangle_is_unboxed() {
        let empty = GeometryForm::Polygon(PolygonRings::new(Vec::new()));
        pretty_assertions::assert_eq!(placement("e", &empty, &GeoRel::Within), SubscriptionPlacement::Unboxed);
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

    /// ETSI GS CIM 009 v1.9.1 clause 4.10 reads `overlaps` by the Simple
    /// Features relation, and both lines share the reference's second segment:
    /// the one turning back and crossing that segment overlaps it as the one
    /// leaving it does.
    #[test]
    fn an_overlaps_subscription_is_a_candidate_for_a_line_crossing_back_over_a_segment_it_shares() {
        let index = SpatialSubscriptionIndex::new();
        let reference = line(&[
            (17.041_112_899_780_3, 48.208_068_847_656_3),
            (17.044_538_497_924_8, 48.199_306_488_037_1),
            (17.049_634_933_471_7, 48.196_449_279_785_2),
            (17.052_634_9, 48.198_449_3),
        ]);
        index.insert(key(), entry("overlaps", &reference, &GeoRel::Overlaps));
        let crossing_back = line(&[
            (17.044_538_497_924_8, 48.199_306_488_037_1),
            (17.049_634_933_471_7, 48.196_449_279_785_2),
            (17.048_576_354_980_5, 48.197_162_628_173_8),
            (17.046_571_731_567_4, 48.193_210_601_806_6),
        ]);
        let control = line(&[
            (17.044_538_497_924_8, 48.199_306_488_037_1),
            (17.049_634_933_471_7, 48.196_449_279_785_2),
            (17.05, 48.19),
        ]);
        pretty_assertions::assert_eq!(candidates_of(&index, &key(), &crossing_back), vec![uri("overlaps")]);
        pretty_assertions::assert_eq!(candidates_of(&index, &key(), &control), vec![uri("overlaps")]);
    }

    #[test]
    fn an_entity_inside_a_subscriptions_area_makes_it_a_candidate() {
        let index = SpatialSubscriptionIndex::new();
        index.insert(key(), entry("sub-1", &square(0.0, 0.0, 1.0), &GeoRel::Within));
        pretty_assertions::assert_eq!(candidates_of(&index, &key(), &point(0.5, 0.5)), vec![uri("sub-1")]);
    }

    #[test]
    fn an_entity_outside_every_box_reaches_nothing() {
        let index = SpatialSubscriptionIndex::new();
        index.insert(
            key(),
            entry(
                "sub-near",
                &point(0.0, 0.0),
                &GeoRel::Near {
                    max_distance: Some(PositiveDistance::from_str("100").expect("positive distance")),
                    min_distance: None,
                },
            ),
        );
        assert_eq!(candidates_of(&index, &key(), &point(10.0, 10.0)), [] as [Identifier; 0]);
    }

    #[test]
    fn the_near_envelope_is_grown_far_enough_to_cover_the_maximum_distance() {
        let index = SpatialSubscriptionIndex::new();
        index.insert(
            key(),
            entry(
                "sub-5km",
                &point(0.0, 0.0),
                &GeoRel::Near {
                    max_distance: Some(PositiveDistance::from_str("5000").expect("positive distance")),
                    min_distance: None,
                },
            ),
        );

        // ~4 km east is 0.036 degrees at the equator; ~6 km east is 0.054.
        pretty_assertions::assert_eq!(candidates_of(&index, &key(), &point(0.036, 0.0)), vec![uri("sub-5km")]);
        assert_eq!(candidates_of(&index, &key(), &point(0.054, 0.0)), [] as [Identifier; 0]);
    }

    #[test]
    fn a_removed_subscription_stops_being_a_candidate() {
        let index = SpatialSubscriptionIndex::new();
        index.insert(key(), entry("sub-1", &square(0.0, 0.0, 1.0), &GeoRel::Within));
        index.remove(&uri("sub-1"));
        assert_eq!(candidates_of(&index, &key(), &point(0.0, 0.0)), [] as [Identifier; 0]);
    }

    #[test]
    fn a_subscription_on_one_geoproperty_is_not_a_candidate_for_another() {
        let index = SpatialSubscriptionIndex::new();
        index.insert(observation_space_key(), entry("sub-obs", &square(0.0, 0.0, 1.0), &GeoRel::Within));
        assert_eq!(candidates_of(&index, &key(), &point(0.0, 0.0)), [] as [Identifier; 0]);
    }

    #[test]
    fn a_two_selector_subscription_is_found_under_both_of_its_partitions() {
        // One subscription indexed once per `entities` selector; the second
        // insert must not wipe the first partition's entry (per-key removal).
        let index = SpatialSubscriptionIndex::new();
        index.insert(key(), entry("sub-multi", &square(0.0, 0.0, 1.0), &GeoRel::Within));
        index.insert(observation_space_key(), entry("sub-multi", &square(0.0, 0.0, 1.0), &GeoRel::Within));

        pretty_assertions::assert_eq!(candidates_of(&index, &key(), &point(0.0, 0.0)), vec![uri("sub-multi")]);
        pretty_assertions::assert_eq!(candidates_of(&index, &observation_space_key(), &point(0.0, 0.0)), vec![uri("sub-multi")]);
    }

    #[test]
    fn the_near_envelope_grows_the_longitude_axis_wider_at_high_latitude() {
        // At 60N a metre spans ~twice the longitude it does at the equator, so
        // the east-west grow must be ~2x the north-south grow rather than equal
        // to it, or the reference falls outside a too-narrow envelope.
        let entry = entry(
            "sub-north",
            &point(0.0, 60.0),
            &GeoRel::Near {
                max_distance: Some(PositiveDistance::from_str("5000").expect("positive distance")),
                min_distance: None,
            },
        );
        let width = entry.envelope.upper()[0] - entry.envelope.lower()[0];
        let height = entry.envelope.upper()[1] - entry.envelope.lower()[1];
        assert!(width > height * 1.9, "longitude grow {width} should be ~2x latitude grow {height} at 60N");
    }

    fn near(max_distance: Option<&str>, min_distance: Option<&str>) -> GeoRel {
        GeoRel::Near {
            max_distance: max_distance.map(|metres| PositiveDistance::from_str(metres).expect("positive distance")),
            min_distance: min_distance.map(|metres| PositiveDistance::from_str(metres).expect("positive distance")),
        }
    }

    /// The bowtie's written edges stay between -70 and -50 degrees of
    /// latitude. Its repair adds a vertex at (0, -60), where its edges cross
    /// on the plane, and the arc from there to (-170, -50) passes
    /// (-86.142, -87.772).
    #[test]
    fn a_near_subscription_beside_the_repaired_arc_of_a_self_crossing_entity_is_a_candidate() {
        let index = SpatialSubscriptionIndex::new();
        index.insert(key(), entry("sub-polar", &point(-86.142, -87.772), &near(Some("1000"), None)));
        let bowtie = GeometryForm::Polygon(PolygonRings::new(vec![
            LinearRing::try_new(
                [(-170.0, -50.0), (170.0, -70.0), (170.0, -50.0), (-170.0, -70.0), (-170.0, -50.0)]
                    .into_iter()
                    .map(|(x, y)| Position::try_new(x, y, None).expect("a test position lies on the CRS84 axes"))
                    .collect(),
            )
            .expect("a test bowtie is a closed ring"),
        ]));
        pretty_assertions::assert_eq!(candidates_of(&index, &key(), &bowtie), vec![uri("sub-polar")]);
    }

    #[test]
    fn a_near_subscription_across_the_antimeridian_matches_the_other_side() {
        let index = SpatialSubscriptionIndex::new();
        index.insert(key(), entry("sub-fiji", &point(179.999, -17.0), &near(Some("300"), None)));
        pretty_assertions::assert_eq!(candidates_of(&index, &key(), &point(-179.9995, -17.0)), vec![uri("sub-fiji")]);
    }
}
