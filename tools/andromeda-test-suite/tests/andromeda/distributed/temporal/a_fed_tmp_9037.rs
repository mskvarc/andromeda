//! The value a source holds from before the window groups its first readings.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    namespace::Namespace,
    room_readings::Room,
    shared_averages::rooms_at,
    zoned_rooms::{NORTH, SOUTH, SPEEDS, answer, expect_zone_averages, hold, source},
};
use googletest::prelude::*;

/// Pins: over a Room whose speeds the broker holds and whose zone a source alone holds, north from 08:00 and south from
/// 10:00, Retrieve and Query from 08:30 on as `groupedValues` with attrs=speed and aggrGroupBy=zone answer the average 20
/// under north and 30 under south, and no zone
/// Clause: 5.7.3.4, 5.7.4.4, 4.5.19
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. The value in effect when the
/// window opens lies before it, so the source is asked for its latest instance there
#[gtest]
#[tokio::test]
async fn a_fed_tmp_9037_the_value_a_source_holds_from_before_the_window_groups_its_first_readings() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = source().await?;
    let room = Room::of(&namespace, 1)?;
    hold(&broker, &room, SPEEDS).await?;
    answer(&source, &room, "zone", "after", SOUTH).await?;
    answer(&source, &room, "zone", "before", NORTH).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    expect_zone_averages(&broker, &room, "2026-11-06T08:30:00Z", &[("north", 20), ("south", 30)]).await
}
