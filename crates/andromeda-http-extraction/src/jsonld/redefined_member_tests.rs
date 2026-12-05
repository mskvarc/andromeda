//! Bodies decoded straight into a resource with a member written under a term
//! that redefines a core term: each reads as the body written under the core
//! term with the value JSON-LD 1.1 expansion gives the member under its term,
//! or is refused with `BadRequestData` where that value is no value of the
//! core member (clause 5.5.7).

use crate::jsonld::{JsonLd, tests::with_content_length};
use andromeda_http_response::problem_response::ProblemResponse;
use andromeda_jsonld::{engine::processor::JsonLdEngine, user_context_admission::admit_user_context};
use andromeda_ngsi_ld_model::{query::body::Query, request_body::RequestBody, snapshot_input::SnapshotInput, subscription_request::SubscriptionRequest};
use andromeda_ngsi_ld_problem_details::error_type::NgsiLdErrorType;
use andromeda_ngsi_ld_request::body::entity_map::UpdateEntityMapBody;
use axum::{
    body::Body,
    extract::FromRequest,
    http::{Request, header::CONTENT_TYPE},
};
use serde_json::{Value, json};
use std::fmt::Debug;

/// The IRI of a core term.
fn core(term: &str) -> String {
    format!("https://uri.etsi.org/ngsi-ld/{term}")
}

/// `body`, written as an `application/ld+json` body under the inline user
/// `@context` `context`, read as a `T` once that context was admitted.
async fn read<T: RequestBody + Send + 'static>(context: &Value, body: &Value) -> Result<T, ProblemResponse> {
    let mut body = body.clone();
    body["@context"] = context.clone();
    let request = Request::builder()
        .uri("/ngsi-ld/v1/subscriptions")
        .header(CONTENT_TYPE, "application/ld+json")
        .body(Body::from(serde_json::to_vec(&body).expect("a serializable body")))
        .expect("request builds");
    let JsonLd { body, context } = JsonLd::<T>::from_request(with_content_length(request), &())
        .await
        .unwrap_or_else(|rejection| panic!("the body is admitted: {rejection:?}"));
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the offline engine builds");
    let context = admit_user_context(&engine, context).await.expect("the inline context is admitted");
    body.admitted(&context).await
}

/// Assert that `written`, under `context`, reads as `expected` under the Core
/// `@context` alone.
async fn assert_reads_as<T: RequestBody + Send + Debug + 'static>(context: &Value, written: &Value, expected: &Value) {
    let read_written = read::<T>(context, written)
        .await
        .unwrap_or_else(|refusal| panic!("{written} is read: {refusal:?}"));
    let read_expected = read::<T>(&json!({}), expected)
        .await
        .unwrap_or_else(|refusal| panic!("{expected} is read: {refusal:?}"));
    pretty_assertions::assert_eq!(format!("{read_written:?}"), format!("{read_expected:?}"), "{written}");
}

/// Assert that `written`, under `context`, is refused with `BadRequestData`
/// naming the core member `member`.
async fn assert_refused<T: RequestBody + Send + Debug + 'static>(context: &Value, written: &Value, member: &str) {
    let refusal = read::<T>(context, written).await.expect_err("the member is no value of its core member");
    pretty_assertions::assert_eq!(refusal.problem().error_type(), NgsiLdErrorType::BadRequestData, "{written}");
    assert!(refusal.problem().detail().contains(&format!("'{member}'")), "{}", refusal.problem().detail());
}

/// A Subscription body with `members` beside its type and notification.
fn subscription(members: &Value) -> Value {
    let mut body = json!({
        "type": "Subscription",
        "entities": [{"type": "Vehicle"}],
        "notification": {"endpoint": {"uri": "http://example.org/notify"}}
    });
    members.as_object().into_iter().flatten().for_each(|(name, value)| body[name] = value.clone());
    body
}

/// A term for `expiresAt` with `@set` and no type mapping redefines the
/// `DateTime`-typed core term; the processor reads the set of one away, and
/// the plain string is read as the date-time, as an entity's is.
#[tokio::test]
async fn a_set_of_one_date_time_under_an_untyped_set_term_reads_as_the_date_time() {
    let context = json!({"exp": {"@id": core("expiresAt"), "@container": "@set"}});
    assert_reads_as::<SubscriptionRequest>(
        &context,
        &subscription(&json!({"exp": ["2030-01-01T00:00:00Z"]})),
        &subscription(&json!({"expiresAt": "2030-01-01T00:00:00Z"})),
    )
    .await;
    assert_reads_as::<SubscriptionRequest>(
        &json!({"exp": core("expiresAt")}),
        &subscription(&json!({"exp": "2030-01-01T00:00:00Z"})),
        &subscription(&json!({"expiresAt": "2030-01-01T00:00:00Z"})),
    )
    .await;
}

/// `watchedAttributes` is typed `@vocab`: under a term without it the names
/// are string literals, which name no attribute.
#[tokio::test]
async fn watched_attributes_under_an_untyped_term_are_refused() {
    assert_refused::<SubscriptionRequest>(
        &json!({"wa": core("watchedAttributes")}),
        &subscription(&json!({"wa": ["speed"]})),
        "watchedAttributes",
    )
    .await;
}

/// An absolute IRI expands alike under `@id` and `@vocab`, so a term typed
/// `@id` reads it as written.
#[tokio::test]
async fn watched_attributes_naming_absolute_iris_under_a_term_typed_id_read_as_written() {
    assert_reads_as::<SubscriptionRequest>(
        &json!({"wa": {"@id": core("watchedAttributes"), "@type": "@id"}}),
        &subscription(&json!({"wa": ["https://example.org/speed"]})),
        &subscription(&json!({"watchedAttributes": ["https://example.org/speed"]})),
    )
    .await;
}

/// `datasetId` is typed `@id`; under a term typed `@vocab` a bare name is
/// expanded against the vocabulary, and the IRI it gives is the identifier.
#[tokio::test]
async fn a_dataset_id_under_a_term_typed_vocab_reads_as_its_vocabulary_iri() {
    assert_reads_as::<SubscriptionRequest>(
        &json!({"ds": {"@id": core("datasetId"), "@type": "@vocab"}}),
        &subscription(&json!({"ds": ["x"]})),
        &subscription(&json!({"datasetId": ["https://uri.etsi.org/ngsi-ld/default-context/x"]})),
    )
    .await;
}

/// A type mapping changes nothing for an object, so `notification` under a
/// term typed `@id` reads as written; a member inside it written under a term
/// that redefines its own core term is read in its turn, and refused here.
#[tokio::test]
async fn a_notification_under_a_typed_term_reads_as_written_and_its_own_members_in_turn() {
    let context = json!({"notif": {"@id": core("notification"), "@type": "@id"}, "named": core("attributes")});
    let notification = json!({"format": "keyValues", "endpoint": {"uri": "http://example.org/notify"}});
    assert_reads_as::<SubscriptionRequest>(
        &context,
        &json!({"type": "Subscription", "entities": [{"type": "Vehicle"}], "notif": notification}),
        &json!({"type": "Subscription", "entities": [{"type": "Vehicle"}], "notification": notification}),
    )
    .await;
    assert_refused::<SubscriptionRequest>(
        &context,
        &json!({"type": "Subscription", "entities": [{"type": "Vehicle"}], "notif": {"named": ["speed"], "endpoint": {"uri": "http://example.org/notify"}}}),
        "attributes",
    )
    .await;
}

/// A term typed `@json` reads the `q` string as one JSON literal, which is no
/// query.
#[tokio::test]
async fn a_query_under_a_term_typed_json_is_refused() {
    assert_refused::<SubscriptionRequest>(
        &json!({"filter": {"@id": core("q"), "@type": "@json"}}),
        &subscription(&json!({"filter": "speed>5"})),
        "q",
    )
    .await;
}

/// `coordinates` is a `@list`; under a term without it the positions are a
/// set, which no geometry holds.
#[tokio::test]
async fn geo_query_coordinates_under_a_term_without_a_list_are_refused() {
    assert_refused::<Query>(
        &json!({"coords": "https://purl.org/geojson/vocab#coordinates"}),
        &json!({"type": "Query", "geoQ": {"geometry": "Point", "coords": [1.5, 2.5], "georel": "near;maxDistance==10"}}),
        "coordinates",
    )
    .await;
}

/// `attrs` is untyped: under a term typed `@vocab` its names become node
/// references, which are no plain values.
#[tokio::test]
async fn query_attributes_under_a_term_typed_vocab_are_refused() {
    assert_refused::<Query>(
        &json!({"as": {"@id": core("attrs"), "@type": "@vocab"}}),
        &json!({"type": "Query", "as": ["speed"]}),
        "attrs",
    )
    .await;
}

/// An index map of `@none` holds its value with no index, so a Snapshot
/// lifetime written under an `@index` term reads as the value.
#[tokio::test]
async fn a_snapshot_lifetime_under_an_index_term_keyed_none_reads_as_its_value() {
    assert_reads_as::<SnapshotInput>(
        &json!({"life": {"@id": core("snapshotLifetime"), "@container": "@index"}}),
        &json!({"type": "Snapshot", "life": {"@none": "PT1H"}}),
        &json!({"type": "Snapshot", "snapshotLifetime": "PT1H"}),
    )
    .await;
}

/// An `EntityMap` update is read "according to the @context" (clause 5.5.4)
/// like every other body, so its `expiresAt` under a term redefining it reads
/// as the processor expands it.
#[tokio::test]
async fn an_entity_map_expiry_under_an_untyped_set_term_reads_as_the_date_time() {
    assert_reads_as::<UpdateEntityMapBody>(
        &json!({"exp": {"@id": core("expiresAt"), "@container": "@set"}}),
        &json!({"exp": ["2030-01-01T00:00:00Z"]}),
        &json!({"expiresAt": "2030-01-01T00:00:00Z"}),
    )
    .await;
}
