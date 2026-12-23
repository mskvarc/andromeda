//! Of several values of a key at one instant one rule says which names the group.

use andromeda_test_suite::{
    broker,
    coinciding_zones::{ZoneAtEight, zones},
    grouped_averages::expect_averages,
    namespace::Namespace,
    room_readings::Room,
    zoned_rooms::{SPEEDS, hold},
};
use googletest::prelude::*;

/// Pins: over Rooms whose speeds are 10 at 07:00, 20 at 09:00 and 30 at 11:00 and whose zone has two instances at 08:00,
/// written in either order, Retrieve and Query as `groupedValues` avg by zone answer 10 under `@none` and 25 under one
/// zone: that of the default instance beside one of a dataset, that of the dataset whose identifier comes first of two,
/// and the one that comes first of two default instances one write gave
/// Clause: 4.5.5.1, 4.5.5.3, 4.5.19, 5.7.3.4, 5.7.4.4
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. Its documentation says which of
/// several instances at one instant names the group
#[gtest]
#[tokio::test]
async fn a_ext_agg_9626_one_rule_names_the_group_of_two_zones_at_one_instant() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let within = |dataset: &str, zone| ZoneAtEight::within(namespace.urn_text("Dataset", dataset), zone);
    let given = [
        ([ZoneAtEight::of_the_default("south"), within("a", "north")], "south"),
        ([within("b", "east"), within("a", "west")], "west"),
        ([ZoneAtEight::of_the_default("west"), ZoneAtEight::of_the_default("east")], "east"),
    ];
    let mut number = 0;
    for (mut instances, named) in given {
        for _ in 0..2 {
            number += 1;
            let room = Room::of(&namespace, number)?;
            hold(&broker, &room, &format!("{SPEEDS}, {}", zones(&instances))).await?;
            expect_averages(&broker, &room, "zone", &[("@none", 10.0), (named, 25.0)]).await?;
            instances.reverse();
        }
    }
    Ok(())
}
