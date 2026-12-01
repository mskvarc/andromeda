//! Twenty static Sensors reporting every quarter of an hour for a week answer a temporal geo-query over the week.

use andromeda_test_suite::{
    broker,
    evolution_matcher::has_evolution,
    identity_matcher::has_id,
    namespace::Namespace,
    static_sensors::{SENSORS_INSIDE, square, week_hour, write_static_sensors},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::ResultsCount},
    model::NgsiLdMediaType,
    query::{geoquery, temporal_query},
};

/// Pins: twenty Sensors at fixed points inside a square 0.004 degree wide, each reporting its location 672 times a
/// quarter of an hour apart over seven days, and fifty more elsewhere, are written, and Query Temporal Evolution of
/// Entities of their type within the square over the seven days with `lastN` 1 answers the twenty, each with its one
/// last location, and a total of 20: a stream that stays inside the square holds a bucket for every quarter of an
/// hour of the window, so the twenty Evolutions are named by 13 440 bucket rows
/// Clause: 5.7.4.4, 4.10, 4.11
#[gtest]
#[tokio::test]
async fn n_tmp_qry_9399_twenty_static_sensors_over_a_week_answer_a_week_window() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sensors = write_static_sensors(&broker, &namespace).await?;
    let page = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .query(temporal_query::between(week_hour(0)?, week_hour(7 * 24)?).last_n(1))
        .geo_q(geoquery::within(square()?))
        .entity_type(&sensors.sensor_type)
        .limit(100)
        .count(ResultsCount::Include)
        .send()
        .await?;
    expect_that!(page.total(), some(eq(u64::from(SENSORS_INSIDE))));
    expect_that!(page.items(), len(eq(sensors.inside.len())));
    for id in &sensors.inside {
        expect_that!(page.items(), contains(all!(has_id(id), has_evolution("location", len(eq(1))))));
    }
    Ok(())
}
