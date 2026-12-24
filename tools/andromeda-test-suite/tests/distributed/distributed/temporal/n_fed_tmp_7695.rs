//! A query answers the Scope held here of an Entity whose instances in the window a Context Source has.

use andromeda_test_suite::{
    body_json::{json_absent, json_count, json_equals},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    raw_temporal,
    recording_relay::RecordingRelay,
    room_readings::Room,
    scoped_rooms::{ScopeEvent::Set, expect_scopes, hold_scoped, scope_pairs},
    shared_averages::rooms_at,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::{headers::Accept, operation::EntityMapRequest},
    query::temporal_query::TemporalQuery,
};

/// The start of the window.
const OPENING: &str = "2026-11-06T08:00:00Z";

/// Pins: Room 1 is in the Scope /b from 07:00 at broker A, and in /a from 06:00 at broker B. Room 2 is in /a from 09:00 at
/// broker A. Room 3 is in /c from 06:00 at broker B, and broker A doesn't hold it. Broker B has a temperature of each at
/// 10:00, and broker A one of the first two at 05:00. Room 4 is in /a from 06:00 at broker A, with a temperature at 05:00.
/// Query Temporal Evolution from 08:00 answers Rooms 1 to 3 in /b, /a and /c, with and without `splitEntities` and a `q`
/// the temperatures meet, on a second page of one Room, and under `pick=scope`, which counts three. The pages of an Entity
/// Map hold the same Scopes. `attrs=temperature` and `aggregatedValues` answer no Scope. Broker B is sent one request for
/// each query that answers them
/// Clause: 5.7.4.4, 4.18, 4.5.5, 5.5.14
/// Recorded: a Scope is valid "from the time it has been set until the time it has been explicitly removed", and an Entity
/// has "at most [...] one instance of the scope property", so the latest one any holder has is in force at 08:00
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7695_a_query_answers_the_scope_held_here_of_an_entity_at_a_source() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let relay = RecordingRelay::start(BrokerRole::B)?;
    let rooms = [
        Room::of(&namespace, 1)?,
        Room::of(&namespace, 2)?,
        Room::of(&namespace, 3)?,
        Room::of(&namespace, 4)?,
    ];
    hold_scoped(&rooms[0], &broker, &[Set("/b", 7)], &[5]).await?;
    hold_scoped(&rooms[0], &broker_b, &[Set("/a", 6)], &[10]).await?;
    hold_scoped(&rooms[1], &broker, &[Set("/a", 9)], &[5]).await?;
    hold_scoped(&rooms[1], &broker_b, &[], &[10]).await?;
    hold_scoped(&rooms[2], &broker_b, &[Set("/c", 6)], &[10]).await?;
    hold_scoped(&rooms[3], &broker, &[Set("/a", 6)], &[5]).await?;
    let scopes = [Set("/b", 7), Set("/a", 9), Set("/c", 6)];
    broker
        .registrations()
        .register(&rooms_at(&namespace, relay.endpoint().clone(), None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let room_type = &rooms[0].entity_type;
    let window = [("type", room_type.as_str()), ("timerel", "after"), ("timeAt", OPENING), ("count", "true")];
    let values = [("format", "temporalValues")];
    let second_page = [("limit", "1"), ("offset", "1")];
    let forms = [
        &[][..],
        &[("splitEntities", "true")],
        &[("splitEntities", "true"), ("q", "temperature>0")],
        &[("pick", "scope")],
        &second_page,
    ];
    for form in forms {
        let (first, listed) = if form == second_page { (1, 1) } else { (0, 3) };
        let asking = [&window[..], &values, form].concat();
        let answer = raw_temporal::query(&broker, &asking).await?;
        expect_that!(answer.status(), eq(StatusCode::OK), "{form:?}");
        expect_that!(answer.body(), json_count("$", listed), "{form:?}");
        for (position, scope) in scopes.iter().skip(first).take(listed).enumerate() {
            let path = format!("$[{position}].scope.values");
            expect_that!(answer.body(), json_equals(&path, scope_pairs(&[*scope])), "{form:?}");
        }
        let count = answer.headers().get("NGSILD-Results-Count").and_then(|count| count.to_str().ok());
        expect_that!(count, some(eq("3")), "{form:?}");
    }
    let to_the_source = SourceRequest::new(Method::GET, "/ngsi-ld/v1/temporal/entities");
    expect_that!(relay.received_matching(&to_the_source).await?, len(eq(forms.len())));
    let aggregated = [("format", "aggregatedValues"), ("aggrMethods", "totalCount")];
    for form in [&[values[0], ("attrs", "temperature")][..], &aggregated] {
        let answer = raw_temporal::query(&broker, &[&window[..], form].concat()).await?;
        expect_that!(answer.body(), json_count("$", 3), "{form:?}");
        for position in 0..3 {
            expect_that!(answer.body(), json_absent(&format!("$[{position}].scope")), "{form:?}");
        }
    }
    let reading = broker.with_accept(Accept::any());
    let from_the_opening = TemporalQuery::after(OPENING.parse()?);
    let created = reading
        .temporal()
        .query(from_the_opening.clone())
        .entity_type(room_type)
        .entity_map(&EntityMapRequest::returned())
        .send()
        .await?;
    let map = created.entity_map().valid().or_fail()?;
    let following = reading
        .temporal()
        .query(from_the_opening)
        .entity_type(room_type)
        .entity_map(&EntityMapRequest::reuse(map.clone()))
        .send()
        .await?;
    for page in [created.items(), following.items()] {
        expect_that!(page, len(eq(3)));
        for (room, scope) in page.iter().zip(&scopes) {
            expect_scopes(room, &[*scope])?;
        }
    }
    Ok(())
}
