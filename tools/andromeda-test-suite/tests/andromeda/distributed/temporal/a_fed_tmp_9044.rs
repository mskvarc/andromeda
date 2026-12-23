//! The value in effect is chosen among the parts of an Entity before a key reads into it.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    grouped_averages::expect_averages,
    namespace::Namespace,
    room_readings::Room,
    shared_averages::rooms_at,
    zoned_rooms::{SPEEDS, answer, hold, source},
};
use googletest::prelude::*;

/// Pins: over a Room whose speeds 10, 20 and 30 and whose address in Delft with the district Centre, recorded at 08:00, the
/// broker holds and whose address of 10:00, without a city and with the district East, a source holds, Retrieve and Query as
/// `groupedValues` with attrs=speed answer for aggrGroupBy=address[city] the average 20 under Delft and 20 under `@none` and for
/// address.district 10 under `@none`, 20 under Centre and 30 under East
/// Clause: 4.9, 5.7.3.4, 5.7.4.4, 4.5.19
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. The latest address is in effect,
/// whichever part holds it, and one without a city hides an earlier one with a city
#[gtest]
#[tokio::test]
async fn a_fed_tmp_9044_the_value_in_effect_is_chosen_before_a_key_reads_into_it() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = source().await?;
    let room = Room::of(&namespace, 1)?;
    let here = r#""address": [{"type": "Property", "value": {"city": "Delft"}, "observedAt": "2026-11-06T08:00:00Z",
        "district": {"type": "Property", "value": "Centre"}}]"#;
    hold(&broker, &room, &format!("{SPEEDS}, {here}")).await?;
    let there = r#""address": [{"type": "Property", "value": {"street": "Plein"}, "observedAt": "2026-11-06T10:00:00Z",
        "district": {"type": "Property", "value": "East"}}]"#;
    answer(&source, &room, "address", "after", there).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    expect_averages(&broker, &room, "address[city]", &[("@none", 20.0), ("Delft", 20.0)]).await?;
    let districts = [("@none", 10.0), ("Centre", 20.0), ("East", 30.0)];
    expect_averages(&broker, &room, "address.district", &districts).await
}
