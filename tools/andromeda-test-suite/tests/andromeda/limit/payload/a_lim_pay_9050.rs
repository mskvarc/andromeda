//! An attribute the request's @context maps to null counts nothing against the entity value budget.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    budget::Budget,
    config::SuiteConfig,
    entity_matcher::has_attribute,
    namespace::Namespace,
    null_mapped_names::{NULL_MAPPING, dropped_names_held},
    problem::{answered, problem, request_entity_too_large},
    written_json::ld_json_request_to,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{http::headers::Accept, model::NgsiLdMediaType};

/// Pins: Create Entity under a body @context mapping dropped to null, whose Property dropped holds one number more than
/// the entity value budget beside a Property kept 1, answers 201 and the Entity holds kept 1 alone; the same Entity
/// whose Property is named held, which the Core @context expands, answers 413 `RequestEntityTooLarge` naming the
/// entity value budget
/// Clause: 6.3.2, 5.5.7, 5.6.1, JSON-LD 1.1 API section 5.1.2 (Expansion Algorithm step 13.3)
/// Recorded: ETSI GS CIM 009 sets no size for an entity; Andromeda budgets the JSON values of an entity outside its
/// geometries and JSON literals (1,000,000), the stack running the defaults, and counts the entity JSON-LD expansion
/// leaves, which holds no member a term mapped to null names
#[gtest]
#[tokio::test]
async fn a_lim_pay_9050_an_attribute_the_context_maps_to_null_counts_nothing_against_the_entity_value_budget() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let budget = config.budget(Budget::EntityValue)?;
    let numbers = usize::try_from(budget + 1)?;
    let detail = format!("more than the {budget} JSON values this broker accepts in one entity");
    let core = config.core_context();
    let probe_type = format!("Probe_{namespace}");
    // The size of the body is the subject, so it is sent as text rather than built as a value of the model.
    let body = |id: &str, member: &str| {
        format!(
            r#"{{"@context":[{NULL_MAPPING},"{core}"],"id":"{id}","type":"{probe_type}","{member}":{{"type":"Property","value":[{}0]}},"kept":{{"type":"Property","value":1}}}}"#,
            "0,".repeat(numbers - 1)
        )
    };
    let dropped_id = namespace.urn("Probe", "dropped-budget")?;
    let created = broker
        .send_unchecked(ld_json_request_to(
            &broker,
            Method::POST,
            "entities",
            &body(&dropped_id.to_string(), "dropped"),
        )?)
        .await;
    expect_that!(&created, answered(StatusCode::CREATED));
    let held_id = namespace.urn("Probe", "held-budget")?;
    let refused = broker
        .send_unchecked(ld_json_request_to(&broker, Method::POST, "entities", &body(&held_id.to_string(), "held"))?)
        .await;
    expect_that!(
        &refused,
        problem(StatusCode::PAYLOAD_TOO_LARGE, request_entity_too_large()).with_detail_containing(&detail)
    );
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&dropped_id)
        .send()
        .await?;
    expect_that!(retrieved.body(), has_attribute("https://example.org/kept", property().value(1)));
    expect_that!(dropped_names_held(retrieved.body()), len(eq(0)));
    Ok(())
}
