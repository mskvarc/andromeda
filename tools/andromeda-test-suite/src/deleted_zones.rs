//! Rooms whose `zone` is deleted through the Core API, which dates the deletion by the wall clock, between a speed observed
//! before and one observed long after, and the average speed of each zone.
//!
//! Grouping is an Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
//! `groupedValues` format, and the `temporal_aggregation_grouping` extension adds them.

use crate::{broker::BrokerClient, grouped_averages::expect_averages_asking, outcome::Done, room_readings::Room};
use googletest::prelude::*;
use ngsi_ld::model::AttributeName;

/// The `speed` of the Room: 20 before the test and 30 in 2099.
pub const SPEEDS_AROUND: &str = r#""speed": [
    {"type": "Property", "value": 20, "observedAt": "2026-11-06T09:00:00Z"},
    {"type": "Property", "value": 30, "observedAt": "2099-01-01T00:00:00Z"}]"#;

/// The default `zone` of the Room, north from 08:00.
pub const NORTH_ALONE: &str = r#""zone": [{"type": "Property", "value": "north", "observedAt": "2026-11-06T08:00:00Z"}]"#;

/// The default `zone` of the Room, north from 08:00, beside the south of the dataset `dataset` from 07:00.
#[must_use]
pub fn north_beside_south(dataset: &str) -> String {
    format!(
        r#""zone": [{{"type": "Property", "value": "north", "observedAt": "2026-11-06T08:00:00Z"}},
        {{"type": "Property", "value": "south", "observedAt": "2026-11-06T07:00:00Z", "datasetId": "{dataset}"}}]"#
    )
}

/// Deletes the default `zone` of `room` at `broker` through the Core API.
///
/// # Errors
///
/// Returns an error when the broker does not delete it.
pub async fn delete_zone(broker: &BrokerClient, room: &Room) -> Result<()> {
    broker
        .entities()
        .delete_attribute(&room.id, &"zone".parse::<AttributeName>()?)
        .send()
        .await?
        .done()?;
    Ok(())
}

/// Requires Retrieve and Query of `room` to answer the average 20 under north and 30 under `then`, over a window from
/// before the speeds, and 30 under `then` alone over one that opens after the deletion.
///
/// # Errors
///
/// Returns the error of a request that cannot be written, sent or read.
pub async fn expect_north_until_deleted(broker: &BrokerClient, room: &Room, then: &str) -> Result<()> {
    for (opening, zones) in [
        ("2026-11-06T00:00:00Z", [("north", 20.0), (then, 30.0)].as_slice()),
        ("2098-01-01T00:00:00Z", &[(then, 30.0)]),
    ] {
        let grouped = [
            ("timerel", "after"),
            ("timeAt", opening),
            ("attrs", "speed"),
            ("format", "groupedValues"),
            ("aggrMethods", "avg"),
            ("aggrGroupBy", "zone"),
        ];
        expect_averages_asking(broker, room, &grouped, zones).await?;
    }
    Ok(())
}
