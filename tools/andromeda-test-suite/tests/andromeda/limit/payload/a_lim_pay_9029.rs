//! A Property of numbers within the entity value budget held under a term that redefines `hasValue` is created.

use andromeda_test_suite::{
    answered_status::AnsweredStatus,
    broker,
    many_entries::HeldEntries,
    namespace::Namespace,
    outcome::Done,
    written_json::ld_json_request_to,
};
use googletest::prelude::*;
use http::{Method, StatusCode};

/// The numbers the Property holds: with the list object they expand to and the six values of the entity, its
/// attribute and its instance, under the entity value budget.
const NUMBERS: usize = 999_000;

/// Pins: Create Entity of an Entity whose Property holds 999,000 numbers under a term its body `@context` defines for
/// `hasValue` with a `@list` container is created: counting the member held as written before the JSON-LD processor
/// expands it refuses nothing the entity value budget admits
/// Clause: 6.3.2
/// Recorded: ETSI GS CIM 009 sets no size for an entity; Andromeda budgets the JSON values of an entity outside its
/// geometries and JSON literals (1,000,000), the stack running the defaults, and counts the list object and each
/// number of the value
#[gtest]
#[tokio::test]
async fn a_lim_pay_9029_a_property_of_numbers_within_the_entity_value_budget_held_under_a_term_redefining_has_value_is_created() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let probe_id = namespace.urn("Probe", "held-within")?;
    let body = HeldEntries::Numbers.entity(&probe_id.to_string(), &format!("Probe_{namespace}"), "m", NUMBERS);
    let created = broker.send_unchecked(ld_json_request_to(&broker, Method::POST, "entities", &body)?).await;
    expect_that!(created.answered_status(), some(eq(StatusCode::CREATED)));
    broker.entities().delete(&probe_id).send().await?.done()?;
    Ok(())
}
