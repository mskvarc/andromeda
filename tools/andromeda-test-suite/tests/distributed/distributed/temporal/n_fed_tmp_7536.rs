//! A page a source cuts short keeps every Scope of a merged entity and ends on an attribute instance.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    link_header::link_text,
    namespace::Namespace,
    paged_history::has_range,
    room_readings::{Room, WINDOW},
    scoped_rooms::{ScopeEvent::Set, hold_scoped, scope_pairs, scoped_evolution},
    shared_averages::rooms_at,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode};
use ngsi_ld::http::{
    ResponseHead,
    headers::{ContentRange, ContentRangeSize},
};

/// The path the source answers a query at.
const SOURCE_PATH: &str = "/a/ngsi-ld/v1/temporal/entities";

/// Pins: over a Room in the Scopes /a and /b with a temperature at 08:00 at the broker, and in /c, /d and /e from 09:00,
/// 11:00 and 13:00 at a source that stops short at 10:00, Retrieve and Query Temporal Evolution answer 206 with the five
/// Scopes. The page holds the temperature of 08:00 and ranges to 08:00 without lastN, and with lastN=50 it holds the one of
/// 12:00 and ranges from 12:00 to 12:00. The Link rel="next" of the retrieval opens past 08:00, and closes at 12:00
/// Clause: 6.3.10, 4.18, 5.7.3.4, 5.7.4.4
/// Recorded: the range ends on "the most recent timestamp in the range of the response", or the least recent with lastN.
/// A Scope is valid over a span, so a page that ended on the time one was set would have the client read on from there
/// and miss the temperatures between it and the last one the page holds
/// Recorded: clause 6.3.10 defines no request that continues a partial response; Andromeda points a partial retrieve at
/// one with a rel="next" Link
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7536_a_page_cut_short_keeps_every_scope_and_ends_on_an_attribute_instance() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let room = Room::of(&namespace, 1)?;
    let (here, there) = ([Set("/a", 6), Set("/b", 7)], [Set("/c", 9), Set("/d", 11), Set("/e", 13)]);
    hold_scoped(&room, &broker, &here, &[8]).await?;
    let retrieved = format!("{SOURCE_PATH}/{}", room.id);
    let forwards = (
        HeaderValue::from_static("DateTime 2026-11-06T00:00:00Z-2026-11-06T10:00:00Z/*"),
        [10].as_slice(),
    );
    let backwards = (
        HeaderValue::from_static("DateTime 2026-11-06T12:00:00Z-2026-11-06T10:00:00Z/50"),
        [10, 12].as_slice(),
    );
    for (path, one) in [(SOURCE_PATH, false), (retrieved.as_str(), true)] {
        let request = || SourceRequest::new(Method::GET, path);
        for (request, (range, hours)) in [
            (request().without_query("lastN"), forwards.clone()),
            (request().query("lastN", "50"), backwards.clone()),
        ] {
            let evolution = scoped_evolution(&room, &there, hours)?;
            let answer = if one {
                source_answer::partial_temporal_entity(&evolution, range)
            } else {
                source_answer::partial_temporal_entities(&[evolution], range)
            };
            source.answer_when(request, answer).await?;
        }
    }
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let scopes = scope_pairs(&[here.as_slice(), &there].concat());
    let (midnight, eight, noon) = ("2026-11-06T00:00:00Z", "2026-11-06T08:00:00Z", "2026-11-06T12:00:00Z");
    for (last_n, held, (start, end, size), next) in [
        (None, 8, (midnight, eight, ContentRangeSize::Unknown), "timeAt=2026-11-06T08%3A00%3A00.000001Z"),
        (
            Some(("lastN", "50")),
            12,
            (noon, noon, ContentRangeSize::LastN(50.try_into()?)),
            "endTimeAt=2026-11-06T12%3A00%3A00Z",
        ),
    ] {
        let asking = [WINDOW.as_slice(), &[("format", "temporalValues")], last_n.as_slice()].concat();
        for (answer, path) in room.read(&broker, &asking).await? {
            expect_that!(answer.status(), eq(StatusCode::PARTIAL_CONTENT), "{path} {asking:?}");
            expect_that!(answer.body(), json_equals(&format!("{path}.scope.values"), scopes.clone()), "{path} {asking:?}");
            expect_that!(answer.body(), json_count(&format!("{path}.temperature.values"), 1), "{path} {asking:?}");
            expect_that!(
                answer.body(),
                json_equals(&format!("{path}.temperature.values[0][0]"), held),
                "{path} {asking:?}"
            );
            expect_that!(
                ResponseHead::new(answer.headers().clone()).typed::<ContentRange>().valid(),
                some(has_range(start.parse()?, end.parse()?, size)),
                "{path} {asking:?}"
            );
            if path == "$" {
                expect_that!(link_text(answer.headers()), contains_substring(next), "{asking:?}");
            }
        }
    }
    Ok(())
}
