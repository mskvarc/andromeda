//! What several temporal queries of one Snapshot retrieve is stored once, named by its holder or not, and so is a Scope.

use andromeda_test_suite::{
    broker,
    captured_rooms::{capture, values_of},
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    room_readings::Room,
    scoped_rooms::{ScopeEvent::Set, expect_scopes, hold_scoped, scoped_evolution},
    shared_averages::rooms_at,
    source_answer,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{http::headers::Accept, query::temporal_query::TemporalQuery, snapshot::QueryDocument};
use std::num::NonZeroU64;

/// Pins: Room 1 at broker A, Room 2 at a source that names no instance, and Room 3 at both are in the Scope /a from 06:00
/// and in /b from 12:00, with a temperature at 08:00, 12:00 and 20:00. The source has two alike at 12:00. A Snapshot with a
/// temporal query from 00:00 and one from 10:00, in either order, or with one for the last two temperatures and one from
/// 00:00, holds each temperature as often as its holder does, and each Scope once
/// Clause: 5.16.1.4, 5.7.4.4, 4.5.7, 4.5.6, 4.18
/// Recorded: clause 4.5.7 has systems maintain an `instanceId` as a "should" and clause 4.5.6 gives a Scope none, so what is
/// answered without one is told by what it holds and when
#[gtest]
#[tokio::test]
async fn n_snp_cre_9539_what_two_temporal_queries_retrieve_is_stored_once() -> Result<()> {
    let broker = broker::front()?;
    let namespace = Namespace::fresh();
    let source = ContextSource::start().await?;
    let scopes = [Set("/a", 6), Set("/b", 12)];
    let room = |number| Room::of(&namespace, number);
    let (once, twice) = ([8, 12, 20], [8, 12, 12, 20]);
    hold_scoped(&room(1)?, &broker, &scopes, &once).await?;
    hold_scoped(&room(3)?, &broker, &scopes, &once).await?;
    source
        .answer(
            Method::GET,
            "/a/ngsi-ld/v1/temporal/entities",
            source_answer::temporal_entities(&[scoped_evolution(&room(2)?, &scopes, &twice)?, scoped_evolution(&room(3)?, &scopes, &twice)?]),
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
    let room_type = room(1)?.entity_type;
    let whole = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?);
    let rest = TemporalQuery::after("2026-11-06T10:00:00Z".parse()?);
    let last = whole.clone().with_last_n(NonZeroU64::new(2).or_fail()?);
    let reader = broker.with_accept(Accept::any());
    for (label, queries) in [
        ("the rest last", [whole.clone(), rest.clone()]),
        ("the rest first", [rest, whole.clone()]),
        ("the last two first", [last, whole.clone()]),
    ] {
        let queries = queries
            .into_iter()
            .map(|window| Ok(QueryDocument::temporal_builder(window).entities([room_type.as_str()]).build()?))
            .collect::<Result<Vec<_>>>()?;
        let snapshot_id = capture(&broker, &namespace, queries).await?;
        let page = reader
            .on_snapshot(&snapshot_id)
            .temporal()
            .query(whole.clone())
            .entity_type(&room_type)
            .send()
            .await?;
        let expected = [
            (room(1)?.id, once.map(i64::from).to_vec()),
            (room(2)?.id, twice.map(i64::from).to_vec()),
            (room(3)?.id, twice.map(i64::from).to_vec()),
        ];
        expect_that!(values_of(page.items(), "temperature")?, eq(&expected), "{label}");
        for evolution in page.items() {
            expect_scopes(evolution, &scopes)?;
        }
        broker.snapshots().delete(&snapshot_id).send().await?;
    }
    Ok(())
}
