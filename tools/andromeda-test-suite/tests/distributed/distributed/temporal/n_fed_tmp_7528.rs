//! An entity a source answers without an aggregate is not asked for again.

use andromeda_test_suite::{
    body_json::{json_absent, json_count, json_equals},
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    raw_temporal,
    room_readings::{Room, WINDOW},
    shared_averages::rooms_at,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode};

/// The path the source answers at.
const SOURCE_PATH: &str = "/a/ngsi-ld/v1/temporal/entities";

/// Pins: over a source answering the temperature average 21 of Room 1 in the dataset a and Rooms 2 and 3 by `id` and `type`
/// alone, Query Temporal Evolution as `aggregatedValues` avg with the `datasetId` a answers the 21 and asks the source once,
/// with attrs=temperature and without a list. Without attrs, and with pick=id,type,temperature, it answers Rooms 2 and 3 by
/// `id` and `type`, and asks once more for the latest instances with the pick alone. It never asks for a history
/// Clause: 5.7.4.4, 4.5.19
/// Recorded: step S8 leaves an entity without an instance of the named datasets in the result without an Attribute, so its
/// source has nothing to aggregate. A source isn't told the pick, and may leave an entity out over an Attribute outside it
/// Recorded: Andromeda configuration, not v1.9.1: `federation.query.aggregation` is `overlapping-instances`
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7528_an_entity_a_source_answers_without_an_aggregate_is_not_asked_for_again() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let dataset = namespace.dataset_id("Dataset", "a")?;
    let rooms = [Room::of(&namespace, 1)?, Room::of(&namespace, 2)?, Room::of(&namespace, 3)?];
    let answer = |temperature: String| {
        let [warm, second, third] = &rooms;
        let bare = |room: &Room| format!(r#"{{"id": "{}", "type": "{}"}}"#, room.id, room.entity_type);
        let body = format!(
            r#"[{{"id": "{}", "type": "{}", "temperature": {temperature}}}, {}, {}]"#,
            warm.id,
            warm.entity_type,
            bare(second),
            bare(third)
        );
        source_answer::text(StatusCode::OK, HeaderValue::from_static("application/json"), &body)
    };
    let aggregates = format!(r#"{{"type": "Property", "datasetId": "{dataset}", "avg": [[21, "2026-11-06T08:00:00Z", "2026-11-06T09:00:00Z"]]}}"#);
    let instances = format!(r#"[{{"type": "Property", "datasetId": "{dataset}", "value": 21, "observedAt": "2026-11-06T08:00:00Z"}}]"#);
    let request = || SourceRequest::new(Method::GET, SOURCE_PATH);
    source.answer_when(request().query("format", "aggregatedValues"), answer(aggregates)).await?;
    source.answer_when(request().without_query("format"), answer(instances)).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let dataset_text = dataset.to_string();
    let mut selecting = WINDOW.to_vec();
    selecting.extend([
        ("type", rooms[0].entity_type.as_str()),
        ("datasetId", &dataset_text),
        ("splitEntities", "false"),
        ("format", "aggregatedValues"),
        ("aggrMethods", "avg"),
        ("aggrPeriodDuration", "PT1H"),
    ]);
    let mut asked_before = 0;
    for (list, requests) in [(Some(("attrs", "temperature")), 1), (None, 1), (Some(("pick", "id,type,temperature")), 2)] {
        let asking = [selecting.as_slice(), list.as_slice()].concat();
        let answer = raw_temporal::query(&broker, &asking).await?;
        expect_that!(answer.status(), eq(StatusCode::OK), "{list:?}");
        expect_that!(answer.headers().get("ngsild-warning"), none(), "{list:?}");
        expect_that!(answer.body(), json_equals("$[0].id", rooms[0].id.to_string()), "{list:?}");
        expect_that!(answer.body(), json_equals("$[0].temperature.avg[0][0]", 21), "{list:?}");
        if list.is_none_or(|(name, _)| name == "pick") {
            expect_that!(answer.body(), json_count("$", 3), "{list:?}");
            for (position, room) in rooms.iter().enumerate().skip(1) {
                expect_that!(answer.body(), json_equals(&format!("$[{position}].id"), room.id.to_string()), "{list:?}");
                expect_that!(
                    answer.body(),
                    json_equals(&format!("$[{position}].type"), room.entity_type.to_string()),
                    "{list:?}"
                );
                expect_that!(answer.body(), json_absent(&format!("$[{position}].temperature")), "{list:?}");
            }
        }
        let asked = source.received_on(Method::GET, SOURCE_PATH).await?.len();
        expect_that!(asked - asked_before, eq(requests), "{list:?}");
        asked_before = asked;
    }
    let histories = request().without_query("format").without_query("lastN");
    expect_that!(source.received_matching(&histories).await?, is_empty());
    Ok(())
}
