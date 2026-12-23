//! A value key a source alone holds groups the readings held here.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    namespace::Namespace,
    room_readings::Room,
    shared_averages::rooms_at,
    zoned_rooms::{SPEEDS, ZONES, answer, expect_zone_averages, hold, source},
};
use googletest::prelude::*;

/// Pins: over a Room whose speeds 10, 20 and 30 the broker holds and whose zone, north and then south, a source alone
/// holds, Retrieve and Query as `groupedValues` with attrs=speed and aggrGroupBy=zone answer the average 10 under `@none`,
/// 20 under north and 30 under south, and no zone
/// Clause: 5.7.3.4, 5.7.4.4, 4.5.19
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. The value in effect at an
/// instant is a fact of the entity, whichever part holds it, and `attrs` names what is answered, so the source is asked
/// for the key apart
#[gtest]
#[tokio::test]
async fn a_fed_tmp_9036_a_value_key_a_source_alone_holds_groups_the_readings_held_here() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = source().await?;
    let room = Room::of(&namespace, 1)?;
    hold(&broker, &room, SPEEDS).await?;
    answer(&source, &room, "zone", "after", ZONES).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    expect_zone_averages(&broker, &room, "2026-11-06T00:00:00Z", &[("@none", 10), ("north", 20), ("south", 30)]).await
}
