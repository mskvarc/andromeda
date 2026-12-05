//! The NGSI-LD Strings of the Core terms with no type mapping (`unitCode`,
//! `scope`, the clause 4.7.2 geometry string) written as value objects.
//!
//! JSON-LD 1.1 API section 6.3.2 has compaction write such a String as
//! `{"@value": ...}` under a context with a default `@language` or
//! `@direction`, so a client may write it so. A value object expands untagged
//! and a bare string under a default language tagged; the String holds
//! neither tag (Table 5.2.5-1), so either form is stored as the untagged
//! String, item by item in a Scope array mixing the two.

use crate::{
    expansion_fixture::{engine, entity},
    normalization::Normalization,
};
use serde_json::{Value, json};

/// The clause 4.7.2 string of a Point.
const POINT: &str = r#"{"type":"Point","coordinates":[1,2]}"#;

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
}
