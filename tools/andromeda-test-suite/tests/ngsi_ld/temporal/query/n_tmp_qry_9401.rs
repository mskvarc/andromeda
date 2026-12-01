//! A type beside twenty busy Sensors answers its own matches of a temporal geo-query over a week.

use andromeda_test_suite::{
    broker,
    identity_matcher::has_id,
    namespace::Namespace,
    outcome::Upserted,
    static_sensors::{elsewhere_position, inside_position, square, week_hour, week_instant, write_static_sensors},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::ResultsCount},
    model::{GeoProperty, NgsiLdMediaType, evolution::TemporalEntity, geometry::Shape},
    query::{geoquery, temporal_query},
};

/// Pins: twenty Sensors reporting from inside a square 0.004 degree wide every quarter of an hour for a week, fifty
/// more elsewhere, and three Vehicles that each pass through the square for a quarter of an hour on the third day are
/// written, and Query Temporal Evolution of Entities of the Vehicle type within the square over the week answers the
/// three Vehicles alone, with a total of 3: the Sensors' buckets fill most of the window's bucket rows, and the type
/// selection keeps them from the answer
/// Clause: 5.7.4.4, 4.10, 4.11
#[gtest]
#[tokio::test]
async fn n_tmp_qry_9401_a_vehicle_type_beside_busy_sensors_answers_its_own_matches() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    write_static_sensors(&broker, &namespace).await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicle_ids = (0..3)
        .map(|index| namespace.urn("Vehicle", format!("passing-{index}")))
        .collect::<Result<Vec<_>, _>>()?;
    let day_3_noon = (2 * 24 + 12) * 60 * 60;
    for (index, vehicle_id) in (0..).zip(&vehicle_ids) {
        let vehicle = TemporalEntity::builder()
            .id(vehicle_id.clone())
            .entity_type(vehicle_type.clone())
            .geo_property(
                "location",
                GeoProperty::builder(Shape::Point(elsewhere_position(index)?)).observed_at(week_instant(day_3_noon - 10 * 60)?),
            )
            .geo_property(
                "location",
                GeoProperty::builder(Shape::Point(inside_position(index)?)).observed_at(week_instant(day_3_noon + 5 * 60)?),
            )
            .geo_property(
                "location",
                GeoProperty::builder(Shape::Point(elsewhere_position(index)?)).observed_at(week_instant(day_3_noon + 20 * 60)?),
            )
            .build()?;
        broker.temporal().create_or_update(&vehicle).send().await?.created()?;
    }
    let page = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .query(temporal_query::between(week_hour(0)?, week_hour(7 * 24)?))
        .geo_q(geoquery::within(square()?))
        .entity_type(&vehicle_type)
        .limit(100)
        .count(ResultsCount::Include)
        .send()
        .await?;
    expect_that!(page.total(), some(eq(3)));
    expect_that!(page.items(), len(eq(vehicle_ids.len())));
    for vehicle_id in &vehicle_ids {
        expect_that!(page.items(), contains(has_id(vehicle_id)));
    }
    Ok(())
}
