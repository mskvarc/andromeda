//! The envelope of a distance horizon around an `orderFrom` reference, which
//! a page sorted nearest the reference first narrows its Entities to
//! (clause 4.23.1).
//!
//! The page tests the envelope on the box of each Entity's hoisted
//! `location`. A semi-join on the geo-query tests it on the box of each
//! hoisted default instance it reads, or, where the reference is one point
//! and the geo-query's reach and the envelope each take one rectangle and
//! meet, the lens where the two regions meet ([`HorizonEnvelope::lens_test`]). An instance that meets the geo-query
//! and has a point within the horizon passes either, so the semi-join drops
//! no Entity the page needs.
//!
//! The semi-join also measures each hoisted default instance it reads with
//! the ordering's own measure and keeps those within the horizon widened by
//! [`MEASURE_SLACK_METRES`]. The envelope is a box around a circle, so the
//! box test alone passes every instance in its corners, and where a
//! geo-query's region lies off the reference those corners hold most of what
//! the box test passes. An Entity the page returns is measured within the
//! horizon on that same instance, so the test drops none of them.
//!
//! The two measures are separate evaluations of one expression, and they
//! need not agree to the bit. `ST_DistanceSphere` measures through the
//! geography distance, which caches the argument it sees repeated, the
//! reference, from the second row an expression evaluates on, and measures
//! the pair in the opposite argument order once it does. The spherical
//! formula is not symmetric in floating point, so one instance measured
//! first by one expression and later by the other reads two values one
//! nanometre step apart after rounding: from `(14.5, 46.05)`, a point at
//! `(14.459386, 46.002835)` measures 6110.412097465 m one way and
//! 6110.412097464 m the other. An Entity at exactly the horizon could then
//! fail an unwidened test while the page sorts it within the horizon, and a
//! co-located Entity sorted after it would take its place in the window.

use crate::{
    error::RenderError,
    geo_reference::GeoReference,
    ordering::order_geography::spherical_distance,
    stored_geometry::{GeometryBox, horizon_box_test, lens_box_test},
};
use andromeda_ngsi_ld_geometry::{distance_horizon::DistanceHorizon, geo_rel::GeoRel, geometry::Geometry, reach_region::ReachRegion};
use andromeda_postgresql_encoding::ewkb::encode;
use sea_query::{ExprTrait, SimpleExpr};

/// How far past the horizon, in metres, the distance test keeps an
/// instance: two evaluations of the ordering's measure on one instance
/// differ by a few nanometres at most (about 7.5e-9 m over 400 000 pairs from
/// a few metres to antipodal), so a millimetre keeps every instance the
/// ordering measures within the horizon and admits no more than a ring one
/// millimetre wide.
pub const MEASURE_SLACK_METRES: f64 = 1e-3;

/// How a semi-join on a geo-query reads the hoisted default instances of
/// `location` within the envelope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HorizonBoxes {
    /// One disjunction of the rectangles of the lens where the geo-query's
    /// reach and the envelope's region meet ([`HorizonEnvelope::lens_test`]),
    /// which change with every horizon and every reference.
    Lens,
    /// The envelope's box test beside the box test of the geo-query's reach.
    EnvelopeBesideReach,
}

/// The envelope every geometry with a point within a horizon of a reference
/// lies in, the distance measured on the sphere the `location` ordering
/// measures on.
#[derive(Debug, Clone, Copy)]
pub struct HorizonEnvelope<'g> {
    /// The `orderFrom` reference, read as the statement reads it.
    reference: GeoReference<'g>,
    /// The distance from the reference the envelope reaches, in metres.
    horizon: DistanceHorizon,
}

impl<'g> HorizonEnvelope<'g> {
    /// The envelope of the points within `horizon` of `reference`.
    #[must_use]
    pub const fn new(reference: GeoReference<'g>, horizon: DistanceHorizon) -> HorizonEnvelope<'g> {
        HorizonEnvelope { reference, horizon }
    }

    /// `subject`, a box a spatial index keys, meeting the envelope, a test
    /// the index serves ([`horizon_box_test`]); `None` for a reference with
    /// no coordinates.
    #[must_use]
    pub fn box_test(&self, subject: &GeometryBox) -> Option<SimpleExpr> {
        horizon_box_test(&self.reference, self.horizon, subject)
    }

    /// `subject`, a box a spatial index keys, meeting the lens where the
    /// envelope's region and the reach of `georel` against `reference` meet,
    /// a test the index serves ([`lens_box_test`]) that every geometry
    /// meeting the relation with a point within the horizon passes; `None`
    /// where no lens is cut, and the reader tests the envelope and the reach
    /// each on its own.
    #[must_use]
    pub fn lens_test(&self, georel: &GeoRel, reference: &GeoReference<'_>, subject: &GeometryBox) -> Option<SimpleExpr> {
        lens_box_test(&self.reference, self.horizon, georel, reference, subject)
    }

    /// How a semi-join on the geo-query `georel` against `reference` reads
    /// the hoisted default instances of `location` within the envelope: in
    /// the lens where one is cut ([`ReachRegion::within_horizon`]), as
    /// [`HorizonEnvelope::lens_test`] tests them, else in the envelope beside
    /// the reach.
    #[must_use]
    pub fn boxes(&self, georel: &GeoRel, reference: &Geometry) -> HorizonBoxes {
        let lens = ReachRegion::within_horizon(georel, &reference.planar(), &self.reference.geometry().planar(), self.horizon);
        match lens {
            Some(_) => HorizonBoxes::Lens,
            None => HorizonBoxes::EnvelopeBesideReach,
        }
    }

    /// `geometry`, a hoisted `location` standing at the statement's instant,
    /// measured by the `location` ordering's spherical distance
    /// ([`spherical_distance`]) at most the horizon widened by
    /// [`MEASURE_SLACK_METRES`] from the reference: the test the envelope's
    /// box bounds, which no index serves. Every instance the ordering
    /// measures within the horizon passes, however its two measures round.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::ReferenceGeometryEncoding`] when the reference
    /// has no EWKB spelling the store can bind.
    pub fn distance_test(&self, geometry: SimpleExpr) -> Result<SimpleExpr, RenderError> {
        let ewkb = encode(self.reference.geometry().form())?.to_vec();
        Ok(spherical_distance(geometry, &ewkb, self.reference.reading()).lte(self.horizon.metres() + MEASURE_SLACK_METRES))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        geo_reference::{GeoReference, ReferenceReading},
        ordering::horizon_envelope::{HorizonBoxes, HorizonEnvelope, MEASURE_SLACK_METRES},
        stored_geometry::{StoredGeometry, horizon_box_test},
    };
    use andromeda_ngsi_ld_geometry::{distance_horizon::DistanceHorizon, geo_rel::GeoRel, geometry::Geometry, positive_distance::PositiveDistance};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, Expr, PostgresQueryBuilder, Query, Value};
    use std::str::FromStr;

    /// A 1 km circle around (1, 2) meets the envelope of 4.8 km around
    /// (1.05, 2), 5.57 km east of it, so its hoisted default instances are
    /// read in the lens; the envelope of 4 km stops short of the circle's box,
    /// and they are read in the envelope beside the reach.
    #[test]
    fn a_semi_join_reads_the_lens_where_the_reach_meets_the_envelope() {
        let point =
            |longitude: f64| serde_json::from_value::<Geometry>(serde_json::json!({ "type": "Point", "coordinates": [longitude, 2.0] })).expect("point parses");
        let (centre, origin) = (point(1.0), point(1.05));
        let near = GeoRel::Near {
            max_distance: Some(PositiveDistance::from_str("1000").expect("positive distance")),
            min_distance: None,
        };
        let boxes = |metres: f64| {
            HorizonEnvelope::new(
                GeoReference::new(&origin, ReferenceReading::Inline),
                DistanceHorizon::try_from(metres).expect("a horizon"),
            )
            .boxes(&near, &centre)
        };
        assert_eq!((boxes(4_800.0), boxes(4_000.0)), (HorizonBoxes::Lens, HorizonBoxes::EnvelopeBesideReach));
    }

    #[test]
    fn the_envelope_tests_a_box_as_the_horizon_box_test_of_its_reference() {
        let point = serde_json::from_value::<Geometry>(serde_json::json!({ "type": "Point", "coordinates": [14.5, 46.05] })).expect("point parses");
        let reference = GeoReference::new(&point, ReferenceReading::Once);
        let horizon = DistanceHorizon::try_from(812.0).expect("a horizon");
        let subject = StoredGeometry::valid(Expr::col(Alias::new("reach")), Expr::col(Alias::new("location"))).indexed_box();
        let rendered = |test| Query::select().and_where(test).to_string(PostgresQueryBuilder);
        assert_eq!(
            rendered(HorizonEnvelope::new(reference, horizon).box_test(&subject).expect("a point has coordinates")),
            rendered(horizon_box_test(&reference, horizon, &subject).expect("a point has coordinates"))
        );
    }

    /// An instance the page sorts at exactly 812 m can measure one rounding
    /// step farther in the test's own evaluation, so the bound is the horizon
    /// widened by the slack and never the horizon itself.
    #[test]
    fn the_distance_test_keeps_an_instance_one_rounding_step_past_the_horizon() {
        let point = serde_json::from_value::<Geometry>(serde_json::json!({ "type": "Point", "coordinates": [14.5, 46.05] })).expect("point parses");
        let envelope = HorizonEnvelope::new(
            GeoReference::new(&point, ReferenceReading::Inline),
            DistanceHorizon::try_from(812.0).expect("a horizon"),
        );
        let test = envelope.distance_test(Expr::col(Alias::new("location"))).expect("a point encodes");
        let (_, values) = Query::select().and_where(test).build(PostgresQueryBuilder);
        let bounds: Vec<f64> = values
            .iter()
            .filter_map(|value| if let Value::Double(Some(metres)) = value { Some(*metres) } else { None })
            .collect();
        assert_eq!(bounds, vec![812.0 + MEASURE_SLACK_METRES]);
    }

    /// The test is the spherical distance the `location` ordering sorts by,
    /// against the horizon widened by the slack in metres, with the reference
    /// read once for a statement planned without its values.
    #[test]
    fn the_distance_test_measures_the_ordering_distance_within_the_horizon() {
        let point = serde_json::from_value::<Geometry>(serde_json::json!({ "type": "Point", "coordinates": [14.5, 46.05] })).expect("point parses");
        let envelope = HorizonEnvelope::new(
            GeoReference::new(&point, ReferenceReading::Once),
            DistanceHorizon::try_from(812.0).expect("a horizon"),
        );
        let test = envelope
            .distance_test(Expr::col((Alias::new("geo_default"), Alias::new("location"))))
            .expect("a point encodes");
        assert_statement_snapshot!(
            "horizon-envelope-the-distance-test-measures-the-ordering-distance-within-the-horizon",
            Query::select().and_where(test).to_owned()
        );
    }
}
