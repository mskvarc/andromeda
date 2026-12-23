//! A Snapshot holds an instance once that a source answers without its `instanceId` and this broker has past its first page.

use andromeda_test_suite::{
    broker,
    captured_rooms::{capture, values},
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    room_readings::Room,
    shared_averages::rooms_at,
    shared_instance::{HeldTemperatures, expect_captured},
    source_answer,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{http::headers::Accept, query::temporal_query::TemporalQuery, snapshot::QueryDocument};
use std::num::NonZeroU64;

/// Pins: broker A holds 1,100 temperatures of a Room from 09:00 on, more than one answer holds, and a 1 at 08:00 and at
/// 12:00. A source answers the same two without an `instanceId`, and a 2 at 20:00. A Snapshot with one temporal query, with
/// and without `lastN`, holds 1,103 temperatures, and at 12:00 what the live query answers there: the 1 alone
/// Clause: 5.16.1.4, 5.7.4.4, 4.5.7, 6.3.10
/// Recorded: clause 4.5.7 has systems maintain an `instanceId` as a "should", so an instance answered without one is told
/// by its value and its instants
#[gtest]
#[tokio::test]
async fn n_snp_cre_9535_an_instance_a_source_answers_without_its_instance_id_is_stored_once() -> Result<()> {
    let broker = broker::front()?;
    let namespace = Namespace::fresh();
    let source = ContextSource::start().await?;
    let room = Room::of(&namespace, 1)?;
    let held = || HeldTemperatures::default().at(1, 8)?.at(1, 12);
    held()?.each_second(0..1_100)?.hold(&broker, &room).await?;
    source
        .answer(
            Method::GET,
            "/a/ngsi-ld/v1/temporal/entities",
            source_answer::temporal_entities(&[held()?.at(2, 20)?.evolution(&room)?]),
        )
        .await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let noon = TemporalQuery::between("2026-11-06T12:00:00Z".parse()?, "2026-11-06T12:01:00Z".parse()?);
    let live = values(broker.with_accept(Accept::any()).temporal(), &room.entity_type, "temperature", noon).await?;
    expect_that!(live, eq(&[(room.id.clone(), vec![1])]));
    let whole = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?);
    for window in [whole.clone(), whole.with_last_n(NonZeroU64::new(2_000).or_fail()?)] {
        let snapshot_id = capture(
            &broker,
            &namespace,
            [QueryDocument::temporal_builder(window).entities([room.entity_type.as_str()]).build()?],
        )
        .await?;
        expect_captured(&broker, &snapshot_id, &room, 1_103, &[(8, Some(1)), (12, Some(1)), (20, Some(2))]).await?;
        broker.snapshots().delete(&snapshot_id).send().await?;
    }
    Ok(())
}
