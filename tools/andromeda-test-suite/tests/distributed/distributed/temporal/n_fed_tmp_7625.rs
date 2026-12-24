//! A split aggregate counts the instances of a source that meet a filter by what they carry beside their value.

use andromeda_test_suite::{
    body_json::json_equals,
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    peer_role::PeerRole,
    raw_temporal,
    room_readings::{Room, WINDOW},
    shared_averages::numbered_rooms_at,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::model::{DateTime, Property, evolution::TemporalEntity};

/// Pins: a Room has a temperature with the sub-Attribute `accuracy` 0 at broker B alone, and one without it here. Query
/// Temporal Evolution with `splitEntities` and `q=temperature.accuracy<=1`, or `q=temperature.accuracy`, lists the one of
/// broker B and counts one
/// Clause: 4.9, 5.7.4.4, 4.5.19
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7625_a_split_aggregate_filters_a_source_by_a_sub_attribute() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room = Room::of(&namespace, 1)?;
    let read_at = |value: i64, hour: u32, accuracy: Option<i64>| -> Result<_> {
        let observed: DateTime = format!("2026-11-06T{hour:02}:00:00Z").parse()?;
        let temperature = Property::builder(value).observed_at(observed);
        let temperature = match accuracy {
            Some(accuracy) => temperature.property("accuracy", Property::builder(accuracy)),
            None => temperature,
        };
        Ok(TemporalEntity::builder()
            .id(room.id.clone())
            .entity_type(room.entity_type.clone())
            .property("temperature", temperature)
            .build()?)
    };
    broker.temporal().create_or_update(&read_at(20, 9, None)?).send().await?;
    broker_b.temporal().create_or_update(&read_at(10, 10, Some(0))?).send().await?;
    broker
        .registrations()
        .register(&numbered_rooms_at(&namespace, 1, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);

    for filter in ["temperature.accuracy<=1", "temperature.accuracy"] {
        let narrowing = [("type", room.entity_type.as_str()), ("splitEntities", "true"), ("q", filter)];
        let query = [WINDOW.as_slice(), &narrowing].concat();
        let listed = raw_temporal::query(&broker, &query).await?;
        expect_that!(listed.status(), eq(StatusCode::OK), "{filter}");
        expect_that!(listed.body(), json_equals("$[0].temperature[0].value", 10), "{filter}");
        let counting = [query.as_slice(), &[("format", "aggregatedValues"), ("aggrMethods", "totalCount")]].concat();
        let counted = raw_temporal::query(&broker, &counting).await?;
        expect_that!(counted.status(), eq(StatusCode::OK), "{filter}");
        expect_that!(counted.body(), json_equals("$[0].temperature.totalCount[0][0]", 1), "{filter}");
    }
    Ok(())
}
