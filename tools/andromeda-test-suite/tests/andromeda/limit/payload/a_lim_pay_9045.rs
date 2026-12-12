//! A write carrying an inline Linked Entity, typed or held under a term that redefines `entity`, is refused naming the
//! member before anything is expanded.

use andromeda_test_suite::{
    answered_status::AnsweredStatus,
    broker,
    namespace::Namespace,
    partial_outcome::reported,
    problem::{answered, problem},
    written_json::ld_json_request_to,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::{BatchOperationResult, headers::Accept},
    model::{ErrorType, NgsiLdMediaType},
};

/// Pins: Create Entity and Batch Entity Creation of an Entity whose Relationship carries an inline `entity`, whose
/// `ListRelationship` carries an inline `entityList`, or whose Relationship holds an inline entity under a term its body
/// `@context` defines for `entity` typed `@id`, answer 400 `BadRequestData` naming the member (the batch reports the
/// entity with a 400) and create nothing
/// Clause: 4.5.3.2, 4.5.22.2, 5.6.1, 5.6.7
/// Recorded: the inline Linked Entity members are kept for responses; Andromeda refuses one in a write before the
/// JSON-LD processor expands the write, as the reading of the expanded write refuses it
#[gtest]
#[tokio::test]
async fn a_lim_pay_9045_a_write_carrying_an_inline_linked_entity_is_refused_naming_the_member() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let probe_type = namespace.entity_type("Probe")?;
    let target = namespace.urn("Target", "inline")?;
    let inline = format!(r#"{{"id":"{target}","type":"Target","p":{{"type":"Property","value":[1,2,3]}}}}"#);
    let unrelated = r#"[{"unrelated":"https://example.org/unrelated"}]"#;
    let redefining = r#"[{"heldEntity":{"@id":"https://uri.etsi.org/ngsi-ld/entity","@type":"@id"}}]"#;
    for (case, context, attribute, member) in [
        (
            "entity",
            unrelated,
            format!(r#"{{"type":"Relationship","object":"{target}","entity":{inline}}}"#),
            "'entity'",
        ),
        (
            "entityList",
            unrelated,
            format!(r#"{{"type":"ListRelationship","objectList":[{{"object":"{target}"}}],"entityList":[{inline}]}}"#),
            "'entityList'",
        ),
        (
            "held entity",
            redefining,
            format!(r#"{{"type":"Relationship","object":"{target}","heldEntity":{inline}}}"#),
            "'entity'",
        ),
    ] {
        let probe_id = namespace.urn("Probe", case.replace(' ', "-"))?;
        let body = format!(r#"{{"@context":{context},"id":"{probe_id}","type":"{probe_type}","r":{attribute}}}"#);
        let refused = broker.send_unchecked(ld_json_request_to(&broker, Method::POST, "entities", &body)?).await;
        expect_that!(
            &refused,
            problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail_containing(member),
            "create {case}"
        );
        let absent = broker
            .with_responses()
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .retrieve(&probe_id)
            .send()
            .await;
        expect_that!(&absent, answered(StatusCode::NOT_FOUND), "create {case}");

        let answer = broker
            .send_unchecked(ld_json_request_to(&broker, Method::POST, "entityOperations/create", &format!("[{body}]"))?)
            .await;
        expect_that!(answer.answered_status(), some(eq(StatusCode::MULTI_STATUS)), "batch {case}");
        let report: BatchOperationResult = reported(answer)?;
        expect_that!(report.success, is_empty(), "batch {case}");
        expect_that!(
            report.errors.iter().map(|failure| failure.error.status).collect::<Vec<_>>(),
            elements_are![some(eq(&400))],
            "batch {case}"
        );
    }
    Ok(())
}
