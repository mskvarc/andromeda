//! The `attrs` of a Query held under a term that redefines `attrs`, one value over the entity value budget, are 413.

use andromeda_test_suite::{
    broker,
    budget::Budget,
    config::SuiteConfig,
    many_entries::held_list_body,
    problem::{problem, problem_status, request_entity_too_large},
    written_json::ld_json_request_to,
};
use googletest::prelude::*;
use http::{Method, StatusCode};

/// Pins: Query Entities by POST whose `attrs` are written under a term the body `@context` defines for `attrs` with a
/// `@list` container, holding one number more than the entity value budget, answers 413 `RequestEntityTooLarge` naming
/// the entity value budget
/// Clause: 6.3.2, 5.5.7
/// Recorded: ETSI GS CIM 009 sets no size for a request member; Andromeda reads a member written under a term that
/// redefines a core term through the JSON-LD processor before the body is decoded, and holds the values of such members
/// to the entity value budget (1,000,000), one per number, before the processor reads them, the stack running the
/// defaults
#[gtest]
#[tokio::test]
async fn a_lim_pay_9035_query_attrs_held_over_the_entity_value_budget_are_413() -> Result<()> {
    let broker = broker::front()?;
    let budget = SuiteConfig::get()?.budget(Budget::EntityValue)?;
    let body = held_list_body("attrs", r#""type":"Query""#, usize::try_from(budget + 1)?);
    let refused = broker
        .send_unchecked(ld_json_request_to(&broker, Method::POST, "entityOperations/query", &body)?)
        .await;
    expect_that!(
        &refused,
        problem(StatusCode::PAYLOAD_TOO_LARGE, request_entity_too_large())
            .with_detail_containing(&format!("more than the {budget} JSON values this broker accepts in one entity"))
    );
    expect_that!(problem_status(&refused), some(eq(413)));
    Ok(())
}
