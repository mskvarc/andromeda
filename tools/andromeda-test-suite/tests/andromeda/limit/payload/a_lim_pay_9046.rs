//! A declined value holding one list more than the entity value budget under a `@list` term is 413 on Create Entity,
//! Merge Entity, Partial Attribute Update and a batch create.

use andromeda_test_suite::{
    answered_status::AnsweredStatus,
    broker,
    budget::Budget,
    config::SuiteConfig,
    many_entries::DeclinedLists,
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

/// Pins: Create Entity, Merge Entity, Partial Attribute Update and Batch Entity Creation of a Property whose value the
/// typed expansion declines for an alias of `@nest`, and which holds empty arrays under a term with a `@list` container
/// at the top of the value or below it, one list more than the entity value budget, answer 413
/// `RequestEntityTooLarge` naming the entity value budget (the batch reports the entity with a 413)
/// Clause: 6.3.2, 5.6.1, 5.6.17, 5.6.4, 5.6.7
/// Recorded: ETSI GS CIM 009 sets no size for an entity; Andromeda budgets the JSON values of an entity outside its
/// geometries and JSON literals (1,000,000), the stack running the defaults, and counts a value it leaves to the
/// JSON-LD processor under the `@list` containers of the request's context: every array under such a term is a list
#[gtest]
#[tokio::test]
async fn a_lim_pay_9046_a_declined_value_holding_lists_over_the_entity_value_budget_is_413() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let budget = SuiteConfig::get()?.budget(Budget::EntityValue)?;
    let detail = format!("more than the {budget} JSON values this broker accepts in one entity");
    let probe_type = namespace.entity_type("Probe")?;
    let patched_id = namespace.urn("Probe", "declined-lists-patch")?;
    let patched = Entity::builder()
        .id(patched_id.clone())
        .entity_type(probe_type.clone())
        .property("m", Property::builder(1))
        .build()?;
    broker.entities().create(&patched).send().await?.done()?;
    for lists in DeclinedLists::iter() {
        let count = usize::try_from(budget + 1 - lists.values_beside_lists())?;
        let created_id = namespace.urn("Probe", format!("declined-{lists:?}").to_lowercase())?;
        let body = lists.entity(&created_id.to_string(), probe_type.as_ref(), "m", count);
        let refused = broker.send_unchecked(ld_json_request_to(&broker, Method::POST, "entities", &body)?).await;
        expect_that!(
            &refused,
            problem(StatusCode::PAYLOAD_TOO_LARGE, request_entity_too_large()).with_detail_containing(&detail),
            "create {lists:?}"
        );
        expect_that!(problem_status(&refused), some(eq(413)), "create {lists:?}");
        let absent = broker
            .with_responses()
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .retrieve(&created_id)
            .send()
            .await;
        expect_that!(&absent, answered(StatusCode::NOT_FOUND), "create {lists:?}");

        for (operation, target, fragment) in [
            ("merge", format!("entities/{patched_id}"), lists.fragment("m", count)),
            ("partial update", format!("entities/{patched_id}/attrs/m"), lists.attribute_fragment(count)),
        ] {
            let refused = broker.send_unchecked(ld_json_request_to(&broker, Method::PATCH, &target, &fragment)?).await;
            expect_that!(
                &refused,
                problem(StatusCode::PAYLOAD_TOO_LARGE, request_entity_too_large()).with_detail_containing(&detail),
                "{operation} {lists:?}"
            );
            expect_that!(problem_status(&refused), some(eq(413)), "{operation} {lists:?}");
        }

        let answer = broker
            .send_unchecked(ld_json_request_to(&broker, Method::POST, "entityOperations/create", &format!("[{body}]"))?)
            .await;
        expect_that!(answer.answered_status(), some(eq(StatusCode::MULTI_STATUS)), "batch {lists:?}");
        let report: BatchOperationResult = reported(answer)?;
        expect_that!(report.success, is_empty(), "batch {lists:?}");
        expect_that!(
            report.errors.iter().map(|failure| failure.error.status).collect::<Vec<_>>(),
            elements_are![some(eq(&413))],
            "batch {lists:?}"
        );
    }
    broker.entities().delete(&patched_id).send().await?.done()?;
    Ok(())
}
