//! Two keys into one Attribute nest two levels.

use andromeda_test_suite::{
    broker,
    grouped_averages::expect_averages,
    namespace::Namespace,
    room_readings::Room,
    zoned_rooms::{SPEEDS, hold},
};
use googletest::prelude::*;

/// Pins: a grouped temporal retrieve and query with aggrGroupBy=address[city],address[street] over a Room moving 10 before
/// its address is recorded, 20 on the Markt and 30 on the Oude Delft of Delft answer the average 10 under `@none` in `@none`
/// and 20 and 30 under either street in Delft, and with the keys exchanged the city in either street
/// Clause: 4.9, 4.5.19, 6.19.3.1
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. Each term
/// nests one level deeper than the one before it, whichever Attribute it reads
#[gtest]
#[tokio::test]
async fn a_ext_agg_0018_two_keys_into_one_attribute_nest_two_levels() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room = Room::of(&namespace, 1)?;
    let addresses = r#""address": [
        {"type": "Property", "value": {"city": "Delft", "street": "Markt"}, "observedAt": "2026-11-06T08:00:00Z"},
        {"type": "Property", "value": {"city": "Delft", "street": "Oude Delft"}, "observedAt": "2026-11-06T10:00:00Z"}]"#;
    hold(&broker, &room, &format!("{SPEEDS}, {addresses}")).await?;
    let by_city = [("@none / @none", 10.0), ("Delft / Markt", 20.0), ("Delft / Oude Delft", 30.0)];
    expect_averages(&broker, &room, "address[city],address[street]", &by_city).await?;
    let by_street = [("@none / @none", 10.0), ("Markt / Delft", 20.0), ("Oude Delft / Delft", 30.0)];
    expect_averages(&broker, &room, "address[street],address[city]", &by_street).await
}
