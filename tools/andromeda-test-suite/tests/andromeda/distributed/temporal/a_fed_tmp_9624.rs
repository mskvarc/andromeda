//! Grouping by the type gives the one group of the Entity Type, whichever broker holds the Entity.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    raw_temporal,
    recording_relay::RecordingRelay,
    room_readings::Room,
    shared_averages::rooms_at,
    typed_groups::{NEAR, expect_counts_by_type, expect_no_type_group},
    zoned_rooms::{SPEEDS, hold},
};
use googletest::prelude::*;
use http::StatusCode;

/// Pins: over a Room with three values of the Property `speed` and one of the Relationship `near`, Retrieve and Query as
/// `groupedValues` totalCount by type answer 3 and 1, each under the one group the `type` of the answer names, whether a
/// second broker holds the whole Room or `near` alone. A Room whose `near` that broker holds under two Entity Types
/// answers 400 `BadRequestData` naming `type`
/// Clause: 4.5.1, 4.16, 4.5.19, 5.7.3.4, 5.7.4.4
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. An Entity held in several parts has the
/// types every part names
#[gtest]
#[tokio::test]
async fn a_fed_tmp_9624_the_entity_type_is_one_group_whichever_broker_holds_the_entity() -> Result<()> {
    let namespace = Namespace::fresh();
    let (broker, second) = (broker::front()?, broker::client(BrokerRole::Edge)?);
    let relay = RecordingRelay::start(BrokerRole::Edge)?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, relay.endpoint().clone(), None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let there = Room::of(&namespace, 1)?;
    hold(&second, &there, &format!("{SPEEDS}, {NEAR}")).await?;
    let in_two_parts = Room::of(&namespace, 2)?;
    hold(&broker, &in_two_parts, SPEEDS).await?;
    hold(&second, &in_two_parts, NEAR).await?;
    for room in [&there, &in_two_parts] {
        expect_counts_by_type(&broker, room, &[("speed", 3), ("near", 1)]).await?;
    }
    let of_two_types = Room::of(&namespace, 3)?;
    hold(&broker, &of_two_types, SPEEDS).await?;
    let studio = namespace.entity_type("Studio")?;
    let body = format!(
        r#"{{"id": "{}", "type": ["{}", "{studio}"], {NEAR}}}"#,
        of_two_types.id, of_two_types.entity_type
    );
    let created = raw_temporal::create(&second, &body).await?;
    verify_that!(created.status(), eq(StatusCode::CREATED))?;
    expect_no_type_group(&broker, &of_two_types).await
}
