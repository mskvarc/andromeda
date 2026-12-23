//! A bucket holds the instants of the Temporal Property its key names.

use andromeda_test_suite::{
    broker,
    grouped_averages::expect_averages_asking,
    instance_time::instance_time_at,
    namespace::Namespace,
    room_readings::Room,
    system_time::SystemMember,
    zoned_rooms::hold,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::SystemAttributes},
    model::NgsiLdMediaType,
};

/// Pins: over a Room whose speeds 10 and 30, observed in 2020 and 2021, and 50, without `observedAt`, one request wrote,
/// Retrieve and Query as `groupedValues` avg answer for aggrGroupBy=createdAt;year the one group of the year of the write
/// holding 20 over `observedAt` and 30 over `createdAt`, with a period of a hundred years and without one, for
/// createdAt;hourOfDay its hour alone, for observedAt;year over `createdAt` 10 under 2020, 30 under 2021 and 50 under
/// `@none`, and for deletedAt;year everything under `@none`
/// Clause: 4.5.7, 4.8, 4.5.19, 6.19.3.1
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them, here with at most 3 groups. The key of
/// a term is what it groups on, whatever Temporal Property the query selects by. Clause 4.5.7 sets `deletedAt` on the
/// instance recording a deletion alone, which holds no value
#[gtest]
#[tokio::test]
async fn a_ext_agg_9620_a_bucket_holds_the_instants_of_the_temporal_property_its_key_names() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room = Room::of(&namespace, 1)?;
    let speeds = r#""speed": [
        {"type": "Property", "value": 10, "observedAt": "2020-03-01T07:00:00Z"},
        {"type": "Property", "value": 30, "observedAt": "2021-03-01T07:00:00Z"},
        {"type": "Property", "value": 50}]"#;
    hold(&broker, &room, speeds).await?;
    let written = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .retrieve(&room.id)
        .system_attributes(SystemAttributes::Include)
        .send()
        .await?;
    let created = instance_time_at(written.body(), &"speed".parse()?, 0, SystemMember::CreatedAt)?.to_string();
    let year = format!("{}-01-01T00:00:00Z", created.get(..4).or_fail()?);
    let hour = created.get(11..13).or_fail()?.parse::<u32>()?.to_string();
    let by = |timeproperty: &'static str, grouping: &'static str| {
        [
            ("timerel", "after"),
            ("timeAt", "2020-01-01T00:00:00Z"),
            ("timeproperty", timeproperty),
            ("attrs", "speed"),
            ("format", "groupedValues"),
            ("aggrMethods", "avg"),
            ("aggrGroupBy", grouping),
        ]
    };
    for (timeproperty, average) in [("observedAt", 20.0), ("createdAt", 30.0)] {
        let whole = by(timeproperty, "createdAt;year");
        expect_averages_asking(&broker, &room, &whole, &[(&year, average)]).await?;
        let periods = [whole.as_slice(), &[("aggrPeriodDuration", "P100Y")]].concat();
        expect_averages_asking(&broker, &room, &periods, &[(&year, average)]).await?;
        expect_averages_asking(&broker, &room, &by(timeproperty, "createdAt;hourOfDay"), &[(&hour, average)]).await?;
        expect_averages_asking(&broker, &room, &by(timeproperty, "deletedAt;year"), &[("@none", average)]).await?;
    }
    let observed = [("2020-01-01T00:00:00Z", 10.0), ("2021-01-01T00:00:00Z", 30.0), ("@none", 50.0)];
    expect_averages_asking(&broker, &room, &by("createdAt", "observedAt;year"), &observed).await
}
