//! The readings a source holds are grouped by a key held anywhere.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    forwarded_query::query_values,
    namespace::Namespace,
    room_readings::Room,
    shared_averages::rooms_at,
    zoned_rooms::{SPEEDS, ZONES, answer, expect_zone_averages, hold, source},
};
use googletest::prelude::*;

/// Pins: over two Rooms whose speeds 10, 20 and 30 a source alone holds, the zone of the first held by the source and
/// that of the second by the broker, Retrieve and Query as `groupedValues` with attrs=speed and aggrGroupBy=zone answer the
/// average 10 under `@none`, 20 under north and 30 under south, and no zone, and no request to the source carries
/// `aggrGroupBy` or a format
/// Clause: 5.7.3.4, 5.7.4.4, 4.5.19
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. Clause 4.5.19 has no grouping,
/// so no source can be asked for one, and the broker groups the instances it gathers
#[gtest]
#[tokio::test]
async fn a_fed_tmp_9038_the_readings_a_source_holds_are_grouped_by_a_key_held_anywhere() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = source().await?;
    let (keyed_there, keyed_here) = (Room::of(&namespace, 1)?, Room::of(&namespace, 2)?);
    hold(&broker, &keyed_here, ZONES).await?;
    answer(&source, &keyed_there, "speed", "after", SPEEDS).await?;
    answer(&source, &keyed_there, "zone", "after", ZONES).await?;
    answer(&source, &keyed_here, "speed", "after", SPEEDS).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    for room in [&keyed_there, &keyed_here] {
        expect_zone_averages(&broker, room, "2026-11-06T00:00:00Z", &[("@none", 10), ("north", 20), ("south", 30)]).await?;
    }
    let asked = source.received().await?;
    expect_that!(asked, not(is_empty()));
    for request in asked {
        expect_that!(query_values(&request, "aggrGroupBy"), is_empty());
        expect_that!(query_values(&request, "format"), is_empty());
    }
    Ok(())
}
