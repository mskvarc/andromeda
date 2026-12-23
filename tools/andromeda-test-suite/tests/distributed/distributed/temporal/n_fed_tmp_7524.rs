//! A source of a split query keeps the datasets the query names, whatever it holds of the others.

use andromeda_test_suite::{
    body_json::{json_absent, json_count, json_equals},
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
use http::{HeaderValue, Method, StatusCode};
use ngsi_ld::model::{Input, evolution::TemporalEntity};

/// Pins: over a source holding Room 1 with the temperatures 20 and 21 in the dataset a and a later 30 by default, and the
/// other Rooms with a temperature by default alone, Query Temporal Evolution as `temporalValues` under `splitEntities`
/// with attrs=temperature and the `datasetId` a answers 200 with the 20 and the 21 of Room 1 and with the other Rooms
/// without a temperature, and counts them all. Over two Rooms and over five it sends the source two requests: one naming
/// the `datasetId` and no `attrs`, and one naming the temperature, lastN=1 and no `datasetId`. A request for the
/// instances of every dataset is answered 206
/// Clause: 5.7.4.4, 5.7.4.3, 6.3.10
/// Recorded: the listed Attribute selects an entity by an instance of any dataset, which the latest one shows, and step
/// S8 keeps the named dataset of the entities selected, so nothing reads the history of the others
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7524_a_source_answers_the_named_dataset_and_the_latest_listed_instances() -> Result<()> {
    for rooms in [2, 5] {
        let namespace = Namespace::fresh();
        let broker = broker::front()?;
        let source = ContextSource::start().await?;
        let path = "/a/ngsi-ld/v1/temporal/entities";
        let dataset = namespace.dataset_id("Dataset", "a")?;
        let temperature = |value, hour| Reading::new("temperature", value, hour);
        let holding = |first: &[Reading], other: &[Reading]| -> Result<Vec<TemporalEntity<Input>>> {
            (1..=rooms)
                .map(|number| Room::of(&namespace, number)?.evolution(if number == 1 { first } else { other }))
                .collect()
        };
        let (earlier, later) = (temperature(20, 8).within(&dataset), temperature(21, 9).within(&dataset));
        let named = holding(&[earlier.clone(), later.clone()], &[])?;
        let latest = holding(&[later, temperature(30, 13)], &[temperature(5, 10)])?;
        let every_dataset = holding(&[earlier], &[])?;
        let cut = HeaderValue::from_static("DateTime 2026-11-06T00:00:00Z-2026-11-06T08:00:00Z/*");
        for (request, answer) in [
            (
                SourceRequest::new(Method::GET, path).query("datasetId", &dataset).priority(1),
                source_answer::temporal_entities(&named),
            ),
            (
                SourceRequest::new(Method::GET, path).query("lastN", "1").priority(2),
                source_answer::temporal_entities(&latest),
            ),
            (
                SourceRequest::new(Method::GET, path).priority(3),
                source_answer::partial_temporal_entities(&every_dataset, cut),
            ),
        ] {
            source.answer_when(request, answer).await?;
        }
        broker
            .registrations()
            .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
            .send()
            .await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
        let room_type = namespace.entity_type("Room")?;
        let dataset_text = dataset.to_string();
        let mut selecting = WINDOW.to_vec();
        selecting.extend([
            ("type", room_type.as_str()),
            ("attrs", "temperature"),
            ("datasetId", &dataset_text),
            ("splitEntities", "true"),
            ("format", "temporalValues"),
            ("count", "true"),
        ]);
        let answer = raw_temporal::query(&broker, &selecting).await?;
        expect_that!(answer.status(), eq(StatusCode::OK), "{rooms} rooms");
        expect_that!(answer.headers().get("ngsild-results-count"), some(eq(&rooms.to_string())), "{rooms} rooms");
        expect_that!(answer.body(), json_count("$[0].temperature.values", 2), "{rooms} rooms");
        expect_that!(answer.body(), json_equals("$[0].temperature.values[0][0]", 20), "{rooms} rooms");
        expect_that!(answer.body(), json_equals("$[0].temperature.values[1][0]", 21), "{rooms} rooms");
        for number in 2..=rooms {
            let room = format!("$[{}]", number - 1);
            expect_that!(answer.body(), json_equals(&format!("{room}.id"), namespace.urn_text("Room", number)));
            expect_that!(answer.body(), json_absent(&format!("{room}.temperature")), "Room {number}");
        }
        let asked = source.received_on(Method::GET, path).await?;
        expect_that!(asked, len(eq(2)), "{rooms} rooms");
        let (query, selection) = (asked.first().or_fail()?, asked.last().or_fail()?);
        expect_that!(query_values(query, "datasetId"), elements_are![eq(&dataset_text)]);
        expect_that!(query_values(query, "attrs"), is_empty());
        expect_that!(query_values(selection, "datasetId"), is_empty());
        expect_that!(query_values(selection, "attrs"), elements_are![eq("temperature")]);
        expect_that!(query_values(selection, "lastN"), elements_are![eq("1")]);
    }
    Ok(())
}
