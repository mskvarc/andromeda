//! A temporal capture merges the backward pages of a source with what this broker holds before it keeps the last n.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    captured_rooms::{capture, values},
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    room_readings::{Reading, Room},
    shared_averages::rooms_at,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method};
use ngsi_ld::{http::headers::Accept, query::temporal_query::TemporalQuery, snapshot::QueryDocument};
use std::num::NonZeroU64;

/// Pins: broker-f holds temperatures of 7 and 11 of Room 1 and of 14 of Room 2, each observed at its hour, and a source
/// answers the other ones backwards in four windows, cut at 12:00 (12 and 13 of both), at 09:00 (9 and 10 of Room 1), at
/// 05:00 (5 of Room 1, 5 and 6 of Room 2) and whole (4 of Room 1, 3 and 4 of Room 2). A Snapshot whose one temporal query
/// has `lastN` 4 holds 10, 11, 12 and 13 of Room 1 and 6, 12, 13 and 14 of Room 2, and asks the source for the two offset
/// pages of each window once
/// Clause: 5.16.1.4, 5.7.4.4, 5.2.21, 6.3.10, 4.11
#[gtest]
#[tokio::test]
async fn n_snp_cre_9513_the_backward_pages_of_a_source_merge_with_the_instances_held_here_before_the_last_n() -> Result<()> {
    let namespace = Namespace::fresh();
    let bounded = broker::client(BrokerRole::F)?;
    let source = ContextSource::start().await?;
    let path = "/a/ngsi-ld/v1/temporal/entities";
    let rooms = [Room::of(&namespace, 1)?, Room::of(&namespace, 2)?];
    let at_hours = |hours: &[u32]| -> Vec<Reading> { hours.iter().map(|hour| Reading::new("temperature", i64::from(*hour), *hour)).collect() };
    rooms[0].hold(&bounded, &at_hours(&[7, 11])).await?;
    rooms[1].hold(&bounded, &at_hours(&[14])).await?;
    let request = |priority| SourceRequest::new(Method::GET, path).priority(priority);
    source.answer_when(request(1).query("offset", 2), source_answer::temporal_entities(&[])).await?;
    for (priority, closing, held, cut) in [
        (
            2,
            "2026-11-06T12",
            [&[9, 10][..], &[]],
            Some("DateTime 2026-11-06T10:00:00Z-2026-11-06T09:00:00Z/4"),
        ),
        (
            3,
            "2026-11-06T09",
            [&[5], &[5, 6]],
            Some("DateTime 2026-11-06T06:00:00Z-2026-11-06T05:00:00Z/4"),
        ),
        (4, "2026-11-06T05", [&[4], &[3, 4]], None),
        (5, "", [&[12, 13], &[12, 13]], Some("DateTime 2026-11-06T13:00:00Z-2026-11-06T12:00:00Z/4")),
    ] {
        let evolutions = rooms
            .iter()
            .zip(held)
            .filter(|(_, hours)| !hours.is_empty())
            .map(|(room, hours)| room.evolution(&at_hours(hours)))
            .collect::<Result<Vec<_>>>()?;
        let asked = if closing.is_empty() {
            request(priority)
        } else {
            request(priority).query_containing("endTimeAt", closing)
        };
        let answer = match cut {
            Some(range) => source_answer::partial_temporal_entities(&evolutions, HeaderValue::from_static(range)),
            None => source_answer::temporal_entities(&evolutions),
        };
        source.answer_when(asked, answer).await?;
    }
    bounded
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&bounded).registration(&namespace.registration_id(1)?);
    let window = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?);
    let last_four = window.clone().with_last_n(NonZeroU64::new(4).or_fail()?);
    let room_type = &rooms[0].entity_type;
    let snapshot_id = capture(
        &bounded,
        &namespace,
        [QueryDocument::temporal_builder(last_four).entities([room_type.as_str()]).build()?],
    )
    .await?;
    let reader = bounded.with_accept(Accept::any());
    expect_that!(
        values(reader.on_snapshot(&snapshot_id).temporal(), room_type, "temperature", window).await?,
        elements_are![
            eq(&(rooms[0].id.clone(), vec![10, 11, 12, 13])),
            eq(&(rooms[1].id.clone(), vec![6, 12, 13, 14]))
        ]
    );
    expect_that!(source.received_on(Method::GET, path).await?, len(eq(8)));
    bounded.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
