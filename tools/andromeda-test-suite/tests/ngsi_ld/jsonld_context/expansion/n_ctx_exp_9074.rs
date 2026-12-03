//! A geometry holding at id or an alias of it is read.

use andromeda_test_suite::{
    broker,
    core_context::core_entry,
    geometry_matcher::geometry,
    geometry_members::geo_property_geometry,
    namespace::Namespace,
    problem::answered,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{ContextDelivery, UncheckedDocument, headers::Accept, operation::CreateEntity},
    model::{Context, ContextEntry, Entity, InlineContext, Lossless, NgsiLdMediaType, RawJson, Value},
};

/// Pins: Create Entity whose `location` geometry writes the member `id` as `id`, as `@id`, and as `ident` under a
/// body @context aliasing `@id` as `ident`, answers 201 each time, and Retrieve Entity answers the same Point with
/// neither `@id` nor `ident` in the answer
/// Clause: 4.4, 4.7.1, 5.5.7, IETF RFC 7946 section 6.1
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9074_a_geometry_holding_at_id_or_an_alias_of_it_is_read() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let aliasing = broker
        .with_context(Context::Multiple(vec![
            ContextEntry::Inline(r#"{"ident": "@id"}"#.parse::<InlineContext>()?),
            core_entry()?,
        ]))?
        .with_context_delivery(ContextDelivery::LdJsonBody);
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let geometry_id = format!("urn:ngsi-ld:Geometry:{namespace}-1");
    for (suffix, spelling, writer) in [("plain", "id", &broker), ("keyword", "@id", &broker), ("alias", "ident", &aliasing)] {
        let id = namespace.urn("Vehicle", suffix)?;
        let vehicle = Entity::builder().id(id.clone()).entity_type(vehicle_type.clone()).build()?;
        // The model holds a geometry as a geometry, so the keyword spellings of its member are written as text.
        let location: RawJson =
            format!(r#"{{"type": "GeoProperty", "value": {{"type": "Point", "coordinates": [1.5, 2.5], "{spelling}": "{geometry_id}"}}}}"#).parse()?;
        let document = UncheckedDocument::from_entity(&vehicle, Lossless::Normalized).set_member("location", &location);
        let request = writer.unchecked(&CreateEntity::builder().entity(&vehicle).build())?.document(&document);
        expect_that!(&writer.send_unchecked(request).await, answered(StatusCode::CREATED), "{spelling}");
        let received = broker
            .with_responses()
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .retrieve(&id)
            .send()
            .await?;
        let written = geo_property_geometry(received.outcome.body(), "location");
        expect_that!(
            written,
            some(
                geometry()
                    .of_type("Point")
                    .ordinate([0], Value::Number("1.5".parse()?))
                    .ordinate([1], Value::Number("2.5".parse()?))
            ),
            "{spelling}"
        );
        let text = String::from_utf8_lossy(&received.body);
        expect_that!(text, not(contains_substring(r#""@id""#)), "{spelling}");
        expect_that!(text, not(contains_substring(r#""ident""#)), "{spelling}");
    }
    Ok(())
}
