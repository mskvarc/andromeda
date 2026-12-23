//! The instance that selects an entity is not counted among its last ones a second time.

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

/// Pins: over a source that holds the temperatures 10, 20 and 30 of a Room and answers without an `instanceId`, Query
/// Temporal Evolution under `splitEntities` with attrs=temperature, datasetId=@none and lastN=2 answers one Room with the
/// two temperatures 20 and 30, each once
/// Clause: 5.7.4.4, 5.2.5
/// Recorded: the source is asked for the last two instances of the dataset and, apart, for the latest instance that
/// selects the Room, which is one of the two; `instanceId` has cardinality 0..1, so nothing in the answers tells the copy
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7522_the_instance_that_selects_a_room_is_counted_once() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let path = "/a/ngsi-ld/v1/temporal/entities";
    let room = Room::of(&namespace, 1)?;
    let (earlier, latest) = (Reading::new("temperature", 20, 9), Reading::new("temperature", 30, 10));
    for (last, readings) in [("1", vec![latest.clone()]), ("2", vec![earlier, latest])] {
        let answer = source_answer::temporal_entities(&[room.evolution(&readings)?]);
        source.answer_when(SourceRequest::new(Method::GET, path).query("lastN", last), answer).await?;
    }
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let mut selecting = WINDOW.to_vec();
    selecting.extend([
        ("type", room.entity_type.as_str()),
        ("attrs", "temperature"),
        ("datasetId", "@none"),
        ("splitEntities", "true"),
        ("lastN", "2"),
        ("format", "temporalValues"),
    ]);
    let answer = raw_temporal::query(&broker, &selecting).await?;
    expect_that!(answer.status(), eq(StatusCode::OK));
    expect_that!(answer.body(), json_count("$", 1));
    expect_that!(answer.body(), json_count("$[0].temperature.values", 2));
    expect_that!(answer.body(), json_equals("$[0].temperature.values[0][0]", 20));
    expect_that!(answer.body(), json_equals("$[0].temperature.values[1][0]", 30));
    expect_that!(answer.body(), json_equals("$[0].id", room.id.to_string()));
    Ok(())
}
