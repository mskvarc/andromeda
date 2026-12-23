//! A deletion ends the value of a key.

use andromeda_test_suite::{
    broker,
    deleted_zones::{NORTH_ALONE, SPEEDS_AROUND, delete_zone, expect_north_until_deleted, north_beside_south},
    namespace::Namespace,
    room_readings::Room,
    zoned_rooms::hold,
};
use googletest::prelude::*;

/// Pins: over a Room whose zone is north from 08:00 until it is deleted through the Core API, and whose speeds are 20
/// before the deletion and 30 long after it, Retrieve and Query as `groupedValues` avg by zone answer 20 under north and 30
/// under `@none`, and 30 under `@none` alone where the window opens after the deletion. A Room with a zone of the south in
/// a dataset of its own answers 30 under south
/// Clause: 4.5.5.1, 4.5.7, 4.5.19, 4.8, 5.7.3.4, 5.7.4.4
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. A
/// deletion is an instance with a `deletedAt`, of one dataset, and the instances of the others stay
#[gtest]
#[tokio::test]
async fn a_ext_agg_9642_a_deletion_ends_the_value_of_a_key() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let beside = north_beside_south(&namespace.urn_text("Dataset", "a"));
    for (number, (zones, then)) in (1..).zip([(NORTH_ALONE, "@none"), (&beside, "south")]) {
        let room = Room::of(&namespace, number)?;
        hold(&broker, &room, &format!("{SPEEDS_AROUND}, {zones}")).await?;
        delete_zone(&broker, &room).await?;
        expect_north_until_deleted(&broker, &room, then).await?;
    }
    Ok(())
}
