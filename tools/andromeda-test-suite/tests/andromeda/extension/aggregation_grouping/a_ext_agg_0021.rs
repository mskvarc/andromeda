//! A dotted key ending on a member of the instance groups by that member.

use andromeda_test_suite::{
    broker,
    grouped_averages::expect_averages,
    namespace::Namespace,
    room_readings::Room,
    zoned_rooms::{SPEEDS, hold},
};
use googletest::prelude::*;

/// Pins: a grouped temporal retrieve and query over a Room moving 10 before its load is recorded, 20 while the load has a
/// `unitCode`, a `valueType`, a `datasetId` and a sub-Attribute source with an `observedAt` of its own and 30 while it has none of
/// them answer the average 20 under each member of the first load and 20 under `@none`, and for aggrGroupBy=load.observedAt
/// each average under the instant its load was observed at
/// Clause: 4.9, 4.8, 4.5.2, 4.5.5, 4.5.19, 6.19.3.1
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. A `valueType` is
/// a vocabulary term, named by the request context
#[gtest]
#[tokio::test]
async fn a_ext_agg_0021_a_dotted_key_ending_on_a_member_of_the_instance_groups_by_it() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room = Room::of(&namespace, 1)?;
    let dataset = namespace.dataset_id("Dataset", "A")?.to_string();
    let loads = format!(
        r#""load": [
            {{"type": "Property", "value": 1, "observedAt": "2026-11-06T08:00:00Z", "unitCode": "KGM", "valueType": "Mass", "datasetId": "{dataset}",
                "source": {{"type": "Property", "value": "scale", "observedAt": "2026-11-06T06:00:00.500Z"}}}},
            {{"type": "Property", "value": 1, "observedAt": "2026-11-06T10:00:00Z"}}]"#
    );
    hold(&broker, &room, &format!("{SPEEDS}, {loads}")).await?;
    for (key, group) in [
        ("load.unitCode", "KGM"),
        ("load.valueType", "Mass"),
        ("load.datasetId", dataset.as_str()),
        ("load.source.observedAt", "2026-11-06T06:00:00.500Z"),
    ] {
        expect_averages(&broker, &room, key, &[("@none", 20.0), (group, 20.0)]).await?;
    }
    let instants = [("@none", 10.0), ("2026-11-06T08:00:00Z", 20.0), ("2026-11-06T10:00:00Z", 30.0)];
    expect_averages(&broker, &room, "load.observedAt", &instants).await
}
