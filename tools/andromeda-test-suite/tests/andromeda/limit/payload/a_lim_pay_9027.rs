//! An entity whose Property value keeps more numbers than the entity value budget in one JSON literal is created when a
//! body context makes the typed expansion decline the request.

use andromeda_test_suite::{
    answered_status::AnsweredStatus,
    broker,
    budget::Budget,
    config::SuiteConfig,
    many_entries::declined_literal_entity,
    namespace::Namespace,
    outcome::Done,
    written_json::ld_json_request_to,
};
use googletest::prelude::*;
use http::{Method, StatusCode};

/// Pins: Create Entity of an Entity whose structured Property `value` holds one number more than the entity value budget
/// under a term its body `@context` types `@json`, under a body `@context` aliasing `@nest`, which an attribute written
/// first nests a member under, is created: counting the request before the JSON-LD processor expands it counts the JSON
/// literal once, as the entity it stores holds it
/// Clause: 6.3.2
/// Recorded: ETSI GS CIM 009 sets no size for an entity; Andromeda budgets the JSON values of an entity outside its
/// geometries and JSON literals (1,000,000), the stack running the defaults, and counts each attribute of a request the
/// typed expansion declines as the typed expansion counts it, under the request `@context`, wherever it reads the
/// attribute
#[gtest]
#[tokio::test]
async fn a_lim_pay_9027_a_json_literal_over_the_entity_value_budget_is_created_when_the_typed_expansion_declines_the_request() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let budget = SuiteConfig::get()?.budget(Budget::EntityValue)?;
    let probe_id = namespace.urn("Probe", "declined-literal")?;
    let body = declined_literal_entity(&probe_id.to_string(), &format!("Probe_{namespace}"), "m", usize::try_from(budget + 1)?);
    let created = broker.send_unchecked(ld_json_request_to(&broker, Method::POST, "entities", &body)?).await;
    expect_that!(created.answered_status(), some(eq(StatusCode::CREATED)));
    broker.entities().delete(&probe_id).send().await?.done()?;
    Ok(())
}
