//! The corpus entities holding JSON literals.
//!
//! A JSON literal is data the request context never reshapes (clauses
//! 4.5.24.2, 5.5.7 and 4.6.4), so an array of zero, one or two elements and an
//! array of arrays each read back as written, in the three spellings a client
//! writes one: the `json` of a `JsonProperty`, a member of a structured value
//! under a term typed `@json`, and a Property value written as a `@json` value
//! object. A second entity holds an object, a string, a number and `null` in
//! the same spellings. Beside them stand six generated entities holding `@json`
//! value objects with array values among unrelated members, each with the
//! context it is written under and the one it is read under.

use crate::differential_tests::corpus::{Written, written};
use andromeda_json_literal::JsonLiteral;
use andromeda_jsonld::context_spec::ContextSpec;
use serde_json::{Value, json};

/// The IRI the `settings` term of the JSON literal contexts names.
pub(crate) const SETTINGS: &str = "https://example.org/settings";

/// The NGSI-LD `hasValue` IRI.
const HAS_VALUE: &str = "https://uri.etsi.org/ngsi-ld/hasValue";

/// Every array shape a JSON literal array takes here: empty, one element, two
/// elements, and an array of arrays.
pub(crate) fn array_literals() -> [Value; 5] {
    [json!([]), json!([1]), json!([[1, 2]]), json!([1, 2]), json!([{"code": "a"}])]
}

/// The JSON literals that are no array: an object, a string, a number.
pub(crate) fn other_literals() -> [Value; 3] {
    [json!({"code": "a"}), json!("s"), json!(5)]
}

/// A body context.
pub(crate) fn body_context(context: &Value) -> ContextSpec {
    ContextSpec::from_body(JsonLiteral::admit(&context.to_string()).expect("an admissible context"))
}

/// The term `settings`, typed `@json`, which a structured value's member is
/// written under.
pub(crate) fn settings_term() -> Value {
    json!({"settings": {"@id": SETTINGS, "@type": "@json"}})
}

/// The terms a JSON literal is read through: `settings` typed `@json`, and
/// `v` for `hasValue` typed `@json`.
pub(crate) fn json_literal_terms() -> Value {
    json!({"settings": {"@id": SETTINGS, "@type": "@json"}, "v": {"@id": HAS_VALUE, "@type": "@json"}})
}

/// The entity holding a JSON literal array of every shape in every spelling.
pub(crate) fn json_literal_arrays() -> Value {
    json!({
        "id": "urn:ngsi-ld:Thing:json-literal-arrays",
        "type": "Thing",
        "ticketsEmpty": {"type": "JsonProperty", "json": []},
        "ticketsOne": {"type": "JsonProperty", "json": [{"code": "a"}]},
        "ticketsTwo": {"type": "JsonProperty", "json": [{"a": 1}, {"b": 2}]},
        "ticketsNested": {"type": "JsonProperty", "json": [[1, 2]]},
        "settingsEmpty": {"type": "Property", "value": {"settings": []}},
        "settingsOne": {"type": "Property", "value": {"settings": [1]}},
        "settingsNested": {"type": "Property", "value": {"settings": [[1, 2]]}},
        "settingsTwo": {"type": "Property", "value": {"settings": [1, 2]}},
        "literalEmpty": {"type": "Property", "value": {"@value": [], "@type": "@json"}},
        "literalOne": {"type": "Property", "value": {"@value": [{"code": "a"}], "@type": "@json"}},
        "literalNested": {"type": "Property", "value": {"@value": [[1, 2]], "@type": "@json"}},
        "literalTwo": {"type": "Property", "value": {"@value": [1, 2], "@type": "@json"}}
    })
}

/// The entity holding a JSON literal that is no array in every spelling.
pub(crate) fn json_literal_others() -> Value {
    json!({
        "id": "urn:ngsi-ld:Thing:json-literal-others",
        "type": "Thing",
        "ticketsObject": {"type": "JsonProperty", "json": {"code": "a"}},
        "ticketsString": {"type": "JsonProperty", "json": "s"},
        "ticketsNumber": {"type": "JsonProperty", "json": 5},
        "settingsObject": {"type": "Property", "value": {"settings": {"code": "a"}}},
        "settingsString": {"type": "Property", "value": {"settings": "s"}},
        "settingsNumber": {"type": "Property", "value": {"settings": 5}},
        "settingsNull": {"type": "Property", "value": {"settings": null}},
        "literalObject": {"type": "Property", "value": {"@value": {"code": "a"}, "@type": "@json"}},
        "literalString": {"type": "Property", "value": {"@value": "s", "@type": "@json"}},
        "literalNumber": {"type": "Property", "value": {"@value": 5, "@type": "@json"}}
    })
}

/// The corpus entities holding JSON literals, each written under the context
/// it was written under.
pub(crate) fn json_literal_entities() -> Vec<Written> {
    let mut entities = vec![
        written("json-literal-arrays", json_literal_arrays(), body_context(&settings_term())),
        written("json-literal-others", json_literal_others(), body_context(&settings_term())),
    ];
    entities.extend(generated_cases().into_iter().map(|case| written(case.name, case.entity, case.written_under)));
    entities
}

/// One generated entity.
pub(crate) struct GeneratedCase {
    /// The case, by the seed it was generated from.
    pub(crate) name: &'static str,
    /// The entity as a client writes it.
    pub(crate) entity: Value,
    /// The context it was written under.
    pub(crate) written_under: ContextSpec,
    /// The context it was read under.
    pub(crate) read_under: ContextSpec,
}

/// A case written under the core context alone.
fn read_under(name: &'static str, entity: Value, read: &Value) -> GeneratedCase {
    GeneratedCase {
        name,
        entity,
        written_under: ContextSpec::none(),
        read_under: body_context(read),
    }
}

/// The six generated entities, each read under a context with a term for
/// `hasValue` typed `@json`.
pub(crate) fn generated_cases() -> Vec<GeneratedCase> {
    vec![gen_107956(), gen_119826(), gen_204265(), gen_227677(), gen_239250(), gen_250116()]
}

/// An empty array as a Property value, beside a `@base` and a `@set` term.
fn gen_107956() -> GeneratedCase {
    read_under(
        "gen-107956",
        json!({
            "id": "http://example.org/ns/a0",
            "type": "Thing",
            "http://example.org/ns/a5": {"type": "Property", "value": "x", "observedAt": "2020-08-01T12:03:00Z", "unitCode": "MTR"},
            "http://example.org/ns/a1": {
                "type": "Property", "value": {"@value": [], "@type": "@json"}, "datasetId": "urn:ngsi-ld:Dataset:obd",
                "quality": {"type": "Property", "value": 924, "unitCode": "KMH"}
            }
        }),
        &json!({
            "t0": {"@type": "http://www.w3.org/2001/XMLSchema#string", "@container": "@set", "@id": "https://uri.etsi.org/ngsi-ld/default-context/street"},
            "t1": {"@type": "https://uri.etsi.org/ngsi-ld/DateTime", "@id": "https://uri.etsi.org/ngsi-ld/default-context/street"},
            "@base": "https://example.com/x/y",
            "v": {"@type": "@json", "@id": HAS_VALUE},
            "ot": {"@language": "en", "@id": "https://uri.etsi.org/ngsi-ld/hasObjectType"}
        }),
    )
}

/// An array holding an object, a value object and an array, as a Property
/// value, beside `@list` and `@index` terms and a prefix.
fn gen_119826() -> GeneratedCase {
    read_under(
        "gen-119826",
        json!({
            "id": "urn:ngsi-ld:Thing:1",
            "type": "http://example.org/things/Kind",
            "http://example.org/ns/a1": {
                "type": "Property",
                "value": {"@value": [{"k3": 0.5}, {"@value": "2020-08-01T12:03:00Z", "@type": "DateTime"}, [true, 0]], "@type": "@json"},
                "accuracy": {"type": "Relationship", "object": "urn:ngsi-ld:Thing:2"}
            }
        }),
        &json!({
            "t0": {"@type": "https://uri.etsi.org/ngsi-ld/DateTime", "@id": "http://example.org/ns/a0"},
            "t1": {"@container": "@list", "@id": "http://example.org/ns/a1"},
            "t2": {"@direction": null, "@id": "http://example.org/ns/a4"},
            "t3": {"@type": "@json", "@container": "@index", "@id": "https://uri.etsi.org/ngsi-ld/default-context/nested"},
            "t4": {"@type": "http://www.w3.org/2001/XMLSchema#integer", "@container": "@index", "@id": "https://uri.etsi.org/ngsi-ld/default-context/k1"},
            "ux": "urn:x:",
            "gj": "https://purl.org/geojson/vocab#",
            "pfx": {"@id": "urn:ngsi-ld:Thing", "@prefix": true},
            "v": {"@type": "@json", "@id": HAS_VALUE},
            "ca": {"@language": "fr", "@id": "https://uri.etsi.org/ngsi-ld/createdAt"}
        }),
    )
}

/// Two datasets each holding an empty array as a Property value, beside the
/// context's own definition of `coordinates`, which the core context appended
/// last replaces.
fn gen_204265() -> GeneratedCase {
    read_under(
        "gen-204265",
        json!({
            "id": "http://example.org/entities/e2",
            "type": "http://example.org/things/Kind",
            "http://example.org/ns/a5": [
                {"type": "Property", "value": {"@value": [], "@type": "@json"}, "datasetId": "urn:ngsi-ld:Dataset:a"},
                {"type": "Property", "value": {"@value": [], "@type": "@json"}, "datasetId": "urn:ngsi-ld:Dataset:b"}
            ],
            "http://example.org/ns/a4": {"type": "Property", "value": {"@value": "a b", "@direction": "rtl"}, "observedAt": "2025-01-01T00:00:00.123Z"}
        }),
        &json!({
            "o": {"@type": "https://uri.etsi.org/ngsi-ld/Time", "@id": "https://uri.etsi.org/ngsi-ld/hasObject"},
            "val": {"@type": "@json", "@id": HAS_VALUE},
            "coordinates": {"@id": "https://purl.org/geojson/vocab#coordinates", "@container": "@list"}
        }),
    )
}

/// Nested arrays as a Property value, beside a `@vocab` and an attribute term
/// typed `@json`.
fn gen_227677() -> GeneratedCase {
    read_under(
        "gen-227677",
        json!({
            "id": "urn:ngsi-ld:Person:bob",
            "type": ["Vehicle", "http://example.org/vehicle/Car"],
            "http://example.org/ns/a1": {
                "type": "Property",
                "value": {"@value": [{"k3": 413}, [[{"k2": 100}, 482], "null"], [true]], "@type": "@json"},
                "accuracy": {"type": "ListProperty", "valueList": [888, 743, false], "datasetId": "http://example.org/ns/ds", "observedAt": "2025-12-31T23:59:59.999999Z"}
            },
            "owner": {"type": "Property", "value": {"@value": "ex:foo", "@direction": "ltr"}}
        }),
        &json!({
            "t0": {"@type": "@id", "@id": "https://uri.etsi.org/ngsi-ld/default-context/brand"},
            "t1": {"@type": "@json", "@id": "http://example.org/ns/a1"},
            "t2": {"@language": null, "@id": "http://example.org/ns/a5"},
            "pfx": {"@id": "urn:ngsi-ld:Thing", "@prefix": true},
            "@vocab": "http://example.org/ns/",
            "v": {"@type": "@json", "@id": HAS_VALUE},
            "obs": {"@type": "@id", "@id": "https://uri.etsi.org/ngsi-ld/observedAt"}
        }),
    )
}

/// An array of one array as a Property value, written and read under the same
/// context.
fn gen_239250() -> GeneratedCase {
    let context = json!({
        "t0": {"@direction": null, "@id": "https://uri.etsi.org/ngsi-ld/default-context/k1"},
        "full": "urn:ngsi-ld:Thing:1",
        "u": "urn:ngsi-ld:",
        "ns": "http://example.org/ns/",
        "ma": {"@type": "@json", "@id": "https://uri.etsi.org/ngsi-ld/modifiedAt"},
        "val": {"@type": "@json", "@id": HAS_VALUE}
    });
    GeneratedCase {
        name: "gen-239250",
        entity: json!({
            "id": "urn:ngsi-ld:Thing:1",
            "type": "Vehicle",
            "seq": {
                "type": "Property",
                "value": {"@value": [[100, {"k2": 2.0, "k3": {"k2": 2.0, "street": "x"}}, false]], "@type": "@json"},
                "observedAt": "2024-04-04T04:04:04Z",
                "unitCode": "KMH"
            },
            "status": {"type": "JsonProperty", "json": 12.50, "datasetId": "urn:ngsi-ld:Dataset:gps"}
        }),
        written_under: body_context(&context),
        read_under: body_context(&context),
    }
}

/// An array of one string as a Property value, beside a default direction.
fn gen_250116() -> GeneratedCase {
    read_under(
        "gen-250116",
        json!({
            "id": "urn:ngsi-ld:Vehicle:63",
            "type": ["Vehicle", "http://example.org/vehicle/Car"],
            "k": {"type": "ListProperty", "valueList": [826], "observedAt": "2025-12-31T23:59:59.999999Z"},
            "http://example.org/ns/a4": {"type": "ListRelationship", "objectList": [{"object": "urn:ngsi-ld:Thing:1"}, {"object": "http://example.org/things/t2"}]},
            "http://example.org/ns/a3": {
                "type": "Property", "value": {"@value": ["a b"], "@type": "@json"},
                "datasetId": "http://example.org/things/ds", "observedAt": "2024-04-04T04:04:04Z"
            }
        }),
        &json!({
            "t0": "http://example.org/ns/a5",
            "t1": "http://example.org/ns/a0",
            "t2": {"@type": "@json", "@id": "https://uri.etsi.org/ngsi-ld/default-context/k"},
            "pfx": {"@id": "urn:ngsi-ld:Thing", "@prefix": true},
            "full": "urn:ngsi-ld:Thing:1",
            "ns": "http://example.org/ns/",
            "@direction": "ltr",
            "v": {"@type": "@json", "@id": HAS_VALUE}
        }),
    )
}
