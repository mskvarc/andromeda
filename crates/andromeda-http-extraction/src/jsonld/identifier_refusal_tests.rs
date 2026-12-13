//! Tables 5.2.4-1, 5.2.6-1, 5.2.8-1, 5.2.33-1 and 5.2.37-1 make every
//! identifier member a URI, which a relative reference is not. Every write and
//! every selector refuses one as a body that does not decode, before the body
//! is expanded, so a `@base` its `@context` sets changes neither the refusal
//! nor its detail.

use crate::{
    admitted_payload::AdmittedPayload,
    jsonld::{
        JsonLd,
        tests::{request_of, with_content_length},
    },
    request_decode_bounds::read_within,
    undecodable_body::{DecodeReason, UndecodableBody},
};
use andromeda_jsonld::{engine::processor::JsonLdEngine, user_context_admission::admit_user_context};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, attribute_type::AttributeType, identifier::IdentifierParseError, uri::UriParseError};
use andromeda_ngsi_ld_model::{
    attribute::{instance::AttributeValue, member_reading::MemberReading, merge_member::MergeMember, written_attribute::WrittenAttribute},
    entity::{Entity, EntityPatch},
    node_refusal::{NodeRefusal, RefusedMember, RefusedNode},
    query::body::Query,
    request_body::RequestBody,
    subscription_request::SubscriptionRequest,
    temporal::written_temporal_entity::WrittenTemporalEntity,
};
use andromeda_ngsi_ld_number::json_value::json_pointer::{JsonPointer, JsonPointerSegment};
use andromeda_ngsi_ld_problem_details::error_type::NgsiLdErrorType;
use andromeda_ngsi_ld_query::dataset_selector::DatasetSelectorError;
use axum::{
    body::{Body, Bytes},
    extract::FromRequest,
    http::Request,
};
use serde::de::Error as DecodeError;
use sonic_rs::{Value, json};

/// The request `@context` that sets a base every relative reference below
/// would resolve against, beside the core context.
fn based_context() -> Value {
    json!([{"@base": "http://example.org/things/"}, "https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.9.jsonld"])
}

/// `body` with `context` as its `@context` member, or `body` alone.
fn written_body(context: Option<&Value>, body: &Value) -> Value {
    let mut written = body.clone();
    if let Some(context) = context {
        written["@context"] = context.clone();
    }
    written
}

/// A request carrying `body` with `context` as its `@context` member, as
/// `application/ld+json`, or `body` alone, as `application/json`.
fn request_under(context: Option<&Value>, body: &Value) -> Request<Body> {
    let content_type = if context.is_some() { "application/ld+json" } else { "application/json" };
    request_of(content_type, &written_body(context, body))
}

/// The engine every context below is admitted by, which reads only the
/// contexts the broker embeds.
fn offline_engine() -> JsonLdEngine {
    JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds")
}

/// The detail of the `BadRequestData` the body `body`, carried under
/// `context` and decoded as a `T` once that context is admitted, is refused
/// with.
async fn refusal_detail<T: RequestBody + Send + 'static>(context: Option<&Value>, body: &Value) -> String {
    let JsonLd {
        body: held,
        context: submitted,
    } = JsonLd::<T>::from_request(with_content_length(request_under(context, body)), &())
        .await
        .unwrap_or_else(|rejection| panic!("{body} is admitted: {rejection:?}"));
    let admitted = admit_user_context(&offline_engine(), submitted).await.expect("the context is admitted");
    match held.admitted(&admitted).await {
        Err(response) => {
            pretty_assertions::assert_eq!(response.problem().error_type(), NgsiLdErrorType::BadRequestData, "{body}");
            response.problem().detail().to_owned()
        }
        Ok(_) => panic!("{body} was read"),
    }
}

/// The refusal the body `body`, carried under `context` and decoded as a `T`
/// once that context is admitted, fails with, and the detail of the
/// `BadRequestData` it is answered with.
async fn member_refusal<T: RequestBody + Send + 'static>(context: Option<&Value>, body: &Value) -> (UndecodableBody, String) {
    let JsonLd {
        body: held,
        context: submitted,
    } = JsonLd::<T>::from_request(with_content_length(request_under(context, body)), &())
        .await
        .unwrap_or_else(|rejection| panic!("{body} is admitted: {rejection:?}"));
    let admitted = admit_user_context(&offline_engine(), submitted).await.expect("the context is admitted");
    let text = sonic_rs::to_vec(&written_body(context, body)).expect("the body renders");
    let reading = admitted.terms().reading();
    let payload = AdmittedPayload::admit(Bytes::from(text.clone())).expect("an admitted body");
    let Err(source) = read_within::<T>(None, &payload, reading) else {
        panic!("{body} was decoded");
    };
    let refusal = UndecodableBody::of_text::<T>(&text, reading, None, source);
    let detail = match held.admitted(&admitted).await {
        Err(response) => {
            pretty_assertions::assert_eq!(response.problem().error_type(), NgsiLdErrorType::BadRequestData, "{body}");
            response.problem().detail().to_owned()
        }
        Ok(_) => panic!("{body} was read"),
    };
    (refusal, detail)
}

/// The detail of the `BadRequestData` the Attribute Fragment `fragment`,
/// carried under `context` and read as an `M` for the attribute `owner` once
/// that context is admitted, is refused with.
async fn fragment_refusal_detail<M: MemberReading>(context: Option<&Value>, fragment: &Value) -> String {
    let JsonLd {
        body: held,
        context: submitted,
    } = JsonLd::<WrittenAttribute>::from_request(with_content_length(request_under(context, fragment)), &())
        .await
        .unwrap_or_else(|rejection| panic!("{fragment} is admitted: {rejection:?}"));
    let admitted = admit_user_context(&offline_engine(), submitted).await.expect("the context is admitted");
    let owner: AttributeName = "owner".parse().expect("an attribute name");
    match held.admitted_attribute::<M>(&owner, &admitted).await {
        Err(response) => {
            pretty_assertions::assert_eq!(response.problem().error_type(), NgsiLdErrorType::BadRequestData, "{fragment}");
            response.problem().detail().to_owned()
        }
        Ok(_) => panic!("{fragment} was read"),
    }
}

/// The details one body is refused with, without a `@context` and under one
/// that sets a base.
async fn details<T: RequestBody + Send + 'static>(body: &Value) -> [String; 2] {
    [refusal_detail::<T>(None, body).await, refusal_detail::<T>(Some(&based_context()), body).await]
}

/// The details one fragment is refused with, without a `@context` and under
/// one that sets a base.
async fn fragment_details<M: MemberReading>(fragment: &Value) -> [String; 2] {
    [
        fragment_refusal_detail::<M>(None, fragment).await,
        fragment_refusal_detail::<M>(Some(&based_context()), fragment).await,
    ]
}

/// The pointer the segments of `path`, written as `/`-separated members and
/// indexes, name.
fn pointer(path: &str) -> JsonPointer {
    JsonPointer::from_segments(
        path.split('/')
            .skip(1)
            .map(|segment| {
                segment
                    .parse()
                    .map_or_else(|_| JsonPointerSegment::Member(Box::from(segment)), JsonPointerSegment::Index)
            })
            .collect(),
    )
}

/// The refusal of the identifier member `member` at `path` of an attribute
/// read on its own, rendered from the variants the reader raises: a relative
/// reference is no URI (clause 4.6.2), and a `datasetId` names the identifier
/// it is not.
fn value_refused(path: &str, member: RefusedMember) -> String {
    let reason = if matches!(member, RefusedMember::DatasetId) {
        DatasetSelectorError::InvalidIdentifier(IdentifierParseError::Malformed(UriParseError)).to_string()
    } else {
        UriParseError.to_string()
    };
    RefusedNode {
        path: pointer(path),
        refusal: NodeRefusal::Member {
            member,
            source: DecodeError::custom(reason),
        },
    }
    .to_string()
}

/// The refusal of the identifier member `member` at `path` of a body.
fn body_refused(path: &str, member: RefusedMember) -> String {
    UndecodableBody::Document {
        reason: DecodeReason::Refused(DecodeError::custom(value_refused(path, member))),
    }
    .to_string()
}

/// The `object` member of a Relationship.
const OBJECT: RefusedMember = RefusedMember::Value(AttributeType::Relationship);

/// The `objectList` member of a `ListRelationship`.
const OBJECT_LIST: RefusedMember = RefusedMember::Value(AttributeType::ListRelationship);

/// A Relationship whose `object` is a relative reference.
fn relative_object() -> Value {
    json!({"type": "Relationship", "object": "e2"})
}

/// A Relationship whose `datasetId` is a relative reference.
fn relative_dataset_id() -> Value {
    json!({"type": "Relationship", "object": "urn:ngsi-ld:Vehicle:x-2", "datasetId": "d1"})
}

/// A `ListRelationship` whose one entry, written wrapped in `object`, is a
/// relative reference.
fn relative_wrapped_entry() -> Value {
    json!({"type": "ListRelationship", "objectList": [{"object": "s1"}]})
}

/// A `ListRelationship` whose one entry, written bare, is a relative reference.
fn relative_bare_entry() -> Value {
    json!({"type": "ListRelationship", "objectList": ["s1"]})
}

/// Clause 5.5.4: Create Entity, Replace Entity, Update and Append Attributes
/// and Merge Entity refuse an `id`, an `object`, a `datasetId` or an
/// `objectList` entry written as a relative reference, with one detail with
/// and without a `@base`.
#[tokio::test]
async fn an_entity_write_refuses_a_relative_identifier_alike_with_and_without_a_base() {
    let owner = |member: Value| json!({"id": "urn:ngsi-ld:Vehicle:x-1", "type": "Vehicle", "owner": member});
    let patch = |member: Value| json!({"owner": member});
    let id = body_refused("/id", RefusedMember::Id);
    let object = body_refused("/owner/object", OBJECT);
    let dataset_id = body_refused("/owner/datasetId", RefusedMember::DatasetId);
    let object_list = body_refused("/owner/objectList", OBJECT_LIST);
    for (operation, refused, expected) in [
        ("Create Entity id", details::<Entity>(&json!({"id": "e1", "type": "Vehicle"})).await, &id),
        ("Create Entity object", details::<Entity>(&owner(relative_object())).await, &object),
        ("Create Entity datasetId", details::<Entity>(&owner(relative_dataset_id())).await, &dataset_id),
        (
            "Create Entity wrapped entry",
            details::<Entity>(&owner(relative_wrapped_entry())).await,
            &object_list,
        ),
        ("Create Entity bare entry", details::<Entity>(&owner(relative_bare_entry())).await, &object_list),
        ("Replace Entity id", details::<EntityPatch>(&json!({"id": "e1", "type": "Vehicle"})).await, &id),
        ("Append Attributes object", details::<EntityPatch>(&patch(relative_object())).await, &object),
        (
            "Append Attributes datasetId",
            details::<EntityPatch>(&patch(relative_dataset_id())).await,
            &dataset_id,
        ),
        (
            "Append Attributes wrapped entry",
            details::<EntityPatch>(&patch(relative_wrapped_entry())).await,
            &object_list,
        ),
        (
            "Append Attributes bare entry",
            details::<EntityPatch>(&patch(relative_bare_entry())).await,
            &object_list,
        ),
        ("Merge Entity id", details::<EntityPatch<MergeMember>>(&json!({"id": "e1"})).await, &id),
        (
            "Merge Entity object",
            details::<EntityPatch<MergeMember>>(&patch(relative_object())).await,
            &object,
        ),
        (
            "Merge Entity datasetId",
            details::<EntityPatch<MergeMember>>(&patch(relative_dataset_id())).await,
            &dataset_id,
        ),
        (
            "Merge Entity wrapped entry",
            details::<EntityPatch<MergeMember>>(&patch(relative_wrapped_entry())).await,
            &object_list,
        ),
    ] {
        pretty_assertions::assert_eq!(refused, [expected.clone(), expected.clone()], "{operation}");
    }
}

/// Clause 5.5.4: Create or Update Temporal Evolution and Add Attributes to a
/// Temporal Evolution refuse an `id`, an `object` or a
/// `datasetId` written as a relative reference, located in the instance array,
/// with one detail with and without a `@base`.
#[tokio::test]
async fn a_temporal_write_refuses_a_relative_identifier_alike_with_and_without_a_base() {
    let object = body_refused("/owner/0/object", OBJECT);
    for (operation, refused, expected) in [
        (
            "Create or Update Temporal Evolution id",
            details::<WrittenTemporalEntity>(&json!({"id": "e9", "type": "Vehicle"})).await,
            body_refused("/id", RefusedMember::Id),
        ),
        (
            "Create or Update Temporal Evolution object",
            details::<WrittenTemporalEntity>(&json!({"id": "urn:ngsi-ld:Vehicle:x-1", "type": "Vehicle", "owner": [relative_object()]})).await,
            object.clone(),
        ),
        (
            "Add Attributes object",
            details::<WrittenTemporalEntity>(&json!({"owner": [relative_object()]})).await,
            object,
        ),
        (
            "Add Attributes datasetId",
            details::<WrittenTemporalEntity>(&json!({"owner": [relative_dataset_id()]})).await,
            body_refused("/owner/0/datasetId", RefusedMember::DatasetId),
        ),
    ] {
        pretty_assertions::assert_eq!(refused, [expected.clone(), expected], "{operation}");
    }
}

/// Clause 5.5.4: Replace Attribute and Partial Attribute Update read the
/// Attribute Fragment under the name its path gives, so the
/// refusal is located from the fragment, with one detail with and without a
/// `@base`.
#[tokio::test]
async fn an_attribute_fragment_refuses_a_relative_identifier_alike_with_and_without_a_base() {
    for (operation, refused, expected) in [
        (
            "Replace Attribute object",
            fragment_details::<AttributeValue>(&relative_object()).await,
            value_refused("/object", OBJECT),
        ),
        (
            "Replace Attribute datasetId",
            fragment_details::<AttributeValue>(&relative_dataset_id()).await,
            value_refused("/datasetId", RefusedMember::DatasetId),
        ),
        (
            "Replace Attribute wrapped entry",
            fragment_details::<AttributeValue>(&relative_wrapped_entry()).await,
            value_refused("/objectList", OBJECT_LIST),
        ),
        (
            "Partial Attribute Update object",
            fragment_details::<MergeMember>(&relative_object()).await,
            value_refused("/object", OBJECT),
        ),
    ] {
        pretty_assertions::assert_eq!(refused, [expected.clone(), expected], "{operation}");
    }
}

/// Tables 5.2.8-1 and 5.2.33-1: the `id` of an `EntitySelector` and of an
/// `EntityInfo` is a URI, so a Query and a Subscription refuse one written as
/// a relative reference, named by its path, alike with and without a
/// `@base`.
#[tokio::test]
async fn a_selector_refuses_a_relative_identifier_alike_with_and_without_a_base() {
    let query = json!({"type": "Query", "entities": [{"id": "e1", "type": "Vehicle"}]});
    let query_array = json!({"type": "Query", "entities": [{"id": ["urn:ngsi-ld:Vehicle:x-1", "e1"], "type": "Vehicle"}]});
    let subscription = json!({
        "type": "Subscription",
        "entities": [{"id": "e1", "type": "Vehicle"}],
        "notification": {"endpoint": {"uri": "http://notify.example.org/"}}
    });
    for (operation, refusals, expected_member) in [
        (
            "Query entities",
            [
                member_refusal::<Query>(None, &query).await,
                member_refusal::<Query>(Some(&based_context()), &query).await,
            ],
            "entities[0].id",
        ),
        (
            "Query entities array",
            [
                member_refusal::<Query>(None, &query_array).await,
                member_refusal::<Query>(Some(&based_context()), &query_array).await,
            ],
            "entities[0].id[1]",
        ),
        (
            "Subscription entities",
            [
                member_refusal::<SubscriptionRequest>(None, &subscription).await,
                member_refusal::<SubscriptionRequest>(Some(&based_context()), &subscription).await,
            ],
            "entities[0].id",
        ),
    ] {
        for (refusal, detail) in refusals {
            let UndecodableBody::Member { member, reason } = &refusal else {
                panic!("{operation}: the refusal names no member: {refusal}");
            };
            pretty_assertions::assert_eq!(member.to_string(), expected_member, "{operation}");
            pretty_assertions::assert_eq!(reason.to_string(), UriParseError.to_string(), "{operation}");
            pretty_assertions::assert_eq!(detail, refusal.to_string(), "{operation}");
        }
    }
}
