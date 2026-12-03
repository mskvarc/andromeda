//! The defined object list entry spellings are read each under its own context.

use andromeda_test_suite::{
    attribute_matcher::attribute_of,
    broker::{self, BrokerClient},
    core_context::core_entry,
    entity_matcher::has_attribute,
    namespace::Namespace,
    problem::{answered, problem},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{ContextDelivery, UncheckedDocument, UncheckedRequest, headers::Accept, operation::CreateEntity},
    model::{AttributeKind, Context, ContextEntry, Entity, EntityId, EntityTypeName, ErrorType, InlineContext, Lossless, NgsiLdMediaType, RawJson},
};

/// The body @context defining `o` as the term of `ngsi-ld:hasObject`.
const OBJECT_ALIAS: &str = r#"{"o": {"@id": "https://uri.etsi.org/ngsi-ld/hasObject", "@type": "@id"}}"#;

/// The detail of the refusal of an entry written under `o` where the request's @context does not define it.
const UNDEFINED_TERM: &str = "the request body does not decode: the value at /route/objectList is refused: invalid 'objectList' member: an objectList entry written as an object holds the single member 'object', and this one holds 'o'";

/// Create Entity of the Vehicle `id` through `writer`, its `route` written as `route`.
fn create_request(writer: &BrokerClient, id: &EntityId, vehicle_type: &EntityTypeName, route: &str) -> Result<UncheckedRequest> {
    let vehicle = Entity::builder().id(id.clone()).entity_type(vehicle_type.clone()).build()?;
    // The model writes an entry as `object` only, so the attribute is written as text.
    let route: RawJson = route.parse()?;
    let document = UncheckedDocument::from_entity(&vehicle, Lossless::Normalized).set_member("route", &route);
    Ok(writer.unchecked(&CreateEntity::builder().entity(&vehicle).build())?.document(&document))
}

/// Pins: Create Entity with an `objectList` of `{"object": ...}` entries, of strings in the concise form, and of
/// `{"o": ...}` entries under a body @context defining `o` as the term of `ngsi-ld:hasObject` answers 201, and
/// Retrieve Entity answers each `route` as a `ListRelationship` of the two targets in order, while the `{"o": ...}`
/// entries under the Core @context answer 400 `BadRequestData` naming the member `o`
/// Clause: 4.5.22.2, 4.5.22.3, 5.5.4, 5.5.7, 5.6.1
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9076_the_defined_object_list_entry_spellings_are_read_each_under_its_own_context() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let aliasing = broker
        .with_context(Context::Multiple(vec![
            ContextEntry::Inline(OBJECT_ALIAS.parse::<InlineContext>()?),
            core_entry()?,
        ]))?
        .with_context_delivery(ContextDelivery::LdJsonBody);
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let first = namespace.urn("City", 1)?;
    let second = namespace.urn("City", 2)?;
    let objects = |term: &str| format!(r#"{{"type": "ListRelationship", "objectList": [{{"{term}": "{first}"}}, {{"{term}": "{second}"}}]}}"#);
    let read = [
        ("object", objects("object"), &broker),
        ("concise", format!(r#"{{"objectList": ["{first}", "{second}"]}}"#), &broker),
        ("alias", objects("o"), &aliasing),
    ];
    for (suffix, route, writer) in read {
        let id = namespace.urn("Vehicle", suffix)?;
        let request = create_request(writer, &id, &vehicle_type, &route)?;
        expect_that!(&writer.send_unchecked(request).await, answered(StatusCode::CREATED), "{suffix}");
        let retrieved = broker.with_accept(Accept::new(NgsiLdMediaType::Json)).entities().retrieve(&id).send().await?;
        expect_that!(
            retrieved.body(),
            has_attribute(
                "route",
                attribute_of(AttributeKind::ListRelationship)
                    .list_length(2)
                    .list_object(0, first.clone())
                    .list_object(1, second.clone())
            ),
            "{suffix}"
        );
    }
    let undefined_id = namespace.urn("Vehicle", "undefined")?;
    let request = create_request(&broker, &undefined_id, &vehicle_type, &objects("o"))?;
    expect_that!(
        &broker.send_unchecked(request).await,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail(UNDEFINED_TERM)
    );
    Ok(())
}
