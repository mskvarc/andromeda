//! A batch whose entity nests past the request reader is refused whole.

use andromeda_test_suite::{
    answered_status::AnsweredStatus,
    broker,
    identity_matcher::has_id,
    namespace::Namespace,
    nesting::object_chain_text,
    partial_outcome::reported,
    problem::{answered, problem},
    report_matcher::batch_error,
    written_json::json_request_to,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::{BatchOperationResult, headers::Accept},
    model::{ErrorType, NgsiLdMediaType},
};

/// Pins: Batch Entity Creation of an Entity whose p value nests 125 objects beside a small Entity answers 400
/// `InvalidRequest` and creates neither; with 124 objects it answers 207, the first alone in errors as
/// `BadRequestData` naming p and the 32-level limit, and the second created
/// Clause: 5.5.4, 5.6.7.4
/// Recorded: the request reader takes 127 nested containers counted from the root of the body, so the array around
/// the entities of a batch is one of them, and a body nesting deeper is no JSON document the broker reads
#[gtest]
#[tokio::test]
async fn a_lim_dep_9016_a_batch_whose_entity_nests_past_the_request_reader_is_refused_whole() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let probe_type = namespace.entity_type("NestingProbe")?;
    // The depth of the body is the subject, so it is sent as text rather than built as a value of the model.
    let body = |deep_id: &str, small_id: &str, objects: usize| {
        format!(
            r#"[{{"id":"{deep_id}","type":"{probe_type}","p":{{"type":"Property","value":{}}}}},{{"id":"{small_id}","type":"{probe_type}","n":{{"type":"Property","value":1}}}}]"#,
            object_chain_text(objects, "leaf")
        )
    };
    let refused_deep_id = namespace.urn("NestingProbe", "reader-deep")?;
    let refused_small_id = namespace.urn("NestingProbe", "reader-small")?;
    let refused = broker
        .send_unchecked(json_request_to(
            &broker,
            Method::POST,
            "entityOperations/create",
            &body(&refused_deep_id.to_string(), &refused_small_id.to_string(), 125),
        )?)
        .await;
    expect_that!(&refused, problem(StatusCode::BAD_REQUEST, ErrorType::InvalidRequest));
    for absent_id in [&refused_deep_id, &refused_small_id] {
        let absent = broker
            .with_responses()
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .retrieve(absent_id)
            .send()
            .await;
        expect_that!(&absent, answered(StatusCode::NOT_FOUND), "{absent_id}");
    }
    let model_deep_id = namespace.urn("NestingProbe", "model-deep")?;
    let model_small_id = namespace.urn("NestingProbe", "model-small")?;
    let answer = broker
        .send_unchecked(json_request_to(
            &broker,
            Method::POST,
            "entityOperations/create",
            &body(&model_deep_id.to_string(), &model_small_id.to_string(), 124),
        )?)
        .await;
    expect_that!(answer.answered_status(), some(eq(StatusCode::MULTI_STATUS)));
    let report: BatchOperationResult = reported(answer)?;
    expect_that!(&report.success, elements_are![eq(&model_small_id)]);
    expect_that!(
        &report.errors,
        elements_are![
            batch_error()
                .entity(&model_deep_id)
                .problem(ErrorType::BadRequestData)
                .with_detail_containing("'https://uri.etsi.org/ngsi-ld/default-context/p'")
                .with_detail_containing("32 levels")
        ]
    );
    let small = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&model_small_id)
        .send()
        .await?;
    expect_that!(small.body(), has_id(&model_small_id));
    let absent = broker
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&model_deep_id)
        .send()
        .await;
    expect_that!(&absent, answered(StatusCode::NOT_FOUND));
    Ok(())
}
