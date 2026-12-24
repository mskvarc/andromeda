//! A Snapshot of a split query with a filter keeps every Scope of an Entity a source leaves out of its first answer.

use andromeda_test_suite::{
    broker,
    captured_rooms::capture,
    cleanup::Cleanup,
    context_source::ContextSource,
    late_room::{LATE_SCOPES, leave_out_first, whole_scope_request},
    namespace::Namespace,
    room_readings::Room,
    scoped_rooms::expect_scopes,
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    query::{EntitySplitting, scope_query::ScopeQuery, temporal_query::TemporalQuery},
    snapshot::QueryDocument,
};

/// Pins: Room 2 was put in /a at 06:00, in /b at 08:00 and in /c at 10:00, and its one temperature is of 20:00. A source
/// leaves it out of a first answer that ends at 09:00, and gives /b and /c with the rest. A Snapshot of a temporal query
/// with `splitEntities` true and `scopeQ` /a holds Room 2 with the three Scopes, and asks the source once for them
/// Clause: 5.16.1.4, 5.7.4.4, 4.18, 4.19, 6.3.10
/// Recorded: a Scope is valid from the time it was set until it is removed, so /a was in force in the window
#[gtest]
#[tokio::test]
async fn n_snp_cre_9547_a_split_capture_keeps_every_scope_of_an_entity_a_source_first_answers_late() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let rooms = [Room::of(&namespace, 1)?, Room::of(&namespace, 2)?];
    let late = &rooms[1];
    leave_out_first(&source, &rooms).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let window = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?);
    let snapshot_id = capture(
        &broker,
        &namespace,
        [QueryDocument::temporal_builder(window.clone())
            .entities([late.entity_type.as_str()])
            .split_entities(EntitySplitting::Split)
            .scope_q("/a".parse::<ScopeQuery>()?)
            .build()?],
    )
    .await?;
    let captured = broker
        .with_accept(Accept::any())
        .on_snapshot(&snapshot_id)
        .temporal()
        .query(window)
        .entity_type(&late.entity_type)
        .send()
        .await?;
    expect_that!(captured.items(), len(eq(1)));
    let room = captured.items().iter().find(|evolution| evolution.id == late.id).or_fail()?;
    expect_scopes(room, &LATE_SCOPES)?;
    expect_that!(source.received_matching(&whole_scope_request(late)).await?, len(eq(1)));
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
