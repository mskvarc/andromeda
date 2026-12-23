//! A dotted key names a sub-Attribute, not a member of the value.

use andromeda_test_suite::{
    broker,
    grouped_averages::expect_averages,
    namespace::Namespace,
    room_readings::Room,
    zoned_rooms::{SPEEDS, hold},
};
use googletest::prelude::*;

/// Pins: a grouped temporal retrieve and query over a Room moving 10 before its address is recorded, 20 while the address
/// has a sub-Attribute city Delft of the district Centre and 30 while only its value has a member city answer for
/// aggrGroupBy=address.city the average 20 under Delft and 20 under `@none`, for address.city.district the same under
/// Centre, for address.city.district.ward[code] under C, and for address[city] 30 under Leiden and 15 under `@none`
/// Clause: 4.9, 4.5.2, 4.5.19, 6.19.3.1
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. Clause 4.9 has
/// each name after a dot "represent a (sub)Property or (sub)Relationship", and a bracketed one a member of the value
#[gtest]
#[tokio::test]
async fn a_ext_agg_0020_a_dotted_key_names_a_sub_attribute() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room = Room::of(&namespace, 1)?;
    let addresses = r#""address": [
        {"type": "Property", "value": "here", "observedAt": "2026-11-06T08:00:00Z",
            "city": {"type": "Property", "value": "Delft", "district": {"type": "Property", "value": {"@type": "@json", "@value": "Centre"},
                "ward": {"type": "Property", "value": {"code": "C"}}}}},
        {"type": "Property", "value": {"city": "Leiden"}, "observedAt": "2026-11-06T10:00:00Z"}]"#;
    hold(&broker, &room, &format!("{SPEEDS}, {addresses}")).await?;
    for (key, group) in [
        ("address.city", "Delft"),
        ("address.city.district", "Centre"),
        ("address.city.district.ward[code]", "C"),
    ] {
        expect_averages(&broker, &room, key, &[("@none", 20.0), (group, 20.0)]).await?;
    }
    expect_averages(&broker, &room, "address[city]", &[("@none", 15.0), ("Leiden", 30.0)]).await
}
