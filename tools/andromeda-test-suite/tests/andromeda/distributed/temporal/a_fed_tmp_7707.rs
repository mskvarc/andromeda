//! The periods of a grouped Retrieve without a window start where they do ungrouped when a source holds the key.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    raw_temporal,
    recording_relay::RecordingRelay,
    room_readings::{Reading, Room},
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use http::StatusCode;

/// Pins: broker A holds a Room with a temperature at 06:00 and 08:00, and the edge broker with a humidity at 03:00 and a
/// pressure at 04:00. Retrieve Temporal Evolution of the temperature without a window, as `groupedValues` totalCount by
/// the pressure under aggrPeriodDuration=PT2H, answers the periods from 05:00 and from 07:00, laid from the humidity
/// Clause: 4.5.19.1, 5.7.3.4
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. The periods start from "the initial
/// timestamp of the Temporal Evolution", which is the one of the merged Entity, whichever of its Attributes the request
/// names
#[gtest]
#[tokio::test]
async fn a_fed_tmp_7707_the_periods_grouped_by_a_key_of_a_source_start_at_the_first_instant() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = broker::client(BrokerRole::Edge)?;
    let room = Room::of(&namespace, 1)?;
    room.hold(&broker, &[6, 8].map(|hour| Reading::new("temperature", 20, hour))).await?;
    room.hold(&source, &[Reading::new("humidity", 40, 3), Reading::new("pressure", 5, 4)]).await?;
    let relay = RecordingRelay::start(BrokerRole::Edge)?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, relay.endpoint().clone(), None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let asking = [
        ("format", "groupedValues"),
        ("aggrMethods", "totalCount"),
        ("aggrGroupBy", "pressure"),
        ("aggrPeriodDuration", "PT2H"),
        ("attrs", "temperature"),
    ];
    let answer = raw_temporal::retrieve(&broker, &room.id, &asking).await?;
    expect_that!(answer.status(), eq(StatusCode::OK));
    let body = String::from_utf8_lossy(answer.body());
    for start in ["2026-11-06T05:00:00Z", "2026-11-06T07:00:00Z"] {
        expect_that!(body, contains_substring(format!(r#"[1,"{start}""#)));
    }
    Ok(())
}
