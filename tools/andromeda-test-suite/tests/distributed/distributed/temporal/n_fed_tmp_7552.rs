//! A source that disregards `format` has what it holds aggregated here.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    room_readings::{Reading, Room, WINDOW},
    shared_averages::rooms_at,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use std::slice;

/// Pins: over a source that answers every request for a Room with its temperatures 10 at 08:00 and 20 at 09:00 in
/// normalized representation, Query and Retrieve Temporal Evolution as `aggregatedValues` avg answer one average, 15, and
/// send the source one request each
/// Clause: 5.7.3.4, 5.7.4.4, 4.5.19.0
/// Recorded: the aggregated representation is asked for, and a source of an earlier version of the standard knows it by
/// another parameter than `format`
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7552_the_instances_of_a_source_that_disregards_the_format_are_aggregated() -> Result<()> {
    let namespace = Namespace::fresh();
    // A Retrieve names no type, so in a shared tenant the registrations of other tests would be asked too.
    let broker = broker::private_tenant(&broker::front()?, &namespace).await?;
    let source = ContextSource::start().await?;
    let room = Room::of(&namespace, 1)?;
    let evolution = room.evolution(&[Reading::new("temperature", 10, 8), Reading::new("temperature", 20, 9)])?;
    let path = "/a/ngsi-ld/v1/temporal/entities";
    source
        .answer_when(
            SourceRequest::new(Method::GET, path),
            source_answer::temporal_entities(slice::from_ref(&evolution)),
        )
        .await?;
    source
        .answer_when(
            SourceRequest::new(Method::GET, &format!("{path}/{}", room.id)),
            source_answer::temporal_entity(&evolution),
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
    let asking = [WINDOW.as_slice(), &[("format", "aggregatedValues"), ("aggrMethods", "avg")]].concat();
    for (answer, path) in room.read(&broker, &asking).await? {
        expect_that!(answer.status(), eq(StatusCode::OK), "{path}");
        expect_that!(answer.body(), json_count(&format!("{path}.temperature.avg"), 1), "{path}");
        expect_that!(answer.body(), json_equals(&format!("{path}.temperature.avg[0][0]"), 15), "{path}");
    }
    for path in [String::from(path), format!("{path}/{}", room.id)] {
        expect_that!(source.received_on(Method::GET, &path).await?, len(eq(1)), "{path}");
    }
    Ok(())
}
