//! A `@base` in a user `@context` has no effect (an NGSI-LD document has no
//! base IRI), so the request a client wrote under one is read, or refused, as
//! the same request is without it, and a refusal is rendered as the client
//! sees it.

use crate::jsonld::{JsonLd, tests::with_content_length};
use andromeda_failure_classification::jsonld_failure::classify_jsonld_error;
use andromeda_http_response::problem_response::ProblemResponse;
use andromeda_json_literal::piece::JsonKind;
use andromeda_jsonld::{
    context_fault::{ContextFault, FaultyContext},
    engine::processor::JsonLdEngine,
    error::JsonLdError,
    loader::error::InvalidContextDocument,
    user_context_admission::admit_user_context,
};
use andromeda_ngsi_ld_model::entity::Entity;
use andromeda_ngsi_ld_problem_details::error_type::NgsiLdErrorType;
use andromeda_ngsi_ld_vocabulary::NGSI_LD_CORE_CONTEXT_URL;
use axum::{
    body::Body,
    extract::FromRequest,
    http::{
        Request,
        Uri,
        header::{CONTENT_TYPE, LINK},
    },
};
use serde_json::{Value, json};
use wiremock::{
    Mock,
    MockServer,
    ResponseTemplate,
    matchers::{method, path},
};

/// The definition a body names, and a referenced document holds, beside the
/// core context: a `@base` beside a document-relative `@vocab` that maps
/// `speed` to `fast`.
fn vocab_definition() -> Value {
    json!({"@base": "https://test.andromeda/ns/", "@vocab": "", "speed": "fast"})
}

/// The engine a Create Entity request is admitted by, which reads only the
/// contexts the broker embeds.
fn offline_engine() -> JsonLdEngine {
    JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds")
}

/// The engine a Create Entity request is admitted by, which also downloads
/// the contexts a request names by URL.
fn downloading_engine() -> JsonLdEngine {
    JsonLdEngine::builder().allow_remote(true).build().expect("the engine builds")
}

/// A Create Entity request carrying `body` as `content_type`, with a context
/// `Link` naming `link` when one is given.
fn create_entity(content_type: &str, body: String, link: Option<&str>) -> Request<Body> {
    let request = Request::builder().uri("/ngsi-ld/v1/entities").header(CONTENT_TYPE, content_type);
    let request = match link {
        Some(url) => request.header(
            LINK,
            format!(r#"<{url}>; rel="http://www.w3.org/ns/json-ld#context"; type="application/ld+json""#),
        ),
        None => request,
    };
    with_content_length(request.body(Body::from(body)).expect("the request builds"))
}

/// A Create Entity body for one Vehicle, carrying `context` as its
/// `@context` member when one is given.
fn vehicle(context: Option<Value>) -> String {
    let mut body = json!({"id": "urn:ngsi-ld:Vehicle:base-1", "type": "Vehicle"});
    if let Some(context) = context {
        body["@context"] = context;
    }
    body.to_string()
}

/// The refusal admitting the context `request` names ends in.
async fn admission_refusal(engine: &JsonLdEngine, request: Request<Body>) -> JsonLdError {
    let JsonLd { context, .. } = JsonLd::<Entity>::from_request(request, &()).await.expect("the request is extracted");
    admit_user_context(engine, context).await.expect_err("the context is refused")
}

/// The detail a client is answered with for `error`, which is `BadRequestData`.
fn rendered_detail(error: &JsonLdError) -> String {
    let response = ProblemResponse::classified(classify_jsonld_error(error), Uri::from_static("/ngsi-ld/v1/entities"));
    pretty_assertions::assert_eq!(response.problem().error_type(), NgsiLdErrorType::BadRequestData, "{error}");
    response.problem().detail().to_owned()
}

/// A key spelled with an escape is the key it spells, so a body `@context`
/// whose `@base` key is written with a JSON escape, as `\u0040base`, loses it
/// as a key written plainly does, from the value its documents are processed
/// under.
#[tokio::test]
async fn an_escaped_base_key_is_left_out_of_the_processed_context() {
    let backslash = char::from(0x5C_u8);
    let core = NGSI_LD_CORE_CONTEXT_URL.as_str();
    let body = format!(
        r#"{{"@context":[{{"{backslash}u0040base":"https://test.andromeda/ns/","speed":"https://example.org/speed"}},"{core}"],"id":"urn:ngsi-ld:Vehicle:base-1","type":"Vehicle"}}"#
    );
    let JsonLd { context, .. } = JsonLd::<Entity>::from_request(create_entity("application/ld+json", body, None), &())
        .await
        .expect("the request is extracted");
    let admitted = admit_user_context(&offline_engine(), context).await.expect("the context is admitted");

    let processed: Value = serde_json::from_str(admitted.resolved_context().text()).expect("the processed context is JSON");
    pretty_assertions::assert_eq!(processed, json!([{"speed": "https://example.org/speed"}, core]));
}

/// JSON-LD 1.1 section 9.15: a `@base` is an IRI reference or `null`, so a
/// body `@context` whose `@base` is `true` is no valid context, and Create
/// Entity is refused with `BadRequestData` (clause 5.5.6) naming the member.
#[tokio::test]
async fn create_entity_under_a_body_base_of_true_is_refused_naming_the_member() {
    let request = create_entity(
        "application/ld+json",
        vehicle(Some(json!([{"@base": true}, NGSI_LD_CORE_CONTEXT_URL.as_str()]))),
        None,
    );
    let error = admission_refusal(&offline_engine(), request).await;

    assert!(
        matches!(
            &error,
            JsonLdError::ContextUnprocessable {
                context: FaultyContext::Unnamed,
                fault: ContextFault::MemberKind { member, found: JsonKind::Boolean, .. },
            } if member.to_string() == "@base"
        ),
        "{error:?}"
    );
    pretty_assertions::assert_eq!(rendered_detail(&error), error.to_string());
}

/// A body `@base` has no effect, so a document-relative `@vocab` beside it
/// resolves against no base, and a term it maps is no IRI (JSON-LD 1.1 API,
/// Create Term Definition): Create Entity is refused with `BadRequestData`
/// naming the term, for the definition written in the body and for the same
/// definition in a document a `Link` header names, alike.
#[tokio::test]
async fn create_entity_under_a_relative_vocab_beside_a_base_is_refused_alike_in_the_body_and_by_reference() {
    let origin = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/vocab.jsonld"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(json!({"@context": vocab_definition()}).to_string(), "application/ld+json"))
        .mount(&origin)
        .await;
    let url = format!("{}/vocab.jsonld", origin.uri());
    let engine = downloading_engine();

    let in_body = admission_refusal(
        &engine,
        create_entity(
            "application/ld+json",
            vehicle(Some(json!([vocab_definition(), NGSI_LD_CORE_CONTEXT_URL.as_str()]))),
            None,
        ),
    )
    .await;
    let by_reference = admission_refusal(&engine, create_entity("application/json", vehicle(None), Some(&url))).await;

    let JsonLdError::ContextUnprocessable {
        context: FaultyContext::Unnamed,
        fault: body_fault @ ContextFault::TermDefinition { .. },
    } = &in_body
    else {
        panic!("the body context is refused as one that does not process: {in_body:?}");
    };
    let JsonLdError::ContextInvalid {
        url: refused,
        source: InvalidContextDocument::InvalidContext(reference_fault @ ContextFault::TermDefinition { .. }),
    } = &by_reference
    else {
        panic!("the referenced document is refused as no valid context: {by_reference:?}");
    };
    pretty_assertions::assert_eq!(refused.as_str(), url);
    pretty_assertions::assert_eq!(body_fault.to_string(), reference_fault.to_string());
    pretty_assertions::assert_eq!(rendered_detail(&in_body), in_body.to_string());
    pretty_assertions::assert_eq!(rendered_detail(&by_reference), by_reference.to_string());
}
