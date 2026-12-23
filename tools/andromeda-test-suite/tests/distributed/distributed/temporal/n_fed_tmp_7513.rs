//! The value filter of a split query decides before an aggregation method refuses a value.

use andromeda_test_suite::{
    body_json::{json_contains_text, json_count, json_equals},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    peer_role::PeerRole,
    raw_temporal,
    room_readings::{Reading, Room, WINDOW},
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use http::StatusCode;

/// Pins: over a Room whose temperature broker A holds as the String n/a and then 5 and whose humidity 40 broker B holds,
/// Query Temporal Evolution as `aggregatedValues` avg with `splitEntities` and attrs=temperature answers 400
/// `InvalidRequest` without a filter, the average 5 under q=temperature>3, whose instances leave the String out, and no
/// Room under q=humidity==41
/// Clause: 5.7.4.4, Table 4.5.19.1-1
/// Recorded: the filters are applied to the aggregated entities (steps S5 to S7), and the aggregation methods to the
/// Attribute instances that remain
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7513_the_value_filter_of_a_split_query_decides_before_a_method_refuses() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room = Room::of(&namespace, 1)?;
    let evolution = format!(
        r#"{{"id": "{}", "type": "{}", "temperature": [
            {{"type": "Property", "value": "n/a", "observedAt": "2026-11-06T07:00:00Z"}},
            {{"type": "Property", "value": 5, "observedAt": "2026-11-06T08:00:00Z"}}]}}"#,
        room.id, room.entity_type
    );
    let created = raw_temporal::create(&broker, &evolution).await?;
    expect_that!(created.status(), eq(StatusCode::CREATED), "the body of the answer is {:?}", created.body());
    room.hold(&broker_b, &[Reading::new("humidity", 40, 8)]).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let mut averaging = WINDOW.to_vec();
    averaging.extend([
        ("type", room.entity_type.as_str()),
        ("attrs", "temperature"),
        ("splitEntities", "true"),
        ("format", "aggregatedValues"),
        ("aggrMethods", "avg"),
    ]);
    let refused = raw_temporal::query(&broker, &averaging).await?;
    expect_that!(refused.status(), eq(StatusCode::BAD_REQUEST));
    expect_that!(refused.body(), json_contains_text("$.type", "InvalidRequest"));
    let warm = raw_temporal::query(&broker, &[averaging.as_slice(), &[("q", "temperature>3")]].concat()).await?;
    expect_that!(warm.status(), eq(StatusCode::OK));
    expect_that!(warm.body(), json_equals("$[0].temperature.avg[0][0]", 5));
    let humid = raw_temporal::query(&broker, &[averaging.as_slice(), &[("q", "humidity==41")]].concat()).await?;
    expect_that!(humid.status(), eq(StatusCode::OK));
    expect_that!(humid.body(), json_count("$", 0));
    Ok(())
}
