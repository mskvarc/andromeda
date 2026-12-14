//! A batch over the request value budget is 413 whatever its first entity writes.

use andromeda_test_suite::{
    broker,
    budget::Budget,
    config::SuiteConfig,
    namespace::Namespace,
    problem::{answered, problem, request_entity_too_large},
    written_json::json_request_to,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{http::headers::Accept, model::NgsiLdMediaType};

/// Pins: Batch Entity Creation of two Entities, the first writing `"id": 7` and the second holding a Property of as
/// many numbers as the request value budget, answers 413 `RequestEntityTooLarge` naming the budget, and the second
/// Entity does not exist
/// Clause: 6.3.2, 5.6.7.4
/// Recorded: ETSI GS CIM 009 sets no size for a request; Andromeda budgets the JSON values of a request (4,000,000),
/// the stack running the defaults, and judges the budget over the whole body before it reads any of its entities
#[gtest]
#[tokio::test]
async fn a_lim_pay_9048_a_batch_over_the_request_value_budget_is_413_whatever_its_first_entity_writes() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let budget = SuiteConfig::get()?.budget(Budget::RequestValue)?;
    let probe_type = namespace.entity_type("Probe")?;
    let second_id = namespace.urn("Probe", "batch-values")?;
    // The size of the body is the subject, so it is sent as text rather than built as a value of the model.
    let body = format!(
        r#"[{{"id":7,"type":"{probe_type}"}},{{"id":"{second_id}","type":"{probe_type}","n":{{"type":"Property","value":[{}0]}}}}]"#,
        "0,".repeat(usize::try_from(budget)? - 1)
    );
    let refused = broker
        .send_unchecked(json_request_to(&broker, Method::POST, "entityOperations/create", &body)?)
        .await;
    expect_that!(
        &refused,
        problem(StatusCode::PAYLOAD_TOO_LARGE, request_entity_too_large())
            .with_detail_containing(&format!("more than the {budget} JSON values this broker accepts in one request"))
    );
    let absent = broker
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&second_id)
        .send()
        .await;
    expect_that!(&absent, answered(StatusCode::NOT_FOUND));
    Ok(())
}
