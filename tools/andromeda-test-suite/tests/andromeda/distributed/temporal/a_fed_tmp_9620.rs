//! A bucket of a system time holds the instants a source answers.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    grouped_averages::expect_averages_asking,
    namespace::Namespace,
    room_readings::{Room, WINDOW},
    shared_averages::rooms_at,
    zoned_rooms::{answer, source},
};
use googletest::prelude::*;

/// Pins: over a Room a source alone holds, whose speeds 10, 20 and 30 of one day were created in 2018, in 2019 and at no
/// instant it tells, and modified in May 2019, in May 2020 and at none, Retrieve and Query as `groupedValues` avg with
/// aggrGroupBy=createdAt;year answer 10 under 2018, 20 under 2019 and 30 under `@none`, for modifiedAt;monthOfYear 15 under
/// 5 and 30 under `@none`, and both alike with a period of a day
/// Clause: 4.8, 4.5.19, 5.7.3.4, 5.7.4.4
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. The system times are those of the
/// broker that holds the instance, so the source is scripted: a broker dates every instance at its write
#[gtest]
#[tokio::test]
async fn a_fed_tmp_9620_a_bucket_of_a_system_time_holds_the_instants_a_source_answers() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = source().await?;
    let room = Room::of(&namespace, 1)?;
    let speeds = r#""speed": [
        {"type": "Property", "value": 10, "observedAt": "2026-11-06T07:00:00Z",
            "createdAt": "2018-02-01T00:00:00Z", "modifiedAt": "2019-05-01T00:00:00Z"},
        {"type": "Property", "value": 20, "observedAt": "2026-11-06T09:00:00Z",
            "createdAt": "2019-02-01T00:00:00Z", "modifiedAt": "2020-05-01T00:00:00Z"},
        {"type": "Property", "value": 30, "observedAt": "2026-11-06T11:00:00Z"}]"#;
    answer(&source, &room, "speed", "after", speeds).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let created = [("2018-01-01T00:00:00Z", 10.0), ("2019-01-01T00:00:00Z", 20.0), ("@none", 30.0)];
    let modified = [("5", 15.0), ("@none", 30.0)];
    for (grouping, expected) in [("createdAt;year", created.as_slice()), ("modifiedAt;monthOfYear", &modified)] {
        let grouped = [
            ("attrs", "speed"),
            ("format", "groupedValues"),
            ("aggrMethods", "avg"),
            ("aggrGroupBy", grouping),
        ];
        let whole = [WINDOW.as_slice(), &grouped].concat();
        expect_averages_asking(&broker, &room, &whole, expected).await?;
        let daily = [whole.as_slice(), &[("aggrPeriodDuration", "P1D")]].concat();
        expect_averages_asking(&broker, &room, &daily, expected).await?;
    }
    Ok(())
}
