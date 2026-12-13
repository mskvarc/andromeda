//! A geometry string the object form would refuse is refused and creates nothing.

use andromeda_test_suite::{
    broker,
    core_context::under_inline_context,
    geometry_strings::string_member,
    json_literal_probes::Probe,
    namespace::Namespace,
    problem::{answered, problem},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::CreateEntity},
    model::{Entity, ErrorType, Lossless, NgsiLdMediaType},
};

/// Pins: Create Entity with a `GeoProperty` whose value is a JSON string that is no JSON text, a JSON array, a
/// Feature, a `GeometryCollection` or a Polygon with an open ring, or that encodes a Point carrying a member named by
/// the empty string, `@none`, `@id`, a member the body @context maps to null, a member named twice, a member holding
/// an embedded @context or a string holding U+0000, each answers 400 `BadRequestData` and creates nothing, as the same
/// geometry written as an object is refused
/// Clause: 4.6.4, 4.7.1, 4.7.2, 5.5.4, 5.5.7, IETF RFC 7946 sections 3 and 7, IETF RFC 8259 section 4
#[gtest]
#[tokio::test]
async fn n_ent_cre_9077_a_geometry_string_the_object_form_would_refuse_is_refused_and_creates_nothing() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let nulling = under_inline_context(&broker, r#"{"nulled": null}"#)?;
    let footprint = namespace.suffixed("footprint");
    let point = r#""type":"Point","coordinates":[1,2]"#;
    let unholdable = format!(r#"{{{point},"note":"a{}u0000b"}}"#, '\\');
    let cases = [
        (&broker, "POINT(1 2)".to_owned()),
        (&broker, "[1,2]".to_owned()),
        (&broker, format!(r#"{{"type":"Feature","geometry":{{{point}}},"properties":{{}}}}"#)),
        (&broker, format!(r#"{{"type":"GeometryCollection","geometries":[{{{point}}}]}}"#)),
        (&broker, r#"{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1]]]}"#.to_owned()),
        (&broker, format!(r#"{{{point},"":1}}"#)),
        (&broker, format!(r#"{{{point},"@none":1}}"#)),
        (&broker, format!(r#"{{{point},"@id":"urn:ngsi-ld:Geometry:1"}}"#)),
        (&nulling, format!(r#"{{{point},"nulled":1}}"#)),
        (&broker, format!(r#"{{{point},"x":1,"x":2}}"#)),
        (&broker, format!(r#"{{{point},"x":{{"@context":{{"@vocab":"https://example.org/"}},"y":1}}}}"#)),
        (&broker, unholdable),
    ];
    let json = broker.with_responses().with_accept(Accept::new(NgsiLdMediaType::Json));
    for (index, (writer, text)) in cases.iter().enumerate() {
        let probe = Probe::numbered(&namespace, index)?;
        let entity = Entity::builder().id(probe.id.clone()).entity_type(probe.entity_type.clone()).build()?;
        let document = UncheckedDocument::from_entity(&entity, Lossless::Normalized).set_member(&footprint, &string_member(text)?);
        let request = writer.unchecked(&CreateEntity::builder().entity(&entity).build())?.document(&document);
        expect_that!(
            &writer.send_unchecked(request).await,
            problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData),
            "{text}"
        );
        let missing = json.entities().retrieve(&probe.id).send().await;
        expect_that!(&missing, answered(StatusCode::NOT_FOUND), "{text}");
    }
    Ok(())
}
