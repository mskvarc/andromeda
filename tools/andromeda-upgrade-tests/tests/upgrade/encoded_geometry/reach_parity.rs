//! The great-circle reach the upgrade stores beside a converted geometry
//! covers the reach the broker's own write computes for it, extends past it
//! by no more than its widening, is kept wherever the write keeps one, and is
//! left out where a write leaves it out.

use crate::{
    encoded_geometry::{
        converted::{stored_reach, written_reach},
        rectangle::Rectangle,
        written::FOOTPRINT,
    },
    fixtures::{
        current_state::{insert_encoded_geometry_attribute, insert_entity, intern_attribute},
        rehearsal::at,
        test_error::UpgradeTestError,
    },
};
use andromeda_upgrade_tests::release_schema::SealedRelease;
use pretty_assertions::assert_eq;

/// The degrees the upgrade widens a reach by on every side, with room for
/// the rounding of the two computations.
const WIDENING: f64 = 1e-6 + 1e-9;

/// A ring around the north pole whose edge across the antimeridian lies
/// south of the equator, so that edge reaches the south pole and no edge
/// reaches the north pole: only the polygon's holding of the north pole
/// does.
const NORTH_POLE_RING: &str = r#"{"type":"Polygon","coordinates":[[[170,-5],[-170,-5],[-100,40],[0,80],[100,40],[170,-5]]]}"#;

/// A ring around the north pole whose edge across the antimeridian lies
/// south of the equator, with a hole holding the pole whose edge across the
/// antimeridian lies south of the equator too, so the hole decides that the
/// polygon holds no pole.
const NORTH_POLE_HOLE: &str =
    r#"{"type":"Polygon","coordinates":[[[170,-20],[-170,-20],[-100,30],[0,70],[100,30],[170,-20]],[[170,-5],[-170,-5],[-100,40],[0,80],[100,40],[170,-5]]]}"#;

/// What a write stores as the reach of a geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WrittenReach {
    /// The geometry bows past its planar box by more than the tolerance.
    Kept,
    /// The geometry stays within the tolerance of its planar box.
    LeftOut,
}

/// Each written geometry, beside whether a write keeps its reach.
const CORPUS: [(&str, WrittenReach); 15] = [
    (r#"{"type":"Point","coordinates":[8.8072,53.0758]}"#, WrittenReach::LeftOut),
    (r#"{"type":"LineString","coordinates":[[10.0,45.0],[10.0127,45.0]]}"#, WrittenReach::LeftOut),
    (r#"{"type":"LineString","coordinates":[[0,0],[90,0]]}"#, WrittenReach::LeftOut),
    (r#"{"type":"LineString","coordinates":[[-30,60],[30,60]]}"#, WrittenReach::Kept),
    (r#"{"type":"LineString","coordinates":[[-30,-60],[30,-60]]}"#, WrittenReach::Kept),
    (r#"{"type":"LineString","coordinates":[[170,0],[-170,0]]}"#, WrittenReach::Kept),
    (r#"{"type":"LineString","coordinates":[[-30,60,100],[30,60,200]]}"#, WrittenReach::Kept),
    (
        r#"{"type":"Polygon","coordinates":[[[0,80],[90,80],[180,80],[-90,80],[0,80]]]}"#,
        WrittenReach::Kept,
    ),
    (
        r#"{"type":"Polygon","coordinates":[[[0,-80],[90,-80],[180,-80],[-90,-80],[0,-80]]]}"#,
        WrittenReach::Kept,
    ),
    (
        r#"{"type":"Polygon","coordinates":[[[0,60],[90,60],[180,60],[-90,60],[0,60]],[[0,80],[90,80],[180,80],[-90,80],[0,80]]]}"#,
        WrittenReach::Kept,
    ),
    (
        r#"{"type":"MultiPolygon","coordinates":[[[[0,80],[90,80],[180,80],[-90,80],[0,80]]],[[[10,10],[11,10],[11,11],[10,11],[10,10]]]]}"#,
        WrittenReach::Kept,
    ),
    (
        r#"{"type":"Polygon","coordinates":[[[-170,-10],[0,-10],[170,-10],[170,10],[0,10],[-170,10],[-170,-10]]]}"#,
        WrittenReach::Kept,
    ),
    (
        r#"{"type":"Polygon","coordinates":[[[-170,-50],[170,-70],[170,-50],[-170,-70],[-170,-50]]]}"#,
        WrittenReach::Kept,
    ),
    (NORTH_POLE_RING, WrittenReach::Kept),
    (NORTH_POLE_HOLE, WrittenReach::Kept),
];

/// The northern latitude of the reach the broker's own write stores beside
/// the geometry the JSON text `text` encodes.
fn written_north(text: &str) -> Result<f64, UpgradeTestError> {
    let reach = written_reach(text)?.expect("a write keeps the reach of a ring across the antimeridian");
    Ok(Rectangle::of_polygon(&reach)?.expect("a reach is a polygon").north)
}

/// A point, a short edge, an edge along the equator, whose great circle has
/// no northernmost point, a long edge along a parallel in each hemisphere, an
/// edge across the antimeridian, an elevated edge, a ring around each pole, a
/// ring around the north pole whose hole holds the pole, a `MultiPolygon` one
/// part of which holds a pole, a band too wide for a hemisphere, read with
/// straight edges, a self-crossing ring with edges across the antimeridian,
/// and a ring around the north pole without and with a hole holding it, each
/// with its edge across the antimeridian south of the equator, so that the
/// holding of the pole by the ring or the hole alone decides whether the
/// reach reaches the north pole.
async fn the_reach_of_each_converted_geometry_covers_the_one_a_write_computes_and_no_more(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(release).await?;
    let footprint = intern_attribute(database.pool(), FOOTPRINT).await?;
    let mut entities = Vec::new();
    for (position, (text, _)) in CORPUS.iter().enumerate() {
        let entity = insert_entity(database.pool(), &format!("urn:ngsi-ld:Building:reach-{position}")).await?;
        insert_encoded_geometry_attribute(database.pool(), entity, footprint, text).await?;
        entities.push(entity);
    }

    database.migrate_to_current().await?;

    for ((text, written), entity) in CORPUS.iter().zip(entities) {
        let stored = stored_reach(database.pool(), entity, footprint).await?;
        let computed = written_reach(text)?;
        assert_eq!(computed.is_some(), *written == WrittenReach::Kept, "{text}: the write's own reach");
        match (stored, computed) {
            (Some(stored), Some(computed)) => {
                let stored = Rectangle::of_polygon(&stored)?.expect("a stored reach is a polygon");
                let computed = Rectangle::of_polygon(&computed)?.expect("a computed reach is a polygon");
                assert!(stored.widens_by_at_most(&computed, WIDENING), "{text}: {stored:?} against {computed:?}");
            }
            (None, Some(computed)) => panic!("{text}: no reach is stored where a write keeps {computed:?}"),
            (stored, None) => assert_eq!(stored, None, "{text}: a reach is stored where a write leaves it out"),
        }
    }
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_2!(the_reach_of_each_converted_geometry_covers_the_one_a_write_computes_and_no_more);

#[test]
fn a_write_reaches_the_north_pole_a_ring_holds_and_not_the_one_its_hole_holds() -> Result<(), UpgradeTestError> {
    let held = written_north(NORTH_POLE_RING)?;
    assert!(held >= 90.0, "{held}");
    let left_out = written_north(NORTH_POLE_HOLE)?;
    assert!(left_out < 90.0, "{left_out}");
    Ok(())
}
