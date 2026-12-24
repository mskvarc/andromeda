//! An Entity a source leaves out of its first answer keeps every Scope in a split read.

use andromeda_test_suite::{
    aggregation_matcher::{has_aggregate, period},
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    late_room::{LATE_SCOPES, leave_out_first, whole_scope_request},
    namespace::Namespace,
    nth::nth,
    room_readings::Room,
    scoped_rooms::expect_scopes,
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{DateTime, evolution::AggregationMethod},
    query::{EntitySplitting, q, scope_query::ScopeQuery, temporal_query},
};

/// Pins: Room 2 was put in /a at 06:00, in /b at 08:00 and in /c at 10:00, and its one temperature is of 20:00. A source
/// leaves it out of a first answer that ends at 09:00, and gives /b and /c with the rest. Query Temporal Evolution of
/// Entities with `splitEntities` true answers Room 2 with the three Scopes, for `scopeQ` /a and for q temperature>9, and
/// asks the source once for them. With `scopeQ` /a it answers the max of Room 2 too. The max for q temperature>9 has no
/// use for the Scope, and the source isn't asked for it
/// Clause: 5.7.4.4, 4.18, 4.19, 6.3.10
/// Recorded: a Scope is valid from the time it was set until it is removed, so /a was in force in the window
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7630_an_entity_a_source_first_answers_late_keeps_every_scope_in_a_split_read() -> Result<()> {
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
    let reader = broker.with_accept(Accept::any());
    let start: DateTime = "2026-11-06T00:00:00Z".parse()?;
    let window = || temporal_query::after(start);
    let in_a = "/a".parse::<ScopeQuery>()?;
    let warm = q::attr("temperature").gt(9).build()?;
    let asked = whole_scope_request(late);

    let temporal = reader.temporal();
    let listing = || temporal.query(window()).entity_type(&late.entity_type).split_entities(EntitySplitting::Split);
    for page in [listing().scope_q(in_a.clone()).send().await?, listing().q(warm.clone()).send().await?] {
        let room = page.items().iter().find(|evolution| evolution.id == late.id).or_fail()?;
        expect_scopes(room, &LATE_SCOPES)?;
    }
    expect_that!(source.received_matching(&asked).await?, len(eq(2)));

    let highest = || {
        temporal
            .query_aggregated(window().aggregation_methods([AggregationMethod::Max]))
            .entity_type(&late.entity_type)
            .split_entities(EntitySplitting::Split)
    };
    for (label, page) in [("scopeQ", highest().scope_q(in_a).send().await?), ("q", highest().q(warm).send().await?)] {
        let room = page.items().iter().find(|evolution| evolution.id == late.id).or_fail()?;
        expect_that!(
            room,
            has_aggregate("temperature", AggregationMethod::Max, nth(0, period().value(20))),
            "{label}"
        );
    }
    // The q alone asks for no Scope.
    expect_that!(source.received_matching(&asked).await?, len(eq(3)));
    Ok(())
}
