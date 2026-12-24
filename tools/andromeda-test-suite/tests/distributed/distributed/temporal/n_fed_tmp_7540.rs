//! What a source names without an instance is answered from an answer that stops short alone.

use andromeda_test_suite::{
    body_json::{json_absent, json_count, json_equals, json_exists},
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

/// The path the source answers a query at.
const SOURCE_PATH: &str = "/a/ngsi-ld/v1/temporal/entities";

/// Pins: over a source answering Room 1 with a temperature at 12:00 and an empty humidity, and Room 2 by `id` and `type`,
/// Query and Retrieve Temporal Evolution under lastN=50, which the source answers 206 down to 12:00, answer 206 with both
/// Rooms, a count of 2 and the humidity of Room 1 without a value. Without lastN, where the source answers 200, they answer
/// 200 with Room 1 alone, a count of 1 and no humidity. Each sends the source one request, with and without
/// `splitEntities`, and the Retrieve that is answered 206 one more, which the source finds nothing for
/// Clause: 5.7.4.4, 5.7.3.4, 6.3.10, 6.3.13
/// Recorded: an entity whose time series "does not include data corresponding to the temporal query interval [...] shall not
/// appear in the final result set". An answer that is whole says so of one it gives no instance of, and one that stops
/// short does not
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7540_a_source_names_what_lies_past_its_page_and_not_what_it_has_none_of() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let rooms = [Room::of(&namespace, 1)?, Room::of(&namespace, 2)?];
    let first = format!(
        r#"{{"id": "{}", "type": "{}", "humidity": [],
            "temperature": [{{"type": "Property", "value": 21, "observedAt": "2026-11-06T12:00:00Z"}}]}}"#,
        rooms[0].id, rooms[0].entity_type
    );
    let both = format!(r#"[{first}, {{"id": "{}", "type": "{}"}}]"#, rooms[1].id, rooms[1].entity_type);
    let retrieved = format!("{SOURCE_PATH}/{}", rooms[0].id);
    for (path, body) in [(SOURCE_PATH, &both), (&retrieved, &first)] {
        let answer = |status| source_answer::text(status, HeaderValue::from_static("application/json"), body);
        let cut = answer(StatusCode::PARTIAL_CONTENT).insert_header(CONTENT_RANGE, "DateTime 2026-11-06T12:00:00Z-2026-11-06T12:00:00Z/50");
        let request = || SourceRequest::new(Method::GET, path);
        source.answer_when(request().query("lastN", "50"), cut).await?;
        source.answer_when(request().without_query("lastN"), answer(StatusCode::OK)).await?;
    }
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let selecting = [WINDOW.as_slice(), &[("type", rooms[0].entity_type.as_str()), ("count", "true")]].concat();
    let last = [("lastN", "50")];
    let mut asked = (0, 0);
    for (last_n, status, held) in [(&last[..], StatusCode::PARTIAL_CONTENT, 2), (&[], StatusCode::OK, 1)] {
        for split in ["false", "true"] {
            let asking = [selecting.as_slice(), last_n, &[("splitEntities", split)]].concat();
            let answer = raw_temporal::query(&broker, &asking).await?;
            asked.0 += 1;
            expect_that!(answer.status(), eq(status), "{asking:?}");
            expect_that!(answer.headers().get("ngsild-results-count"), some(eq(held.to_string().as_str())), "{asking:?}");
            expect_that!(answer.body(), json_count("$", held), "{asking:?}");
            for (position, room) in rooms.iter().take(held).enumerate() {
                expect_that!(answer.body(), json_equals(&format!("$[{position}].id"), room.id.to_string()), "{asking:?}");
            }
            if held == 2 {
                expect_that!(answer.body(), json_exists("$[0].humidity"), "{asking:?}");
                expect_that!(answer.body(), json_count("$[0].humidity", 0), "{asking:?}");
            } else {
                expect_that!(answer.body(), json_absent("$[0].humidity"), "{asking:?}");
            }
        }
        let asking = [WINDOW.as_slice(), last_n].concat();
        let answer = raw_temporal::retrieve(&broker, &rooms[0].id, &asking).await?;
        // An answer that stops short need not name everything that lies past it, so the source is asked for the latest
        // instances there.
        asked.1 += if status == StatusCode::PARTIAL_CONTENT { 2 } else { 1 };
        expect_that!(answer.status(), eq(status), "{asking:?}");
        if held == 2 {
            expect_that!(answer.body(), json_exists("$.humidity"), "{asking:?}");
            expect_that!(answer.body(), json_count("$.humidity", 0), "{asking:?}");
        } else {
            expect_that!(answer.body(), json_absent("$.humidity"), "{asking:?}");
        }
    }
    expect_that!(source.received_on(Method::GET, SOURCE_PATH).await?, len(eq(asked.0)));
    expect_that!(source.received_on(Method::GET, &retrieved).await?, len(eq(asked.1)));
    Ok(())
}
