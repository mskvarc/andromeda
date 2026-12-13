use crate::{
    node_refusal::{NodeReadError, RefusedNode},
    temporal::written_temporal_entity::WrittenTemporalEntity,
};
use andromeda_json_literal::raw_json::RawJson;

/// The body holding `attribute` under the attribute named `name`.
fn body(name: &str, attribute: &str) -> String {
    format!(r#"{{"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle","{name}":{attribute}}}"#)
}

/// What `attribute` under the attribute named `name` reads as: the text its
/// Temporal Evolution writes, or the location and the text of its refusal.
fn outcome(name: &str, attribute: &str) -> String {
    let raw = RawJson::validated(body(name, attribute)).expect("raw JSON");
    match WrittenTemporalEntity::from_node(raw.piece()) {
        Ok(entity) => sonic_rs::to_string(&entity).expect("the entity writes"),
        Err(NodeReadError::Refused(RefusedNode { path, refusal })) => format!("{path}: {refusal}"),
    }
}

#[test]
fn golden_simplified_pairs_of_every_family_unfold_to_one_instance_each() {
    let attributes = [
        r#"{"type":"Property","values":[[1.50,"2022-08-09T18:25:02Z"],[1E2,"2022-08-09T18:25:03.123Z"],[-0.0,"2022-08-09T18:25:04Z"]]}"#,
        r#"{"type":"Property","values":[["a~u00e9\"b\/c","2022-08-09T18:25:02Z"],[{"b":1,"a~u0062":[true,null,1.0]},"2022-08-09T18:25:02Z"],[[1,2.50],"2022-08-09T18:25:02Z"]]}"#,
        r#"{"type":"Relationship","objects":[["urn:ngsi-ld:Device:1","2022-08-09T18:25:02Z"],[["urn:ngsi-ld:Device:1","urn:ngsi-ld:Device:2"],"2022-08-09T18:25:02Z"]]}"#,
        r#"{"type":"LanguageProperty","languageMaps":[[{"languageMap":{"en":"yes","fr":"oui"}},"2022-08-09T18:25:02Z"]]}"#,
        r#"{"type":"JsonProperty","jsons":[[{"json":{"z":[1.0,{"y":"~u0041"}],"a":10}},"2022-08-09T18:25:02Z"],[{"json":5E-1},"2022-08-09T18:25:02Z"]]}"#,
        r#"{"type":"VocabProperty","vocabs":[[{"vocab":["Male","Female"]},"2022-08-09T18:25:02Z"]]}"#,
        r#"{"type":"ListProperty","valueLists":[[["First",2.0,{"k":1E1}],"2022-08-09T18:25:02Z"]]}"#,
        r#"{"type":"ListRelationship","objectLists":[[["urn:ngsi-ld:Person:Alice"],"2022-08-09T18:25:02Z"]]}"#,
        r#"{"type":"GeoProperty","values":[[{"type":"Point","coordinates":[1.0,2.50]},"2022-08-09T18:25:02Z"]]}"#,
    ];
    let expected = [
        r#"{"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle","attribute":[{"type":"Property","value":1.5,"observedAt":"2022-08-09T18:25:02Z"},{"type":"Property","value":100,"observedAt":"2022-08-09T18:25:03.123Z"},{"type":"Property","value":0,"observedAt":"2022-08-09T18:25:04Z"}]}"#,
        r#"{"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle","attribute":[{"type":"Property","value":"a~u00e9\"b\/c","observedAt":"2022-08-09T18:25:02Z"},{"type":"Property","value":{"b":1,"ab":[true,null,1]},"observedAt":"2022-08-09T18:25:02Z"},{"type":"Property","value":[1,2.5],"observedAt":"2022-08-09T18:25:02Z"}]}"#,
        r#"{"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle","attribute":[{"type":"Relationship","object":"urn:ngsi-ld:Device:1","observedAt":"2022-08-09T18:25:02Z"},{"type":"Relationship","object":["urn:ngsi-ld:Device:1","urn:ngsi-ld:Device:2"],"observedAt":"2022-08-09T18:25:02Z"}]}"#,
        r#"{"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle","attribute":[{"type":"LanguageProperty","languageMap":{"en":"yes","fr":"oui"},"observedAt":"2022-08-09T18:25:02Z"}]}"#,
        r#"{"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle","attribute":[{"type":"JsonProperty","json":{"z":[1,{"y":"~u0041"}],"a":10},"observedAt":"2022-08-09T18:25:02Z"},{"type":"JsonProperty","json":0.5,"observedAt":"2022-08-09T18:25:02Z"}]}"#,
        r#"{"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle","attribute":[{"type":"VocabProperty","vocab":["Male","Female"],"observedAt":"2022-08-09T18:25:02Z"}]}"#,
        r#"{"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle","attribute":[{"type":"ListProperty","valueList":["First",2,{"k":10}],"observedAt":"2022-08-09T18:25:02Z"}]}"#,
        r#"{"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle","attribute":[{"type":"ListRelationship","objectList":[{"object":"urn:ngsi-ld:Person:Alice"}],"observedAt":"2022-08-09T18:25:02Z"}]}"#,
        r#"{"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle","attribute":[{"type":"GeoProperty","value":{"type":"Point","coordinates":[1,2.5]},"observedAt":"2022-08-09T18:25:02Z"}]}"#,
    ];
    pretty_assertions::assert_eq!(
        attributes.map(|attribute| outcome("attribute", &attribute.replace("~u", "\\u"))),
        expected.map(|text| text.replace("~u", "\\u"))
    );
}

#[test]
fn golden_simplified_pair_refusals_keep_their_location() {
    let cases = [
        (
            "attribute",
            r#"{"type":"Relationship","objects":[["urn:ngsi-ld:A:1","2022-08-09T18:25:02Z"],[5,"2022-08-09T18:25:02Z"]]}"#,
        ),
        ("attribute", r#"{"type":"Property","values":[[1,"yesterday"]]}"#),
        ("attribute", r#"{"type":"Property","values":[[1,"2022-08-09T18:25:02+02:00"]]}"#),
        ("attribute", r#"{"type":"Property","values":[[null,"2022-08-09T18:25:02Z"]]}"#),
        (
            "attribute",
            r#"{"type":"LanguageProperty","languageMaps":[[{"languageMap":{"en":5}},"2022-08-09T18:25:02Z"]]}"#,
        ),
        (
            "attribute",
            r#"{"type":"JsonProperty","jsons":[[{"json":{"a":1,"a":2}},"2022-08-09T18:25:02Z"]]}"#,
        ),
        ("attribute", r#"{"type":"JsonProperty","jsons":[[{"json":null},"2022-08-09T18:25:02Z"]]}"#),
        ("attribute", r#"{"type":"Property","values":[[1e400,"2022-08-09T18:25:02Z"]]}"#),
        ("attribute", r#"{"type":"VocabProperty","vocabs":[[{"vocab":5},"2022-08-09T18:25:02Z"]]}"#),
        (
            "attribute",
            r#"{"type":"GeoProperty","values":[[{"type":"Point","coordinates":[1]},"2022-08-09T18:25:02Z"]]}"#,
        ),
        (
            "attribute",
            r#"{"type":"ListRelationship","objectLists":[[[{"id":"urn:ngsi-ld:City:1"}],"2022-08-09T18:25:02Z"]]}"#,
        ),
        ("attribute", r#"{"type":"Property","values":[[{"a":{"a":1,"a":2}},"2022-08-09T18:25:02Z"]]}"#),
        ("ngsildproof", r#"{"type":"Property","values":[[5,"2022-08-09T18:25:02Z"]]}"#),
        ("attribute", r#"{"type":"Property","values":[[1,"2022-08-09T18:25:02.1234567Z"]]}"#),
    ];
    let expected = [
        "/attribute/0/1/objects/object: invalid 'object' member: invalid type: integer `5`, expected a string or an array of strings",
        "/attribute/0/0/values/observedAt: invalid 'observedAt' member: NGSI-LD DateTime value is not written in the complete form its type defines",
        "/attribute/0/0/values/observedAt: invalid 'observedAt' member: NGSI-LD DateTime value has a trailing zone designator other than the literal character 'Z'",
        "/attribute/0/0/values/value: a JSON null stands where a value is required",
        "/attribute/0/0/languageMaps/languageMap: invalid 'languageMap' member: invalid type: integer `5`, expected a string or an array of strings under the language tag 'en'",
        "/attribute/0/0/jsons: invalid 'json' member: the member at /a is named twice in its object, and IETF RFC 8259 gives a repeated member name no meaning",
        "/attribute/0/0/jsons/json: a JSON null stands where a value is required",
        r#"{"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle","attribute":[{"type":"Property","value":1e+400,"observedAt":"2022-08-09T18:25:02Z"}]}"#,
        "/attribute/0/0/vocabs/vocab: invalid 'vocab' member: invalid type: integer `5`, expected a string or an array of strings",
        "/attribute/0/0/values/value: invalid 'value' member: GeoJSON position has too few ordinates (1); a position needs at least two, longitude and latitude (RFC 7946 section 3.1.1) (at coordinates)",
        "/attribute/0/0/objectLists/objectList: invalid 'objectList' member: an objectList entry written as an object holds the single member 'object', and this one is a node reference under 'id'",
        "/attribute/0/0/values: invalid 'value' member: the member at /a/a is named twice in its object, and IETF RFC 8259 gives a repeated member name no meaning",
        "/ngsildproof/0/0/values: the attribute carries a value that is not one JSON object, which the value of an ngsildproof is",
        "/attribute/0/0/values/observedAt: invalid 'observedAt' member: NGSI-LD DateTime value carries more than 6 fractional-second digits",
    ];
    pretty_assertions::assert_eq!(cases.map(|(name, attribute)| outcome(name, attribute)), expected.map(str::to_owned));
}

#[test]
fn golden_simplified_pair_nested_past_the_literal_limit_is_refused_where_it_nests() {
    let nested = format!("{}{}", "[".repeat(128), "]".repeat(128));
    let attribute = format!(r#"{{"type":"Property","values":[[{nested},"2022-08-09T18:25:02Z"]]}}"#);
    pretty_assertions::assert_eq!(
        outcome("attribute", &attribute),
        format!(
            "/attribute/0/0/values: invalid 'value' member: the value at {} nests deeper than the 127 levels a JSON text may have",
            "/0".repeat(127)
        )
    );
}
