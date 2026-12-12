//! A Snapshot `endpoint` held under a term that redefines `endpoint`, one value over the entity value budget, is 413 on
//! Create Snapshot, Update Snapshot and Clone Snapshot.

use andromeda_test_suite::{
    broker,
    budget::Budget,
    config::SuiteConfig,
    many_entries::held_list_body,
    namespace::Namespace,
    problem::{problem, problem_status, request_entity_too_large},
    written_json::ld_json_request_to,
};
use googletest::prelude::*;
use http::{Method, StatusCode};

/// Pins: Create Snapshot, Update Snapshot and Clone Snapshot whose `endpoint` is written under a term the body
/// `@context` defines for `endpoint` with a `@list` container, holding one number more than the entity value budget,
/// answer 413 `RequestEntityTooLarge` naming the entity value budget, the body refused before the Snapshot it names is
/// looked up
/// Clause: 6.3.2, 5.5.7
/// Recorded: ETSI GS CIM 009 sets no size for a request member; Andromeda reads a member written under a term that
/// redefines a core term through the JSON-LD processor before the body is decoded, and holds the values of such members
/// to the entity value budget (1,000,000), one per number, before the processor reads them, the stack running the
/// defaults
#[gtest]
#[tokio::test]
async fn a_lim_pay_9036_a_snapshot_endpoint_held_over_the_entity_value_budget_is_413_on_create_update_and_clone() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let budget = SuiteConfig::get()?.budget(Budget::EntityValue)?;
    let numbers = usize::try_from(budget + 1)?;
    let snapshot = format!("snapshots/urn:ngsi-ld:Snapshot:{namespace}-held");
    for (operation, method, path, members) in [
        ("create", Method::POST, "snapshots".to_owned(), r#""type":"Snapshot""#),
        ("update", Method::PATCH, snapshot.clone(), ""),
        ("clone", Method::POST, format!("{snapshot}/clone"), r#""type":"Snapshot""#),
    ] {
        let body = held_list_body("endpoint", members, numbers);
        let refused = broker.send_unchecked(ld_json_request_to(&broker, method, &path, &body)?).await;
        expect_that!(
            &refused,
            problem(StatusCode::PAYLOAD_TOO_LARGE, request_entity_too_large())
                .with_detail_containing(&format!("more than the {budget} JSON values this broker accepts in one entity")),
            "{operation}"
        );
        expect_that!(problem_status(&refused), some(eq(413)), "{operation}");
    }
    Ok(())
}
