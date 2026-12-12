//! A `location`, `observationSpace` or `operationSpace` held under a term that redefines it, one value over the entity
//! value budget, is 413 on Create Entity, Merge Entity and a batch create.

use andromeda_test_suite::{
    answered_status::AnsweredStatus,
    broker,
    budget::Budget,
    config::SuiteConfig,
    many_entries::HeldGeometryAttribute,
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

/// Pins: Create Entity, Merge Entity and Batch Entity Creation of an Entity whose `location`, `observationSpace` or
/// `operationSpace` is written under a term its body `@context` defines for the core term typed `@id`, and whose
/// sub-attribute holds one number more than the entity value budget, answer 413 `RequestEntityTooLarge` naming the
/// entity value budget (the batch reports the entity with a 413) and create nothing
/// Clause: 6.3.2, 5.6.1, 5.6.17, 5.6.7
/// Recorded: ETSI GS CIM 009 sets no size for an entity; Andromeda budgets the JSON values of an entity outside its
/// geometries and JSON literals (1,000,000), the stack running the defaults, and counts an attribute held as written
/// for the JSON-LD processor as the attribute it stands for before the processor expands it
#[gtest]
#[tokio::test]
async fn a_lim_pay_9039_a_held_geometry_attribute_over_the_entity_value_budget_is_413_on_create_merge_and_batch() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let budget = SuiteConfig::get()?.budget(Budget::EntityValue)?;
    let numbers = usize::try_from(budget + 1)?;
    let detail = format!("more than the {budget} JSON values this broker accepts in one entity");
    let probe_type = namespace.entity_type("Probe")?;
    let merged_id = namespace.urn("Probe", "held-geometry-merge")?;
    let merged = Entity::builder()
        .id(merged_id.clone())
        .entity_type(probe_type.clone())
        .property("m", Property::builder(1))
        .build()?;
    broker.entities().create(&merged).send().await?.done()?;
    for attribute in HeldGeometryAttribute::iter() {
        let created_id = namespace.urn("Probe", format!("held-{attribute:?}").to_lowercase())?;
        let body = attribute.entity(&created_id.to_string(), probe_type.as_ref(), numbers);
        let refused = broker.send_unchecked(ld_json_request_to(&broker, Method::POST, "entities", &body)?).await;
        expect_that!(
            &refused,
            problem(StatusCode::PAYLOAD_TOO_LARGE, request_entity_too_large()).with_detail_containing(&detail),
            "create {attribute:?}"
        );
        expect_that!(problem_status(&refused), some(eq(413)), "create {attribute:?}");
        let absent = broker
            .with_responses()
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .retrieve(&created_id)
            .send()
            .await;
        expect_that!(&absent, answered(StatusCode::NOT_FOUND), "create {attribute:?}");

        let refused = broker
            .send_unchecked(ld_json_request_to(
                &broker,
                Method::PATCH,
                &format!("entities/{merged_id}"),
                &attribute.fragment(numbers),
            )?)
            .await;
        expect_that!(
            &refused,
            problem(StatusCode::PAYLOAD_TOO_LARGE, request_entity_too_large()).with_detail_containing(&detail),
            "merge {attribute:?}"
        );
        expect_that!(problem_status(&refused), some(eq(413)), "merge {attribute:?}");

        let batch = format!("[{body}]");
        let answer = broker
            .send_unchecked(ld_json_request_to(&broker, Method::POST, "entityOperations/create", &batch)?)
            .await;
        expect_that!(answer.answered_status(), some(eq(StatusCode::MULTI_STATUS)), "batch {attribute:?}");
        let report: BatchOperationResult = reported(answer)?;
        expect_that!(report.success, is_empty(), "batch {attribute:?}");
        expect_that!(
            report.errors.iter().map(|failure| failure.error.status).collect::<Vec<_>>(),
            elements_are![some(eq(&413))],
            "batch {attribute:?}"
        );
    }
    broker.entities().delete(&merged_id).send().await?.done()?;
    Ok(())
}
