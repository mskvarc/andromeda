//! A split temporal capture has its sources spend lastN on the named dataset, and selects by every other one.

use andromeda_test_suite::{
    broker,
    captured_rooms::{capture, values},
    cleanup::Cleanup,
    context_source::ContextSource,
    forwarded_query::query_values,
    identity_matcher::has_id,
    namespace::Namespace,
    room_readings::{Reading, Room},
    shared_averages::rooms_at,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    http::headers::Accept,
    query::{EntitySplitting, temporal_query::TemporalQuery},
    snapshot::QueryDocument,
};
use std::num::NonZeroU64;

/// Pins: over a source that counts `lastN` per Attribute and holds Room 1 with the temperatures 20 and 21 in the dataset
/// a and a later 29 and 30 by default, Room 2 with a temperature of 5 by default alone, and Room 3 with a humidity in a
/// alone, a Snapshot whose one temporal query has `splitEntities` true, attrs temperature, the `datasetId` a and `lastN` 2
/// holds the 20 and the 21 of Room 1, Room 2 without a temperature, and no Room 3. It sends the source two requests: one
/// naming the `datasetId`, `lastN` 2 and no `attrs`, and one naming the temperature, `lastN` 1 and no `datasetId`
/// Clause: 5.16.1.4, 5.7.4.4, 5.7.4.3, 5.2.21
/// Recorded: "the last n instances, per Attribute, per Entity" lets a source count over every dataset, so one asked for
/// the others too answers none of the named one
#[gtest]
#[tokio::test]
async fn n_snp_cre_9515_a_split_temporal_capture_asks_a_source_for_the_last_n_of_the_named_dataset() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let path = "/a/ngsi-ld/v1/temporal/entities";
    let dataset = namespace.dataset_id("Dataset", "a")?;
    let rooms = [Room::of(&namespace, 1)?, Room::of(&namespace, 2)?, Room::of(&namespace, 3)?];
    let temperature = |value, hour| Reading::new("temperature", value, hour);
    let unlisted = rooms[2].evolution(&[Reading::new("humidity", 40, 8).within(&dataset)])?;
    let named = [
        rooms[0].evolution(&[temperature(20, 8).within(&dataset), temperature(21, 9).within(&dataset)])?,
        unlisted.clone(),
    ];
    let other = rooms[1].evolution(&[temperature(5, 10)])?;
    let latest = [rooms[0].evolution(&[temperature(30, 13)])?, other.clone()];
    let every_dataset = [rooms[0].evolution(&[temperature(29, 12), temperature(30, 13)])?, other, unlisted];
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
            source_answer::temporal_entities(&every_dataset),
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
    let window = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?);
    let last_two = window.clone().with_last_n(NonZeroU64::new(2).or_fail()?);
    let room_type = &rooms[0].entity_type;
    let snapshot_id = capture(
        &broker,
        &namespace,
        [QueryDocument::temporal_builder(last_two)
            .entities([room_type.as_str()])
            .attrs(["temperature"])
            .dataset_ids([dataset.clone()])
            .split_entities(EntitySplitting::Split)
            .build()?],
    )
    .await?;
    let asked = source.received_on(Method::GET, path).await?;
    expect_that!(asked, len(eq(2)));
    let (query, selection) = (asked.first().or_fail()?, asked.last().or_fail()?);
    expect_that!(query_values(query, "datasetId"), elements_are![eq(&dataset.to_string())]);
    expect_that!(query_values(query, "lastN"), elements_are![eq("2")]);
    expect_that!(query_values(query, "attrs"), is_empty());
    expect_that!(query_values(selection, "datasetId"), is_empty());
    expect_that!(query_values(selection, "lastN"), elements_are![eq("1")]);
    expect_that!(query_values(selection, "attrs"), elements_are![eq("temperature")]);
    let reader = broker.with_accept(Accept::any());
    expect_that!(
        values(reader.on_snapshot(&snapshot_id).temporal(), room_type, "temperature", window).await?,
        elements_are![eq(&(rooms[0].id.clone(), vec![20, 21]))]
    );
    let captured = reader.on_snapshot(&snapshot_id).entities().query().entity_type(room_type).send().await?;
    expect_that!(captured.items(), unordered_elements_are![has_id(&rooms[0].id), has_id(&rooms[1].id)]);
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
