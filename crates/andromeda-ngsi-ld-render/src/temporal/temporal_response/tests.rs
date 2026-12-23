use crate::{
    context::ResponseContext,
    error::RenderError,
    page_ceiling::PageByteCeiling,
    response::ResponseRenderer,
    structural_projection::StructuralProjection,
    temporal::temporal_response::{TemporalPayload, TemporalRepresentation, TemporalRoot},
};
use andromeda_http_headers::{language::LanguageFilter, media_type::ResponseMediaType};
use andromeda_json_literal::{JsonLiteral, raw_json::RawJson};
use andromeda_ngsi_ld_lexicon::{
    aggr_method::AggrMethod,
    attribute_name::AttributeName,
    attribute_type::AttributeType,
    spec_version::SpecVersion,
    temporal_format::TemporalFormat,
    time::date_time::NgsiLdDateTime,
    time_prop::TimeProp,
};
use andromeda_ngsi_ld_model::{
    entity_type::EntityTypeValue,
    temporal::{
        StreamExtent,
        aggregated_entity::AggregatedTemporalEntity,
        aggregation_row::{AggregationAverage, AggregationMinMax, GroupKeyValue, TemporalAggregationRow},
        period_bounds::PeriodBounds,
        temporal_attribute::TemporalAttribute,
        temporal_body::TemporalBody,
        temporal_entity::TemporalEntity,
    },
};
use andromeda_ngsi_ld_number::JsonNumber;
use andromeda_ngsi_ld_query::projection::expanded_projection_term::ExpandedProjectionTerm;
use chrono::{DateTime, Utc};
use iri_rs::IriBuf;
use pretty_assertions::assert_eq;
use sonic_rs::{JsonContainerTrait, JsonValueTrait, Value, json};
use std::str::FromStr;

/// The evolution of one vehicle holding `members`.
fn evolution(members: Value) -> TemporalBody {
    let mut document = members;
    document["id"] = json!("urn:ngsi-ld:Vehicle:1");
    document["type"] = json!("Vehicle");
    let raw = RawJson::validated(document.to_string()).expect("raw JSON");
    TemporalBody::Evolution(TemporalEntity::from_node(raw.piece()).expect("an evolution"))
}

/// The representation a request over `format` and `timeproperty` asks for.
const fn representation(format: TemporalFormat, timeproperty: TimeProp) -> TemporalRepresentation {
    TemporalRepresentation { format, timeproperty }
}

/// The body one evolution is written to, as parsed JSON.
fn written(body: &TemporalBody, representation: TemporalRepresentation, version: Option<SpecVersion>, lang: Option<&LanguageFilter>) -> Value {
    written_with(&TemporalRoot::new(body, None), representation, version, lang)
}

/// The body one root is written to, as parsed JSON.
fn written_with(root: &TemporalRoot<'_>, representation: TemporalRepresentation, version: Option<SpecVersion>, lang: Option<&LanguageFilter>) -> Value {
    sonic_rs::from_slice(&written_bytes(root, representation, version, lang)).expect("the body is JSON")
}

/// The raw bytes one root is written as.
fn written_bytes(root: &TemporalRoot<'_>, representation: TemporalRepresentation, version: Option<SpecVersion>, lang: Option<&LanguageFilter>) -> Vec<u8> {
    let mut bytes = Vec::new();
    ResponseRenderer::new(ResponseMediaType::Json, ResponseContext::Absent)
        .with_requested_version(version)
        .with_temporal(TemporalPayload::Single(*root), representation, lang)
        .render_into(&mut bytes)
        .expect("the evolution is written");
    bytes
}

const NORMALIZED: TemporalRepresentation = representation(TemporalFormat::Normalized, TimeProp::Observed);

const VALUES: TemporalRepresentation = representation(TemporalFormat::TemporalValues, TimeProp::Observed);

/// Clause 4.5.7: every attribute is the array of its instances, even one.
#[test]
fn every_attribute_is_written_as_an_array() {
    let body = evolution(json!({"speed": {"type": "Property", "value": 25, "observedAt": "2025-01-01T00:00:00Z"}}));
    assert_eq!(
        written(&body, NORMALIZED, None, None)["speed"],
        json!([{"type": "Property", "value": 25, "observedAt": "2025-01-01T00:00:00Z"}])
    );
}

/// Clause 4.5.0: a deleted instance is its family's null encoding and the
/// `deletedAt` it is deleted at.
#[test]
fn a_tombstone_is_written_as_the_family_null() {
    let body = evolution(json!({
        "speed": [{"type": "Property", "value": "urn:ngsi-ld:null", "deletedAt": "2025-01-01T00:00:00Z"}],
        "owner": [{"type": "Relationship", "object": "urn:ngsi-ld:null", "deletedAt": "2025-01-01T00:00:00Z"}],
        "name": [{"type": "LanguageProperty", "languageMap": {"@none": "urn:ngsi-ld:null"}, "deletedAt": "2025-01-01T00:00:00Z"}],
        "tags": [{"type": "ListProperty", "valueList": ["urn:ngsi-ld:null"], "deletedAt": "2025-01-01T00:00:00Z"}],
        "location": [{"type": "GeoProperty", "value": "urn:ngsi-ld:null", "deletedAt": "2025-01-01T00:00:00Z"}]
    }));
    let result = written(&body, NORMALIZED, None, None);
    assert_eq!(result["speed"][0]["value"], json!("urn:ngsi-ld:null"));
    assert_eq!(result["owner"][0]["object"], json!("urn:ngsi-ld:null"));
    assert_eq!(result["name"][0]["languageMap"], json!({"@none": "urn:ngsi-ld:null"}));
    assert_eq!(result["tags"][0]["valueList"], json!(["urn:ngsi-ld:null"]));
    assert_eq!(result["location"][0]["type"], json!("GeoProperty"));
    assert_eq!(result["location"][0]["value"], json!("urn:ngsi-ld:null"));
    for name in ["speed", "owner", "name", "tags", "location"] {
        assert_eq!(result[name][0]["deletedAt"], json!("2025-01-01T00:00:00Z"), "{name}");
    }
}

/// Clause 4.5.9: a pair carries the instant on the Temporal Property the query
/// ran on, so a query over `modifiedAt` pairs each value with its `modifiedAt`.
#[test]
fn temporal_values_pair_by_the_timeproperty() {
    let body = evolution(json!({"currentStatus": [
        {"type": "Property", "value": "inTransitTo", "createdAt": "2025-01-01T00:00:00Z", "modifiedAt": "2025-01-02T00:00:00Z"},
        {"type": "Property", "value": "stoppedAt", "observedAt": "2025-01-03T00:00:00Z", "createdAt": "2025-01-01T01:00:00Z", "modifiedAt": "2025-01-02T01:00:00Z"}
    ]}));
    for (timeproperty, expected) in [
        (
            TimeProp::Modified,
            json!([["inTransitTo", "2025-01-02T00:00:00Z"], ["stoppedAt", "2025-01-02T01:00:00Z"]]),
        ),
        (
            TimeProp::Created,
            json!([["inTransitTo", "2025-01-01T00:00:00Z"], ["stoppedAt", "2025-01-01T01:00:00Z"]]),
        ),
        (TimeProp::Observed, json!([["inTransitTo", null], ["stoppedAt", "2025-01-03T00:00:00Z"]])),
    ] {
        let result = written(&body, representation(TemporalFormat::TemporalValues, timeproperty), None, None);
        assert_eq!(result["currentStatus"], json!({"type": "Property", "values": expected}), "{timeproperty}");
    }
}

/// Clause 4.5.9 with clause 4.5.7: a removed Scope has no `observedAt`, so its
/// pair carries the `deletedAt` it was removed at as its instant.
#[test]
fn a_removed_scope_pair_carries_its_deleted_at_as_the_instant() {
    let body = evolution(json!({"scope": [
        {"type": "Property", "value": ["/Madrid"], "observedAt": "2025-01-01T00:00:00Z"},
        {"type": "Property", "value": "urn:ngsi-ld:null", "deletedAt": "2025-01-02T00:00:00Z"}
    ]}));
    let result = written(&body, VALUES, None, None);
    assert_eq!(result["scope"]["values"][1][1], json!("2025-01-02T00:00:00Z"));
}

/// Clause 4.5.9: one object per `datasetId`, the `datasetId` on the named one.
#[test]
fn temporal_values_split_by_dataset() {
    let body = evolution(json!({"speed": [
        {"type": "Property", "value": 25, "observedAt": "2025-01-01T00:00:00Z"},
        {"type": "Property", "value": 30, "observedAt": "2025-01-01T01:00:00Z", "datasetId": "urn:ngsi-ld:Dataset:a"},
        {"type": "Property", "value": 26, "observedAt": "2025-01-01T02:00:00Z"}
    ]}));
    assert_eq!(
        written(&body, VALUES, None, None)["speed"],
        json!([
            {"type": "Property", "values": [[25, "2025-01-01T00:00:00Z"], [26, "2025-01-01T02:00:00Z"]]},
            {"type": "Property", "datasetId": "urn:ngsi-ld:Dataset:a", "values": [[30, "2025-01-01T01:00:00Z"]]}
        ])
    );
}

/// Clause 4.5.9 keeps every family on the plural member it names, three of
/// them wrapping their value in a one-member object.
#[test]
fn temporal_values_of_each_family_use_its_plural_member() {
    let at = "2025-01-01T00:00:00Z";
    let body = evolution(json!({
        "speed": [{"type": "Property", "value": 25, "observedAt": at}],
        "location": [{"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1, 2]}, "observedAt": at}],
        "spouse": [{"type": "Relationship", "object": "urn:ngsi-ld:Person:1", "observedAt": at}],
        "says": [{"type": "LanguageProperty", "languageMap": {"en": "yes"}, "observedAt": at}],
        "gender": [{"type": "VocabProperty", "vocab": "Male", "observedAt": at}],
        "tickets": [{"type": "JsonProperty", "json": {"id": "1"}, "observedAt": at}],
        "period": [{"type": "ListProperty", "valueList": ["First", "Second"], "observedAt": at}],
        "members": [{"type": "ListRelationship", "objectList": [{"object": "urn:ngsi-ld:Person:A"}, {"object": "urn:ngsi-ld:Person:B"}], "observedAt": at}],
        "devices": [{"type": "Relationship", "object": ["urn:ngsi-ld:Device:1", "urn:ngsi-ld:Device:2"], "observedAt": at}]
    }));
    let result = written(&body, VALUES, None, None);
    assert_eq!(result["speed"]["values"], json!([[25, at]]));
    assert_eq!(result["location"]["values"], json!([[{"type": "Point", "coordinates": [1, 2]}, at]]));
    assert_eq!(result["spouse"]["objects"], json!([["urn:ngsi-ld:Person:1", at]]));
    assert_eq!(result["says"]["languageMaps"], json!([[{"languageMap": {"en": "yes"}}, at]]));
    assert_eq!(result["gender"]["vocabs"], json!([[{"vocab": "Male"}, at]]));
    assert_eq!(result["tickets"]["jsons"], json!([[{"json": {"id": "1"}}, at]]));
    assert_eq!(result["period"]["valueLists"], json!([[["First", "Second"], at]]));
    assert_eq!(
        result["members"]["objectLists"],
        json!([[["urn:ngsi-ld:Person:A", "urn:ngsi-ld:Person:B"], at]])
    );
    assert_eq!(result["devices"]["objects"], json!([[["urn:ngsi-ld:Device:1", "urn:ngsi-ld:Device:2"], at]]));
    for (name, member) in [("period", "value"), ("members", "object"), ("members", "objects"), ("period", "values")] {
        assert!(result[name].get(member).is_none(), "{name} writes no {member}: {}", result[name]);
    }
}

/// Clause 4.5.9 with clause 6.3.10: an attribute whose instances all lie past
/// the page's cut is still represented, by its family's member holding no pair,
/// and by the empty array of its datasets where the family isn't known.
#[test]
fn an_emptied_attribute_writes_an_empty_sequence() {
    let members = json!({"fuel": [{"type": "Property", "value": 1, "observedAt": "2025-01-01T00:00:00Z"}], "charge": []});
    let TemporalBody::Evolution(mut entity) = evolution(members) else {
        panic!("an evolution is built");
    };
    entity.attrs.insert(
        AttributeName::from_str("speed").expect("a name"),
        TemporalAttribute::emptied(Some(AttributeType::Property)),
    );
    entity.attrs.insert(
        AttributeName::from_str("isParked").expect("a name"),
        TemporalAttribute::emptied(Some(AttributeType::Relationship)),
    );
    let body = TemporalBody::Evolution(entity);
    let result = written(&body, VALUES, None, None);
    assert_eq!(result["speed"], json!({"type": "Property", "values": []}));
    assert_eq!(result["isParked"], json!({"type": "Relationship", "objects": []}));
    assert_eq!(result["charge"], json!([]));
    let normalized = written(&body, NORMALIZED, None, None);
    assert_eq!(normalized["speed"], json!([]));
    assert_eq!(normalized["charge"], json!([]));
}

/// Clause 4.5.9: a deletion has no instant on an observation axis, so its
/// `deletedAt` stands in for it.
#[test]
fn a_deletion_pairs_with_deleted_at() {
    let body = evolution(json!({
        "speed": [{"type": "Property", "value": "urn:ngsi-ld:null", "deletedAt": "2025-01-01T00:00:00Z"}],
        "period": [{"type": "ListProperty", "valueList": ["urn:ngsi-ld:null"], "deletedAt": "2025-01-02T00:00:00Z"}],
        "location": [{"type": "GeoProperty", "value": "urn:ngsi-ld:null", "deletedAt": "2025-01-03T00:00:00Z"}]
    }));
    let result = written(&body, VALUES, None, None);
    assert_eq!(result["speed"]["values"], json!([["urn:ngsi-ld:null", "2025-01-01T00:00:00Z"]]));
    assert_eq!(result["period"]["valueLists"], json!([[["urn:ngsi-ld:null"], "2025-01-02T00:00:00Z"]]));
    assert_eq!(result["location"]["type"], json!("GeoProperty"));
    assert_eq!(result["location"]["values"], json!([["urn:ngsi-ld:null", "2025-01-03T00:00:00Z"]]));
}

/// Clause 4.15: a `LanguageProperty` negotiated against `lang=en` is written
/// as a Property holding the string and the `lang` it is in, each instance.
#[test]
fn lang_reduces_language_properties() {
    let body = evolution(json!({"label": [
        {"type": "LanguageProperty", "languageMap": {"en": "Hello", "fr": "Bonjour"}, "observedAt": "2025-01-01T00:00:00Z"},
        {"type": "LanguageProperty", "languageMap": {"en": "Hi", "fr": "Salut"}, "observedAt": "2025-01-02T00:00:00Z"}
    ]}));
    let filter = LanguageFilter::parse("en").expect("a language filter");
    assert_eq!(
        written(&body, NORMALIZED, None, Some(&filter))["label"],
        json!([
            {"type": "Property", "value": "Hello", "lang": "en", "observedAt": "2025-01-01T00:00:00Z"},
            {"type": "Property", "value": "Hi", "lang": "en", "observedAt": "2025-01-02T00:00:00Z"}
        ])
    );
}

/// Clause 4.15 converts the family and the value alone: the instance keeps the
/// `instanceId` of clause 4.5.7, the system times of clause 4.8 and its
/// expiry. A deletion (clause 4.5.18.2) is the Null under `@none`, converted
/// like any other entry, at its `deletedAt`.
#[test]
fn lang_keeps_the_members_of_an_instance() {
    let body = evolution(json!({"label": [
        {
            "type": "LanguageProperty", "languageMap": {"en": "north", "nl": "noord"}, "valueType": "langString",
            "observedAt": "2025-01-01T00:00:00Z", "createdAt": "2025-01-01T00:00:01Z", "modifiedAt": "2025-01-01T00:00:02Z",
            "expiresAt": "2035-01-01T00:00:00Z", "instanceId": "urn:ngsi-ld:attribute:instance:1", "datasetId": "urn:ngsi-ld:Dataset:a",
            "accuracy": {"type": "Property", "value": 1}
        },
        {
            "type": "LanguageProperty", "languageMap": {"@none": "urn:ngsi-ld:null"},
            "deletedAt": "2025-01-02T00:00:00Z", "instanceId": "urn:ngsi-ld:attribute:instance:2"
        }
    ]}));
    let filter = LanguageFilter::parse("nl").expect("a language filter");
    assert_eq!(
        written(&body, NORMALIZED, None, Some(&filter))["label"],
        json!([
            {
                "type": "Property", "value": "noord", "lang": "nl",
                "observedAt": "2025-01-01T00:00:00Z", "createdAt": "2025-01-01T00:00:01Z", "modifiedAt": "2025-01-01T00:00:02Z",
                "expiresAt": "2035-01-01T00:00:00Z", "instanceId": "urn:ngsi-ld:attribute:instance:1", "datasetId": "urn:ngsi-ld:Dataset:a",
                "accuracy": {"type": "Property", "value": 1}
            },
            {
                "type": "Property", "value": "urn:ngsi-ld:null", "lang": "@none",
                "deletedAt": "2025-01-02T00:00:00Z", "instanceId": "urn:ngsi-ld:attribute:instance:2"
            }
        ])
    );
}

/// Clauses 4.15, 4.5.9: a `LanguageProperty` negotiated against `lang=nl` is
/// written as a Property whose pairs hold the texts, one that has no Dutch text
/// holding its `@none` default (clause 5.7.2.5), and a deletion its Null.
#[test]
fn lang_converts_the_language_maps_of_temporal_values() {
    let body = evolution(json!({"label": [
        {"type": "LanguageProperty", "languageMap": {"en": "north", "nl": "noord"}, "observedAt": "2025-01-01T00:00:00Z"},
        {"type": "LanguageProperty", "languageMap": {"en": "south", "@none": "S"}, "observedAt": "2025-01-02T00:00:00Z"},
        {"type": "LanguageProperty", "languageMap": {"nl": ["oost", "oosten"]}, "observedAt": "2025-01-03T00:00:00Z"},
        {"type": "LanguageProperty", "languageMap": {"@none": "urn:ngsi-ld:null"}, "deletedAt": "2025-01-04T00:00:00Z"},
        {"type": "LanguageProperty", "languageMap": {"nl": "west"}, "observedAt": "2025-01-01T00:00:00Z", "datasetId": "urn:ngsi-ld:Dataset:a"}
    ]}));
    let filter = LanguageFilter::parse("nl").expect("a language filter");
    assert_eq!(
        written(&body, VALUES, None, Some(&filter))["label"],
        json!([
            {"type": "Property", "values": [
                ["noord", "2025-01-01T00:00:00Z"],
                ["S", "2025-01-02T00:00:00Z"],
                [["oost", "oosten"], "2025-01-03T00:00:00Z"],
                ["urn:ngsi-ld:null", "2025-01-04T00:00:00Z"]
            ]},
            {"type": "Property", "datasetId": "urn:ngsi-ld:Dataset:a", "values": [["west", "2025-01-01T00:00:00Z"]]}
        ])
    );
}

/// Clause 4.15 with clause 6.3.10: a `LanguageProperty` whose instances all lie
/// past the page's cut is the Property the other pages answer it as.
#[test]
fn an_emptied_language_property_is_a_property_under_lang() {
    let TemporalBody::Evolution(mut entity) = evolution(json!({})) else {
        panic!("an evolution is built");
    };
    entity.attrs.insert(
        AttributeName::from_str("label").expect("a name"),
        TemporalAttribute::emptied(Some(AttributeType::LanguageProperty)),
    );
    let body = TemporalBody::Evolution(entity);
    let filter = LanguageFilter::parse("nl").expect("a language filter");
    assert_eq!(written(&body, VALUES, None, Some(&filter))["label"], json!({"type": "Property", "values": []}));
    assert_eq!(
        written(&body, VALUES, None, None)["label"],
        json!({"type": "LanguageProperty", "languageMaps": []})
    );
}

/// Clause 4.5.9 describes the object of each family by itself, its `type` and
/// its plural member, so an attribute that was a Property and is a
/// `LanguageProperty` is one object of each. Under `lang` both are Properties,
/// and one object holds them.
#[test]
fn an_attribute_of_two_families_is_one_object_of_each() {
    let body = evolution(json!({"label": [
        {"type": "Property", "value": "north", "observedAt": "2025-01-01T00:00:00Z"},
        {"type": "LanguageProperty", "languageMap": {"en": "south", "nl": "zuid"}, "observedAt": "2025-01-02T00:00:00Z"},
        {"type": "Relationship", "object": "urn:ngsi-ld:Label:1", "observedAt": "2025-01-03T00:00:00Z"}
    ]}));
    assert_eq!(
        written(&body, VALUES, None, None)["label"],
        json!([
            {"type": "Property", "values": [["north", "2025-01-01T00:00:00Z"]]},
            {"type": "LanguageProperty", "languageMaps": [[{"languageMap": {"en": "south", "nl": "zuid"}}, "2025-01-02T00:00:00Z"]]},
            {"type": "Relationship", "objects": [["urn:ngsi-ld:Label:1", "2025-01-03T00:00:00Z"]]}
        ])
    );
    let filter = LanguageFilter::parse("nl").expect("a language filter");
    assert_eq!(
        written(&body, VALUES, None, Some(&filter))["label"],
        json!([
            {"type": "Property", "values": [["north", "2025-01-01T00:00:00Z"], ["zuid", "2025-01-02T00:00:00Z"]]},
            {"type": "Relationship", "objects": [["urn:ngsi-ld:Label:1", "2025-01-03T00:00:00Z"]]}
        ])
    );
}

/// Table 4.3.6.8-1 notes 2 and 3: a target below 1.3 receives the default
/// dataset alone, whole when its family changed.
#[test]
fn a_target_below_1_3_keeps_every_family_of_the_default_dataset() {
    let body = evolution(json!({"label": [
        {"type": "Property", "value": "west", "observedAt": "2025-01-01T00:00:00Z", "datasetId": "urn:ngsi-ld:Dataset:a"},
        {"type": "Property", "value": "north", "observedAt": "2025-01-01T00:00:00Z"},
        {"type": "Relationship", "object": "urn:ngsi-ld:Label:1", "observedAt": "2025-01-02T00:00:00Z"}
    ]}));
    assert_eq!(
        written(&body, VALUES, Some(SpecVersion::new(1, 2)), None)["label"],
        json!([
            {"type": "Property", "values": [["north", "2025-01-01T00:00:00Z"]]},
            {"type": "Relationship", "objects": [["urn:ngsi-ld:Label:1", "2025-01-02T00:00:00Z"]]}
        ])
    );
}

/// RFC 3986 section 6.2.2.2: a percent-encoded reserved character is not
/// equivalent to the character, so a Temporal Evolution names the target the
/// Relationship was written with.
#[test]
fn a_percent_encoded_target_is_written_as_stored() {
    let body = evolution(json!({"owner": [{"type": "Relationship", "object": "urn:ngsi-ld%3ABuilding%3A1", "observedAt": "2025-01-01T00:00:00Z"}]}));
    assert_eq!(
        written(&body, NORMALIZED, None, None)["owner"][0]["object"],
        json!("urn:ngsi-ld%3ABuilding%3A1")
    );
    assert_eq!(
        written(&body, VALUES, None, None)["owner"]["objects"][0][0],
        json!("urn:ngsi-ld%3ABuilding%3A1")
    );
}

/// Clause 4.3.6.8 over a Temporal Evolution: the array is the sequence of
/// instances in time, not the `datasetId` set, so a 1.0 target keeps every
/// instance and the `observedAt` that places it, and loses the `datasetId`.
#[test]
fn a_conformance_target_keeps_the_sequence() {
    let body = evolution(json!({"speed": [
        {"type": "Property", "value": 1, "observedAt": "2025-01-01T00:00:00Z", "datasetId": "urn:ngsi-ld:Dataset:a"},
        {"type": "Property", "value": 2, "observedAt": "2025-01-02T00:00:00Z", "datasetId": "urn:ngsi-ld:Dataset:a"},
        {"type": "Property", "value": 3, "observedAt": "2025-01-03T00:00:00Z", "datasetId": "urn:ngsi-ld:Dataset:a"}
    ]}));
    let result = written(&body, NORMALIZED, Some(SpecVersion::V1_0), None);
    let instances = result["speed"].as_array().expect("an array of instances");
    assert_eq!(instances.len(), 3);
    for instance in instances {
        assert!(instance.get("observedAt").is_some(), "{instance}");
        assert!(instance.get("datasetId").is_none(), "{instance}");
    }
}

/// Clause 4.3.6.8: a `LanguageProperty` the target never defined is a Property
/// holding the map, which renames its plural member in the simplified
/// representation and writes the bare map.
#[test]
fn a_conformance_target_renames_the_plural_member() {
    let body = evolution(json!({"says": [{"type": "LanguageProperty", "languageMap": {"en": "yes"}, "observedAt": "2025-01-01T00:00:00Z"}]}));
    assert_eq!(
        written(&body, VALUES, Some(SpecVersion::new(1, 2)), None)["says"],
        json!({"type": "Property", "values": [[{"en": "yes"}, "2025-01-01T00:00:00Z"]]})
    );
}

/// Clause 4.21: a `pick` that does not list `type` omits it.
#[test]
fn pick_without_type_omits_the_type() {
    let body = evolution(json!({"speed": [{"type": "Property", "value": 1, "observedAt": "2025-01-01T00:00:00Z"}]}));
    let pick = [ExpandedProjectionTerm::Id];
    let projection = StructuralProjection::new(&pick, &[]);
    let result = written_with(&TemporalRoot::new(&body, Some(projection)), NORMALIZED, None, None);
    assert_eq!(result["id"], json!("urn:ngsi-ld:Vehicle:1"));
    assert!(result.get("type").is_none(), "{result}");
}

const WEIGHT: &str = "https://uri.etsi.org/ngsi-ld/default-context/weight";

fn instant(raw: &str) -> DateTime<Utc> {
    raw.parse::<NgsiLdDateTime>().expect("valid instant").get()
}

/// One period of one attribute instance, no method having obtained a value.
fn bucket(start: &str, end: &str) -> TemporalAggregationRow {
    TemporalAggregationRow {
        attribute_name: WEIGHT.parse().expect("valid attribute name"),
        attribute_type: AttributeType::Property,
        dataset_id: None,
        period: PeriodBounds {
            start: instant(start),
            end: instant(end),
        },
        avg: None,
        min: None,
        max: None,
        sum: None,
        sumsq: None,
        stddev: None,
        total_count: None,
        distinct_count: None,
        group_keys: Vec::new(),
        stream_extent: StreamExtent::Whole,
    }
}

/// The hour from midnight of one attribute instance, no method having obtained
/// a value.
fn first_hour() -> TemporalAggregationRow {
    bucket("2026-01-01T00:00:00Z", "2026-01-01T01:00:00Z")
}

/// The one triple of a method obtaining `value` over the hour from midnight.
fn over_first_hour(value: &Value) -> Value {
    json!([[value, "2026-01-01T00:00:00Z", "2026-01-01T01:00:00Z"]])
}

/// The body the aggregated evolution of `rows` is written as.
fn aggregated_bytes(rows: &[TemporalAggregationRow], methods: &[AggrMethod], depth: usize) -> Vec<u8> {
    let entity = AggregatedTemporalEntity::from_rows(
        "urn:ngsi-ld:Vehicle:1".parse().expect("an identifier"),
        EntityTypeValue::Single("Vehicle".parse().expect("a type")),
        rows,
        methods,
        depth,
        AttributeName::clone,
    );
    let body = TemporalBody::Aggregated(entity);
    let format = if depth == 0 {
        TemporalFormat::AggregatedValues
    } else {
        TemporalFormat::GroupedValues
    };
    written_bytes(&TemporalRoot::new(&body, None), representation(format, TimeProp::Observed), None, None)
}

/// The `weight` attribute of the aggregated evolution of `rows`, as parsed
/// JSON.
fn aggregated(rows: &[TemporalAggregationRow], methods: &[AggrMethod], depth: usize) -> Value {
    sonic_rs::from_slice::<Value>(&aggregated_bytes(rows, methods, depth)).expect("the body is JSON")[WEIGHT].clone()
}

/// Clause 4.5.19: the method member holds one `[value, start, end]` triple per
/// period.
#[test]
fn aggregated_values_write_method_triples() {
    let mut row = first_hour();
    row.avg = Some(AggregationAverage::Number(JsonNumber::from_str("2.5").expect("a number")));
    assert_eq!(
        aggregated(&[row], &[AggrMethod::Avg], 0),
        json!({"type": "Property", "avg": [[2.5, "2026-01-01T00:00:00Z", "2026-01-01T01:00:00Z"]]})
    );
}

/// An exact integer beyond 2^53 is written as itself.
#[test]
fn an_exact_sum_is_written_as_the_integer_it_is() {
    let mut row = first_hour();
    row.sum = Some(JsonNumber::from(9_007_199_254_740_993_i64));
    let instance = aggregated(&[row], &[AggrMethod::Sum], 0);
    assert_eq!(instance["sum"], over_first_hour(&json!(9_007_199_254_740_993_i64)));
    assert!(sonic_rs::to_string(&instance).expect("serialises").contains("9007199254740993"), "{instance}");
}

#[test]
fn every_decimal_aggregate_is_written_without_binary64_conversion() {
    let exact = |value: &str| JsonNumber::from_str(value).expect("supported exact aggregate");
    let mut row = first_hour();
    row.avg = Some(AggregationAverage::Number(exact("0.150000000000000005")));
    row.min = Some(AggregationMinMax::Number(exact("0.100000000000000005")));
    row.max = Some(AggregationMinMax::Number(exact("0.200000000000000005")));
    row.sum = Some(exact("0.300000000000000010"));
    row.sumsq = Some(exact("0.050000000000000003000000000000000050"));
    row.stddev = Some(exact("0.070710678118654752"));
    let written = aggregated_bytes(
        &[row],
        &[
            AggrMethod::Avg,
            AggrMethod::Min,
            AggrMethod::Max,
            AggrMethod::Sum,
            AggrMethod::SumSq,
            AggrMethod::StdDev,
        ],
        0,
    );
    let encoded = String::from_utf8(written).expect("the body is UTF-8");
    for expected in [
        "0.150000000000000005",
        "0.100000000000000005",
        "0.200000000000000005",
        "0.30000000000000001",
        "0.05000000000000000300000000000000005",
        "0.070710678118654752",
    ] {
        assert!(encoded.contains(expected), "missing {expected} in {encoded}");
    }
}

/// Every extremum family is written in its own JSON shape, and an instant with
/// the sub-second precision it was observed with.
#[test]
fn each_extremum_family_is_written_in_its_own_json_shape() {
    let cases = [
        (AggregationMinMax::Number(JsonNumber::try_from(1.5).expect("a finite number")), json!(1.5)),
        (AggregationMinMax::String("alpha".to_owned()), json!("alpha")),
        (AggregationMinMax::Boolean(false), json!(false)),
        (
            AggregationMinMax::DateTime(instant("2026-01-01T08:39:59.810Z")),
            json!("2026-01-01T08:39:59.810Z"),
        ),
    ];
    for (extremum, expected) in cases {
        let mut row = first_hour();
        row.min = Some(extremum.clone());
        let instance = aggregated(&[row], &[AggrMethod::Min], 0);
        assert_eq!(instance["min"], over_first_hour(&expected), "{extremum:?}");
    }
}

/// Clause 4.5.0 rules null out as a value, so a period a method obtains no
/// value for has no element: a method with no value at all is written as an
/// empty array beside the others.
#[test]
fn a_method_without_a_value_is_written_as_an_empty_array() {
    let mut second = bucket("2026-01-01T01:00:00Z", "2026-01-01T02:00:00Z");
    second.total_count = Some(1);
    second.max = Some(AggregationMinMax::String("open".to_owned()));
    let mut first = first_hour();
    first.total_count = Some(2);
    let instance = aggregated(&[first, second], &[AggrMethod::Avg, AggrMethod::Max, AggrMethod::TotalCount], 0);
    assert_eq!(
        instance,
        json!({
            "type": "Property",
            "avg": [],
            "max": [["open", "2026-01-01T01:00:00Z", "2026-01-01T02:00:00Z"]],
            "totalCount": [
                [2, "2026-01-01T00:00:00Z", "2026-01-01T01:00:00Z"],
                [1, "2026-01-01T01:00:00Z", "2026-01-01T02:00:00Z"],
            ],
        })
    );
}

/// Every method of a grouped aggregation names the same groups, a group the
/// method obtains no value in holding an empty array.
#[test]
fn a_group_without_a_value_is_written_as_an_empty_array() {
    let mut deviating = grouped_bucket(2, vec![GroupKeyValue::Value("GRM".to_owned())]);
    deviating.stddev = Some(JsonNumber::from(3));
    let single = grouped_bucket(1, vec![GroupKeyValue::Value("KGM".to_owned())]);
    let instance = aggregated(&[deviating, single], &[AggrMethod::StdDev, AggrMethod::TotalCount], 1);
    assert_eq!(instance["stddev"], json!({"GRM": over_first_hour(&json!(3)), "KGM": []}));
    assert_eq!(
        instance["totalCount"],
        json!({"GRM": over_first_hour(&json!(2)), "KGM": over_first_hour(&json!(1))})
    );
}

/// Bucket bounds derived from a `timeAt` carrying milliseconds are written
/// with them.
#[test]
fn bucket_bounds_keep_the_sub_second_precision_of_the_window() {
    let mut row = bucket("2026-01-01T00:00:00.050Z", "2026-01-01T00:00:00.200Z");
    row.total_count = Some(1);
    let instance = aggregated(&[row], &[AggrMethod::TotalCount], 0);
    assert_eq!(instance["totalCount"], json!([[1, "2026-01-01T00:00:00.050Z", "2026-01-01T00:00:00.200Z"]]));
}

/// Clause 4.5.4: two instances told apart by `datasetId` are an array of two
/// objects.
#[test]
fn two_dataset_instances_are_written_as_an_array_of_instances() {
    let mut default_instance = first_hour();
    default_instance.total_count = Some(1);
    let mut named_instance = first_hour();
    named_instance.dataset_id = Some("urn:ngsi-ld:Dataset:one".parse().expect("valid dataset id"));
    named_instance.total_count = Some(4);
    let instance = aggregated(&[default_instance, named_instance], &[AggrMethod::TotalCount], 0);
    let instances = instance.as_array().expect("two instances are an array");
    assert_eq!(instances.len(), 2, "{instance}");
    assert_eq!(instances[1]["datasetId"], json!("urn:ngsi-ld:Dataset:one"));
}

fn grouped_bucket(count: i64, keys: Vec<GroupKeyValue>) -> TemporalAggregationRow {
    let mut row = first_hour();
    row.total_count = Some(count);
    row.group_keys = keys;
    row
}

/// Grouping terms nest a map keyed by the group value
/// between the method member and its triples, absent as `@none` and Null as
/// `urn:ngsi-ld:null`.
#[test]
fn grouping_terms_nest_maps_keyed_by_the_group_value() {
    let by_unit = aggregated(
        &[
            grouped_bucket(2, vec![GroupKeyValue::Value("KGM".to_owned())]),
            grouped_bucket(3, vec![GroupKeyValue::Value("LBR".to_owned())]),
        ],
        &[AggrMethod::TotalCount],
        1,
    );
    assert_eq!(by_unit["totalCount"]["KGM"], over_first_hour(&json!(2)));
    assert_eq!(by_unit["totalCount"]["LBR"], over_first_hour(&json!(3)));

    let by_day = aggregated(
        &[grouped_bucket(
            5,
            vec![GroupKeyValue::Value("KGM".to_owned()), GroupKeyValue::Value("2026-01-01T00:00:00Z".to_owned())],
        )],
        &[AggrMethod::TotalCount],
        2,
    );
    assert_eq!(by_day["totalCount"]["KGM"]["2026-01-01T00:00:00Z"], over_first_hour(&json!(5)));

    let reserved = aggregated(
        &[grouped_bucket(1, vec![GroupKeyValue::Absent]), grouped_bucket(2, vec![GroupKeyValue::Null])],
        &[AggrMethod::TotalCount],
        1,
    );
    assert_eq!(reserved["totalCount"]["@none"], over_first_hour(&json!(1)));
    assert_eq!(reserved["totalCount"]["urn:ngsi-ld:null"], over_first_hour(&json!(2)));
}

/// Clause 4.3.6.8 over an aggregated entity: below 1.3 the `datasetId` set
/// collapses to its default instance.
#[test]
fn an_aggregated_entity_collapses_its_dataset_set_below_1_3() {
    let mut default_instance = first_hour();
    default_instance.total_count = Some(1);
    let mut named_instance = first_hour();
    named_instance.dataset_id = Some("urn:ngsi-ld:Dataset:one".parse().expect("valid dataset id"));
    named_instance.total_count = Some(4);
    let entity = AggregatedTemporalEntity::from_rows(
        "urn:ngsi-ld:Vehicle:1".parse().expect("an identifier"),
        EntityTypeValue::Single("Vehicle".parse().expect("a type")),
        &[default_instance, named_instance],
        &[AggrMethod::TotalCount],
        0,
        AttributeName::clone,
    );
    let body = TemporalBody::Aggregated(entity);
    let result = written(
        &body,
        representation(TemporalFormat::AggregatedValues, TimeProp::Observed),
        Some(SpecVersion::V1_0),
        None,
    );
    assert!(result[WEIGHT].is_object(), "{result}");
    assert!(result[WEIGHT].get("datasetId").is_none(), "{result}");
}

/// Clause 5.7.3.5 reduces "every Entity within the payload body" whatever its
/// representation, so `id` and `type` follow the keyword rule of clause 4.21 in
/// an aggregated one too; `@context` is no Entity member and stays.
#[test]
fn an_aggregated_entity_writes_the_id_and_type_its_projection_keeps() {
    let mut row = first_hour();
    row.total_count = Some(1);
    let body = TemporalBody::Aggregated(AggregatedTemporalEntity::from_rows(
        "urn:ngsi-ld:Vehicle:1".parse().expect("an identifier"),
        EntityTypeValue::Single("Vehicle".parse().expect("a type")),
        &[row],
        &[AggrMethod::TotalCount],
        0,
        AttributeName::clone,
    ));
    let weight = [ExpandedProjectionTerm::Attribute {
        iri: IriBuf::new(WEIGHT.to_owned()).expect("valid IRI"),
        linked: Vec::new(),
    }];
    let members = |pick: &[ExpandedProjectionTerm], omit: &[ExpandedProjectionTerm]| {
        let root = TemporalRoot::new(&body, Some(StructuralProjection::new(pick, omit)));
        let text = embedded_root_text(&root, representation(TemporalFormat::AggregatedValues, TimeProp::Observed));
        let written: Value = sonic_rs::from_str(&text).expect("the body is JSON");
        ["@context", "id", "type", WEIGHT].map(|member| written.get(member).is_some())
    };
    assert_eq!(members(&weight, &[]), [true, false, false, true]);
    assert_eq!(members(&[ExpandedProjectionTerm::Id], &[]), [true, true, false, true]);
    assert_eq!(members(&[], &[ExpandedProjectionTerm::Id]), [true, false, true, true]);
    assert_eq!(members(&[], &[]), [true, true, true, true]);
}

/// The raw text `body` is written as with an embedded `@context`.
fn embedded_text(body: &TemporalBody, representation: TemporalRepresentation) -> String {
    embedded_root_text(&TemporalRoot::new(body, None), representation)
}

/// The raw text `root` is written as with an embedded `@context`.
fn embedded_root_text(root: &TemporalRoot<'_>, representation: TemporalRepresentation) -> String {
    let context = JsonLiteral::admit(r#""https://example.org/ctx.jsonld""#).expect("an admissible literal");
    let mut bytes = Vec::new();
    ResponseRenderer::new(ResponseMediaType::JsonLd, ResponseContext::Body(context))
        .with_temporal(TemporalPayload::Single(*root), representation, None)
        .render_into(&mut bytes)
        .expect("the evolution is written");
    String::from_utf8(bytes).expect("a JSON body is UTF-8")
}

/// Clause 6.3.6: `@context` is the first member of a Temporal Evolution in
/// the normalized, simplified and aggregated representations.
#[test]
fn a_response_context_member_comes_first_in_every_temporal_body() {
    let evolution = evolution(json!({"speed": {"type": "Property", "value": 25, "observedAt": "2025-01-01T00:00:00Z"}}));
    for representation in [NORMALIZED, VALUES] {
        let text = embedded_text(&evolution, representation);
        assert!(text.starts_with(r#"{"@context":"https://example.org/ctx.jsonld","#), "{text}");
    }
    let mut row = first_hour();
    row.total_count = Some(1);
    let aggregate = TemporalBody::Aggregated(AggregatedTemporalEntity::from_rows(
        "urn:ngsi-ld:Vehicle:1".parse().expect("an identifier"),
        EntityTypeValue::Single("Vehicle".parse().expect("a type")),
        &[row],
        &[AggrMethod::TotalCount],
        0,
        AttributeName::clone,
    ));
    let text = embedded_text(&aggregate, representation(TemporalFormat::AggregatedValues, TimeProp::Observed));
    assert!(text.starts_with(r#"{"@context":"https://example.org/ctx.jsonld","#), "{text}");
}

/// A page of `roots` under the embedded carrier, held to `ceiling`.
fn page_text(roots: &[TemporalRoot<'_>], ceiling: usize) -> Result<String, RenderError> {
    let context = JsonLiteral::admit(r#""https://example.org/ctx.jsonld""#).expect("an admissible literal");
    let mut page = ResponseRenderer::new(ResponseMediaType::JsonLd, ResponseContext::Body(context)).start_temporal_page(
        Vec::new(),
        NORMALIZED,
        None,
        PageByteCeiling::new(ceiling),
        roots.len(),
    )?;
    for root in roots {
        page.push(root)?;
    }
    let (_, bytes) = page.finish()?;
    Ok(String::from_utf8(bytes).expect("a JSON body is UTF-8"))
}

/// Clause 6.3.6: every evolution of a page carries the body's `@context`, and
/// the page is the array of the evolutions as each is written alone.
#[test]
fn a_temporal_page_is_the_array_of_its_evolutions_each_carrying_the_context() {
    let evolution = evolution(json!({"speed": {"type": "Property", "value": 25, "observedAt": "2025-01-01T00:00:00Z"}}));
    let roots = [TemporalRoot::new(&evolution, None), TemporalRoot::new(&evolution, None)];
    let single = embedded_text(&evolution, NORMALIZED);
    assert_eq!(page_text(&roots, usize::MAX).expect("a written page"), format!("[{single},{single}]"));
}

/// The evolution that takes a page past its ceiling is refused, and the
/// refusal names the evolutions written whole before it.
#[test]
fn a_temporal_page_over_its_ceiling_is_refused_at_the_evolution_that_passes_it() {
    let evolution = evolution(json!({"speed": {"type": "Property", "value": 25, "observedAt": "2025-01-01T00:00:00Z"}}));
    let roots = [TemporalRoot::new(&evolution, None), TemporalRoot::new(&evolution, None)];
    let whole = page_text(&roots, usize::MAX).expect("a written page");
    assert_eq!(page_text(&roots, whole.len()).expect("a page at its ceiling"), whole);
    let refused = page_text(&roots, whole.len() - 2);
    let Err(RenderError::PageTooLarge(refusal)) = refused else {
        panic!("the second evolution passes the ceiling: {refused:?}");
    };
    assert!(refusal.to_string().contains("with 1 of its 2 members written"), "{refusal}");
}

/// Clause 4.5.16 defines a `GeoJSON` form for Entities only, so a temporal
/// page refuses it before anything is written.
#[test]
fn a_geojson_temporal_page_is_refused() {
    let refused = ResponseRenderer::new(ResponseMediaType::GeoJson, ResponseContext::Absent).start_temporal_page(
        Vec::new(),
        NORMALIZED,
        None,
        PageByteCeiling::new(usize::MAX),
        0,
    );
    assert!(matches!(refused, Err(RenderError::TemporalGeoJson)), "{refused:?}");
}
