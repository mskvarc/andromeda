//! A source that stopped short of a listed Attribute is asked whether it holds one, and never for its history.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    forwarded_query::query_values,
    namespace::Namespace,
    raw_temporal,
    room_readings::{Reading, Room, WINDOW},
    shared_averages::rooms_at,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode, header::CONTENT_RANGE};

/// The path the source answers at.
const SOURCE_PATH: &str = "/a/ngsi-ld/v1/temporal/entities";

/// Pins: over Room 1, whose temperature 21 the broker holds, and Room 2, whose temperature a source alone holds past the
/// cut of its 206, which holds the humidity of both Rooms, Query Temporal Evolution as `temporalValues` under
/// `splitEntities` with attrs=temperature answers 206 with the 21 of Room 1 and a temperature of Room 2 without a value,
/// and sends the source two requests: the query, and one naming Room 2 alone, the temperature and lastN=1. With Room 1
/// alone selected by id it sends the query alone
/// Clause: 5.7.4.4, 5.7.4.3, 6.3.10
/// Recorded: the listed Attribute selects an entity by an instance in the window, which the latest one shows, so no
/// history is asked for; the broker's own part selects Room 1
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7517_a_source_cut_short_is_asked_for_the_latest_listed_instance_alone() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let (here, there) = (Room::of(&namespace, 1)?, Room::of(&namespace, 2)?);
    here.hold(&broker, &[Reading::new("temperature", 21, 7)]).await?;
    let holding = |room: &Room, attribute: &str, value: u32, hour: &str| {
        format!(
            r#"{{"id": "{}", "type": "{}", "{attribute}": [{{"type": "Property", "value": {value}, "observedAt": "2026-11-06T{hour}:00:00Z"}}]}}"#,
            room.id, room.entity_type
        )
    };
    let json = |status, body: &str| source_answer::text(status, HeaderValue::from_static("application/json"), body);
    let cut_short = json(
        StatusCode::PARTIAL_CONTENT,
        &format!("[{}, {}]", holding(&here, "humidity", 40, "08"), holding(&there, "humidity", 40, "08")),
    )
    .insert_header(CONTENT_RANGE, "DateTime 2026-11-06T00:00:00Z-2026-11-06T08:00:00Z/*");
    let latest = json(StatusCode::OK, &format!("[{}]", holding(&there, "temperature", 22, "10")));
    source
        .answer_when(SourceRequest::new(Method::GET, SOURCE_PATH).query("lastN", "1").priority(1), latest)
        .await?;
    source.answer_when(SourceRequest::new(Method::GET, SOURCE_PATH).priority(2), cut_short).await?;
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
        ("type", here.entity_type.as_str()),
        ("attrs", "temperature"),
        ("splitEntities", "true"),
        ("format", "temporalValues"),
    ]);
    let answer = raw_temporal::query(&broker, &selecting).await?;
    expect_that!(answer.status(), eq(StatusCode::PARTIAL_CONTENT));
    expect_that!(answer.body(), json_count("$", 2));
    expect_that!(answer.body(), json_equals("$[0].temperature.values[0][0]", 21));
    expect_that!(answer.body(), json_equals("$[1].id", there.id.to_string()));
    expect_that!(answer.body(), json_count("$[1].temperature.values", 0));
    let asked = source.received_on(Method::GET, SOURCE_PATH).await?;
    expect_that!(asked, len(eq(2)));
    let (query, follow_up) = (asked.first().or_fail()?, asked.last().or_fail()?);
    expect_that!(query_values(query, "attrs"), is_empty());
    expect_that!(query_values(query, "lastN"), is_empty());
    expect_that!(query_values(follow_up, "id"), elements_are![eq(&there.id.to_string())]);
    expect_that!(query_values(follow_up, "attrs"), elements_are![eq("temperature")]);
    expect_that!(query_values(follow_up, "lastN"), elements_are![eq("1")]);

    let id = here.id.to_string();
    selecting.push(("id", &id));
    let answer = raw_temporal::query(&broker, &selecting).await?;
    expect_that!(answer.status(), eq(StatusCode::PARTIAL_CONTENT));
    // The source answers Room 2 whatever it is asked for, which the broker then has to decide too: only the requests
    // naming Room 1 are counted.
    let naming = SourceRequest::new(Method::GET, SOURCE_PATH).query("id", &here.id);
    expect_that!(source.received_matching(&naming).await?, len(eq(1)));
    Ok(())
}
