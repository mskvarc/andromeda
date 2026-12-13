//! Bodies decoded straight into a resource with a member written under a term
//! that redefines a core term: each reads as the body written under the core
//! term with the value JSON-LD 1.1 expansion gives the member under its term,
//! or is refused with `BadRequestData` where that value is no value of the
//! core member (clause 5.5.7).

use crate::{
    admitted_payload::AdmittedPayload,
    blocking_decode::BlockingDecodePolicy,
    jsonld::{JsonLd, read_request_body, tests::with_content_length},
    request_decode_bounds::RequestDecodeBounds,
    submitted_body::{HELD_MEMBER_WORK_LENGTHS, SubmittedBody},
};
use andromeda_failure_classification::classified_report::ClassifiedReport;
use andromeda_http_response::problem_response::ProblemResponse;
use andromeda_jsonld::{
    engine::processor::JsonLdEngine,
    user_context_admission::{AdmittedContext, admit_user_context},
};
use andromeda_ngsi_ld_expansion::{held_member_readings::READ_BODY_LENGTHS, held_member_refusal::HeldMemberRefusal};
use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
use andromeda_ngsi_ld_model::{
    query::body::Query,
    request_body::{HeldMembers, RequestBody},
    snapshot_clone::SnapshotCloneInput,
    snapshot_input::SnapshotInput,
    snapshot_patch::SnapshotPatch,
    subscription_request::SubscriptionRequest,
};
use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
use andromeda_ngsi_ld_problem_details::error_type::NgsiLdErrorType;
use andromeda_ngsi_ld_representation::{aliased_deserializer::AliasedDeserializer, redefining_term::RedefiningTerm};
use andromeda_ngsi_ld_request::body::entity_map::UpdateEntityMapBody;
use axum::{
    body::{Body, Bytes},
    extract::FromRequest,
    http::{Request, Uri, header::CONTENT_TYPE},
};
use serde::Deserialize;
use sonic_rs::{Deserializer, JsonContainerTrait, Value, json};
use std::{
    fmt::Debug,
    num::NonZeroUsize,
    sync::{
        Arc,
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
    thread::{self, ThreadId},
};

/// The IRI of a core term.
fn core(term: &str) -> String {
    format!("https://uri.etsi.org/ngsi-ld/{term}")
}

/// `body` under the inline user `@context` `context`, written as the text of
/// an `application/ld+json` body, its members in the order of their names.
fn written(context: &Value, body: &Value) -> Vec<u8> {
    let mut body = body.clone();
    body["@context"] = context.clone();
    sonic_rs::to_vec(&body).expect("a serializable body")
}

/// The context the `application/ld+json` body `text` carries, admitted by an
/// engine that loads nothing remote.
async fn admitted_context<T: RequestBody + Send + 'static>(text: &[u8]) -> AdmittedContext {
    let request = Request::builder()
        .uri("/ngsi-ld/v1/subscriptions")
        .header(CONTENT_TYPE, "application/ld+json")
        .body(Body::from(text.to_vec()))
        .expect("request builds");
    let JsonLd { body: _, context } = JsonLd::<T>::from_request(with_content_length(request), &())
        .await
        .unwrap_or_else(|rejection| panic!("the body is admitted: {rejection:?}"));
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the offline engine builds");
    admit_user_context(&engine, context).await.expect("the inline context is admitted")
}

/// The `application/ld+json` body `text` read as a `T` once the context it
/// carries was admitted, and how many times it was decoded on the way.
async fn read_text<T: RequestBody + Send + 'static>(text: Vec<u8>) -> (Result<T, ProblemResponse>, usize) {
    read_text_within::<T>(text, None).await
}

/// The `application/ld+json` body `text` read as a `T` within
/// `decode_bounds` once the context it carries was admitted, and how many
/// times it was decoded on the way.
async fn read_text_within<T: RequestBody + Send + 'static>(text: Vec<u8>, decode_bounds: Option<RequestDecodeBounds>) -> (Result<T, ProblemResponse>, usize) {
    let context = admitted_context::<T>(&text).await;
    let decodings = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&decodings);
    let body = SubmittedBody::new(
        AdmittedPayload::admit(Bytes::from(text)).expect("an admitted body"),
        Uri::from_static("/ngsi-ld/v1/subscriptions"),
        None,
        decode_bounds,
        T::HELD_MEMBERS,
        move |text, reading, uri| {
            counted.fetch_add(1, Ordering::SeqCst);
            read_request_body::<T>(text, reading, uri, decode_bounds)
        },
    );
    let read = body.admitted(&context).await;
    (read, decodings.load(Ordering::SeqCst))
}

/// `body`, written as an `application/ld+json` body under the inline user
/// `@context` `context`, read as a `T` once that context was admitted, and
/// how many times its text was decoded on the way.
async fn read_counted<T: RequestBody + Send + 'static>(context: &Value, body: &Value) -> (Result<T, ProblemResponse>, usize) {
    read_text::<T>(written(context, body)).await
}

/// `body`, written as an `application/ld+json` body under the inline user
/// `@context` `context`, read as a `T` once that context was admitted.
async fn read<T: RequestBody + Send + 'static>(context: &Value, body: &Value) -> Result<T, ProblemResponse> {
    read_counted::<T>(context, body).await.0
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

/// The `receiverInfo` entries of a Snapshot, each holding its `value` under a
/// term typed with a datatype.
fn receiver_info(entries: usize, value: &str) -> Value {
    Value::from((0..entries).map(|index| json!({"key": "k", (value): index.to_string()})).collect::<Vec<_>>())
}

/// Clause 5.2.22 makes the `value` of a `receiverInfo` entry a String: under
/// a term typed with a datatype each is read as the plain string. Every entry
/// lacks its required `value` until the member is read, yet thousands of them
/// are read in one decoding of the body, since the members are found and read
/// before it.
#[tokio::test]
async fn thousands_of_held_members_in_one_array_are_read_in_one_decoding() {
    const ENTRIES: usize = 4000;
    let context = json!({"v": {"@id": core("hasValue"), "@type": "https://example.org/T"}});
    let (held, decodings) = read_counted::<SnapshotInput>(&context, &json!({"type": "Snapshot", "receiverInfo": receiver_info(ENTRIES, "v")})).await;
    let expected = read::<SnapshotInput>(&json!({}), &json!({"type": "Snapshot", "receiverInfo": receiver_info(ENTRIES, "value")}))
        .await
        .expect("the entries are read under the core terms");
    pretty_assertions::assert_eq!(format!("{:?}", held.expect("the entries are read")), format!("{expected:?}"));
    pretty_assertions::assert_eq!(decodings, 1);
}

/// Clause 5.16.4.4 reads a Snapshot Fragment under clauses 5.5.4 and 5.5.7: a
/// faithful term for a core term is the core member, a term redefining one is
/// read as the processor expands it, and one expanding to no value of the core
/// member is refused naming it.
#[tokio::test]
async fn a_snapshot_fragment_reads_its_members_under_the_terms_of_its_context() {
    assert_reads_as::<SnapshotPatch>(
        &json!({"life": core("snapshotLifetime")}),
        &json!({"life": "PT2H"}),
        &json!({"snapshotLifetime": "PT2H"}),
    )
    .await;
    assert_reads_as::<SnapshotPatch>(
        &json!({"v": {"@id": core("hasValue"), "@type": "https://example.org/T"}}),
        &json!({"receiverInfo": receiver_info(3, "v")}),
        &json!({"receiverInfo": receiver_info(3, "value")}),
    )
    .await;
    assert_refused::<SnapshotPatch>(
        &json!({"prio": {"@id": core("snapshotPriority"), "@type": "@json"}}),
        &json!({"prio": 5}),
        "snapshotPriority",
    )
    .await;
}

/// Clause 5.16.2.3 takes a JSON-LD document conforming to the Snapshot data
/// type, read under clauses 5.5.4 and 5.5.7 as a created Snapshot is.
#[tokio::test]
async fn a_snapshot_clone_reads_its_members_under_the_terms_of_its_context() {
    assert_reads_as::<SnapshotCloneInput>(
        &json!({"life": core("snapshotLifetime")}),
        &json!({"type": "Snapshot", "life": "PT2H"}),
        &json!({"type": "Snapshot", "snapshotLifetime": "PT2H"}),
    )
    .await;
    assert_reads_as::<SnapshotCloneInput>(
        &json!({"v": {"@id": core("hasValue"), "@type": "https://example.org/T"}}),
        &json!({"type": "Snapshot", "receiverInfo": receiver_info(3, "v")}),
        &json!({"type": "Snapshot", "receiverInfo": receiver_info(3, "value")}),
    )
    .await;
    assert_refused::<SnapshotCloneInput>(
        &json!({"prio": {"@id": core("snapshotPriority"), "@type": "@json"}}),
        &json!({"type": "Snapshot", "prio": 5}),
        "snapshotPriority",
    )
    .await;
}

/// The refusal of a body is that of the first member its decoding fails at:
/// a member under a redefining term that decoding never reached is not
/// answered for, though the decoding retracing the failure reads the members
/// in the order of their names, `aa` first.
#[tokio::test]
async fn a_body_failing_before_a_held_member_is_refused_at_the_member_it_failed_at() {
    let text = format!(
        r#"{{"@context": {{"aa": "{}"}}, "type": "Subscription", "entities": 5, "aa": ["speed"]}}"#,
        core("watchedAttributes")
    );
    let (read, _) = read_text::<SubscriptionRequest>(text.into_bytes()).await;
    let refusal = read.expect_err("the entities are no array");
    pretty_assertions::assert_eq!(refusal.problem().error_type(), NgsiLdErrorType::BadRequestData);
    assert!(refusal.problem().detail().contains("'entities'"), "{}", refusal.problem().detail());
}

/// A member read as another value that the core member then refuses is named
/// by the core member, as the same value written under the core term is.
#[tokio::test]
async fn a_held_value_the_core_member_refuses_is_refused_naming_the_core_member() {
    assert_refused::<SubscriptionRequest>(&json!({"exp": core("expiresAt")}), &subscription(&json!({"exp": "tomorrow"})), "expiresAt").await;
    assert_refused::<SnapshotInput>(
        &json!({"v": {"@id": core("hasValue"), "@type": "https://example.org/T"}}),
        &json!({"type": "Snapshot", "receiverInfo": [{"key": "k", "v": "a"}, {"key": "k", "v": 5}]}),
        "receiverInfo[1].value",
    )
    .await;
}

/// A faithful `@set` term has its array of one read as the element, and a
/// refusal of the element names the core member.
#[tokio::test]
async fn an_element_of_a_faithful_set_term_the_core_member_refuses_is_refused_naming_the_core_member() {
    assert_refused::<SubscriptionRequest>(
        &json!({"exps": {"@id": core("expiresAt"), "@type": core("DateTime"), "@container": "@set"}}),
        &subscription(&json!({"exps": ["tomorrow"]})),
        "expiresAt",
    )
    .await;
}

/// JSON-LD 1.1 API Expansion Algorithm step 13.8.3.7 adds no `@index` to a
/// value under `@none`, so an index map of `@none` holding the notification
/// expands to exactly the notification node and reads as it.
#[tokio::test]
async fn a_notification_under_an_index_term_keyed_none_reads_as_the_notification() {
    let endpoint = json!({"endpoint": {"uri": "http://example.org/notify"}});
    assert_reads_as::<SubscriptionRequest>(
        &json!({"notif": {"@id": core("notification"), "@container": "@index"}}),
        &json!({"type": "Subscription", "entities": [{"type": "Vehicle"}], "notif": {"@none": endpoint}}),
        &json!({"type": "Subscription", "entities": [{"type": "Vehicle"}], "notification": endpoint}),
    )
    .await;
}

/// The context of the members nested in one another below: `notification`
/// and `receiverInfo` under terms typed `@id`, which changes nothing for an
/// object, and `value` under a term typed with a datatype.
fn nesting_context(notification: &Value) -> Value {
    json!({
        "notif": notification,
        "ri": {"@id": core("receiverInfo"), "@type": "@id"},
        "v": {"@id": core("hasValue"), "@type": "https://example.org/T"}
    })
}

/// The notification the nested members are written in, its own members
/// spaced and its names escaped as a client may write them.
const SPACED_NOTIFICATION: &str = r#"{ "endpoint" : { "uri" : "http://example.org/notify" , "ri" : [ { "key" : "k" , "v" : "x" } ] } }"#;

/// The Subscription `notif` written as `notification` under `context`, in the
/// text a client wrote.
fn nesting_body(context: &Value, notification: &str) -> Vec<u8> {
    format!(r#"{{"@context": {context}, "type": "Subscription", "entities": [{{"type": "Vehicle"}}], "notif": {notification}}}"#).into_bytes()
}

/// The Subscription the nested members read as, written under the Core
/// `@context` alone.
async fn nesting_expected() -> String {
    let expected = json!({
        "type": "Subscription",
        "entities": [{"type": "Vehicle"}],
        "notification": {"endpoint": {"uri": "http://example.org/notify", "receiverInfo": [{"key": "k", "value": "x"}]}}
    });
    format!(
        "{:?}",
        read::<SubscriptionRequest>(&json!({}), &expected).await.expect("the Subscription is read")
    )
}

/// The decoding meets a member inside a value read as written in the text the
/// client wrote, and the reading before it found that member in the canonical
/// text of the value: both write the same canonical text of the member, so its
/// reading is found however it is spaced and spelled.
#[tokio::test]
async fn a_member_inside_a_value_read_as_written_is_read_whatever_its_spelling() {
    let context = nesting_context(&json!({"@id": core("notification"), "@type": "@id"}));
    let (read, _) = read_text::<SubscriptionRequest>(nesting_body(&context, SPACED_NOTIFICATION)).await;
    pretty_assertions::assert_eq!(format!("{:?}", read.expect("the nested members are read")), nesting_expected().await);
}

/// A faithful `@set` term has its array of one delivered as the element, and
/// the members inside the element are found and met alike.
#[tokio::test]
async fn a_member_inside_the_element_of_a_set_term_read_as_written_is_read_whatever_its_spelling() {
    let context = nesting_context(&json!({"@id": core("notification"), "@type": "@id", "@container": "@set"}));
    let (read, _) = read_text::<SubscriptionRequest>(nesting_body(&context, &format!("[ {SPACED_NOTIFICATION} ]"))).await;
    pretty_assertions::assert_eq!(format!("{:?}", read.expect("the nested members are read")), nesting_expected().await);
}

/// An index map keyed `@none` is delivered as its value, and the members
/// inside that value are found and met alike.
#[tokio::test]
async fn a_member_inside_the_value_of_an_index_map_is_read_whatever_its_spelling() {
    let context = nesting_context(&json!({"@id": core("notification"), "@container": "@index"}));
    let (read, _) = read_text::<SubscriptionRequest>(nesting_body(&context, &format!(r#"{{ "@none" : {SPACED_NOTIFICATION} }}"#))).await;
    pretty_assertions::assert_eq!(format!("{:?}", read.expect("the nested members are read")), nesting_expected().await);
}

/// A notification that holds a notification, as deep as it is written.
#[derive(Debug, Deserialize)]
struct NestedNotification {
    /// The notification it holds.
    #[serde(default)]
    notification: Option<Box<NestedNotification>>,
    /// Values beside it.
    #[serde(default)]
    pad: Vec<u32>,
}

impl NestedNotification {
    /// How many values it and the notifications it holds carry.
    fn values(&self) -> usize {
        self.pad.len() + self.notification.as_deref().map_or(0, NestedNotification::values)
    }
}

/// Every member nested in another is read again with the one around it, so
/// the first member past the values the body's length lets be read is not
/// read, and the decoding meeting it refuses the body naming it.
#[tokio::test]
async fn a_member_nested_past_the_values_the_body_lets_be_read_is_refused_naming_it() {
    const LEVELS: usize = 12;
    let context = json!({"notif": {"@id": core("notification"), "@type": "@id"}});
    let pad = (0..2000).map(|index| index.to_string()).collect::<Vec<_>>().join(",");
    let text = format!(
        r#"{{"@context": {context}, {}"pad": [{pad}]{}}}"#,
        r#""notif": {"#.repeat(LEVELS),
        "}".repeat(LEVELS)
    )
    .into_bytes();
    let admitted = admitted_context::<SubscriptionRequest>(&text).await;
    let limit = READ_BODY_LENGTHS * text.len();
    let body = SubmittedBody::new(
        AdmittedPayload::admit(Bytes::from(text)).expect("an admitted body"),
        Uri::from_static("/ngsi-ld/v1/subscriptions"),
        None,
        None,
        HeldMembers::ReadByProcessor,
        |text, reading, uri| {
            let mut reader = Deserializer::from_slice(text.bytes());
            NestedNotification::deserialize(AliasedDeserializer::new(&mut reader, reading))
                .map(|nested| nested.values())
                .map_err(|error| ProblemResponse::classified(ClassifiedReport::public(NgsiLdErrorType::BadRequestData, error.to_string()), uri.clone()))
        },
    );
    let refusal = body.admitted(&admitted).await.expect_err("the member past the bound is not read");
    let expected = HeldMemberRefusal::OverRead {
        member: RedefiningTerm::new("notif", "notification"),
        limit,
    };
    pretty_assertions::assert_eq!(
        (refusal.problem().error_type(), refusal.problem().detail()),
        (NgsiLdErrorType::BadRequestData, expected.to_string().as_str())
    );
}

/// The entity value limit of 10 values.
fn ten_values() -> JsonValueLimit {
    JsonValueLimit::new(NonZeroUsize::new(10).expect("a positive limit"))
}

/// The bounds of a request whose entity value limit is [`ten_values`].
fn ten_value_bounds() -> RequestDecodeBounds {
    RequestDecodeBounds::new(
        GeometryPositionLimit::new(NonZeroUsize::new(1_000_000).expect("a positive limit")),
        ten_values(),
    )
}

/// `count` attribute names.
fn attribute_names(count: usize) -> Value {
    json!((0..count).map(|index| format!("a{index}")).collect::<Vec<_>>())
}

/// `count` attribute names written as absolute IRIs, which expand alike
/// under `@id` and `@vocab`.
fn attribute_iris(count: usize) -> Value {
    json!((0..count).map(|index| format!("https://example.org/a{index}")).collect::<Vec<_>>())
}

/// A context defining `w` for `watchedAttributes`, typed `@id` where the core
/// term is typed `@vocab`.
fn watched_id_term() -> Value {
    json!({"w": {"@id": core("watchedAttributes"), "@type": "@id"}})
}

/// Clause 6.3.2: the members the processor reads before a body is decoded
/// hold the entity value limit together, so a member of one value more than
/// the limit is never read, and the decoding meeting it refuses the body as
/// too large, naming the limit.
#[tokio::test]
async fn a_member_holding_more_values_than_the_entity_value_limit_is_refused_as_too_large_naming_the_limit() {
    let watched = written(&watched_id_term(), &subscription(&json!({"w": attribute_iris(11)})));
    let (subscription, _) = read_text_within::<SubscriptionRequest>(watched, Some(ten_value_bounds())).await;
    let attrs = json!({"t": {"@id": core("attrs"), "@container": "@list"}});
    let (query, _) = read_text_within::<Query>(written(&attrs, &json!({"type": "Query", "t": attribute_names(11)})), Some(ten_value_bounds())).await;
    for (read, member) in [
        (subscription.map(drop), RedefiningTerm::new("w", "watchedAttributes")),
        (query.map(drop), RedefiningTerm::new("t", "attrs")),
    ] {
        let refusal = read.expect_err("the member past the limit is not read");
        let expected = HeldMemberRefusal::OverValues { member, limit: ten_values() };
        pretty_assertions::assert_eq!(
            (refusal.problem().error_type(), refusal.problem().detail()),
            (NgsiLdErrorType::RequestEntityTooLarge, expected.to_string().as_str())
        );
    }
}

/// A member holding the entity value limit of values is read, and the body
/// reads as the one written under the core term.
#[tokio::test]
async fn watched_attributes_holding_the_entity_value_limit_under_a_term_typed_id_read_as_under_the_core_term() {
    let watched = written(&watched_id_term(), &subscription(&json!({"w": attribute_iris(10)})));
    let (held, _) = read_text_within::<SubscriptionRequest>(watched, Some(ten_value_bounds())).await;
    let held = held.unwrap_or_else(|refusal| panic!("the names within the limit are read: {refusal:?}"));
    let expected = read::<SubscriptionRequest>(&json!({}), &subscription(&json!({"watchedAttributes": attribute_iris(10)})))
        .await
        .expect("the names are read under the core term");
    pretty_assertions::assert_eq!(format!("{held:?}"), format!("{expected:?}"));
}

/// A Snapshot body whose `receiverInfo` entries carry their value under
/// `value`.
fn snapshot(value: &str) -> Value {
    json!({"type": "Snapshot", "receiverInfo": receiver_info(3, value)})
}

/// A context defining `v` for `value`, typed with a datatype.
fn value_term() -> Value {
    json!({"v": {"@id": core("hasValue"), "@type": "https://example.org/T"}})
}

/// The thread the Snapshot written as `body` under the inline user
/// `@context` `context` was decoded on, under a blocking policy leaving the
/// executor from the size `threshold` gives for the length of the body's
/// text, and what the body read as.
async fn snapshot_decoding(context: &Value, body: &Value, threshold: impl FnOnce(usize) -> usize) -> (ThreadId, SnapshotInput) {
    let text = written(context, body);
    let admitted = admitted_context::<SnapshotInput>(&text).await;
    let decoded_on = Arc::new(OnceLock::new());
    let decoding = Arc::clone(&decoded_on);
    let policy = BlockingDecodePolicy::new(threshold(text.len()), NonZeroUsize::MIN);
    let body = SubmittedBody::new(
        AdmittedPayload::admit(Bytes::from(text)).expect("an admitted body"),
        Uri::from_static("/ngsi-ld/v1/snapshots"),
        Some(policy),
        None,
        SnapshotInput::HELD_MEMBERS,
        move |text, reading, uri| {
            decoding.get_or_init(|| thread::current().id());
            read_request_body::<SnapshotInput>(text, reading, uri, None)
        },
    );
    let read = body.admitted(&admitted).await.expect("the entries are read");
    (*decoded_on.get().expect("the body is decoded"), read)
}

/// A body at the threshold of the blocking policy has its members found, read
/// by the processor and decoded on the blocking pool, and reads as the body
/// read on the calling task does.
#[tokio::test]
async fn the_members_of_a_body_at_the_blocking_threshold_are_read_beside_the_executor() {
    let (decoded_on, held) = snapshot_decoding(&value_term(), &snapshot("v"), |_| 0).await;
    let expected = read::<SnapshotInput>(&json!({}), &snapshot("value"))
        .await
        .expect("the entries are read under the core terms");
    pretty_assertions::assert_eq!(format!("{held:?}"), format!("{expected:?}"));
    assert_ne!(decoded_on, thread::current().id());
}

/// The reading of the members a body holds under a term redefining a core
/// term weighs [`HELD_MEMBER_WORK_LENGTHS`] times the body's length, so a body
/// below the threshold holding one is read and decoded on the blocking pool
/// once that weight reaches the threshold.
#[tokio::test]
async fn a_body_below_the_blocking_threshold_holding_a_member_is_read_beside_the_executor_once_its_reading_reaches_it() {
    let (decoded_on, held) = snapshot_decoding(&value_term(), &snapshot("v"), |bytes| bytes * HELD_MEMBER_WORK_LENGTHS).await;
    let expected = read::<SnapshotInput>(&json!({}), &snapshot("value"))
        .await
        .expect("the entries are read under the core terms");
    pretty_assertions::assert_eq!(format!("{held:?}"), format!("{expected:?}"));
    assert_ne!(decoded_on, thread::current().id());
}

#[tokio::test]
async fn a_body_holding_a_member_whose_reading_weighs_less_than_the_blocking_threshold_is_read_on_the_calling_task() {
    let (decoded_on, _) = snapshot_decoding(&value_term(), &snapshot("v"), |bytes| bytes * HELD_MEMBER_WORK_LENGTHS + 1).await;
    pretty_assertions::assert_eq!(decoded_on, thread::current().id());
}

/// A body holding no member under a term redefining a core term is decoded
/// where a body of its length under any other context is.
#[tokio::test]
async fn a_body_below_the_blocking_threshold_holding_no_held_member_is_decoded_on_the_calling_task() {
    let (decoded_on, _) = snapshot_decoding(&value_term(), &snapshot("value"), |bytes| bytes + 1).await;
    pretty_assertions::assert_eq!(decoded_on, thread::current().id());
}
