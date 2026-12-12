//! A geometry held under a term that redefines `hasValue`, one position over the budget, is 413 on Create Entity, Merge
//! Entity and a batch create.

use andromeda_test_suite::{
    answered_status::AnsweredStatus,
    broker,
    budget::Budget,
    config::SuiteConfig,
    held_geometry::HeldGeometry,
    namespace::Namespace,
    outcome::Done,
    partial_outcome::reported,
    problem::{answered, problem, problem_status, request_entity_too_large},
    written_json::ld_json_request_to,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::{BatchOperationResult, headers::Accept},
    model::{Entity, NgsiLdMediaType, Property},
};
use strum::IntoEnumIterator;

/// Pins: Create Entity, Merge Entity and Batch Entity Creation of an Entity whose `GeoProperty` `zone` holds a
/// `MultiPoint`, a `LineString` or a `Polygon` of one position more than the budget under a term its body `@context` defines
/// for `hasValue` typed `@id` answer 413 `RequestEntityTooLarge` naming the budget and `zone` (the batch reports the
/// entity with a 413) and create nothing
/// Clause: 6.3.2, 5.6.1, 5.6.17, 5.6.7
/// Recorded: ETSI GS CIM 009 sets no size for a geometry; Andromeda budgets the positions of one geometry (100,000 on
/// the front broker), and holds a geometry held as written for the JSON-LD processor to it, counted from its text,
/// before the processor expands it
#[gtest]
#[tokio::test]
async fn a_lim_pay_9043_a_held_geometry_over_the_position_budget_is_413_on_create_merge_and_batch() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let budget = SuiteConfig::get()?.budget(Budget::Position)?;
    let probe_type = namespace.entity_type("Probe")?;
    let merged_id = namespace.urn("Probe", "held-geometry-merge")?;
    let merged = Entity::builder()
        .id(merged_id.clone())
        .entity_type(probe_type.clone())
        .property("m", Property::builder(1))
        .build()?;
    broker.entities().create(&merged).send().await?.done()?;
    for geometry in HeldGeometry::iter() {
        let created_id = namespace.urn("Probe", format!("held-{geometry:?}").to_lowercase())?;
        let body = geometry.entity(&created_id.to_string(), probe_type.as_ref(), "zone", budget + 1)?;
        let refused = broker.send_unchecked(ld_json_request_to(&broker, Method::POST, "entities", &body)?).await;
        expect_that!(
            &refused,
            problem(StatusCode::PAYLOAD_TOO_LARGE, request_entity_too_large())
                .with_detail_containing(&budget.to_string())
                .with_detail_containing("zone"),
            "create {geometry:?}"
        );
        expect_that!(problem_status(&refused), some(eq(413)), "create {geometry:?}");
        let absent = broker
            .with_responses()
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .retrieve(&created_id)
            .send()
            .await;
        expect_that!(&absent, answered(StatusCode::NOT_FOUND), "create {geometry:?}");

        let fragment = geometry.fragment("zone", budget + 1)?;
        let refused = broker
            .send_unchecked(ld_json_request_to(&broker, Method::PATCH, &format!("entities/{merged_id}"), &fragment)?)
            .await;
        expect_that!(
            &refused,
            problem(StatusCode::PAYLOAD_TOO_LARGE, request_entity_too_large())
                .with_detail_containing(&budget.to_string())
                .with_detail_containing("zone"),
            "merge {geometry:?}"
        );
        expect_that!(problem_status(&refused), some(eq(413)), "merge {geometry:?}");

        let answer = broker
            .send_unchecked(ld_json_request_to(&broker, Method::POST, "entityOperations/create", &format!("[{body}]"))?)
            .await;
        expect_that!(answer.answered_status(), some(eq(StatusCode::MULTI_STATUS)), "batch {geometry:?}");
        let report: BatchOperationResult = reported(answer)?;
        expect_that!(report.success, is_empty(), "batch {geometry:?}");
        expect_that!(
            report.errors.iter().map(|failure| failure.error.status).collect::<Vec<_>>(),
            elements_are![some(eq(&413))],
            "batch {geometry:?}"
        );
    }
    broker.entities().delete(&merged_id).send().await?.done()?;
    Ok(())
}
