//! An object list entry written as a node reference is refused in every spelling.

use andromeda_test_suite::{
    broker,
    core_context::core_entry,
    namespace::Namespace,
    problem::{answered, problem},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{ContextDelivery, UncheckedDocument, headers::Accept, operation::CreateEntity},
    model::{Context, ContextEntry, Entity, ErrorType, InlineContext, Lossless, NgsiLdMediaType, RawJson},
};

/// The detail of the refusal of an entry whose member is the node reference `id`, the Core name of every spelling.
const NODE_REFERENCE: &str = "the request body does not decode: the value at /route/objectList is refused: invalid 'objectList' member: an objectList entry written as an object holds the single member 'object', and this one is a node reference under 'id'";

/// Pins: Create Entity with an `objectList` entry written `{"id": ...}`, `{"@id": ...}`, `{"ident": ...}` under a body
/// @context aliasing `@id` as `ident`, `{"id": ...}` beside a valid `{"object": ...}` entry, and `{"@id": ...}` in a
/// concise `ListRelationship`, answers 400 `BadRequestData` each time with a detail naming the member `id` and that an
/// entry written as an object holds the single member `object`, and creates nothing
/// Clause: 4.4, 4.5.22.2, 4.5.22.3, 5.2.37, 5.5.4
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9075_an_object_list_entry_written_as_a_node_reference_is_refused_in_every_spelling() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let aliasing = broker
        .with_context(Context::Multiple(vec![
            ContextEntry::Inline(r#"{"ident": "@id"}"#.parse::<InlineContext>()?),
            core_entry()?,
        ]))?
        .with_context_delivery(ContextDelivery::LdJsonBody);
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let first = namespace.urn("City", 1)?;
    let second = namespace.urn("City", 2)?;
    let normalized = |entries: String| format!(r#"{{"type": "ListRelationship", "objectList": [{entries}]}}"#);
    let written = [
        ("id", normalized(format!(r#"{{"id": "{first}"}}"#)), &broker),
        ("keyword", normalized(format!(r#"{{"@id": "{first}"}}"#)), &broker),
        ("alias", normalized(format!(r#"{{"ident": "{first}"}}"#)), &aliasing),
        (
            "beside-object",
            normalized(format!(r#"{{"object": "{first}"}}, {{"id": "{second}"}}"#)),
            &broker,
        ),
        ("concise", format!(r#"{{"objectList": [{{"@id": "{first}"}}]}}"#), &broker),
    ];
    for (suffix, route, writer) in written {
        let id = namespace.urn("Vehicle", suffix)?;
        let vehicle = Entity::builder().id(id.clone()).entity_type(vehicle_type.clone()).build()?;
        // The model writes an entry as `object` only, so the attribute is written as text.
        let route: RawJson = route.parse()?;
        let document = UncheckedDocument::from_entity(&vehicle, Lossless::Normalized).set_member("route", &route);
        let request = writer.unchecked(&CreateEntity::builder().entity(&vehicle).build())?.document(&document);
        expect_that!(
            &writer.send_unchecked(request).await,
            problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail(NODE_REFERENCE),
            "{suffix}"
        );
        let missing = broker
            .with_responses()
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .retrieve(&id)
            .send()
            .await;
        expect_that!(&missing, answered(StatusCode::NOT_FOUND), "{suffix}");
    }
    Ok(())
}
