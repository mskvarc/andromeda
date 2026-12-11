//! A Property of millions of numbers held under a term that redefines `hasValue` is 413 and creates nothing.

use andromeda_test_suite::{
    broker,
    budget::Budget,
    config::SuiteConfig,
    many_entries::HeldEntries,
    namespace::Namespace,
    problem::{answered, problem, problem_status, request_entity_too_large},
    written_json::ld_json_request_to,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{http::headers::Accept, model::NgsiLdMediaType};

/// The numbers the Property holds: under the request value budget, far over the entity value budget.
const NUMBERS: usize = 3_900_000;

/// Pins: Create Entity of an Entity whose Property holds 3,900,000 numbers under a term its body `@context` defines
/// for `hasValue` with a `@list` container answers 413 `RequestEntityTooLarge` naming the entity value budget and
/// creates nothing
/// Clause: 6.3.2
/// Recorded: ETSI GS CIM 009 sets no size for an entity; Andromeda budgets the JSON values of a request (4,000,000) and
/// of an entity outside its geometries and JSON literals (1,000,000), the stack running the defaults; a member written
/// under a term that redefines its core term is held as written for the JSON-LD processor, and is counted as the typed
/// expansion counts the value it expands to before the processor is handed the request
#[gtest]
#[tokio::test]
async fn a_lim_pay_9028_a_property_of_millions_of_numbers_held_under_a_term_redefining_has_value_is_413_and_creates_nothing() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let budget = SuiteConfig::get()?.budget(Budget::EntityValue)?;
    let probe_id = namespace.urn("Probe", "held-millions")?;
    let body = HeldEntries::Numbers.entity(&probe_id.to_string(), &format!("Probe_{namespace}"), "m", NUMBERS);
    let refused = broker.send_unchecked(ld_json_request_to(&broker, Method::POST, "entities", &body)?).await;
    expect_that!(
        &refused,
        problem(StatusCode::PAYLOAD_TOO_LARGE, request_entity_too_large())
            .with_detail_containing(&format!("more than the {budget} JSON values this broker accepts in one entity"))
    );
    expect_that!(problem_status(&refused), some(eq(413)));
    let absent = broker
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&probe_id)
        .send()
        .await;
    expect_that!(&absent, answered(StatusCode::NOT_FOUND));
    Ok(())
}
