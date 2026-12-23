//! The instance that selects an entity of a split query ends no page, and decides the entity where it is cut short too.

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
use http::{HeaderValue, Method, StatusCode, header::CONTENT_RANGE};
use std::slice;

/// The path the source answers at.
const SOURCE_PATH: &str = "/a/ngsi-ld/v1/temporal/entities";

/// The end of the window a partial answer covers.
const CUT: &str = "DateTime 2026-11-06T00:00:00Z-2026-11-06T08:00:00Z/*";

/// Pins: over a source holding the humidity of Rooms 1 and 2 in the dataset a and the temperature of Room 1 by default,
/// Query Temporal Evolution under `splitEntities` with attrs=temperature and the `datasetId` a answers Room 1 by `id` and
/// `type`, Room 2 not at all and Room 3, as `temporalValues` and as `aggregatedValues` avg. It answers 206 when the source
/// answers the named dataset 206 and the latest instances 200, after two requests, and Room 3, whose temperature the source
/// holds in a past the cut, with a temperature without a value. It answers 200 when the source answers the named dataset
/// 200 and the latest instances 206 without a temperature, whose history it is then asked for once, and Room 3, which the
/// source left out of its first answer and holds by default alone, by `id` and `type`
/// Clause: 6.3.10, 5.7.4.4
/// Recorded: the page ends where the answer it is made of ends. The instances that select an entity are no part of the
/// page, so where they stop bounds nothing, and an entity they leave open is decided by what the source holds past them
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7527_the_instances_that_select_an_entity_end_no_page() -> Result<()> {
    let values = [("format", "temporalValues")];
    let averages = [("format", "aggregatedValues"), ("aggrMethods", "avg"), ("aggrPeriodDuration", "PT1H")];
    for (cut_named, status, histories) in [(true, StatusCode::PARTIAL_CONTENT, 0), (false, StatusCode::OK, 1)] {
        let namespace = Namespace::fresh();
        let broker = broker::front()?;
        let source = ContextSource::start().await?;
        let dataset = namespace.dataset_id("Dataset", "a")?;
        let rooms = [Room::of(&namespace, 1)?, Room::of(&namespace, 2)?, Room::of(&namespace, 3)?];
        let (humidity, temperature) = (Reading::new("humidity", 40, 7), Reading::new("temperature", 21, 10));
        let named = humidity.clone().within(&dataset);
        let third = if cut_named {
            [named.clone(), temperature.clone().within(&dataset)]
        } else {
            [humidity, temperature.clone()]
        };
        let whole = [
            rooms[0].evolution(&[named.clone(), temperature])?,
            rooms[1].evolution(slice::from_ref(&named))?,
            rooms[2].evolution(&third)?,
        ];
        let short = [
            rooms[0].evolution(slice::from_ref(&named))?,
            rooms[1].evolution(slice::from_ref(&named))?,
            rooms[2].evolution(&third[..1])?,
        ];
        let first = if cut_named { 3 } else { 2 };
        let aggregate = |room: &Room| {
            format!(
                r#"{{"id": "{}", "type": "{}", "humidity": {{"type": "Property", "datasetId": "{dataset}",
                    "avg": [[40, "2026-11-06T07:00:00Z", "2026-11-06T08:00:00Z"]],
                    "totalCount": [[1, "2026-11-06T07:00:00Z", "2026-11-06T08:00:00Z"]]}}}}"#,
                room.id, room.entity_type
            )
        };
        let aggregates = format!("[{}]", rooms[..first].iter().map(aggregate).collect::<Vec<_>>().join(", "));
        let json = HeaderValue::from_static("application/json");
        let (aggregated, instances, latest) = if cut_named {
            (
                source_answer::text(StatusCode::PARTIAL_CONTENT, json, &aggregates).insert_header(CONTENT_RANGE, CUT),
                source_answer::partial_temporal_entities(&short[..first], HeaderValue::from_static(CUT)),
                source_answer::temporal_entities(&whole),
            )
        } else {
            (
                source_answer::text(StatusCode::OK, json, &aggregates),
                source_answer::temporal_entities(&short[..first]),
                source_answer::partial_temporal_entities(&short, HeaderValue::from_static(CUT)),
            )
        };
        let request = || SourceRequest::new(Method::GET, SOURCE_PATH);
        let history = request().without_query("datasetId").without_query("lastN");
        for (request, answer) in [
            (request().query("format", "aggregatedValues").priority(1), aggregated),
            (request().query("datasetId", &dataset).priority(2), instances),
            (request().query("lastN", "1").priority(3), latest),
            (history.clone(), source_answer::temporal_entities(&whole)),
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
        let dataset_text = dataset.to_string();
        let mut selecting = WINDOW.to_vec();
        selecting.extend([
            ("type", rooms[0].entity_type.as_str()),
            ("attrs", "temperature"),
            ("datasetId", &dataset_text),
            ("splitEntities", "true"),
            ("count", "true"),
        ]);
        let mut before = (0, 0);
        for (representation, member) in [(values.as_slice(), "values"), (averages.as_slice(), "avg")] {
            let answer = raw_temporal::query(&broker, &[selecting.as_slice(), representation].concat()).await?;
            expect_that!(answer.status(), eq(status), "{representation:?}");
            expect_that!(answer.headers().contains_key(CONTENT_RANGE), eq(cut_named), "{representation:?}");
            expect_that!(answer.headers().get("ngsild-results-count"), some(eq("2")), "{representation:?}");
            expect_that!(answer.body(), json_count("$", 2), "{representation:?}");
            expect_that!(answer.body(), json_equals("$[0].id", rooms[0].id.to_string()), "{representation:?}");
            expect_that!(answer.body(), json_absent("$[0].temperature"), "{representation:?}");
            expect_that!(answer.body(), json_absent("$[0].humidity"), "{representation:?}");
            expect_that!(answer.body(), json_equals("$[1].id", rooms[2].id.to_string()), "{representation:?}");
            let asked = (
                source.received_on(Method::GET, SOURCE_PATH).await?.len(),
                source.received_matching(&history).await?.len(),
            );
            expect_that!(asked.1 - before.1, eq(histories), "{representation:?}");
            if cut_named {
                expect_that!(asked.0 - before.0, eq(2), "{representation:?}");
                expect_that!(answer.body(), json_count(&format!("$[1].temperature.{member}"), 0), "{representation:?}");
            } else {
                expect_that!(answer.body(), json_absent("$[1].temperature"), "{representation:?}");
            }
            before = asked;
        }
    }
    Ok(())
}
