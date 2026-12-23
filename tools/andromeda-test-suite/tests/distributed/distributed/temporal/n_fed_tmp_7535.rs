//! An entity a source answers by its id and type under a filter is answered, and not asked for again.

use andromeda_test_suite::{
    body_json::{json_absent, json_count, json_equals},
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

/// The path the source answers at.
const SOURCE_PATH: &str = "/a/ngsi-ld/v1/temporal/entities";

/// Pins: over a source answering Room 1 by `id` and `type` alone and Room 2 with the temperature 25, and Room 3, whose
/// temperatures 10 and 35 the broker holds, Query Temporal Evolution without `splitEntities` with
/// q=temperature>20;temperature<30 answers Rooms 1 and 3 by `id` and `type` and Room 2 with the 25, and counts 3, as
/// `temporalValues` and as `aggregatedValues` avg, without attrs and with attrs=temperature, asking the source once. Under
/// limit=1 its page holds Room 1 and counts 3. With scopeQ=/a, which leaves out no instance, and under `splitEntities`,
/// where the source is told no filter, Room 1 is in no answer
/// Clause: 5.7.4.4, 4.19, 6.3.13
/// Recorded: a source that applied the filters answers the Rooms it selected, and one it gives no instance of has none
/// "which meet the temporal, query and geoquery restrictions". One it was told no filter for has no data "corresponding to
/// the temporal query interval", and "shall not appear in the final result set"
/// Recorded: Andromeda configuration, not v1.9.1: `federation.query.aggregation` is `overlapping-instances`
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7535_an_entity_a_source_leaves_no_instance_under_q_is_answered_by_its_id_and_type() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let rooms = [Room::of(&namespace, 1)?, Room::of(&namespace, 2)?, Room::of(&namespace, 3)?];
    rooms[2]
        .hold(&broker, &[Reading::new("temperature", 10, 8), Reading::new("temperature", 35, 9)])
        .await?;
    let answer = |temperature: &str| {
        let [bare, warm, _] = &rooms;
        let body = format!(
            r#"[{{"id": "{}", "type": "{}"}}, {{"id": "{}", "type": "{}", "temperature": {temperature}}}]"#,
            bare.id, bare.entity_type, warm.id, warm.entity_type
        );
        source_answer::text(StatusCode::OK, HeaderValue::from_static("application/json"), &body)
    };
    let request = || SourceRequest::new(Method::GET, SOURCE_PATH);
    let average = r#"{"type": "Property", "avg": [[25, "2026-11-06T08:00:00Z", "2026-11-06T09:00:00Z"]]}"#;
    let instance = r#"[{"type": "Property", "value": 25, "observedAt": "2026-11-06T08:00:00Z"}]"#;
    source.answer_when(request().query("format", "aggregatedValues"), answer(average)).await?;
    source.answer_when(request().without_query("format"), answer(instance)).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let mut selecting = WINDOW.to_vec();
    selecting.extend([("type", rooms[0].entity_type.as_str()), ("count", "true")]);
    let filtered = ("q", "temperature>20;temperature<30");
    let mut asked_before = 0;
    for (representation, member) in [
        (&[("format", "temporalValues")][..], "values"),
        (&[("format", "aggregatedValues"), ("aggrMethods", "avg"), ("aggrPeriodDuration", "PT1H")], "avg"),
    ] {
        for paged in [&[][..], &[("attrs", "temperature")], &[("limit", "1")]] {
            let asking = [selecting.as_slice(), representation, &[filtered, ("splitEntities", "false")], paged].concat();
            let answer = raw_temporal::query(&broker, &asking).await?;
            expect_that!(answer.status(), eq(StatusCode::OK), "{asking:?}");
            expect_that!(answer.headers().get("ngsild-results-count"), some(eq("3")), "{asking:?}");
            let held = if paged == [("limit", "1")] { 1 } else { 3 };
            expect_that!(answer.body(), json_count("$", held), "{asking:?}");
            for (position, room) in rooms.iter().take(held).enumerate() {
                expect_that!(answer.body(), json_equals(&format!("$[{position}].id"), room.id.to_string()), "{asking:?}");
                expect_that!(
                    answer.body(),
                    json_equals(&format!("$[{position}].type"), room.entity_type.to_string()),
                    "{asking:?}"
                );
                let temperature = format!("$[{position}].temperature");
                if position == 1 {
                    expect_that!(answer.body(), json_equals(&format!("{temperature}.{member}[0][0]"), 25), "{asking:?}");
                } else {
                    expect_that!(answer.body(), json_absent(&temperature), "{asking:?}");
                }
            }
            let asked = source.received_on(Method::GET, SOURCE_PATH).await?.len();
            expect_that!(asked - asked_before, eq(1), "{asking:?}");
            asked_before = asked;
        }
    }
    let values = [("format", "temporalValues")];
    for (selected_by, answered) in [
        (&[("scopeQ", "/a"), ("splitEntities", "false")], &rooms[1..2]),
        (&[filtered, ("splitEntities", "true")], &rooms[1..3]),
    ] {
        let asking = [selecting.as_slice(), &values, selected_by].concat();
        let answer = raw_temporal::query(&broker, &asking).await?;
        expect_that!(answer.body(), json_count("$", answered.len()), "{asking:?}");
        for (position, room) in answered.iter().enumerate() {
            expect_that!(answer.body(), json_equals(&format!("$[{position}].id"), room.id.to_string()), "{asking:?}");
        }
    }
    Ok(())
}
