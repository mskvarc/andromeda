//! A position one float4 step from the first of its bucket answers a temporal geo-query.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    evolution_matcher::has_evolution,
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

/// Pins: a Sensor created at (17.0000001, 48.1) observed at 2026-03-09T10:01, then given (17.0000018, 48.1) observed at
/// 10:07 in the same fifteen-minute bucket through Add Attributes to Temporal Evolution, answers a temporal geoquery
/// within a polygon whose west edge lies at longitude 17.0000015, between the two positions, over 10:00 to 11:00, and
/// represents its location by the second instance alone: the two longitudes share one float4 interval, and the box of
/// the bucket still holds the second position
/// Clause: 5.7.4.4, 4.10, 5.6.12
#[gtest]
#[tokio::test]
async fn n_tmp_qry_9402_a_position_one_float4_step_from_the_first_of_its_bucket_answers_a_geo_query() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sensor_type = namespace.entity_type("Sensor")?;
    let sensor_id = namespace.urn("Sensor", "jittering")?;
    let created = TemporalEntity::builder()
        .id(sensor_id.clone())
        .entity_type(sensor_type.clone())
        .geo_property(
            "location",
            GeoProperty::builder(Shape::Point(Position::try_new(17.000_000_1, 48.1)?)).observed_at("2026-03-09T10:01:00Z".parse()?),
        )
        .build()?;
    broker.temporal().create_or_update(&created).send().await?.created()?;
    let moved = TemporalEntity::builder()
        .id(sensor_id.clone())
        .entity_type(sensor_type.clone())
        .geo_property(
            "location",
            GeoProperty::builder(Shape::Point(Position::try_new(17.000_001_8, 48.1)?)).observed_at("2026-03-09T10:07:00Z".parse()?),
        )
        .build()?;
    broker.temporal().add_attributes(&sensor_id, &moved.attributes).send().await?;
    let page = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .query(temporal_query::between("2026-03-09T10:00:00Z".parse()?, "2026-03-09T11:00:00Z".parse()?))
        .geo_q(geoquery::within(rectangle_polygon(17.000_001_5, 48.09, 17.01, 48.11)?))
        .entity_type(&sensor_type)
        .send()
        .await?;
    expect_that!(page.items(), len(eq(1)));
    expect_that!(
        page.items(),
        nth(
            0,
            has_evolution(
                "location",
                all!(
                    len(eq(1)),
                    nth(0, any_attribute().geometry(Shape::Point(Position::try_new(17.000_001_8, 48.1)?)))
                )
            )
        )
    );
    Ok(())
}
