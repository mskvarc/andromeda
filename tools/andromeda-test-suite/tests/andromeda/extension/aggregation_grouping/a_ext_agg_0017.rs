//! A key naming a member of a compound value groups by that member.

use andromeda_test_suite::{broker, grouped_averages::expect_averages, namespace::Namespace, room_readings::Room, zoned_rooms::hold};
use googletest::prelude::*;

/// Pins: a grouped temporal retrieve and query with aggrGroupBy=address[city] over a Room moving 10 before its address is
/// recorded, 20 and 30 at two addresses in Delft and 50 at an address without a city answer the average 25 under Delft and
/// 30 under `@none`
/// Clause: 4.9, 4.5.19, 6.19.3.1
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. The key is a clause
/// 4.9 `ValuePath`, applied to the one value in effect: the last address holds no city, whatever the ones before it hold
#[gtest]
#[tokio::test]
async fn a_ext_agg_0017_a_key_naming_a_member_groups_by_the_member() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room = Room::of(&namespace, 1)?;
    let attributes = r#""speed": [
            {"type": "Property", "value": 10, "observedAt": "2026-11-06T07:00:00Z"},
            {"type": "Property", "value": 20, "observedAt": "2026-11-06T08:30:00Z"},
            {"type": "Property", "value": 30, "observedAt": "2026-11-06T09:30:00Z"},
            {"type": "Property", "value": 50, "observedAt": "2026-11-06T10:30:00Z"}],
        "address": [
            {"type": "Property", "value": {"city": "Delft", "street": "Markt"}, "observedAt": "2026-11-06T08:00:00Z"},
            {"type": "Property", "value": {"city": "Delft", "street": "Oude Delft"}, "observedAt": "2026-11-06T09:00:00Z"},
            {"type": "Property", "value": {"street": "Plein"}, "observedAt": "2026-11-06T10:00:00Z"}]"#;
    hold(&broker, &room, attributes).await?;
    expect_averages(&broker, &room, "address[city]", &[("Delft", 25.0), ("@none", 30.0)]).await
}
