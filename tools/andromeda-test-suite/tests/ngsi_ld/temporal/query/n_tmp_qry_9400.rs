//! A Sensor seen inside a square once, in the middle of a week, answers a temporal geo-query over the week.

use andromeda_test_suite::{
    broker,
    identity_matcher::has_id,
    namespace::Namespace,
    outcome::Upserted,
    static_sensors::{elsewhere_position, inside_position, square, week_hour, week_instant},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{GeoProperty, NgsiLdMediaType, evolution::TemporalEntity, geometry::Shape},
    query::{geoquery, temporal_query},
};

/// Pins: a Sensor reporting its location outside a square 0.004 degree wide at the opening of a week, inside the square
/// at 12:07 on the third day and outside it at 06:00 on the fourth, is created, and Query Temporal Evolution of
/// Entities within the square answers it over the week and over the third day and answers nothing over the fourth
/// day: the single bucket it spent inside the square meets the first two windows and not the third, and the instances
/// outside the square decide nothing
/// Clause: 5.7.4.4, 4.10, 4.11
#[gtest]
#[tokio::test]
async fn n_tmp_qry_9400_a_week_window_answers_a_sensor_seen_once_inside_it() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sensor_type = namespace.entity_type("Sensor")?;
    let sensor_id = namespace.urn("Sensor", "seen-once")?;
    let sensor = TemporalEntity::builder()
        .id(sensor_id.clone())
        .entity_type(sensor_type.clone())
        .geo_property(
            "location",
            GeoProperty::builder(Shape::Point(elsewhere_position(0)?)).observed_at(week_hour(0)?),
        )
        .geo_property(
            "location",
            GeoProperty::builder(Shape::Point(inside_position(0)?)).observed_at(week_instant((2 * 24 + 12) * 60 * 60 + 7 * 60)?),
        )
        .geo_property(
            "location",
            GeoProperty::builder(Shape::Point(elsewhere_position(1)?)).observed_at(week_hour(3 * 24 + 6)?),
        )
        .build()?;
    broker.temporal().create_or_update(&sensor).send().await?.created()?;
    let week = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .query(temporal_query::between(week_hour(0)?, week_hour(7 * 24)?))
        .geo_q(geoquery::within(square()?))
        .entity_type(&sensor_type)
        .send()
        .await?;
    expect_that!(week.items(), elements_are![has_id(&sensor_id)]);
    let third_day = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .query(temporal_query::between(week_hour(2 * 24)?, week_hour(3 * 24)?))
        .geo_q(geoquery::within(square()?))
        .entity_type(&sensor_type)
        .send()
        .await?;
    expect_that!(third_day.items(), elements_are![has_id(&sensor_id)]);
    let fourth_day = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .query(temporal_query::between(week_hour(3 * 24)?, week_hour(4 * 24)?))
        .geo_q(geoquery::within(square()?))
        .entity_type(&sensor_type)
        .send()
        .await?;
    expect_that!(fourth_day.items(), len(eq(0)));
    Ok(())
}
