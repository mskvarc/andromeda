//! An instance a source answers without an instanceId through two registrations is one instance.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    room_readings::{Reading, Room, WINDOW},
    scoped_rooms::{ScopeEvent::Set, evolution_in_scopes, hold_scoped, scope_pairs},
    shared_averages::numbered_rooms_at,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode};
use std::slice;

/// The path the source answers a query at.
const SOURCE_PATH: &str = "/a/ngsi-ld/v1/temporal/entities";

/// Pins: over a Room with a temperature of 8 at the broker, and with a 9, a 10 and an 11 of the same hour, a humidity by
/// default and the same one in a dataset, and two Scopes at a source that sends no `instanceId` and that two registrations
/// lead to, Retrieve and Query Temporal Evolution answer the four temperatures, both humidities and each Scope once, with
/// lastN=2 the 10 and the 11, and as `aggregatedValues` a `totalCount` of 4
/// Clause: 4.5.7, 4.5.5.3, 5.7.3.4, 5.7.4.4
/// Recorded: "Systems should maintain an instanceId", so a source may answer without one. What such an instance holds, its
/// `datasetId` and its instant then tell it from the others
/// Recorded: Andromeda configuration, not v1.9.1: `federation.query.aggregation` is `overlapping-instances`
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7538_an_instance_answered_twice_without_an_instance_id_is_one_instance() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let room = Room::of(&namespace, 1)?;
    let (a, b) = (Set("/a", 6), Set("/b", 9));
    hold_scoped(&room, &broker, &[a], &[8]).await?;
    let humidity = Reading::new("humidity", 40, 9);
    let evolution = evolution_in_scopes(
        &room,
        &[a, b],
        &[
            Reading::new("temperature", 9, 9),
            Reading::new("temperature", 10, 10),
            Reading::new("temperature", 11, 10),
            humidity.clone(),
            humidity.within(&namespace.dataset_id("Dataset", "a")?),
        ],
    )?;
    let count = format!(
        r#"{{"id": "{}", "type": "{}", "temperature": {{"type": "Property", "totalCount": [[3, "2026-11-06T09:00:00Z", "2026-11-06T10:00:00Z"]]}}}}"#,
        room.id, room.entity_type
    );
    let json = || HeaderValue::from_static("application/json");
    let query = || SourceRequest::new(Method::GET, SOURCE_PATH);
    let retrieval = || SourceRequest::new(Method::GET, &format!("{SOURCE_PATH}/{}", room.id));
    for (request, answer) in [
        (
            query().query("format", "aggregatedValues"),
            source_answer::text(StatusCode::OK, json(), &format!("[{count}]")),
        ),
        (query().without_query("format"), source_answer::temporal_entities(slice::from_ref(&evolution))),
        (
            retrieval().query("format", "aggregatedValues"),
            source_answer::text(StatusCode::OK, json(), &count),
        ),
        (retrieval().without_query("format"), source_answer::temporal_entity(&evolution)),
    ] {
        source.answer_when(request, answer).await?;
    }
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let mut cleanups = Vec::new();
    for number in [1, 2] {
        let registration = numbered_rooms_at(&namespace, number, source.endpoint("a")?, None)?;
        broker.registrations().register(&registration).send().await?;
        cleanups.push(Cleanup::of(&broker).registration(&namespace.registration_id(number)?));
    }
    let values = [("format", "temporalValues")];
    for (asking, temperatures) in [
        ([WINDOW.as_slice(), &values].concat(), [8, 9, 10, 11].as_slice()),
        ([WINDOW.as_slice(), &values, &[("lastN", "2")]].concat(), &[10, 11]),
    ] {
        for (answer, path) in room.read(&broker, &asking).await? {
            expect_that!(answer.status(), eq(StatusCode::OK), "{path} {asking:?}");
            expect_that!(
                answer.body(),
                json_equals(&format!("{path}.scope.values"), scope_pairs(&[a, b])),
                "{path} {asking:?}"
            );
            expect_that!(answer.body(), json_count(&format!("{path}.humidity"), 2), "{path} {asking:?}");
            for dataset in 0..2 {
                expect_that!(answer.body(), json_count(&format!("{path}.humidity[{dataset}].values"), 1), "{path} {asking:?}");
            }
            let held = format!("{path}.temperature.values");
            expect_that!(answer.body(), json_count(&held, temperatures.len()), "{path} {asking:?}");
            for (position, temperature) in temperatures.iter().enumerate() {
                expect_that!(answer.body(), json_equals(&format!("{held}[{position}][0]"), *temperature), "{path} {asking:?}");
            }
        }
    }
    let counting = [WINDOW.as_slice(), &[("format", "aggregatedValues"), ("aggrMethods", "totalCount")]].concat();
    for (answer, path) in room.read(&broker, &counting).await? {
        expect_that!(answer.status(), eq(StatusCode::OK), "{path}");
        expect_that!(answer.body(), json_equals(&format!("{path}.temperature.totalCount[0][0]"), 4), "{path}");
    }
    Ok(())
}
