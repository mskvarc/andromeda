//! The three spellings of a geometry's type create the same geo property.

use andromeda_test_suite::{
    attribute_matcher::geo_property,
    broker::{self, BrokerClient},
    core_context::core_entry,
    entity_matcher::has_attribute,
    namespace::Namespace,
    problem::answered,
    remote_context::RemoteContexts,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{ContextDelivery, UncheckedDocument, headers::Accept, operation::CreateEntity},
    model::{
        Context,
        ContextEntry,
        Entity,
        EntityId,
        InlineContext,
        Lossless,
        NgsiLdMediaType,
        RawJson,
        geometry::{Geometry, Position, Shape},
    },
};

/// The @context of the document each Entity is written under, and the geometry's value it writes.
const WRITTEN: [(&str, &str); 4] = [
    (r#"{"tps": "@type"}"#, r#"{"type": "Point", "coordinates": [1.5, 2.5]}"#),
    (r#"{"tps": "@type"}"#, r#"{"@type": "Point", "coordinates": [1.5, 2.5]}"#),
    (r#"{"tps": "@type"}"#, r#"{"tps": "Point", "coordinates": [1.5, 2.5]}"#),
    (
        r#"{"tps": {"@id": "@type", "@container": "@set"}}"#,
        r#"{"tps": ["Point"], "coordinates": [1.5, 2.5]}"#,
    ),
];

/// Retrieves each of `ids` through `reader` and checks the one Point and that its answer names no spelling but `type`.
async fn expect_point(reader: &BrokerClient, ids: &[EntityId]) -> Result<()> {
    let expected = Geometry::from(Shape::Point(Position::try_new(1.5, 2.5)?));
    for id in ids {
        let received = reader
            .with_responses()
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .retrieve(id)
            .send()
            .await?;
        expect_that!(
            received.outcome.body(),
            has_attribute("location", geo_property().geometry(expected.clone())),
            "{id}"
        );
        let text = String::from_utf8_lossy(&received.body);
        expect_that!(text, not(contains_substring(r#""@type""#)), "{id}");
        expect_that!(text, not(contains_substring(r#""tps""#)), "{id}");
    }
    Ok(())
}

/// Pins: Create Entity as application/ld+json under a body @context aliasing `@type` as `tps` (plain, and with a
/// `@set` container) whose geometry writes its type as `type`, `@type` or `tps` answers 201 each time, and Retrieve
/// Entity under the Core @context and under a Link to a served @context aliasing `tps` answers `location` as the same
/// Point, its type under `type`, with neither `@type` nor `tps` in the answer
/// Clause: 4.4, 4.7.1, 5.5.7, 5.6.1, JSON-LD 1.1 section 4.1.6
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9070_the_three_spellings_of_a_geometrys_type_create_the_same_geo_property() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let contexts = RemoteContexts::start().await?;
    contexts
        .serve("ctx/type-alias.jsonld", r#"{"@context": {"tps": "@type"}}"#, Some("application/ld+json"))
        .await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let mut ids = Vec::new();
    for (index, (context, value)) in WRITTEN.into_iter().enumerate() {
        let id = namespace.urn("Vehicle", index)?;
        let vehicle = Entity::builder().id(id.clone()).entity_type(vehicle_type.clone()).build()?;
        // The model writes a geometry's type as `type` only, so `location` is written as text.
        let location: RawJson = format!(r#"{{"type": "GeoProperty", "value": {value}}}"#).parse()?;
        let document = UncheckedDocument::from_entity(&vehicle, Lossless::Normalized).set_member("location", &location);
        let writer = broker
            .with_context(Context::Multiple(vec![ContextEntry::Inline(context.parse::<InlineContext>()?), core_entry()?]))?
            .with_context_delivery(ContextDelivery::LdJsonBody);
        let request = writer.unchecked(&CreateEntity::builder().entity(&vehicle).build())?.document(&document);
        expect_that!(&writer.send_unchecked(request).await, answered(StatusCode::CREATED), "{value}");
        ids.push(id);
    }
    expect_point(&broker, &ids).await?;
    let linked = broker.with_context(Context::Single(contexts.reference("ctx/type-alias.jsonld")?))?;
    expect_point(&linked, &ids).await?;
    Ok(())
}
