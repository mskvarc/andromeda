//! A purge asks a source only for the datasets its registration lists.

use andromeda_test_suite::{
    broker,
    dataset_sources::{DatasetBinding, DatasetBoundSources},
    namespace::Namespace,
    problem::answered,
    source_answer,
    source_request::SourceRequest,
    wire::request_to,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    model::DatasetId,
    registration::{DistributedOperation, EntityInfo, RegistrationInfo},
};

/// Pins: over inclusive registrations of `Vehicle` Entities listing the `datasetId`s [A] (source a) and [@none, B]
/// (source d), and one listing none (source n), Purge Entities by type with drop speed and the `datasetId`s A and B
/// answers 204 and asks a for A, d for B and n for A and B
/// Clause: 4.3.6.1, 5.12, 5.6.21.4
/// Recorded: Andromeda extension, not v1.9.1: clause 5.6.21.3 gives Purge Entities no `datasetId`; the
/// `purge_dataset_scope` extension adds it
#[gtest]
#[tokio::test]
async fn a_ent_prg_0015_a_purge_asks_a_source_only_for_the_datasets_its_registration_lists() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let [dataset_a, dataset_b] = [namespace.dataset_id("Dataset", "a")?, namespace.dataset_id("Dataset", "b")?];
    let sources = DatasetBoundSources::register(
        &broker,
        &namespace,
        &RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
            .build()?,
        &[DistributedOperation::PurgeEntity],
        vec![
            DatasetBinding {
                prefix: "a",
                dataset_ids: Some(vec![dataset_a.clone()]),
            },
            DatasetBinding {
                prefix: "d",
                dataset_ids: Some(vec![DatasetId::DefaultInstance, dataset_b.clone()]),
            },
            DatasetBinding {
                prefix: "n",
                dataset_ids: None,
            },
        ],
    )
    .await?;
    let purged_at =
        |prefix: &str| SourceRequest::new(Method::DELETE, &format!("/{prefix}/ngsi-ld/v1/entities")).query_containing("type", format!("Vehicle_{namespace}"));
    sources.answer(purged_at, |_| source_answer::status(StatusCode::NO_CONTENT)).await?;
    // Purge Entities defines no datasetId, so the parameter is written as the test needs it.
    let request = request_to(
        &broker,
        Method::DELETE,
        &format!("entities?type={vehicle_type}&drop=speed&datasetId={dataset_a},{dataset_b}"),
    )?;
    expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::NO_CONTENT));
    let asked = sources.asked_in_query(purged_at).await?;
    verify_that!(
        asked,
        eq(&vec![
            ("a", Some(vec![dataset_a.clone()])),
            ("d", Some(vec![dataset_b.clone()])),
            ("n", Some(vec![dataset_a, dataset_b])),
        ])
    )
}
