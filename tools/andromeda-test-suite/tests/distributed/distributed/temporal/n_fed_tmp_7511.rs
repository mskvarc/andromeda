//! A source of a split query with a filter is asked for the instances of every dataset.

use andromeda_test_suite::{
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
use http::{Method, StatusCode};
use ngsi_ld::model::{Input, evolution::TemporalEntity};

/// Pins: Query Temporal Evolution with q=humidity==40 naming the `datasetId` a forwards it to a source without
/// `splitEntities`, and none with it, in the normalized representation and as `aggregatedValues`
/// Clause: 5.7.4.4
/// Recorded: a split query's filters read the instances of every dataset of the aggregated entity, so a source asked for
/// one dataset would hide the rest from them
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7511_a_source_of_a_filtered_split_query_is_asked_for_every_dataset() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let path = "/a/ngsi-ld/v1/temporal/entities";
    let nothing: [TemporalEntity<Input>; 0] = [];
    source.answer(Method::GET, path, source_answer::temporal_entities(&nothing)).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let room = Room::of(&namespace, 1)?;
    let dataset = namespace.urn_text("Dataset", "a");
    let naming = SourceRequest::new(Method::GET, path).query("datasetId", &dataset);
    let silent = SourceRequest::new(Method::GET, path).without_query("datasetId");
    let mut selecting = WINDOW.to_vec();
    selecting.extend([
        ("type", room.entity_type.as_str()),
        ("attrs", "temperature"),
        ("q", "humidity==40"),
        ("datasetId", &dataset),
    ]);
    for representation in [vec![], vec![("format", "aggregatedValues"), ("aggrMethods", "totalCount")]] {
        for (split, others) in [("true", &naming), ("false", &silent)] {
            let before = source.received_matching(others).await?.len();
            let asking = [selecting.clone(), representation.clone(), vec![("splitEntities", split)]].concat();
            let asked = source.received_on(Method::GET, path).await?.len();
            expect_that!(raw_temporal::query(&broker, &asking).await?.status(), eq(StatusCode::OK));
            expect_that!(source.received_on(Method::GET, path).await?.len(), gt(asked), "splitEntities={split}");
            expect_that!(source.received_matching(others).await?.len(), eq(before), "splitEntities={split}");
        }
    }
    Ok(())
}
