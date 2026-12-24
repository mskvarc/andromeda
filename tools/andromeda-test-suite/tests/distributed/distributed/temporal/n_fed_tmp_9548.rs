//! An instance answered without an instanceId is told against the version another source replaced, whoever answers first.

use andromeda_test_suite::{
    broker,
    captured_rooms::{capture, values},
    cleanup::Cleanup,
    context_source::ContextSource,
    listed_and_counted::{listed_and_counted, queried_and_counted},
    namespace::Namespace,
    room_readings::{Room, WINDOW},
    shared_averages::numbered_rooms_at,
    shared_instance::HeldTemperatures,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode};
use ngsi_ld::{http::headers::Accept, query::temporal_query::TemporalQuery, snapshot::QueryDocument};
use std::{slice, time::Duration};

/// How long after the one before it a source answers.
const APART: Duration = Duration::from_millis(100);

/// Pins: three sources hold one temperature of a Room. Source a answers the 4 of 08:00 without its `instanceId`, source b
/// the same 4 with it, and source c the 50 of 09:00 that replaced it under that `instanceId`. Whichever of the six orders
/// they answer in, Retrieve and Query Temporal Evolution list the 50 alone and count one instance as `aggregatedValues`,
/// and a Snapshot of the query holds the 50 alone
/// Clause: 4.5.5.3, 4.5.7, 5.7.3.4, 5.7.4.4, 5.16.1.4
/// Recorded: clause 4.5.5.3 leaves the later version standing. The one without a name is the earlier version of it, so it
/// gives way with it
/// Recorded: Andromeda configuration, not v1.9.1: `federation.query.aggregation` is `overlapping-instances`
#[gtest]
#[tokio::test]
async fn n_fed_tmp_9548_an_unnamed_instance_is_told_against_a_replaced_version_whoever_answers_first() -> Result<()> {
    let broker = broker::front()?;
    let window = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?);
    for order in [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]] {
        let namespace = Namespace::fresh();
        let room = Room::of(&namespace, 1)?;
        let source = ContextSource::start().await?;
        let held = HeldTemperatures::default;
        let parts = [held().at(4, 8)?, held().shared(&namespace, 4, 8)?, held().shared(&namespace, 50, 9)?];
        for ((number, name), (part, place)) in (1..).zip(["a", "b", "c"]).zip(parts.iter().zip(order)) {
            let evolution = part.evolution(&room)?;
            // The aggregate of the source's own part, which holds a Room the others hold too and so is not the Room's.
            let count = format!(
                r#"{{"id": "{}", "type": "{}", "temperature": {{"type": "Property", "totalCount": [[1, "2026-11-06T00:00:00Z", "2026-11-06T09:00:00Z"]]}}}}"#,
                room.id, room.entity_type
            );
            let json = || HeaderValue::from_static("application/json");
            let path = format!("/{name}/ngsi-ld/v1/temporal/entities");
            let query = || SourceRequest::new(Method::GET, &path);
            let retrieval = || SourceRequest::new(Method::GET, &format!("{path}/{}", room.id));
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
                source.answer_when(request, answer.set_delay(APART * place)).await?;
            }
            broker
                .registrations()
                .register(&numbered_rooms_at(&namespace, number, source.endpoint(name)?, None)?)
                .send()
                .await?;
        }
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker)
            .registration(&namespace.registration_id(1)?)
            .registration(&namespace.registration_id(2)?)
            .registration(&namespace.registration_id(3)?);
        expect_that!(listed_and_counted(&broker, &room, &WINDOW).await?, eq(&[50]), "{order:?}");
        let split = [WINDOW.as_slice(), &[("splitEntities", "true")]].concat();
        expect_that!(queried_and_counted(&broker, &room, &split).await?, eq(&[50]), "{order:?}");
        let snapshot_id = capture(
            &broker,
            &namespace,
            [QueryDocument::temporal_builder(window.clone()).entities([room.entity_type.as_str()]).build()?],
        )
        .await?;
        let reader = broker.with_accept(Accept::any());
        let captured = values(reader.on_snapshot(&snapshot_id).temporal(), &room.entity_type, "temperature", window.clone()).await?;
        expect_that!(captured, eq(&[(room.id.clone(), vec![50])]), "{order:?}");
        broker.snapshots().delete(&snapshot_id).send().await?;
    }
    Ok(())
}
