//! Aggregating what a source did not gathers the instances of the Entities on the page alone.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    raw_temporal,
    room_readings::{Reading, Room, WINDOW},
    shared_averages::rooms_at,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};

/// Pins: a source that answers `aggregatedValues` with 501 holds the temperatures 10 and 20 of each of three Rooms, and
/// broker A a temperature 30 of the third. Query Temporal Evolution as `aggregatedValues` max with limit=1 and count=true
/// answers Room 1 with 20, Room 2 with 20 and Room 3 with 30 at offset 0, 1 and 2, each with a count of 3. Each query asks
/// the source for the instances of the Room it answers and of no other
/// Clause: 5.7.4.4, 5.5.9, 6.3.10, 6.3.13
/// Recorded: the page is cut from the merged Entities, which the latest instance of each names
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7555_the_instances_of_the_entities_on_the_page_alone_are_gathered() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let rooms = [Room::of(&namespace, 1)?, Room::of(&namespace, 2)?, Room::of(&namespace, 3)?];
    rooms[2].hold(&broker, &[Reading::new("temperature", 30, 7)]).await?;
    let holding = |hours: &[u32]| -> Result<Vec<_>> {
        let readings: Vec<Reading> = hours.iter().map(|hour| Reading::new("temperature", i64::from(*hour - 7) * 10, *hour)).collect();
        rooms.iter().map(|room| room.evolution(&readings)).collect()
    };
    let request = || SourceRequest::new(Method::GET, "/a/ngsi-ld/v1/temporal/entities");
    for (request, answer) in [
        (
            request().query("format", "aggregatedValues").priority(1),
            source_answer::status(StatusCode::NOT_IMPLEMENTED),
        ),
        (request().query("lastN", 1).priority(2), source_answer::temporal_entities(&holding(&[9])?)),
        (request().priority(3), source_answer::temporal_entities(&holding(&[8, 9])?)),
    ] {
        source.answer_when(request, answer).await?;
    }
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    for (offset, (room, highest)) in rooms.iter().zip([20, 20, 30]).enumerate() {
        let offset = offset.to_string();
        let asking = [
            ("type", room.entity_type.as_str()),
            ("format", "aggregatedValues"),
            ("aggrMethods", "max"),
            ("limit", "1"),
            ("offset", offset.as_str()),
            ("count", "true"),
        ];
        let answer = raw_temporal::query(&broker, &[WINDOW.as_slice(), &asking].concat()).await?;
        expect_that!(answer.status(), eq(StatusCode::OK), "offset {offset}");
        expect_that!(answer.headers()["ngsild-results-count"].to_str()?, eq("3"), "offset {offset}");
        expect_that!(answer.body(), json_count("$", 1), "offset {offset}");
        expect_that!(answer.body(), json_equals("$[0].id", room.id.to_string()), "offset {offset}");
        expect_that!(answer.body(), json_equals("$[0].temperature.max[0][0]", highest), "offset {offset}");
        let gathering = request().without_query("format").without_query("lastN");
        expect_that!(source.received_matching(&gathering.query("id", &room.id)).await?, len(eq(1)), "offset {offset}");
    }
    let gathering = request().without_query("format").without_query("lastN");
    expect_that!(source.received_matching(&gathering).await?, len(eq(3)));
    Ok(())
}
