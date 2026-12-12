//! A `location` held under a term that redefines it, whose sub-attribute holds numbers within the entity value budget,
//! is created.

use andromeda_test_suite::{
    answered_status::AnsweredStatus,
    broker,
    many_entries::HeldGeometryAttribute,
    namespace::Namespace,
    outcome::Done,
    written_json::ld_json_request_to,
};
use googletest::prelude::*;
use http::{Method, StatusCode};

/// The numbers the sub-attribute holds: under the entity value budget, the geometry counting none.
const NUMBERS: usize = 999_000;

/// Pins: Create Entity of an Entity whose `location` is written under a term its body `@context` defines for
/// `location` typed `@id`, and whose sub-attribute holds 999,000 numbers, is created: counting the attribute held as
/// written before the JSON-LD processor expands it refuses nothing the entity value budget admits
/// Clause: 6.3.2, 5.6.1
/// Recorded: ETSI GS CIM 009 sets no size for an entity; Andromeda budgets the JSON values of an entity outside its
/// geometries and JSON literals (1,000,000), the stack running the defaults
#[gtest]
#[tokio::test]
async fn a_lim_pay_9040_a_held_location_within_the_entity_value_budget_is_created() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let probe_id = namespace.urn("Probe", "held-location-within")?;
    let body = HeldGeometryAttribute::Location.entity(&probe_id.to_string(), &format!("Probe_{namespace}"), NUMBERS);
    let created = broker.send_unchecked(ld_json_request_to(&broker, Method::POST, "entities", &body)?).await;
    expect_that!(created.answered_status(), some(eq(StatusCode::CREATED)));
    broker.entities().delete(&probe_id).send().await?.done()?;
    Ok(())
}
