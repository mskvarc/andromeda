//! A split filter reads the version of an instance that stands, whichever source has it.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    captured_rooms::capture_nothing,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    raw_temporal,
    room_readings::{Room, WINDOW},
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode};
use ngsi_ld::{
    http::headers::Accept,
    query::{EntitySplitting, q, temporal_query::TemporalQuery},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo},
    snapshot::QueryDocument,
};

/// Pins: two sources hold one instance of the temperature of a Room, observed at 07:00 under one `instanceId`: 9 at the first,
/// modified at 08:00, and 1 at the second, modified at 10:00, which also has the location of the Room at (9, 0) and at
/// (1, 0) likewise. Query Temporal Evolution under `splitEntities` with q=temperature>5, and with a geoquery near (9, 0),
/// answers no Room, as `temporalValues` and as `aggregatedValues` max. With q=temperature<5 it answers the
/// Room with the 1. A Snapshot of the query with q=temperature>5 holds no Room
/// Clause: 5.7.4.4, 4.5.5.3, 5.16.1.4
/// Recorded: the filters apply "after the Entity information from different Context Sources and local information, if there
/// is any, has been aggregated", and the aggregated Entity has the version modified last
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7556_a_split_filter_reads_the_version_that_stands() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room = Room::of(&namespace, 1)?;
    let mut cleanup = Cleanup::of(&broker);
    let mut sources = Vec::new();
    for (number, value, modified) in [(1, 9, 8), (2, 1, 10)] {
        let source = ContextSource::start().await?;
        let system = format!(r#""observedAt": "2026-11-06T07:00:00Z", "createdAt": "2026-11-06T07:00:00Z", "modifiedAt": "2026-11-06T{modified:02}:00:00Z""#);
        let evolution = format!(
            r#"[{{"id": "{id}", "type": "{room_type}",
                "temperature": [{{"type": "Property", "value": {value}, "instanceId": "{id}:temperature", {system}}}],
                "location": [{{"type": "GeoProperty", "value": {{"type": "Point", "coordinates": [{value}, 0]}},
                    "instanceId": "{id}:location", {system}}}]}}]"#,
            id = room.id,
            room_type = room.entity_type,
        );
        let answer = source_answer::text(StatusCode::OK, HeaderValue::from_static("application/json"), &evolution);
        source
            .answer_when(SourceRequest::new(Method::GET, "/a/ngsi-ld/v1/temporal/entities"), answer)
            .await?;
        let registration = CSourceRegistration::builder(source.endpoint("a")?)
            .id(namespace.registration_id(number)?)
            .information([RegistrationInfo::builder().entities([EntityInfo::new(room.entity_type.clone())]).build()?])
            .operations([DistributedOperation::QueryTemporal])
            .build()?;
        broker.registrations().register(&registration).send().await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        cleanup = cleanup.registration(&namespace.registration_id(number)?);
        sources.push(source);
    }
    let _registration_cleanup = cleanup;
    let near = [
        ("georel", "near;maxDistance==1000"),
        ("geometry", "Point"),
        ("coordinates", "[9,0]"),
        ("geoproperty", "location"),
    ];
    let aggregated = [("format", "aggregatedValues"), ("aggrMethods", "max")];
    for (form, values) in [(&[("format", "temporalValues")][..], "values"), (&aggregated, "max")] {
        for (filter, selected) in [(&[("q", "temperature>5")][..], false), (&near, false), (&[("q", "temperature<5")], true)] {
            let asking = [
                WINDOW.as_slice(),
                &[("type", room.entity_type.as_str()), ("splitEntities", "true")],
                form,
                filter,
            ]
            .concat();
            let answer = raw_temporal::query(&broker, &asking).await?;
            expect_that!(answer.status(), eq(StatusCode::OK), "{asking:?}");
            expect_that!(answer.body(), json_count("$", usize::from(selected)), "{asking:?}");
            if selected {
                let values = format!("$[0].temperature.{values}");
                expect_that!(answer.body(), json_count(&values, 1), "{asking:?}");
                expect_that!(answer.body(), json_equals(&format!("{values}[0][0]"), 1), "{asking:?}");
            }
        }
    }
    let window = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?);
    let split = QueryDocument::temporal_builder(window.clone())
        .entities([room.entity_type.as_str()])
        .q(q::attr("temperature").gt(5).build()?)
        .split_entities(EntitySplitting::Split)
        .build()?;
    let snapshot_id = capture_nothing(&broker, &namespace, [split]).await?;
    let reader = broker.with_accept(Accept::any());
    let stored = reader
        .on_snapshot(&snapshot_id)
        .temporal()
        .query(window)
        .entity_type(&room.entity_type)
        .send()
        .await?;
    expect_that!(stored.items(), is_empty());
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
