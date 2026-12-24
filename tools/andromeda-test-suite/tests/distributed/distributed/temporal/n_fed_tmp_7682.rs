//! An aggregate is answered under the methods the request asks for, whichever its source computes.

use andromeda_test_suite::{
    body_json::{json_absent, json_equals},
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
use http::{HeaderValue, Method, StatusCode};
use std::slice;

/// The path the source answers a query at.
const SOURCE_PATH: &str = "/a/ngsi-ld/v1/temporal/entities";

/// The methods, each with what the source computes of the two temperatures 20 and 22 under it.
const COMPUTED: [(&str, i64); 3] = [("max", 22), ("min", 20), ("totalCount", 2)];

/// Pins: over a source that answers the max, the min and the totalCount of the two temperatures of a Room whichever
/// `aggrMethods` asks for, Query and Retrieve Temporal Evolution as `aggregatedValues` answer the one asked for and neither
/// other, without a list, under attrs=temperature, under pick=id,type,temperature and, for the Query, under
/// `splitEntities` with attrs=temperature
/// Clause: 4.5.19.0, 5.7.3.4, 5.7.4.4
/// Recorded: `aggrMethods` is "to express the aggregation methods to apply"
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7682_a_source_answers_no_method_nobody_asked_for() -> Result<()> {
    let namespace = Namespace::fresh();
    // A Retrieve names no type, so in a shared tenant the registrations of other tests would be asked too.
    let broker = broker::private_tenant(&broker::front()?, &namespace).await?;
    let source = ContextSource::start().await?;
    let room = Room::of(&namespace, 1)?;
    let computed: Vec<String> = COMPUTED
        .iter()
        .map(|(method, value)| format!(r#""{method}": [[{value}, "2026-11-06T00:00:00Z", "2026-11-06T09:00:00Z"]]"#))
        .collect();
    let aggregated = format!(
        r#"{{"id": "{}", "type": "{}", "temperature": {{"type": "Property", {}}}}}"#,
        room.id,
        room.entity_type,
        computed.join(", ")
    );
    let latest = room.evolution(&[Reading::new("temperature", 22, 9)])?;
    for (path, aggregated, latest) in [
        (
            String::from(SOURCE_PATH),
            format!("[{aggregated}]"),
            source_answer::temporal_entities(slice::from_ref(&latest)),
        ),
        (
            format!("{SOURCE_PATH}/{}", room.id),
            aggregated.clone(),
            source_answer::temporal_entity(&latest),
        ),
    ] {
        let request = || SourceRequest::new(Method::GET, &path);
        let aggregated = source_answer::text(StatusCode::OK, HeaderValue::from_static("application/json"), &aggregated);
        source.answer_when(request().query("format", "aggregatedValues"), aggregated).await?;
        source.answer_when(request().without_query("format"), latest).await?;
    }
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let listed = ("attrs", "temperature");
    for (asked, value) in COMPUTED {
        let asking = [WINDOW.as_slice(), &[("format", "aggregatedValues"), ("aggrMethods", asked)]].concat();
        let mut answers = Vec::new();
        for list in [&[][..], &[listed], &[("pick", "id,type,temperature")]] {
            answers.extend(room.read(&broker, &[asking.as_slice(), list].concat()).await?);
        }
        let split = [asking.as_slice(), &[("type", room.entity_type.as_str()), listed, ("splitEntities", "true")]].concat();
        answers.push((raw_temporal::query(&broker, &split).await?, "$[0]"));
        for (position, (answer, path)) in answers.iter().enumerate() {
            expect_that!(answer.status(), eq(StatusCode::OK), "{asked} {position}");
            for (method, _) in COMPUTED {
                let given = format!("{path}.temperature.{method}");
                if method == asked {
                    expect_that!(answer.body(), json_equals(&format!("{given}[0][0]"), value), "{asked} {position}");
                } else {
                    expect_that!(answer.body(), json_absent(&given), "{asked} {position}");
                }
            }
        }
    }
    Ok(())
}
