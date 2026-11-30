//! A location recorded as an empty geometry is accepted and answers no temporal geo-query.

use andromeda_test_suite::{broker, identity_matcher::has_id, namespace::Namespace, outcome::Upserted, rectangle_polygon::rectangle_polygon};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        GeoProperty,
        NgsiLdMediaType,
        evolution::TemporalEntity,
        geometry::{Position, Shape},
    },
    query::{geoquery, temporal_query},
};

/// Pins: of three Vehicles, one inside a square 0.02 degree wide at 12:05, one whose only location is a
/// `MultiPolygon` with empty `coordinates` at 12:05, and one whose location is that empty `MultiPolygon` at 12:05 and
/// inside the square at 12:10, each is created, and Query Temporal Evolution of Entities within the square between
/// 12:00 and 13:00 answers the first and the third and not the second: RFC 7946 section 3.1 lets a geometry hold
/// empty `coordinates`, and such a geometry holds no position, so it lies within no polygon
/// Clause: 4.7.1, 4.10, 5.7.4.4
#[gtest]
#[tokio::test]
async fn n_tmp_qry_9397_a_location_recorded_as_an_empty_geometry_answers_no_temporal_geo_query() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let inside_id = namespace.urn("Vehicle", "inside")?;
    let empty_id = namespace.urn("Vehicle", "empty")?;
    let empty_then_inside_id = namespace.urn("Vehicle", "empty-then-inside")?;
    let inside = || -> Result<Shape> { Ok(Shape::Point(Position::try_new(4.5, 52.5)?)) };
    let empty = || Shape::MultiPolygon(Vec::new());
    let inside_vehicle = TemporalEntity::builder()
        .id(inside_id.clone())
        .entity_type(vehicle_type.clone())
        .geo_property("location", GeoProperty::builder(inside()?).observed_at("2026-03-06T12:05:00Z".parse()?))
        .build()?;
    broker.temporal().create_or_update(&inside_vehicle).send().await?.created()?;
    let empty_vehicle = TemporalEntity::builder()
        .id(empty_id)
        .entity_type(vehicle_type.clone())
        .geo_property("location", GeoProperty::builder(empty()).observed_at("2026-03-06T12:05:00Z".parse()?))
        .build()?;
    broker.temporal().create_or_update(&empty_vehicle).send().await?.created()?;
    let empty_then_inside_vehicle = TemporalEntity::builder()
        .id(empty_then_inside_id.clone())
        .entity_type(vehicle_type.clone())
        .geo_property("location", GeoProperty::builder(empty()).observed_at("2026-03-06T12:05:00Z".parse()?))
        .geo_property("location", GeoProperty::builder(inside()?).observed_at("2026-03-06T12:10:00Z".parse()?))
        .build()?;
    broker.temporal().create_or_update(&empty_then_inside_vehicle).send().await?.created()?;
    let page = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .query(temporal_query::between("2026-03-06T12:00:00Z".parse()?, "2026-03-06T13:00:00Z".parse()?))
        .geo_q(geoquery::within(rectangle_polygon(4.49, 52.49, 4.51, 52.51)?))
        .entity_type(&vehicle_type)
        .send()
        .await?;
    expect_that!(page.items(), len(eq(2)));
    expect_that!(page.items(), contains(has_id(&inside_id)));
    expect_that!(page.items(), contains(has_id(&empty_then_inside_id)));
    Ok(())
}
