//! A declined value holding lists within the entity value budget under a `@list` term is created.

use andromeda_test_suite::{
    answered_status::AnsweredStatus,
    broker,
    many_entries::DeclinedLists,
    namespace::Namespace,
    outcome::Done,
    written_json::ld_json_request_to,
};
use googletest::prelude::*;
use http::{Method, StatusCode};

/// The empty arrays the value holds: with the values beside them, under the entity value budget.
const LISTS: usize = 999_000;

/// Pins: Create Entity of a Property whose value the typed expansion declines for an alias of `@nest`, and which
/// holds 999,000 empty arrays under a term with a `@list` container, is created: counting each list refuses nothing
/// the entity value budget admits
/// Clause: 6.3.2, 5.6.1
/// Recorded: ETSI GS CIM 009 sets no size for an entity; Andromeda budgets the JSON values of an entity outside its
/// geometries and JSON literals (1,000,000), the stack running the defaults
#[gtest]
#[tokio::test]
async fn a_lim_pay_9047_a_declined_value_holding_lists_within_the_entity_value_budget_is_created() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let probe_id = namespace.urn("Probe", "declined-lists-within")?;
    let body = DeclinedLists::Top.entity(&probe_id.to_string(), &format!("Probe_{namespace}"), "m", LISTS);
    let created = broker.send_unchecked(ld_json_request_to(&broker, Method::POST, "entities", &body)?).await;
    expect_that!(created.answered_status(), some(eq(StatusCode::CREATED)));
    broker.entities().delete(&probe_id).send().await?.done()?;
    Ok(())
}
