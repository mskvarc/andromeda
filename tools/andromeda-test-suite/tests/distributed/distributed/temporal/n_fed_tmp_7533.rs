//! An entity whose aggregates lie past the cut of its source is on the page without its history being asked for.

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
use http::{HeaderValue, Method, StatusCode, header::CONTENT_RANGE};

/// The path the source answers at.
const SOURCE_PATH: &str = "/a/ngsi-ld/v1/temporal/entities";

/// Pins: over a source answering the hourly temperature average of Room 1 up to 08:00 with 206 and Rooms 2 and 3 by `id`
/// and `type` alone, and among the latest instances of the dataset a a temperature of Room 2 at 10:00 and none of Room 3,
/// Query Temporal Evolution as `aggregatedValues` avg with the `datasetId` a answers 206 with the three Rooms, Room 2 with a
/// temperature without a value and Room 3 by `id` and `type`, after two requests, neither for a history
/// Clause: 6.3.10, 5.7.4.4, 4.5.19
/// Recorded: clause 6.3.10 gives a partial answer no place for an Attribute without an instance on its page, so the answer
/// doesn't tell an entity whose instances lie past the cut from one that holds none in the named dataset
/// Recorded: Andromeda configuration, not v1.9.1: `federation.query.aggregation` is `overlapping-instances`
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7533_an_entity_aggregated_past_the_cut_of_its_source_is_on_the_page() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let dataset = namespace.dataset_id("Dataset", "a")?;
    let rooms = [Room::of(&namespace, 1)?, Room::of(&namespace, 2)?, Room::of(&namespace, 3)?];
    let answer = |status: StatusCode, temperatures: [Option<String>; 3]| {
        let bodies: Vec<String> = rooms
            .iter()
            .zip(temperatures)
            .map(|(room, temperature)| {
                let temperature = temperature.map_or_default(|temperature| format!(r#", "temperature": {temperature}"#));
                format!(r#"{{"id": "{}", "type": "{}"{temperature}}}"#, room.id, room.entity_type)
            })
            .collect();
        source_answer::text(status, HeaderValue::from_static("application/json"), &format!("[{}]", bodies.join(", ")))
    };
    let average = format!(r#"{{"type": "Property", "datasetId": "{dataset}", "avg": [[21, "2026-11-06T07:00:00Z", "2026-11-06T08:00:00Z"]]}}"#);
    let latest = |hour: u32| format!(r#"[{{"type": "Property", "datasetId": "{dataset}", "value": 22, "observedAt": "2026-11-06T{hour:02}:00:00Z"}}]"#);
    let cut =
        answer(StatusCode::PARTIAL_CONTENT, [Some(average), None, None]).insert_header(CONTENT_RANGE, "DateTime 2026-11-06T00:00:00Z-2026-11-06T08:00:00Z/*");
    let request = || SourceRequest::new(Method::GET, SOURCE_PATH);
    source.answer_when(request().query("format", "aggregatedValues"), cut).await?;
    source
        .answer_when(
            request().without_query("format"),
            answer(StatusCode::OK, [Some(latest(11)), Some(latest(10)), None]),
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
    let dataset_text = dataset.to_string();
    let mut asking = WINDOW.to_vec();
    asking.extend([
        ("type", rooms[0].entity_type.as_str()),
        ("datasetId", &dataset_text),
        ("splitEntities", "false"),
        ("format", "aggregatedValues"),
        ("aggrMethods", "avg"),
        ("aggrPeriodDuration", "PT1H"),
    ]);
    let answer = raw_temporal::query(&broker, &asking).await?;
    expect_that!(answer.status(), eq(StatusCode::PARTIAL_CONTENT));
    expect_that!(answer.headers().contains_key(CONTENT_RANGE), eq(true));
    expect_that!(answer.body(), json_count("$", 3));
    for (position, room) in rooms.iter().enumerate() {
        expect_that!(answer.body(), json_equals(&format!("$[{position}].id"), room.id.to_string()));
    }
    expect_that!(answer.body(), json_equals("$[0].temperature.avg[0][0]", 21));
    expect_that!(answer.body(), json_count("$[1].temperature.avg", 0));
    expect_that!(answer.body(), json_absent("$[2].temperature"));
    expect_that!(source.received_on(Method::GET, SOURCE_PATH).await?, len(eq(2)));
    let histories = request().without_query("format").without_query("lastN");
    expect_that!(source.received_matching(&histories).await?, is_empty());
    Ok(())
}
