//! An instance a source answers without an instanceId is aggregated with the one the broker holds as one.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    listed_and_counted::{listed_and_counted, queried_and_counted},
    namespace::Namespace,
    room_readings::{Reading, Room, WINDOW},
    shared_averages::rooms_at,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode};
use std::slice;

/// The path the source answers a query at.
const SOURCE_PATH: &str = "/a/ngsi-ld/v1/temporal/entities";

/// Pins: the broker holds the temperatures 1 of 08:00 and 2 of 09:00 of a Room, and a source that sends no `instanceId`
/// holds the same 2 of 09:00 beside a 2 of 09:00 in a dataset, a 4 of 09:00 and a 3 of 10:00. Retrieve and Query Temporal
/// Evolution, with `splitEntities` and without, list the 1, the 2 by default once, the 2 of the dataset, the 3 and the 4,
/// and as `aggregatedValues` count as many
/// Clause: 4.5.7, 4.5.5.3, 5.7.3.4, 5.7.4.4
/// Recorded: "Systems should maintain an instanceId", so a source may answer without one. What such an instance holds, its
/// `datasetId` and its instant then tell it from the others
/// Recorded: Andromeda configuration, not v1.9.1: `federation.query.aggregation` is `overlapping-instances`
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7601_an_instance_answered_without_an_instance_id_is_aggregated_with_the_one_held() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let room = Room::of(&namespace, 1)?;
    let shared = Reading::new("temperature", 2, 9);
    room.hold(&broker, &[Reading::new("temperature", 1, 8), shared.clone()]).await?;
    let evolution = room.evolution(&[
        shared.clone(),
        shared.within(&namespace.dataset_id("Dataset", "a")?),
        Reading::new("temperature", 4, 9),
        Reading::new("temperature", 3, 10),
    ])?;
    // The aggregate of the source's own part, which holds a Room the broker holds too and so is not the Room's.
    let count = format!(
        r#"{{"id": "{}", "type": "{}", "temperature": {{"type": "Property", "totalCount": [[4, "2026-11-06T00:00:00Z", "2026-11-06T10:00:00Z"]]}}}}"#,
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
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let all = [1, 2, 2, 3, 4];
    expect_that!(listed_and_counted(&broker, &room, &WINDOW).await?, eq(&all));
    let split = [WINDOW.as_slice(), &[("splitEntities", "true")]].concat();
    expect_that!(queried_and_counted(&broker, &room, &split).await?, eq(&all));
    Ok(())
}
