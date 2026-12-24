//! A source that answers the same instance whatever is left of the window ends the walk of its history.

use andromeda_test_suite::{
    body_json::json_equals,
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
use http::{HeaderValue, Method};
use wiremock::{
    Mock,
    matchers::{method, path},
};

/// Where the source answers a temporal query.
const SOURCE_PATH: &str = "/a/ngsi-ld/v1/temporal/entities";

/// Pins: broker A holds a Room with a temperature at 07:00. A source answers every query with the one of 08:00 and 206,
/// the first up to 09:00 and each later one up to a minute more. Query Temporal Evolution under `splitEntities` with
/// q=temperature>1, and as `aggregatedValues` totalCount, asks the source for the rest of the window once and answers the
/// Room with a warning that names the source
/// Clause: 5.7.4.4, 6.3.10, 6.3.17
/// Recorded: a source that answers what stands before the window it is asked for, and nothing else, holds no more to be
/// read. The warning 111 reports a response that can't be used
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7705_a_source_that_repeats_an_instance_is_asked_no_further() -> Result<()> {
    let counting = [("format", "aggregatedValues"), ("aggrMethods", "totalCount")];
    for form in [&[("q", "temperature>1")][..], &counting] {
        let namespace = Namespace::fresh();
        let broker = broker::front()?;
        let source = ContextSource::start().await?;
        let room = Room::of(&namespace, 1)?;
        room.hold(&broker, &[Reading::new("temperature", 20, 7)]).await?;
        let evolution = [room.evolution(&[Reading::new("temperature", 21, 8)])?];
        let mut answers = Vec::new();
        for minute in 0..40 {
            let range = HeaderValue::try_from(format!("DateTime 2026-11-06T00:00:00Z-2026-11-06T09:{minute:02}:00Z/*"))?;
            answers.push(source_answer::partial_temporal_entities(&evolution, range));
        }
        source.answer_in_turn(|| Mock::given(method("GET")).and(path(SOURCE_PATH)), answers).await?;
        broker
            .registrations()
            .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
            .send()
            .await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let registration = namespace.registration_id(1)?;
        let _registration_cleanup = Cleanup::of(&broker).registration(&registration);
        let asking = [&WINDOW[..], &[("type", room.entity_type.as_str()), ("splitEntities", "true")], form].concat();
        let answer = raw_temporal::query(&broker, &asking).await?;
        expect_that!(answer.status().is_success(), eq(true), "{form:?}: {}", answer.status());
        expect_that!(answer.body(), json_equals("$[0].id", room.id.to_string()), "{form:?}");
        let resumed = SourceRequest::new(Method::GET, SOURCE_PATH).query_containing("timeAt", "T09:");
        expect_that!(source.received_matching(&resumed).await?, len(eq(1)), "{form:?}");
        let warnings: Vec<&str> = answer
            .headers()
            .get_all("NGSILD-Warning")
            .iter()
            .filter_map(|warning| warning.to_str().ok())
            .collect();
        expect_that!(
            warnings,
            contains(all!(starts_with("111 "), contains_substring(registration.as_str()))),
            "{form:?}"
        );
    }
    Ok(())
}
