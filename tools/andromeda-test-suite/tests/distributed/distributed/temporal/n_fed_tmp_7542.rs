//! The history of a source that supports no aggregated representation is aggregated by the broker.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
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
use http::{Method, StatusCode};

/// The path the source answers a query at.
const SOURCE_PATH: &str = "/a/ngsi-ld/v1/temporal/entities";

/// Pins: over a source that answers `aggregatedValues` with 501, or with 422, and the normalized representation with the
/// temperatures 20 and 22 of Room 1 and 21 of Room 2, and a temperature 30 of Room 2 at the broker, Query and Retrieve
/// Temporal Evolution as `aggregatedValues` max and `totalCount` answer 200 with the maximum 22 and 2 temperatures of Room 1
/// and the maximum 30 and 2 temperatures of Room 2, without an `NGSILD-Warning`. The registration sets a cooldown, which
/// the refusal doesn't start. A query sends the source its aggregates once, and no request after the instances
/// Clause: 6.3.7, 6.3.2, 5.7.3.4, 5.7.4.4, 6.3.17
/// Recorded: "at a minimum, registered Context Source implementations shall support the normalized representation of
/// Entities as default. When a registered Context Source is unable to support additional representations, a 501 Not
/// Implemented Error shall be raised", so the instances are there to be asked for
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7542_the_instances_of_a_source_without_aggregates_are_aggregated() -> Result<()> {
    for refusal in [StatusCode::NOT_IMPLEMENTED, StatusCode::UNPROCESSABLE_ENTITY] {
        let namespace = Namespace::fresh();
        let broker = broker::front()?;
        let source = ContextSource::start().await?;
        let rooms = [Room::of(&namespace, 1)?, Room::of(&namespace, 2)?];
        let temperature = |value, hour| Reading::new("temperature", value, hour);
        rooms[1].hold(&broker, &[temperature(30, 11)]).await?;
        let held = [
            rooms[0].evolution(&[temperature(20, 8), temperature(22, 9)])?,
            rooms[1].evolution(&[temperature(21, 10)])?,
        ];
        let paths = rooms.each_ref().map(|room| format!("{SOURCE_PATH}/{}", room.id));
        for (path, instances) in [
            (SOURCE_PATH, source_answer::temporal_entities(&held)),
            (&paths[0], source_answer::temporal_entity(&held[0])),
            (&paths[1], source_answer::temporal_entity(&held[1])),
        ] {
            let request = || SourceRequest::new(Method::GET, path);
            source
                .answer_when(request().query("format", "aggregatedValues"), source_answer::status(refusal))
                .await?;
            source.answer_when(request().without_query("format"), instances).await?;
        }
        broker
            .registrations()
            .register(&rooms_at(&namespace, source.endpoint("a")?, Some(60_000))?)
            .send()
            .await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
        let aggregates = [("format", "aggregatedValues"), ("aggrMethods", "max,totalCount")];
        let asking = [WINDOW.as_slice(), &[("type", rooms[0].entity_type.as_str())], &aggregates].concat();
        let queried = raw_temporal::query(&broker, &asking).await?;
        expect_that!(queried.body(), json_count("$", 2), "{refusal}");
        let aggregated = || SourceRequest::new(Method::GET, SOURCE_PATH).query("format", "aggregatedValues");
        expect_that!(source.received_matching(&aggregated()).await?, len(eq(1)), "{refusal}");
        expect_that!(source.received_on(Method::GET, SOURCE_PATH).await?, len(eq(3)), "{refusal}");
        let retrieving = [WINDOW.as_slice(), &aggregates].concat();
        for (position, (room, maximum)) in rooms.iter().zip([22, 30]).enumerate() {
            let retrieved = raw_temporal::retrieve(&broker, &room.id, &retrieving).await?;
            expect_that!(source.received_on(Method::GET, &paths[position]).await?, len(eq(2)), "{refusal}");
            for (answer, path) in [(&queried, format!("$[{position}]")), (&retrieved, "$".to_owned())] {
                expect_that!(answer.status(), eq(StatusCode::OK), "{refusal} {path}");
                expect_that!(answer.headers().get("ngsild-warning"), none(), "{refusal} {path}");
                expect_that!(answer.body(), json_equals(&format!("{path}.id"), room.id.to_string()), "{refusal} {path}");
                expect_that!(
                    answer.body(),
                    json_equals(&format!("{path}.temperature.max[0][0]"), maximum),
                    "{refusal} {path}"
                );
                expect_that!(
                    answer.body(),
                    json_equals(&format!("{path}.temperature.totalCount[0][0]"), 2),
                    "{refusal} {path}"
                );
            }
        }
    }
    Ok(())
}
