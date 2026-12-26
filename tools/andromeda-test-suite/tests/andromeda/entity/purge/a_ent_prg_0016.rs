//! A dataset scope without drop or keep is refused.

use andromeda_test_suite::{
    broker,
    dataset_sources::{DatasetBinding, DatasetBoundSources},
    entity_matcher::has_instances,
    namespace::Namespace,
    outcome::Done,
    problem::{answered, problem},
    source_answer,
    source_request::SourceRequest,
    wire::request_to,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, ErrorType, NgsiLdMediaType, Property},
    registration::{DistributedOperation, EntityInfo, RegistrationInfo},
};

/// Pins: over a Vehicle whose speed has a default instance and one in dataset 1, and an inclusive registration of
/// `Vehicle` Entities, Purge Entities by type with dataset 1, @none, a dataset the Vehicle has nothing in or
/// deleteAll=true, and neither drop nor keep, answers 400 `BadRequestData`, deletes nothing and is not forwarded,
/// while the same purge with drop speed is; deleteAll=false scopes nothing, so alone it answers 204 and deletes the
/// Vehicle
/// Clause: 5.6.21.4, 6.4.3.3
/// Recorded: Andromeda extension, not v1.9.1: clause 5.6.21.3 gives Purge Entities no datasetId and no deleteAll;
/// the `purge_dataset_scope` extension adds them to a purge with drop or keep
#[gtest]
#[tokio::test]
async fn a_ent_prg_0016_a_dataset_scope_without_drop_or_keep_is_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let [dataset_one, dataset_other] = [namespace.dataset_id("Dataset", "1")?, namespace.dataset_id("Dataset", "2")?];
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .property("speed", Property::builder(60))
        .property("speed", Property::builder(61).dataset_id(dataset_one.clone()))
        .property("brandName", "Mercedes")
        .build()?;
    broker.entities().create(&vehicle).send().await?.done()?;
    let sources = DatasetBoundSources::register(
        &broker,
        &namespace,
        &RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
            .build()?,
        &[DistributedOperation::PurgeEntity],
        vec![DatasetBinding {
            prefix: "n",
            dataset_ids: None,
        }],
    )
    .await?;
    let purged_at =
        |prefix: &str| SourceRequest::new(Method::DELETE, &format!("/{prefix}/ngsi-ld/v1/entities")).query_containing("type", format!("Vehicle_{namespace}"));
    sources.answer(purged_at, |_| source_answer::status(StatusCode::NO_CONTENT)).await?;
    // Purge Entities defines neither parameter, so each is written as the test needs it.
    let purge = |scope: &str| request_to(&broker, Method::DELETE, &format!("entities?type={vehicle_type}&{scope}"));
    for scope in [
        format!("datasetId={dataset_one}"),
        "datasetId=@none".to_owned(),
        format!("datasetId={dataset_other}"),
        "deleteAll=true".to_owned(),
    ] {
        let answer = broker.send_unchecked(purge(&scope)?).await;
        expect_that!(&answer, problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_title(), "{scope}");
        let retrieved = broker
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .retrieve(&vehicle_id)
            .send()
            .await?;
        expect_that!(retrieved.body(), has_instances("speed", 2), "{scope}");
        expect_that!(retrieved.body(), has_instances("brandName", 1), "{scope}");
    }
    expect_that!(sources.reached(purged_at).await?, is_empty());
    let scoped = broker.send_unchecked(purge(&format!("drop=speed&datasetId={dataset_one}"))?).await;
    expect_that!(&scoped, answered(StatusCode::NO_CONTENT));
    expect_that!(sources.reached(purged_at).await?, eq(&vec!["n"]));
    let unscoped = broker.send_unchecked(purge("deleteAll=false")?).await;
    expect_that!(&unscoped, answered(StatusCode::NO_CONTENT));
    let deleted = broker
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&vehicle_id)
        .send()
        .await;
    verify_that!(&deleted, problem(StatusCode::NOT_FOUND, ErrorType::ResourceNotFound))
}
