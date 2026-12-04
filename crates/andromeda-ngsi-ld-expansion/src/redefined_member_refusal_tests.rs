//! A member held as written under a term that redefines its core term is not
//! judged by the typed read, so the processor's reading decides it: a value
//! no NGSI-LD member admits is refused there, by the refusal that names the
//! core member, which the HTTP binding answers with `BadRequestData` (clause
//! 5.5.4).

use crate::{entity_expansion::EntityExpansion, error::ExpansionError, normalization::Normalization};
use andromeda_json_literal::JsonLiteral;
use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
use andromeda_ngsi_ld_entity::{document::EntityDocument, member_shape::MemberShape, refusal::EntityRefusal};
use andromeda_ngsi_ld_model::{attribute::instance::AttributeValue, entity::Entity, request_body::RequestBody};
use serde_json::{Value, json};

/// What expanding the attribute `a` written as `attribute` under the body
/// context `context` gives.
async fn expanded(context: &Value, attribute: &Value) -> Result<EntityDocument, ExpansionError> {
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds");
    let spec = ContextSpec::from_body(JsonLiteral::admit(&context.to_string()).expect("an admissible context"));
    let expansion = EntityExpansion::prepare(&engine, &spec).await.expect("the context processes");
    let body = json!({"id": "urn:ngsi-ld:Thing:refused", "type": "Thing", "a": attribute}).to_string();
    let entity = Entity::<AttributeValue>::from_request_text(body.as_bytes(), expansion.context().terms().reading()).expect("the body reads");
    expansion.entity(&entity, Normalization::Entity).await
}

/// Table 5.2.6-1: a Relationship's `object` is a URI. Under a term for
/// `hasObject` with a property-scoped context, or typed `@json`, a value that
/// expands to no URI is refused naming `object`.
#[tokio::test]
async fn an_object_held_as_written_that_expands_to_no_uri_is_refused_naming_object() {
    let scoped = json!({"t": {"@id": "https://uri.etsi.org/ngsi-ld/hasObject", "@type": "@id", "@context": {"x": "https://example.org/x"}}});
    let literal = json!({"t": {"@id": "https://uri.etsi.org/ngsi-ld/hasObject", "@type": "@json"}});
    for (context, object) in [
        (&scoped, json!("bonjour")),
        (&scoped, json!("not an iri")),
        (&scoped, json!(5)),
        (&literal, json!("urn:x")),
    ] {
        let refused = expanded(context, &json!({"type": "Relationship", "t": object})).await;
        assert!(
            matches!(
                refused,
                Err(ExpansionError::Refused(EntityRefusal::Malformed {
                    member: MemberShape::Object,
                    ..
                }))
            ),
            "{object}: {refused:?}"
        );
    }
}

/// Clause 4.7.1 and IETF RFC 7946: a geometry held as written under a term
/// for `hasValue` with a property-scoped context is read as the processor
/// expands it, and one that is no valid geometry is refused for the
/// `GeoProperty` it is the value of.
#[tokio::test]
async fn a_geometry_held_as_written_that_is_no_valid_geometry_is_refused_for_its_geo_property() {
    let scoped = json!({"t": {"@id": "https://uri.etsi.org/ngsi-ld/hasValue", "@context": {"x": "https://example.org/x"}}});
    for geometry in [
        json!({"type": "Point", "coordinates": [1]}),
        json!({"type": "Point", "coordinates": [200, 100]}),
        json!({"type": "Polygon", "coordinates": [[[0, 0], [1, 1]]]}),
    ] {
        let refused = expanded(&scoped, &json!({"type": "GeoProperty", "t": geometry})).await;
        assert!(
            matches!(refused, Err(ExpansionError::Refused(EntityRefusal::GeoProperty { .. }))),
            "{geometry}: {refused:?}"
        );
    }
}
