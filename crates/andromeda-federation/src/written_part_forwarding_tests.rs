//! The resource a forwarded write reaches at its source: the one the client named, whatever
//! delimiters the names in its path hold.

use crate::{
    fixed_registration_store::offline_service,
    mock_source::{endpoint, received},
    operation::{ForwardingOperation, ProvisionResource},
    request::{ForwardProvisionRequest, TriggeringRequest},
    written_part::WrittenPart,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use sonic_rs::json;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::any};

/// The path a source is asked to delete `part` of the Vehicle 1 at.
async fn deleted(resource: ProvisionResource, part: WrittenPart<'_>) -> String {
    let operation = match (resource, part) {
        (ProvisionResource::Entities, _) => ForwardingOperation::DeleteEntityAttribute,
        (ProvisionResource::TemporalEntities, WrittenPart::Instance { .. }) => ForwardingOperation::DeleteTemporalAttributeInstance,
        (ProvisionResource::TemporalEntities, WrittenPart::Whole | WrittenPart::Attributes | WrittenPart::Attribute(_)) => {
            ForwardingOperation::DeleteTemporalAttribute
        }
    };
    asked(resource, part, reqwest::Method::DELETE, operation).await
}

/// The path a source is asked at for `operation`, a `method` on `part` of the Vehicle 1.
async fn asked(resource: ProvisionResource, part: WrittenPart<'_>, method: reqwest::Method, operation: ForwardingOperation) -> String {
    let source = MockServer::start().await;
    Mock::given(any()).respond_with(ResponseTemplate::new(204)).mount(&source).await;
    let registration = sonic_rs::from_value(&json!({
        "id": "urn:ngsi-ld:csr:1",
        "type": "ContextSourceRegistration",
        "endpoint": endpoint(&source),
        "information": [{"entities": [{"id": "urn:ngsi-ld:Vehicle:1", "type": "https://example.org/Vehicle"}]}],
        "operations": ["createEntity", "appendAttrs", "deleteEntity", "deleteAttrs", "deleteAttrsTemporal", "deleteAttrInstanceTemporal"],
        "status": "ok",
        "createdAt": "2024-01-01T00:00:00Z",
        "modifiedAt": "2024-01-01T00:00:00Z"
    }))
    .expect("a valid registration");
    let vehicle: Identifier = "urn:ngsi-ld:Vehicle:1".parse().expect("an identifier");
    let context = ContextSpec::none();
    let request = ForwardProvisionRequest {
        resource,
        entity_id: &vehicle,
        entity_type_selector: None,
        part,
        dataset: None,
        method,
        context: &context,
        operation,
        query_string: None,
        triggering: TriggeringRequest::default(),
    };
    let service = offline_service(vec![registration]);
    service
        .forward_removal(&ContextTarget::Live, request, None)
        .await
        .expect("the forwarding completes");
    let [request] = &received(&source).await[..] else {
        panic!("the source gets one request");
    };
    request.url.path().to_owned()
}

/// A create is sent to the collection (clause 6.4.3.1), and every other write to the entity.
#[tokio::test]
async fn only_a_create_is_sent_to_the_collection() {
    for (part, method, operation, path) in [
        (WrittenPart::Whole, reqwest::Method::POST, ForwardingOperation::CreateEntity, ""),
        (
            WrittenPart::Whole,
            reqwest::Method::DELETE,
            ForwardingOperation::DeleteEntity,
            "/urn:ngsi-ld:Vehicle:1",
        ),
        (
            WrittenPart::Attributes,
            reqwest::Method::POST,
            ForwardingOperation::AppendEntityAttributes,
            "/urn:ngsi-ld:Vehicle:1/attrs",
        ),
    ] {
        let sent = asked(ProvisionResource::Entities, part, method, operation).await;
        pretty_assertions::assert_eq!(sent, format!("/ngsi-ld/v1/entities{path}"), "{operation:?}");
    }
}

/// Clause 4.6.2 lets an Attribute be named by its IRI, which is one segment of the path.
#[tokio::test]
async fn a_name_that_holds_path_delimiters_stays_one_segment() {
    let vehicle = "/ngsi-ld/v1/entities/urn:ngsi-ld:Vehicle:1";
    for (attribute, path) in [
        ("speed", "/attrs/speed"),
        ("https://example.org/speed", "/attrs/https:%2F%2Fexample.org%2Fspeed"),
        ("https://example.org/a?b=c#d", "/attrs/https:%2F%2Fexample.org%2Fa%3Fb=c%23d"),
        (
            "https://example.org/a/../../../../../urn:ngsi-ld:Vehicle:2",
            "/attrs/https:%2F%2Fexample.org%2Fa%2F..%2F..%2F..%2F..%2F..%2Furn:ngsi-ld:Vehicle:2",
        ),
    ] {
        let attribute: AttributeName = attribute.parse().expect("an attribute name");
        let asked = deleted(ProvisionResource::Entities, WrittenPart::Attribute(&attribute)).await;
        pretty_assertions::assert_eq!(asked, format!("{vehicle}{path}"), "{attribute}");
    }
}

/// An `instanceId` is a URI (clause 4.5.7), and one with dot segments names no other
/// resource of the source.
#[tokio::test]
async fn an_instance_id_with_dot_segments_reaches_no_other_resource() {
    let speed: AttributeName = "speed".parse().expect("an attribute name");
    for (instance, segment) in [
        ("urn:ngsi-ld:instance:1", "urn:ngsi-ld:instance:1"),
        (
            "urn:x:i/../../../../urn:ngsi-ld:Vehicle:2",
            "urn:x:i%2F..%2F..%2F..%2F..%2Furn:ngsi-ld:Vehicle:2",
        ),
    ] {
        let instance: Identifier = instance.parse().expect("an identifier");
        let part = WrittenPart::Instance {
            attribute: &speed,
            instance: &instance,
        };
        pretty_assertions::assert_eq!(
            deleted(ProvisionResource::TemporalEntities, part).await,
            format!("/ngsi-ld/v1/temporal/entities/urn:ngsi-ld:Vehicle:1/attrs/speed/{segment}"),
            "{instance}"
        );
    }
}
