//! The NGSI-LD Strings of the Core terms with no type mapping (`unitCode`,
//! `scope`) and the clause 4.7.2 geometry string, written as value objects.
//!
//! JSON-LD 1.1 API section 6.3.2 has compaction write such a String as
//! `{"@value": ...}` under a context with a default `@language` or
//! `@direction`, so a client may write it so. A value object expands untagged
//! and a bare string under a default language tagged; the String holds
//! neither tag (Table 5.2.5-1), so either form is stored as the untagged
//! String, item by item in a Scope array mixing the two. A geometry string, in
//! either form, is read into the geometry it encodes before expansion, so it
//! is stored as that geometry, its members included.

use crate::{
    expansion_fixture::{engine, entity},
    normalization::Normalization,
};
use andromeda_ngsi_ld_entity::{
    document::written_value::{ValueSlot, WrittenValue},
    node_id::NodeId,
};
use sonic_rs::{Value, json};

/// The clause 4.7.2 string of a Point with a `bbox` and an `id`.
const POINT: &str = r#"{"type":"Point","coordinates":[1,2],"bbox":[1,2,1,2],"id":"urn:ngsi-ld:Geometry:1"}"#;

/// An entity holding every Core String, each written as `string` writes it.
fn written(string: impl Fn(&str) -> Value) -> Value {
    json!({
        "id": "urn:ngsi-ld:Site:strings",
        "type": "Site",
        "scope": [string("/a"), "/b"],
        "temperature": {"type": "Property", "value": 21, "unitCode": string("CEL")},
        "readings": {"type": "ListProperty", "valueList": [1, 2], "unitCode": string("CEL")},
        "location": {"type": "GeoProperty", "value": string(POINT)}
    })
}

#[tokio::test]
async fn core_strings_written_as_value_objects_under_a_default_language_store_as_the_bare_strings() {
    let engine = engine();
    let mut under_language = written(|text| json!({"@value": text}));
    under_language["@context"] = json!({"@language": "fr"});
    let stored = entity(&engine, under_language, Normalization::Entity)
        .await
        .expect("the fixture expands")
        .agreed();
    let bare = entity(&engine, written(|text| json!(text)), Normalization::Entity)
        .await
        .expect("the fixture expands")
        .agreed();
    pretty_assertions::assert_eq!(stored, bare);
    let location = stored
        .attributes()
        .get("https://uri.etsi.org/ngsi-ld/location")
        .and_then(|member| member.instances().first())
        .expect("the location");
    let ValueSlot::Set(WrittenValue::Geometry(geometry)) = location.value() else {
        panic!("the location is a geometry: {:?}", location.value());
    };
    let members = geometry.members().expect("the members are kept");
    pretty_assertions::assert_eq!(members.id().map(NodeId::as_str), Some("urn:ngsi-ld:Geometry:1"));
    pretty_assertions::assert_eq!(members.bbox().map(|bbox| bbox.ordinates().collect::<Vec<_>>()), Some(vec![1.0, 2.0, 1.0, 2.0]));
}

/// Tables 5.2.4-1 and 5.2.5-1: the broker answers each String bare under any
/// context, so a client writing an answer back under the same context writes
/// the bare Strings under its default `@language` or `@direction`. Expansion
/// tags each with the default, a tag no String holds, so the entity is stored
/// as the one written bare under the Core @context.
#[tokio::test]
async fn bare_core_strings_written_under_a_default_language_or_direction_store_as_under_the_core_context() {
    let engine = engine();
    let bare = entity(&engine, written(|text| json!(text)), Normalization::Entity)
        .await
        .expect("the fixture expands")
        .agreed();
    for defaults in [
        json!({"@language": "fr"}),
        json!({"@direction": "rtl"}),
        json!({"@language": "en", "@direction": "ltr"}),
    ] {
        let mut under_defaults = written(|text| json!(text));
        under_defaults["@context"] = defaults.clone();
        let stored = entity(&engine, under_defaults, Normalization::Entity)
            .await
            .expect("the fixture expands")
            .agreed();
        pretty_assertions::assert_eq!(stored, bare, "{defaults}");
    }
}
