//! A batch body over the request value budget is 413 whatever its shape.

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

/// Pins: Batch Entity Creation of a body over the request value budget whose first item is `null`, and of a body over
/// the budget that is one Entity rather than an array, each answer 413 `RequestEntityTooLarge` naming the budget, and
/// no Entity of either exists
/// Clause: 6.3.2, 5.6.7.3, 5.6.7.4
/// Recorded: ETSI GS CIM 009 sets no size for a request; Andromeda budgets the JSON values of a request (4,000,000),
/// the stack running the defaults, and judges the budget over the whole body before its shape
#[gtest]
#[tokio::test]
async fn a_lim_pay_9049_a_batch_body_over_the_request_value_budget_is_413_whatever_its_shape() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let budget = SuiteConfig::get()?.budget(Budget::RequestValue)?;
    let probe_type = namespace.entity_type("Probe")?;
    let numbers = "0,".repeat(usize::try_from(budget)? - 1);
    // The size of the body is the subject, so it is sent as text rather than built as a value of the model.
    let entity = |id: &str| format!(r#"{{"id":"{id}","type":"{probe_type}","n":{{"type":"Property","value":[{numbers}0]}}}}"#);
    let after_null_id = namespace.urn("Probe", "after-null")?;
    let object_id = namespace.urn("Probe", "object-body")?;
    for (case, body, probe_id) in [
        ("a null first item", format!("[null,{}]", entity(&after_null_id.to_string())), &after_null_id),
        ("an object body", entity(&object_id.to_string()), &object_id),
    ] {
        let refused = broker
            .send_unchecked(json_request_to(&broker, Method::POST, "entityOperations/create", &body)?)
            .await;
        expect_that!(
            &refused,
            problem(StatusCode::PAYLOAD_TOO_LARGE, request_entity_too_large())
                .with_detail_containing(&format!("more than the {budget} JSON values this broker accepts in one request")),
            "{case}"
        );
        let absent = broker
            .with_responses()
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .retrieve(probe_id)
            .send()
            .await;
        expect_that!(&absent, answered(StatusCode::NOT_FOUND), "{case}");
    }
    Ok(())
}
