//! Locations with and without altitude written in one request answer a temporal geo-query together.

use andromeda_test_suite::{
    broker,
    evolution_matcher::has_evolution,
    identity_matcher::has_id,
    namespace::Namespace,
    nth::nth,
    outcome::Upserted,
    rectangle_polygon::rectangle_polygon,
};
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

/// Pins: a Vehicle created by one request holding two location instances inside a square 0.02 degree wide, a Point
/// with altitude at 12:05 and a Point without at 12:10, is created, and Query Temporal Evolution of Entities within
/// the square between 12:00 and 13:00 answers it with both instances: RFC 7946 section 3.1.1 makes the altitude an
/// optional third ordinate of each position, and clause 4.10 relates geometries on the horizontal surface
/// Clause: 4.7.1, 4.10, 5.7.4.4
#[gtest]
#[tokio::test]
async fn n_tmp_qry_9398_locations_with_and_without_altitude_written_together_answer_a_temporal_geo_query() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicle_id = namespace.urn("Vehicle", "climbing")?;
    let vehicle = TemporalEntity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .geo_property(
            "location",
            GeoProperty::builder(Shape::Point(Position::try_with_altitude(4.5, 52.5, 30.0)?)).observed_at("2026-03-07T12:05:00Z".parse()?),
        )
        .geo_property(
            "location",
            GeoProperty::builder(Shape::Point(Position::try_new(4.505, 52.505)?)).observed_at("2026-03-07T12:10:00Z".parse()?),
        )
        .build()?;
    broker.temporal().create_or_update(&vehicle).send().await?.created()?;
    let page = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .query(temporal_query::between("2026-03-07T12:00:00Z".parse()?, "2026-03-07T13:00:00Z".parse()?))
        .geo_q(geoquery::within(rectangle_polygon(4.49, 52.49, 4.51, 52.51)?))
        .entity_type(&vehicle_type)
        .send()
        .await?;
    expect_that!(page.items(), len(eq(1)));
    expect_that!(page.items(), nth(0, has_id(&vehicle_id)));
    expect_that!(page.items(), nth(0, has_evolution("location", len(eq(2)))));
    Ok(())
}
