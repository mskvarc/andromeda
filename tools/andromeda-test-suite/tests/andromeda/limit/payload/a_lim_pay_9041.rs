//! A `unitCode`, `valueType`, `objectType`, `datasetId`, `observedAt` or `json` held under a `@list` term, one value
//! over the entity value budget, is 413 on Create Entity, Merge Entity and a batch create.

use andromeda_test_suite::{
    answered_status::AnsweredStatus,
    broker,
    budget::Budget,
    config::SuiteConfig,
    held_attribute_member::HeldAttributeMember,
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

/// Pins: Create Entity, Merge Entity and Batch Entity Creation of an Entity whose attribute holds its `unitCode`,
/// `valueType`, `objectType`, `datasetId`, `observedAt` or `json` under a term its body `@context` defines for the
/// member's core term with a `@list` container, the attribute counting one value more than the entity value budget,
/// answer 413 `RequestEntityTooLarge` naming the entity value budget (the batch reports the entity with a 413) and
/// create nothing
/// Clause: 6.3.2, 5.6.1, 5.6.17, 5.6.7
/// Recorded: ETSI GS CIM 009 sets no size for an entity; Andromeda budgets the JSON values of an entity outside its
/// geometries and JSON literals (1,000,000), the stack running the defaults, and counts a member held as written for
/// the JSON-LD processor as it counts a value expanded under the member's term: the list object and each number
#[gtest]
#[tokio::test]
async fn a_lim_pay_9041_a_held_attribute_member_over_the_entity_value_budget_is_413_on_create_merge_and_batch() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let budget = SuiteConfig::get()?.budget(Budget::EntityValue)?;
    let detail = format!("more than the {budget} JSON values this broker accepts in one entity");
    let probe_type = namespace.entity_type("Probe")?;
    let merged_id = namespace.urn("Probe", "held-member-merge")?;
    let merged = Entity::builder()
        .id(merged_id.clone())
        .entity_type(probe_type.clone())
        .property("m", Property::builder(1))
        .build()?;
    broker.entities().create(&merged).send().await?.done()?;
    for member in HeldAttributeMember::iter() {
        let numbers = usize::try_from(member.numbers_for(budget + 1))?;
        let created_id = namespace.urn("Probe", format!("held-{member:?}").to_lowercase())?;
        let body = member.entity(&created_id.to_string(), probe_type.as_ref(), "m", numbers);
        let refused = broker.send_unchecked(ld_json_request_to(&broker, Method::POST, "entities", &body)?).await;
        expect_that!(
            &refused,
            problem(StatusCode::PAYLOAD_TOO_LARGE, request_entity_too_large()).with_detail_containing(&detail),
            "create {member:?}"
        );
        expect_that!(problem_status(&refused), some(eq(413)), "create {member:?}");
        let absent = broker
            .with_responses()
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .retrieve(&created_id)
            .send()
            .await;
        expect_that!(&absent, answered(StatusCode::NOT_FOUND), "create {member:?}");

        let refused = broker
            .send_unchecked(ld_json_request_to(
                &broker,
                Method::PATCH,
                &format!("entities/{merged_id}"),
                &member.fragment("m", numbers),
            )?)
            .await;
        expect_that!(
            &refused,
            problem(StatusCode::PAYLOAD_TOO_LARGE, request_entity_too_large()).with_detail_containing(&detail),
            "merge {member:?}"
        );
        expect_that!(problem_status(&refused), some(eq(413)), "merge {member:?}");

        let answer = broker
            .send_unchecked(ld_json_request_to(&broker, Method::POST, "entityOperations/create", &format!("[{body}]"))?)
            .await;
        expect_that!(answer.answered_status(), some(eq(StatusCode::MULTI_STATUS)), "batch {member:?}");
        let report: BatchOperationResult = reported(answer)?;
        expect_that!(report.success, is_empty(), "batch {member:?}");
        expect_that!(
            report.errors.iter().map(|failure| failure.error.status).collect::<Vec<_>>(),
            elements_are![some(eq(&413))],
            "batch {member:?}"
        );
    }
    broker.entities().delete(&merged_id).send().await?.done()?;
    Ok(())
}
