//! The value in effect names the group of each instance over many histories.

use andromeda_test_suite::{
    broker,
    drawn_zones::{DrawnZones, speeds},
    grouped_averages::expect_counts,
    namespace::Namespace,
    room_readings::{Room, WINDOW},
    zoned_rooms::hold,
};
use googletest::prelude::*;

/// Pins: over 12 Rooms with 72 speeds and drawn histories of up to 39 zones in three datasets, several at one instant,
/// Retrieve and Query as `groupedValues` totalCount by zone answer the number of speeds each zone was in effect at, over
/// the whole history and over a window that opens at 09:05, between two instants the zones change at
/// Clause: 4.5.5.1, 4.5.5.3, 4.5.19, 5.7.3.4, 5.7.4.4
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. Its documentation says which of
/// several instances is in effect
#[gtest]
#[tokio::test]
async fn a_ext_agg_9643_each_instance_is_counted_under_the_value_in_effect_over_many_histories() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let from_the_middle = [("timerel", "after"), ("timeAt", "2026-11-06T09:05:00Z")];
    for (number, seed) in (1..).zip(0..12) {
        let room = Room::of(&namespace, number)?;
        let zones = DrawnZones::drawn(seed)?;
        hold(&broker, &room, &format!("{}, {}", speeds(), zones.member(&namespace))).await?;
        for (window, opening) in [(WINDOW, 0), (from_the_middle, 545)] {
            let counts = zones.counts(opening);
            let counts: Vec<(&str, f64)> = counts.iter().map(|(zone, count)| (zone.as_str(), *count)).collect();
            expect_counts(&broker, &room, window, "zone", &counts).await?;
        }
    }
    Ok(())
}
