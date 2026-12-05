//! A Context Source Registration body with a member written under a term that
//! redefines a core term reads as the body written under the core term with
//! the value JSON-LD 1.1 expansion gives the member under its term, or is
//! refused with `BadRequestData` naming the core member (clause 5.5.7).

use andromeda_http_extraction::jsonld::JsonLd;
use andromeda_http_response::problem_response::ProblemResponse;
use andromeda_jsonld::{engine::processor::JsonLdEngine, user_context_admission::admit_user_context};
use andromeda_ngsi_ld_problem_details::error_type::NgsiLdErrorType;
use andromeda_registration::registration_body::RegistrationBody;
use axum::{
    body::Body,
    extract::FromRequest,
    http::{
        Request,
        header::{CONTENT_LENGTH, CONTENT_TYPE},
    },
};

/// The members every registration below carries beside the one under test.
const REGISTRATION: &str = r#""type": "ContextSourceRegistration", "endpoint": "https://source.example.org""#;

/// The `information` member every registration below carries unless the test
/// writes its own.
const INFORMATION: &str = r#""information": [{"entities": [{"type": "Vehicle"}]}]"#;

/// The registration holding `members` beside [`REGISTRATION`], written as an
/// `application/ld+json` body under the inline user `@context` `context` and
/// read once that context was admitted.
async fn read(context: &str, members: &str) -> Result<RegistrationBody, ProblemResponse> {
    let body = format!(r#"{{"@context": {context}, {REGISTRATION}, {members}}}"#);
    let request = Request::builder()
        .uri("/ngsi-ld/v1/csourceRegistrations")
        .header(CONTENT_TYPE, "application/ld+json")
        .header(CONTENT_LENGTH, body.len())
        .body(Body::from(body))
        .expect("the request builds");
    let JsonLd { body, context } = JsonLd::<RegistrationBody>::from_request(request, &())
        .await
        .unwrap_or_else(|rejection| panic!("the request is extracted: {rejection:?}"));
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds");
    let context = admit_user_context(&engine, context).await.expect("the context is admitted");
    body.admitted(&context).await
}

/// Assert that `members` under `context` read as `expected` under the Core
/// `@context` alone.
async fn assert_reads_as(context: &str, members: &str, expected: &str) {
    let written = read(context, members).await.unwrap_or_else(|refusal| panic!("{members} is read: {refusal:?}"));
    let core = read("{}", expected).await.unwrap_or_else(|refusal| panic!("{expected} is read: {refusal:?}"));
    pretty_assertions::assert_eq!(format!("{written:?}"), format!("{core:?}"), "{members}");
}

/// Assert that `members` under `context` are refused with `BadRequestData`
/// naming the core member `member`.
async fn assert_refused(context: &str, members: &str, member: &str) {
    let refusal = read(context, members).await.expect_err("the member is no value of its core member");
    pretty_assertions::assert_eq!(refusal.problem().error_type(), NgsiLdErrorType::BadRequestData, "{members}");
    assert!(refusal.problem().detail().contains(&format!("'{member}'")), "{}", refusal.problem().detail());
}

/// A term for `expiresAt` with `@set` and no type mapping redefines the
/// `DateTime`-typed core term: the processor reads the set of one away and the
/// string is read as the date-time.
#[tokio::test]
async fn a_set_of_one_expiry_under_an_untyped_set_term_reads_as_the_date_time() {
    assert_reads_as(
        r#"{"exp": {"@id": "https://uri.etsi.org/ngsi-ld/expiresAt", "@container": "@set"}}"#,
        &format!(r#"{INFORMATION}, "exp": ["2030-01-01T00:00:00Z"]"#),
        &format!(r#"{INFORMATION}, "expiresAt": "2030-01-01T00:00:00Z""#),
    )
    .await;
}

/// `propertyNames` is typed `@vocab`: under a term without it the names are
/// string literals, which name no attribute.
#[tokio::test]
async fn property_names_under_an_untyped_term_are_refused() {
    assert_refused(
        r#"{"props": "https://uri.etsi.org/ngsi-ld/propertyNames"}"#,
        r#""information": [{"props": ["speed"]}]"#,
        "propertyNames",
    )
    .await;
}

/// A geometry's `coordinates` is a `@list`: under a term without it the
/// positions are a set, which no geometry holds.
#[tokio::test]
async fn geometry_coordinates_under_a_term_without_a_list_are_refused() {
    assert_refused(
        r#"{"coords": "https://purl.org/geojson/vocab#coordinates"}"#,
        &format!(r#"{INFORMATION}, "location": {{"type": "Point", "coords": [13.4, 52.5]}}"#),
        "coordinates",
    )
    .await;
}
