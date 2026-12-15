//! The reading of attribute members from a compact node: every node written
//! where an attribute stands is read into a typed member the specification
//! defines (clauses 4.5.2.3, 4.5.5, 4.7.3 and their siblings) or refused where
//! it stands (clause 5.5.4).

use crate::{
    attribute::{
        geo_property_value::GeoPropertyValue,
        instance::{Attribute, AttributeValue},
        member_reading::MemberReading,
        merge_instance::Declaration,
        merge_member::MergeMember,
        object_list::ObjectListEntryRefusal,
        patched::Patched,
        value::NgsiLdValue,
        value_member::ValueMember,
    },
    entity::{Entity, EntityPatch},
    node_refusal::{NodeReadError, NodeRefusal, RefusedMember, RefusedNode},
    request_body::RequestBody,
};
use andromeda_json_literal::{JsonLiteral, raw_json::RawJson};
use andromeda_ngsi_ld_lexicon::{attribute_type::AttributeType, time::rendering::instant_text};
use andromeda_ngsi_ld_number::json_value::json_error_text::JsonErrorText;
use andromeda_ngsi_ld_representation::{
    attribute_type_validation::AttributeNodeFault,
    compact_node::context_reading::ContextReading,
    container_terms::{ContainerTerms, TermContainer},
    context_terms::ContextTerms,
    core_term_aliases::CoreTermAliases,
    expansion_key_terms::{ExpansionKeyTerms, TermReading},
    string_literal::StringForm,
};
use pretty_assertions::assert_eq;
use sonic_rs::{JsonValueMutTrait, Value, json};
use std::thread;

/// The member `member` reads as under the name `name`, read from its text.
fn read(name: &str, member: &Value) -> Result<AttributeValue, NodeReadError> {
    let text = RawJson::validated(member.to_string()).expect("the member is JSON");
    <AttributeValue as MemberReading>::from_node(name, text.piece())
}

/// The member as the JSON it renders back to.
fn rendered(member: &AttributeValue) -> Value {
    sonic_rs::to_string(&member)
        .and_then(|text| sonic_rs::from_str::<Value>(&text))
        .expect("an attribute member renders")
}

/// The one instance a member read as.
fn single(member: &Value) -> Attribute {
    match read("member", member) {
        Ok(AttributeValue::Single(instance)) => *instance,
        other => panic!("one instance: {other:?} from {member}"),
    }
}

/// The refusal a member reads as.
fn refused(member: &Value) -> RefusedNode {
    match read("member", member) {
        Err(NodeReadError::Refused(refused)) => refused,
        Ok(read) => panic!("refused, not {read:?}: {member}"),
    }
}

/// A JSON literal of `text`.
fn literal(text: &str) -> JsonLiteral {
    JsonLiteral::admit(text).expect("a literal")
}

/// The value a Property instance holds.
fn property_value(instance: &Attribute) -> &NgsiLdValue {
    let Attribute::Property(property) = instance else {
        panic!("a Property: {instance:?}");
    };
    property.value.read().expect("a read value")
}

/// A bare scalar is a concise Property (clause 4.5.2.3), at the top level
/// and as a sub-attribute.
#[test]
fn a_bare_scalar_member_reads_as_a_concise_property() {
    for (member, value) in [(json!(42), "42"), (json!("x"), r#""x""#), (json!(true), "true"), (json!(1.50), "1.5")] {
        assert_eq!(property_value(&single(&member)), &NgsiLdValue::from(literal(value)), "{member}");
    }
    let instance = single(&json!({"type": "Property", "value": 1, "accuracy": 0.5}));
    let accuracy = instance.common().sub_attributes.get("accuracy").expect("the sub-attribute");
    let AttributeValue::Single(accuracy) = accuracy else {
        panic!("one instance: {accuracy:?}");
    };
    assert_eq!(property_value(accuracy), &NgsiLdValue::from(literal("0.5")));
}

/// An array none of whose items is an instance is the value of a concise
/// Property, the empty array included.
#[test]
fn an_array_of_values_reads_as_a_concise_property_value() {
    for member in [json!([1, 2, 3]), json!([[1]]), json!([{"a": 1}]), json!([])] {
        let expected = literal(&member.to_string());
        assert_eq!(property_value(&single(&member)), &NgsiLdValue::from(expected), "{member}");
    }
}

/// An object with no `type` and no value member is a Property value.
#[test]
fn a_typeless_object_without_a_value_member_reads_as_a_property_value() {
    let instance = single(&json!({"street": "Main", "no": 1}));
    assert_eq!(property_value(&instance), &NgsiLdValue::from(literal(r#"{"street":"Main","no":1}"#)));
}

/// An object with no `type` carrying `value` is a Property, or a
/// `GeoProperty` when the value is a geometry (clauses 4.5.2.3 and 4.7.3).
#[test]
fn a_typeless_object_with_value_reads_as_a_property_or_geo_property() {
    let Attribute::Property(property) = single(&json!({"value": 21, "unitCode": "CEL"})) else {
        panic!("a Property");
    };
    assert_eq!(property.unit_code.map(|code| code.as_str().to_owned()).as_deref(), Some("CEL"));
    let geo = single(&json!({"value": {"type": "Point", "coordinates": [1, 2]}, "accuracy": 3}));
    let Attribute::GeoProperty(geo) = geo else {
        panic!("a GeoProperty: {geo:?}");
    };
    assert!(geo.common.sub_attributes.contains_key("accuracy"));
}

/// An object with no `type` is the family its value member names.
#[test]
fn a_typeless_object_reads_as_the_family_its_value_member_names() {
    for (member, family) in [
        (json!({"object": "urn:ngsi-ld:A:1"}), AttributeType::Relationship),
        (json!({"languageMap": {"en": "a"}}), AttributeType::LanguageProperty),
        (json!({"vocab": "x"}), AttributeType::VocabProperty),
        (json!({"valueList": [1]}), AttributeType::ListProperty),
        (json!({"objectList": ["urn:ngsi-ld:A:1"]}), AttributeType::ListRelationship),
        (json!({"json": {"k": 1}}), AttributeType::JsonProperty),
    ] {
        assert_eq!(single(&member).attribute_type(), family, "{member}");
    }
}

/// A bare geometry is a concise `GeoProperty` (clause 4.7.3).
#[test]
fn a_bare_geometry_reads_as_a_concise_geo_property() {
    let Attribute::GeoProperty(geo) = single(&json!({"type": "Point", "coordinates": [13.4, 52.5]})) else {
        panic!("a GeoProperty");
    };
    assert!(matches!(geo.value, ValueMember::Read(GeoPropertyValue::Geometry(_))));
}

/// An array of instances, some of them concise, is a multi-attribute.
#[test]
fn an_array_of_concise_instances_reads_as_a_multi_attribute() {
    let member = json!([{"value": 1, "datasetId": "urn:ngsi-ld:Dataset:a"}, {"type": "Property", "value": 2}]);
    let Ok(AttributeValue::Multiple(instances)) = read("speed", &member) else {
        panic!("a multi-attribute");
    };
    assert_eq!(instances.len(), 2);
    assert_eq!(
        instances[0].dataset_id().map(|id| id.as_str().to_owned()).as_deref(),
        Some("urn:ngsi-ld:Dataset:a")
    );
}

/// Clause 4.5.5: `"datasetId": "@none"` is the default Attribute instance on
/// every family, so it reads as an instance with no `datasetId`, and beside a
/// named instance it keeps the two instances apart.
#[test]
fn a_dataset_id_none_reads_as_the_default_instance() {
    for member in [
        json!({"type": "Property", "value": 1, "datasetId": "@none"}),
        json!({"type": "Relationship", "object": "urn:ngsi-ld:Person:1", "datasetId": "@none"}),
        json!({"type": "GeoProperty", "value": {"type": "Point", "coordinates": [13.4, 52.5]}, "datasetId": "@none"}),
        json!({"type": "LanguageProperty", "languageMap": {"fr": "Grand Place"}, "datasetId": "@none"}),
    ] {
        assert!(single(&member).dataset_id().is_none(), "{member}");
    }
    let member = json!([{"type": "Property", "value": 1, "datasetId": "@none"}, {"type": "Property", "value": 2, "datasetId": "urn:ngsi-ld:Dataset:a"}]);
    let Ok(AttributeValue::Multiple(instances)) = read("speed", &member) else {
        panic!("a multi-attribute");
    };
    assert_eq!(
        instances
            .iter()
            .map(|instance| instance.dataset_id().map(|id| id.as_str().to_owned()))
            .collect::<Vec<_>>(),
        vec![None, Some("urn:ngsi-ld:Dataset:a".to_owned())]
    );
}

/// Clause 4.6.3: a comma fraction separator is accepted in a request, on
/// `observedAt` and `expiresAt`.
#[test]
fn an_observed_at_with_a_comma_fraction_is_read_as_the_instant_it_names() {
    let attribute = single(&json!({
        "type": "Property", "value": 1,
        "observedAt": "2024-01-01T00:00:00,25Z",
        "expiresAt": "2099-01-01T00:00:00,5Z"
    }));
    let Attribute::Property(property) = attribute else {
        panic!("a Property");
    };
    pretty_assertions::assert_eq!(property.common.observed_at.map(instant_text).as_deref(), Some("2024-01-01T00:00:00.250Z"));
    pretty_assertions::assert_eq!(property.common.expires_at.map(instant_text).as_deref(), Some("2099-01-01T00:00:00.500Z"));
}

/// Clause 4.7.2: a geometry written as a JSON string reads as the geometry
/// it encodes, as the object does; a string that is no geometry is refused at
/// the value.
#[test]
fn a_string_encoded_geometry_reads_as_the_geo_property_the_object_reads_as() {
    let object = json!({"type": "Point", "coordinates": [1, 2], "bbox": [1, 2, 1, 2], "id": "urn:ngsi-ld:Geometry:1"});
    let Attribute::GeoProperty(from_string) = single(&json!({"type": "GeoProperty", "value": object.to_string()})) else {
        panic!("a GeoProperty");
    };
    let Attribute::GeoProperty(from_object) = single(&json!({"type": "GeoProperty", "value": object})) else {
        panic!("a GeoProperty");
    };
    assert!(
        matches!(&from_string.value, ValueMember::Read(GeoPropertyValue::Geometry(_))),
        "{:?}",
        from_string.value
    );
    assert_eq!(from_string.value, from_object.value);
    assert_eq!(refused(&json!({"type": "GeoProperty", "value": "not json"})).path.to_string(), "/value");
}

/// Clause 4.7.2 with clauses 4.5.5 and 4.5.6: a geometry written as a JSON
/// string is the geometry it encodes wherever a `GeoProperty` value stands, an
/// instance with a `datasetId`, an instance of a multi-attribute and a
/// sub-attribute included, and the member renders back as the object.
#[test]
fn a_string_encoded_geometry_reads_as_its_geometry_in_every_instance_and_sub_attribute() {
    let object = json!({"type": "Point", "coordinates": [1, 2], "bbox": [1, 2, 1, 2], "id": "urn:ngsi-ld:Geometry:1"});
    let written = |value: Value| {
        json!([
            {"type": "GeoProperty", "value": value},
            {"type": "GeoProperty", "datasetId": "urn:ngsi-ld:Dataset:gps", "value": value},
            {"type": "Property", "value": 1, "outline": {"type": "GeoProperty", "value": value}}
        ])
    };
    let from_string = rendered(&read("site", &written(json!(object.to_string()))).expect("the member reads"));
    assert_eq!(from_string, rendered(&read("site", &written(object.clone())).expect("the member reads")));
    assert_eq!(from_string, written(object));
}

/// The NGSI-LD Null in place of the whole member.
#[test]
fn a_bare_null_member_reads_as_the_ngsi_ld_null() {
    assert!(matches!(read("owner", &json!("urn:ngsi-ld:null")), Ok(AttributeValue::NgsiLdNull)));
}

/// Clause 4.5.0 with JSON-LD 1.1 expansion: the Null as the one element of
/// an array, as the `@id` of a node reference, or as the string of a value
/// object, the form compaction writes it in under a default language (JSON-LD
/// 1.1 API section 6.3.2), expands to the same Null, so it stands for the
/// whole member as the bare string does.
#[test]
fn every_spelling_of_the_null_in_place_of_the_member_reads_as_the_ngsi_ld_null() {
    for spelling in [
        json!(["urn:ngsi-ld:null"]),
        json!({"@id": "urn:ngsi-ld:null"}),
        json!({"id": "urn:ngsi-ld:null"}),
        json!([{"@id": "urn:ngsi-ld:null"}]),
        json!({"@value": "urn:ngsi-ld:null"}),
        json!({"@value": "urn:ngsi-ld:null", "@language": "fr"}),
        json!([{"@value": "urn:ngsi-ld:null"}]),
    ] {
        assert!(matches!(read("owner", &spelling), Ok(AttributeValue::NgsiLdNull)), "{spelling}");
    }
}

/// Clause 5.5.12: a merge removes by the Null written as a value object what
/// it removes by the bare Null, the whole member or an instance's value; under
/// the `@json` term `json` the value object is JSON data, which a merge sets.
#[test]
fn a_merge_reads_the_null_written_as_a_value_object_as_a_removal() {
    let merged = |member: &Value| {
        let text = RawJson::validated(member.to_string()).expect("the member is JSON");
        <MergeMember as MemberReading>::from_node("owner", text.piece()).expect("the merge member reads")
    };
    let value_object = json!({"@value": "urn:ngsi-ld:null"});
    assert!(matches!(merged(&value_object), MergeMember::NgsiLdNull));
    for (instance, removed) in [
        (json!({"type": "Property", "value": value_object}), true),
        (json!({"type": "ListProperty", "valueList": value_object}), true),
        (json!({"type": "JsonProperty", "json": value_object}), false),
    ] {
        let MergeMember::Single(read) = merged(&instance) else {
            panic!("{instance} is one instance");
        };
        assert_eq!(matches!(read.value, Some(Patched::Null)), removed, "{instance}");
    }
}

/// JSON-LD 1.1 API, Expansion Algorithm step 13.6: a member written under a
/// term typed `@json` is one JSON literal, so a merge removes the attribute by
/// the bare Null alone, and reads the Null written as a value object there as
/// the JSON data it is.
#[test]
fn a_merge_reads_the_null_written_as_a_value_object_under_a_json_term_as_data() {
    let mut keys = ExpansionKeyTerms::core().clone();
    keys.record("settings", TermReading::Literal);
    let terms = ContextTerms::new(CoreTermAliases::keyword_spellings().clone(), ContainerTerms::none(), keys);
    let merged = |name: &str, member: &Value| {
        let text = RawJson::validated(member.to_string()).expect("the member is JSON");
        <MergeMember as MemberReading>::from_node(name, terms.reading().read(text.piece())).expect("the merge member reads")
    };
    let value_object = json!({"@value": "urn:ngsi-ld:null"});
    assert!(matches!(merged("settings", &json!("urn:ngsi-ld:null")), MergeMember::NgsiLdNull));
    assert!(matches!(merged("owner", &value_object), MergeMember::NgsiLdNull));
    let MergeMember::Single(data) = merged("settings", &value_object) else {
        panic!("one instance holding the JSON literal");
    };
    assert_eq!(data.declaration, Declaration::Concise(literal(r#"{"@value":"urn:ngsi-ld:null"}"#)));
}

/// The `@language` container of `languageMap` makes every key of an object
/// under it a language tag (JSON-LD 1.1 API Expansion Algorithm step 13.7),
/// so a merge reads `{"@value": ...}` there as a language map keyed by
/// `@value`, which is no BCP 47 tag (clause 4.5.18), and never as the Null.
#[test]
fn a_merge_reads_a_language_map_holding_the_null_as_a_language_map() {
    for language_map in [json!({"@value": "urn:ngsi-ld:null"}), json!({"@value": "urn:ngsi-ld:null", "@language": "fr"})] {
        let instance = json!({"type": "LanguageProperty", "languageMap": language_map});
        let text = RawJson::validated(instance.to_string()).expect("the member is JSON");
        let read = <MergeMember as MemberReading>::from_node("name", text.piece());
        let Err(NodeReadError::Refused(RefusedNode { path, refusal })) = read else {
            panic!("refused as a language map: {read:?}");
        };
        assert_eq!(path.to_string(), "/languageMap", "{instance}");
        assert!(
            matches!(
                refusal,
                NodeRefusal::Member {
                    member: RefusedMember::Value(AttributeType::LanguageProperty),
                    ..
                }
            ),
            "{instance}: {refusal:?}"
        );
    }
}

/// A `GeoProperty` whose value is the NGSI-LD Null (clause 4.5.0).
#[test]
fn a_geo_property_null_value_reads_typed() {
    let Attribute::GeoProperty(geo) = single(&json!({"type": "GeoProperty", "value": "urn:ngsi-ld:null"})) else {
        panic!("a GeoProperty");
    };
    assert_eq!(geo.value, ValueMember::Read(GeoPropertyValue::Null(StringForm::Bare)));
}

/// Clause 3.1 names the URN alone, so a `GeoProperty` valued with the IRI the
/// `ngsi-ld` prefix makes of `ngsi-ld:null` holds a string that is no
/// geometry.
#[test]
fn a_geo_property_valued_with_the_null_lookalike_iri_is_refused() {
    assert!(read("location", &json!({"type": "GeoProperty", "value": "https://uri.etsi.org/ngsi-ld/null"})).is_err());
}

/// No member admits a JSON `null` directly (clause 5.2.1).
#[test]
fn a_json_null_member_or_family_value_is_refused() {
    assert!(matches!(refused(&Value::new()).refusal, NodeRefusal::Null));
    for (member, at) in [
        (json!({"type": "Property", "value": null}), "/value"),
        (json!({"type": "GeoProperty", "value": null}), "/value"),
        (json!({"type": "Relationship", "object": null}), "/object"),
        (json!({"type": "VocabProperty", "vocab": null}), "/vocab"),
        (json!({"type": "LanguageProperty", "languageMap": null}), "/languageMap"),
        (json!({"type": "ListProperty", "valueList": null}), "/valueList"),
        (json!({"type": "JsonProperty", "json": null}), "/json"),
    ] {
        let refusal = refused(&member);
        assert!(matches!(refusal.refusal, NodeRefusal::Null), "{member}: {refusal}");
        assert_eq!(refusal.path.to_string(), at, "{member}");
    }
}

/// Nodes no clause admits where an attribute stands.
#[test]
fn a_node_no_clause_admits_is_refused_with_its_fault() {
    for (member, fault) in [
        (json!({"type": 7}), AttributeNodeFault::TypeNotAString),
        (
            json!({"type": "Propertyy", "value": 1}),
            AttributeNodeFault::NotAnAttributeType(strum::ParseError::VariantNotFound),
        ),
        (
            json!({"type": "Feature"}),
            AttributeNodeFault::NotAnAttributeType(strum::ParseError::VariantNotFound),
        ),
        (
            json!({"type": "https://uri.etsi.org/ngsi-ld/Property", "value": 1}),
            AttributeNodeFault::NotAnAttributeType(strum::ParseError::VariantNotFound),
        ),
        (json!({"type": "Point"}), AttributeNodeFault::GeometryWithoutCoordinates),
        (json!({"object": "urn:ngsi-ld:A:1", "vocab": "x"}), AttributeNodeFault::SeveralValueMembers),
        (json!([{"type": "Property", "value": 1}, 1]), AttributeNodeFault::MixedInstancesAndValues),
    ] {
        let NodeRefusal::Shape(found) = refused(&member).refusal else {
            panic!("a shape refusal: {member}");
        };
        assert_eq!(found, fault, "{member}");
    }
}

/// An instance missing its family's value member.
#[test]
fn an_instance_without_its_value_member_is_refused() {
    for family in AttributeType::ALL {
        let refusal = refused(&json!({"type": family.to_string()}));
        assert!(matches!(refusal.refusal, NodeRefusal::Missing { .. }), "{family}: {refusal}");
    }
}

/// A family value or an envelope member that does not decode is
/// refused at the member.
#[test]
fn a_malformed_family_value_or_envelope_member_is_refused_where_it_stands() {
    for (member, at) in [
        (json!({"type": "Relationship", "object": "not a uri"}), "/object"),
        (json!({"type": "VocabProperty", "vocab": "bad ref"}), "/vocab"),
        (json!({"type": "LanguageProperty", "languageMap": {"en us": "a"}}), "/languageMap"),
        (json!({"type": "LanguageProperty", "languageMap": "urn:ngsi-ld:null"}), "/languageMap"),
        (json!({"type": "ListProperty", "valueList": 1}), "/valueList"),
        (
            json!({"type": "ListRelationship", "objectList": [{"subject": "urn:ngsi-ld:A:1"}]}),
            "/objectList",
        ),
        (
            json!({"type": "GeoProperty", "value": {"type": "GeometryCollection", "geometries": []}}),
            "/value",
        ),
        (json!({"type": "Property", "value": 1, "unitCode": "QQQ"}), "/unitCode"),
        (json!({"type": "Property", "value": 1, "valueType": "bad ref"}), "/valueType"),
        (json!({"type": "Property", "value": 1, "observedAt": "yesterday"}), "/observedAt"),
        (json!({"type": "Property", "value": 1, "expiresAt": "2030-01-01"}), "/expiresAt"),
        (json!({"type": "Property", "value": 1, "datasetId": "not a uri"}), "/datasetId"),
        (json!({"type": "Property", "value": 1, "instanceId": 3}), "/instanceId"),
    ] {
        assert_eq!(refused(&member).path.to_string(), at, "{member}");
    }
}

/// Clause 5.2.5 admits any JSON value for a Property, and the clause 4.7.1
/// geometry rules bind a `GeoProperty` only: `GeoJSON` written where a
/// Property value, a list item or a previous value stands is that JSON, valid
/// geometry or not, and renders back as written.
#[test]
fn geojson_in_a_stated_property_family_is_read_as_json() {
    for member in [
        json!({"type": "Property", "value": {"type": "Point", "coordinates": [200, 0]}}),
        json!({"type": "Property", "value": {"type": "GeometryCollection", "geometries": [{"type": "Point", "coordinates": [13, 52]}]}}),
        json!({"type": "Property", "value": 1, "previousValue": {"type": "Point", "coordinates": [1]}}),
        json!({"type": "Property", "value": {"area": {"type": "Point", "coordinates": [1, 99]}}}),
        json!({"type": "ListProperty", "valueList": [1, {"type": "Point", "coordinates": [1, 99]}]}),
    ] {
        let read = read("member", &member).expect("any JSON value");
        assert!(matches!(read, AttributeValue::Single(_)), "{member}");
        assert_eq!(rendered(&read), member, "{member}");
    }
}

/// Table 5.2.5-1 and clauses 4.5.3.2, 4.5.18.2, 4.5.20.2, 4.5.22.2 and 4.5.24.2:
/// a `unitCode` that is no common code, and one on a unitless family, is refused
/// at the member in words naming the attribute, the family and `'unitCode'`;
/// the three quantity families keep theirs as their own member.
#[test]
fn a_unit_code_is_read_on_the_quantity_families_and_refused_elsewhere() {
    let unusable = refused(&json!({"type": "Property", "value": 1, "unitCode": "km/h"}));
    assert_eq!(unusable.path.to_string(), "/unitCode");
    assert_eq!(unusable.refusal.to_string(), "attribute 'member': 'unitCode' is not a UN/CEFACT common code");
    for family in AttributeType::ALL {
        let member = match family {
            AttributeType::Property => json!({"type": "Property", "value": 1, "unitCode": "KMH"}),
            AttributeType::GeoProperty => json!({"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1, 2]}, "unitCode": "KMH"}),
            AttributeType::ListProperty => json!({"type": "ListProperty", "valueList": [1], "unitCode": "KMH"}),
            AttributeType::Relationship => json!({"type": "Relationship", "object": "urn:ngsi-ld:A:1", "unitCode": "KMH"}),
            AttributeType::LanguageProperty => json!({"type": "LanguageProperty", "languageMap": {"en": "a"}, "unitCode": "KMH"}),
            AttributeType::VocabProperty => json!({"type": "VocabProperty", "vocab": "x", "unitCode": "KMH"}),
            AttributeType::JsonProperty => json!({"type": "JsonProperty", "json": {"a": 1}, "unitCode": "KMH"}),
            AttributeType::ListRelationship => json!({"type": "ListRelationship", "objectList": ["urn:ngsi-ld:A:1"], "unitCode": "KMH"}),
        };
        match family {
            AttributeType::Property | AttributeType::GeoProperty | AttributeType::ListProperty => {
                let instance = single(&member);
                assert!(instance.common().sub_attributes.is_empty(), "{family}: {instance:?}");
            }
            AttributeType::Relationship
            | AttributeType::LanguageProperty
            | AttributeType::VocabProperty
            | AttributeType::JsonProperty
            | AttributeType::ListRelationship => {
                assert_eq!(
                    refused(&member).refusal.to_string(),
                    format!("attribute 'member': a {family} carries no 'unitCode'"),
                    "{family}"
                );
            }
        }
    }
}

/// A system member a Context Producer wrote is ignored, whatever it holds
/// (clause 5.2.2); a peer's malformed one is refused.
#[test]
fn a_system_member_a_producer_writes_is_ignored() {
    let text = json!({
        "id": "urn:ngsi-ld:T:1",
        "type": "T",
        "createdAt": true,
        "speed": {"type": "Property", "value": 1, "createdAt": true, "modifiedAt": "x"}
    })
    .to_string();
    let entity = <Entity>::from_request_text(text.as_bytes(), ContextReading::keyword_spellings()).expect("the system members are ignored");
    assert!(entity.created_at.is_none());
    let speed = entity.attrs.get("speed").and_then(|speed| speed.instances().next()).expect("the attribute");
    assert!(speed.common().created_at.is_none() && speed.common().modified_at.is_none());
    assert!(sonic_rs::from_str::<Entity>(&text).is_err(), "a peer's malformed system member is refused");
}

/// A sub-attribute named by no attribute name is refused at its name.
#[test]
fn a_sub_attribute_named_by_no_attribute_name_is_refused() {
    let refusal = refused(&json!({"type": "Property", "value": 1, "bad name": {"type": "Property", "value": 1}}));
    assert!(matches!(refusal.refusal, NodeRefusal::AttributeName(_)), "{refusal}");
    assert_eq!(refusal.path.to_string(), "/bad name");
}

/// A geometry carrying a JSON-LD keyword is no `GeoJSON` geometry.
#[test]
fn a_geometry_carrying_a_json_ld_keyword_is_refused() {
    let refusal = refused(&json!({"type": "GeoProperty", "value": {"@context": {}, "type": "Point", "coordinates": [13.4, 52.5]}}));
    assert!(matches!(refusal.refusal, NodeRefusal::Geometry { .. }), "{refusal}");
}

/// A refusal is located from the top of the member, through sub-attributes
/// and the elements of a multi-attribute.
#[test]
fn a_refusal_names_where_it_stands() {
    let member = json!([
        {"type": "Property", "value": 1, "datasetId": "urn:ngsi-ld:Dataset:a"},
        {"type": "Property", "value": 2, "accuracy": {"type": "Propertyy", "value": 0.5}}
    ]);
    assert_eq!(refused(&member).path.to_string(), "/1/accuracy");
}

/// Clause 4.5.2.2: the value of an `ngsildproof` "shall be an object". JSON-LD
/// expansion reads an array of one object as the object itself, so the written
/// value is held to it, in the normalized and the concise spelling alike.
#[test]
fn the_value_of_ngsildproof_is_one_json_object() {
    let seals = json!({"entityIdSealed": "urn:ngsi-ld:Store:2", "entityTypeSealed": "Store"});
    let with_value = |value: Value, family: Option<&str>| {
        let mut proof = seals.clone();
        if let Some(members) = proof.as_object_mut() {
            members.insert("value", value);
            if let Some(family) = family {
                members.insert("type", json!(family));
            }
        }
        proof
    };
    for family in [Some("Property"), None] {
        for value in [json!("a proof"), json!(7), json!(true), json!([{"proofValue": "z"}]), json!(null)] {
            let member = with_value(value, family);
            let Err(NodeReadError::Refused(refusal)) = read("ngsildproof", &member) else {
                panic!("a value that is no object is refused: {member}");
            };
            assert!(
                matches!(refusal.refusal, NodeRefusal::Shape(AttributeNodeFault::ProofValueNotAnObject)),
                "{member}: {refusal}"
            );
        }
        assert!(
            read("ngsildproof", &with_value(json!({}), family)).is_ok(),
            "an object passes the written reading"
        );
    }
    assert!(
        read("speed", &json!({"type": "Property", "value": [{"a": 1}]})).is_ok(),
        "only ngsildproof is held to it"
    );
}

/// Clause 4.5.2.2: the seals of the `ngsildproof` Property are its own
/// non-reified members; anywhere else they "shall never be present" and are
/// refused where they stand, not read as sub-attributes of that name.
#[test]
fn the_seals_of_ngsildproof_are_members_of_the_property() {
    let proof = json!({"type": "Property", "value": {"proofValue": "z"}, "entityIdSealed": "urn:ngsi-ld:Store:2", "entityTypeSealed": "Store"});
    let Ok(AttributeValue::Single(instance)) = read("ngsildproof", &proof) else {
        panic!("one instance");
    };
    let Attribute::Property(property) = *instance else {
        panic!("a Property");
    };
    assert_eq!(property.entity_id_sealed, Some(literal(r#""urn:ngsi-ld:Store:2""#)));
    assert_eq!(property.entity_type_sealed, Some(literal(r#""Store""#)));
    assert!(property.common.sub_attributes.is_empty());
    assert_eq!(rendered(&AttributeValue::Single(Box::new(Attribute::Property(property)))), proof);
    for (name, member, at) in [
        ("member", proof, "/"),
        (
            "ngsildproof",
            json!({"type": "Relationship", "object": "urn:ngsi-ld:Proof:1", "entityIdSealed": "urn:x:1"}),
            "/",
        ),
        ("ngsildproof", json!({"object": "urn:ngsi-ld:Proof:1", "entityTypeSealed": "T"}), "/"),
        (
            "speed",
            json!({"type": "Property", "value": 1, "accuracy": {"value": 0.5, "entityIdSealed": "urn:x:1"}}),
            "/accuracy",
        ),
    ] {
        let Err(NodeReadError::Refused(refusal)) = read(name, &member) else {
            panic!("a seal outside ngsildproof is refused: {member}");
        };
        assert!(
            matches!(refusal.refusal, NodeRefusal::Shape(AttributeNodeFault::ProofSealOutsideNgsildproof(_))),
            "{member}: {refusal}"
        );
        assert_eq!(refusal.path.to_string(), at, "{member}");
    }
}

/// Clause 4.5.2.2 with annex C.11: `entityIdSealed` is the identifier of the
/// sealed Entity, a String, so one written as a value object, as a client may
/// under a default `@language` or `@direction` (JSON-LD 1.1 API section
/// 6.3.2), is held and written back as the bare string, in an instance and in
/// a merge fragment alike. A value object holding no string is held as
/// written, for the expansion to refuse.
#[test]
fn an_identifier_seal_written_as_a_value_object_is_held_as_the_bare_string() {
    let proof = |seal: Value| json!({"type": "Property", "value": {"proofValue": "z"}, "entityIdSealed": seal, "entityTypeSealed": "Store"});
    for (seal, held) in [
        (json!({"@value": "urn:ngsi-ld:Store:2"}), r#""urn:ngsi-ld:Store:2""#),
        (json!({"@value": "urn:ngsi-ld:Store:2", "@language": "fr"}), r#""urn:ngsi-ld:Store:2""#),
        (json!({"@value": "urn:ngsi-ld:Store:2", "@direction": "rtl"}), r#""urn:ngsi-ld:Store:2""#),
        (json!("urn:ngsi-ld:Store:2"), r#""urn:ngsi-ld:Store:2""#),
        (json!({"@value": 2}), r#"{"@value":2}"#),
    ] {
        let written = proof(seal.clone());
        let Ok(AttributeValue::Single(instance)) = read("ngsildproof", &written) else {
            panic!("one instance: {written}");
        };
        let Attribute::Property(property) = *instance else {
            panic!("a Property: {written}");
        };
        assert_eq!(property.entity_id_sealed, Some(literal(held)), "{seal}");
        let text = RawJson::validated(written.to_string()).expect("the member is JSON");
        let MergeMember::Single(merged) = <MergeMember as MemberReading>::from_node("ngsildproof", text.piece()).expect("the merge member reads") else {
            panic!("one merged instance: {written}");
        };
        assert_eq!(merged.entity_id_sealed, Some(literal(held)), "{seal}");
    }
}

/// A Property that carries every member it may carry reads back as written.
#[test]
fn every_family_with_every_member_renders_as_it_was_written() {
    for instance in [
        json!({"type": "Property", "value": 1.5, "unitCode": "CEL", "valueType": "Number", "previousValue": 2, "datasetId": "urn:ngsi-ld:Dataset:a",
            "observedAt": "2024-01-01T00:00:00Z", "instanceId": "urn:ngsi-ld:attribute:instance:1",
            "accuracy": {"type": "Property", "value": 0.5}}),
        json!({"type": "Relationship", "object": ["urn:ngsi-ld:A:1", "urn:ngsi-ld:A:2"], "objectType": ["A", "ex:B"], "previousObject": "urn:ngsi-ld:A:0",
            "entity": {"id": "urn:ngsi-ld:A:1", "type": "A", "name": {"type": "Property", "value": "a"}}}),
        json!({"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1, 2]}, "valueType": "geojson:Point"}),
        json!({"type": "JsonProperty", "json": {"id": "x", "n": [1, 2.25]}, "previousJson": {"a": 1}, "valueType": "json"}),
        json!({"type": "ListProperty", "valueList": [1, "a", [3]], "previousValueList": [0], "valueType": "Integer"}),
    ] {
        assert_eq!(rendered(&AttributeValue::Single(Box::new(single(&instance)))), instance);
    }
}

/// A Property carrying a chain of `levels` sub-attributes, each a Property
/// of a scalar.
fn sub_attribute_chain(levels: usize) -> Value {
    (0..levels).fold(
        json!({"type": "Property", "value": 1}),
        |inner, _| json!({"type": "Property", "value": 1, "s": inner}),
    )
}

/// How many sub-attributes `member` nests.
fn chain_length(member: &AttributeValue) -> usize {
    let AttributeValue::Single(instance) = member else {
        panic!("one instance: {member:?}");
    };
    instance.common().sub_attributes.get("s").map_or(0, |inner| 1 + chain_length(inner))
}

/// The reading recurses once per sub-attribute, and every level runs on
/// sufficient stack: a chain as long as the reader admits in one attribute is
/// read from request text on a 512 KiB thread.
#[test]
fn a_chain_of_sub_attributes_as_long_as_the_reader_admits_is_read_on_a_small_stack() {
    let text = json!({"id": "urn:ngsi-ld:Probe:1", "type": "Probe", "p": sub_attribute_chain(124)}).to_string();
    let length = thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(move || {
            let entity = <Entity>::from_request_text(text.as_bytes(), ContextReading::keyword_spellings()).expect("the entity is read");
            chain_length(entity.attrs.get("p").expect("the attribute is read"))
        })
        .expect("the thread starts")
        .join()
        .expect("the reading stays within the stack");
    assert_eq!(length, 124);
}

/// An entity that is none is refused, located at the member at fault.
#[test]
fn an_entity_that_is_none_is_refused() {
    for (refused_entity, at) in [
        (json!({"type": "T"}), "/"),
        (json!({"id": "urn:ngsi-ld:T:1"}), "/"),
        (json!({"id": "not a uri", "type": "T"}), "/id"),
        (json!({"id": "urn:ngsi-ld:T:1", "type": "T", "bad name": 1}), "/bad name"),
        (json!({"id": "urn:ngsi-ld:T:1", "type": "T", "scope": "no scope"}), "/scope"),
        (json!({"id": "urn:ngsi-ld:T:1", "type": "T", "speed": {"type": "Property"}}), "/speed"),
    ] {
        let text = RawJson::validated(refused_entity.to_string()).expect("the fixture is JSON");
        let Err(NodeReadError::Refused(refusal)) = <Entity>::from_node(text.piece()) else {
            panic!("refused: {refused_entity}");
        };
        assert_eq!(refusal.path.to_string(), at, "{refused_entity}");
    }
    let array = RawJson::validated(json!([{"id": "urn:ngsi-ld:T:1", "type": "T"}]).to_string()).expect("the fixture is JSON");
    assert!(<Entity>::from_node(array.piece()).is_err());
}

/// Clause 4.5.2.3: the empty array is the value of a concise Property, at the
/// top level of an entity as at any other place.
#[test]
fn an_empty_array_member_reads_as_an_empty_property_value() {
    assert_eq!(property_value(&single(&json!([]))), &NgsiLdValue::from(literal("[]")));
    let entity =
        <Entity>::from_request_text(br#"{"id": "urn:ngsi-ld:T:1", "type": "T", "tags": []}"#, ContextReading::keyword_spellings()).expect("the entity is read");
    let Some(AttributeValue::Single(tags)) = entity.attrs.get("tags") else {
        panic!("one instance: {:?}", entity.attrs);
    };
    assert_eq!(property_value(tags), &NgsiLdValue::from(literal("[]")));
}

/// The instance `member` reads as under the name `member`, read through
/// `reading`.
fn single_through(member: &Value, reading: ContextReading<'_>) -> Attribute {
    let text = RawJson::validated(member.to_string()).expect("the member is JSON");
    match <AttributeValue as MemberReading>::from_node("member", reading.read(text.piece())) {
        Ok(AttributeValue::Single(instance)) => *instance,
        other => panic!("one instance: {other:?} from {member}"),
    }
}

/// Clause 4.4: `@type` stands for `type`, on an instance and on its
/// sub-attributes.
#[test]
fn a_keyword_spelled_instance_reads_typed() {
    let instance = single_through(
        &json!({"@type": "Relationship", "object": "urn:ngsi-ld:T:2", "since": {"@type": "Property", "value": 1}}),
        ContextReading::keyword_spellings(),
    );
    assert!(matches!(instance, Attribute::Relationship(_)), "{instance:?}");
    let Some(AttributeValue::Single(since)) = instance.common().sub_attributes.get("since") else {
        panic!("one sub-attribute instance: {instance:?}");
    };
    assert_eq!(property_value(since), &NgsiLdValue::from(literal("1")));
}

/// Clause 5.5.7: the terms a context defines for `@type`, `ngsi-ld:hasValue`
/// and a core class are read as those core terms.
#[test]
fn an_aliased_instance_reads_typed() {
    let mut aliases = CoreTermAliases::keyword_spellings().clone();
    aliases.alias("kind", "type");
    aliases.alias("v", "value");
    aliases.alias("Prop", "Property");
    let terms = ContextTerms::new(aliases, ContainerTerms::none(), ExpansionKeyTerms::core().clone());
    let instance = single_through(&json!({"kind": "Prop", "v": 21, "unitCode": "CEL"}), terms.reading());
    assert_eq!(property_value(&instance), &NgsiLdValue::from(literal("21")));
    let Attribute::Property(property) = &instance else {
        panic!("a Property: {instance:?}");
    };
    assert!(property.unit_code.is_some(), "{instance:?}");
}

/// Clauses 4.7.1 and 4.5.22.2: the `type` of a geometry and the `object` of an
/// `objectList` entry, written under the terms a context defines for them,
/// are read as those core terms. A geometry's `type` and `id` are read in
/// their keyword spellings too (clause 4.4), its `id` under an alias of `@id`.
#[test]
fn an_aliased_geometry_and_object_list_read_typed() {
    let mut aliases = CoreTermAliases::keyword_spellings().clone();
    aliases.alias("tps", "type");
    aliases.alias("o", "object");
    aliases.alias("ident", "id");
    let terms = ContextTerms::new(aliases, ContainerTerms::none(), ExpansionKeyTerms::core().clone());
    let geo = single_through(
        &json!({"tps": "GeoProperty", "value": {"tps": "Point", "coordinates": [1, 2]}}),
        terms.reading(),
    );
    let Attribute::GeoProperty(geo) = &geo else {
        panic!("a GeoProperty: {geo:?}");
    };
    assert!(matches!(geo.value, ValueMember::Read(GeoPropertyValue::Geometry(_))), "{geo:?}");
    let identified = single_through(
        &json!({"tps": "GeoProperty", "value": {"@type": "Point", "coordinates": [1, 2], "ident": "urn:ngsi-ld:Geometry:1"}}),
        terms.reading(),
    );
    let Attribute::GeoProperty(identified) = &identified else {
        panic!("a GeoProperty: {identified:?}");
    };
    assert_eq!(
        sonic_rs::to_string(&identified.value)
            .and_then(|text| sonic_rs::from_str::<Value>(&text))
            .expect("the geometry renders"),
        json!({"type": "Point", "coordinates": [1, 2], "id": "urn:ngsi-ld:Geometry:1"})
    );
    let list = single_through(
        &json!({"tps": "ListRelationship", "objectList": [{"o": "urn:ngsi-ld:T:1"}, "urn:ngsi-ld:T:2"], "previousObjectList": [{"o": "urn:ngsi-ld:T:0"}]}),
        terms.reading(),
    );
    let Attribute::ListRelationship(list) = &list else {
        panic!("a ListRelationship: {list:?}");
    };
    let targets: Vec<&str> = list.object_list.read().expect("a read object list").iter().map(AsRef::as_ref).collect();
    assert_eq!(targets, vec!["urn:ngsi-ld:T:1", "urn:ngsi-ld:T:2"]);
    let previous: Vec<&str> = list.previous_object_list.iter().flatten().map(AsRef::as_ref).collect();
    assert_eq!(previous, vec!["urn:ngsi-ld:T:0"]);
}

/// Clauses 4.5.22.2 and 4.5.22.3 and Table 5.2.37-1: an entry written as an
/// object holds `object`. A node reference is refused in every spelling of its
/// `id`: the Core term, the keyword `@id` and a term a context aliases to
/// `@id` are one key (clause 4.4, JSON-LD 1.1 section 4.1.6).
#[test]
fn an_object_list_entry_written_as_a_node_reference_is_refused_in_every_spelling() {
    let mut aliases = CoreTermAliases::keyword_spellings().clone();
    aliases.alias("ident", "id");
    let terms = ContextTerms::new(aliases, ContainerTerms::none(), ExpansionKeyTerms::core().clone());
    let target = "urn:ngsi-ld:T:1";
    for (member, entry, reading) in [
        ("objectList", json!({"id": target}), ContextReading::keyword_spellings()),
        ("objectList", json!({"@id": target}), ContextReading::keyword_spellings()),
        ("previousObjectList", json!({"id": target}), ContextReading::keyword_spellings()),
        ("objectList", json!({"ident": target}), terms.reading()),
        ("objectList", json!({"@id": target}), terms.reading()),
        ("objectList", json!({"id": target}), terms.reading()),
    ] {
        let mut instance = json!({"type": "ListRelationship", "objectList": [target]});
        instance[member] = json!([entry]);
        let text = RawJson::validated(instance.to_string()).expect("the member is JSON");
        let Err(NodeReadError::Refused(refusal)) = <AttributeValue as MemberReading>::from_node("member", reading.read(text.piece())) else {
            panic!("refused: {instance}");
        };
        assert_eq!(refusal.path.to_string(), format!("/{member}"), "{instance}");
        let NodeRefusal::Member { source, .. } = &refusal.refusal else {
            panic!("a member refusal: {refusal}");
        };
        assert_eq!(
            JsonErrorText::without_position(source).to_string(),
            ObjectListEntryRefusal::NodeReference.to_string(),
            "{instance}"
        );
    }
}

/// Clause 4.5.22.3: an entry written as a string is read whatever term spells
/// the `objectList` it stands in.
#[test]
fn an_object_list_entry_written_as_a_string_under_an_alias_of_object_list_is_read() {
    let mut aliases = CoreTermAliases::keyword_spellings().clone();
    aliases.alias("ol", "objectList");
    let terms = ContextTerms::new(aliases, ContainerTerms::none(), ExpansionKeyTerms::core().clone());
    let list = single_through(&json!({"type": "ListRelationship", "ol": ["urn:ngsi-ld:T:1"]}), terms.reading());
    let Attribute::ListRelationship(list) = &list else {
        panic!("a ListRelationship: {list:?}");
    };
    let targets: Vec<&str> = list.object_list.read().expect("a read object list").iter().map(AsRef::as_ref).collect();
    assert_eq!(targets, vec!["urn:ngsi-ld:T:1"]);
}

/// Clauses 4.4 and 4.7.3: a concise `GeoProperty` whose geometry writes its
/// type as `@type` is read with its `bbox`.
#[test]
fn a_concise_geo_property_written_with_the_keyword_spelling_of_type_is_read() {
    let text = json!({"id": "urn:ngsi-ld:T:1", "type": "T", "area": {"@type": "Point", "coordinates": [3.5, 4.5], "bbox": [3.0, 4.0, 4.0, 5.0]}}).to_string();
    let entity = <Entity>::from_request_text(text.as_bytes(), ContextReading::keyword_spellings()).expect("the entity reads");
    let Some(AttributeValue::Single(area)) = entity.attrs.get("area") else {
        panic!("one instance: {:?}", entity.attrs);
    };
    let Attribute::GeoProperty(area) = &**area else {
        panic!("a GeoProperty: {area:?}");
    };
    let ValueMember::Read(GeoPropertyValue::Geometry(geometry)) = &area.value else {
        panic!("a geometry: {area:?}");
    };
    let rendered = sonic_rs::to_string(&geometry)
        .and_then(|text| sonic_rs::from_str::<Value>(&text))
        .expect("the geometry renders");
    assert_eq!((&rendered["type"], &rendered["coordinates"]), (&json!("Point"), &json!([3.5, 4.5])));
    assert_eq!(
        geometry
            .members()
            .and_then(|members| members.bbox())
            .map(|bbox| bbox.ordinates().collect::<Vec<_>>()),
        Some(vec![3.0, 4.0, 4.0, 5.0])
    );
}

/// Clause 5.2.1: no member of an attribute instance admits a JSON `null`, an
/// optional one included, so none of them is read as absent.
#[test]
fn a_json_null_on_an_optional_instance_member_is_refused() {
    for (family, value_member, value) in [
        ("Property", "value", json!(1)),
        ("Relationship", "object", json!("urn:ngsi-ld:Vehicle:1")),
        ("GeoProperty", "value", json!({"type": "Point", "coordinates": [1, 2]})),
    ] {
        for member in [
            "observedAt",
            "datasetId",
            "instanceId",
            "unitCode",
            "valueType",
            "objectType",
            "expiresAt",
            "previousValue",
            "previousObject",
        ] {
            let mut instance = json!({"type": family});
            instance[value_member] = value.clone();
            instance[member] = Value::new();
            assert!(read("speed", &instance).is_err(), "{family}.{member}");
        }
    }
}

/// Clause 5.2.1: no member of an entity admits a JSON `null`, an optional one
/// included, whole or partial.
#[test]
fn a_json_null_on_an_optional_entity_member_is_refused() {
    for member in ["scope", "expiresAt", "location", "observationSpace", "operationSpace"] {
        let mut entity = json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle"});
        entity[member] = Value::new();
        assert!(
            <Entity>::from_request_text(entity.to_string().as_bytes(), ContextReading::keyword_spellings()).is_err(),
            "{member}"
        );
    }
    for member in ["id", "type", "scope", "location"] {
        let mut patch = json!({"speed": {"type": "Property", "value": 1}});
        patch[member] = Value::new();
        assert!(
            <EntityPatch>::from_request_text(patch.to_string().as_bytes(), ContextReading::keyword_spellings()).is_err(),
            "{member}"
        );
    }
}

/// The terms of a context that gives the attribute term `tags`
/// (`https://example.org/tags`) a `@set` container and `aliases` for core
/// terms.
fn tags_in_a_set(aliases: CoreTermAliases, core_containers: &[&str]) -> ContextTerms {
    let mut containers = ContainerTerms::none();
    containers.contain("tags", TermContainer::Set);
    for term in core_containers {
        containers.contain(term, TermContainer::Set);
    }
    ContextTerms::new(aliases, containers, ExpansionKeyTerms::core().clone())
}

/// IETF RFC 7946 section 6.1: a foreign member of a geometry is data, so the
/// container of an attribute term of the same name leaves it as written,
/// whether or not the context also gives a term for a core term a container.
#[test]
fn a_geometry_foreign_member_under_an_attribute_set_term_reads_as_written() {
    let mut aliases = CoreTermAliases::keyword_spellings().clone();
    aliases.alias("tps", "type");
    for (terms, geometry) in [
        (
            tags_in_a_set(CoreTermAliases::keyword_spellings().clone(), &[]),
            json!({"type": "Point", "coordinates": [1, 2], "tags": ["a"]}),
        ),
        (
            tags_in_a_set(aliases, &["tps"]),
            json!({"tps": ["Point"], "coordinates": [1, 2], "tags": ["a"]}),
        ),
    ] {
        let entity = json!({"id": "urn:ngsi-ld:T:1", "type": "T", "location": {"type": "GeoProperty", "value": geometry}});
        let read = <Entity>::from_request_text(entity.to_string().as_bytes(), terms.reading()).expect("the entity reads");
        assert_eq!(
            sonic_rs::to_string(&read)
                .and_then(|text| sonic_rs::from_str::<Value>(&text))
                .expect("the entity renders")["location"]["value"],
            json!({"type": "Point", "coordinates": [1, 2], "tags": ["a"]}),
            "{geometry}"
        );
    }
}

/// A JSON `null` in a geometry is refused alike under the Core context alone
/// and under a context whose only container term is an attribute term.
#[test]
fn a_null_in_a_geometry_is_refused_alike_under_an_attribute_set_term() {
    let terms = tags_in_a_set(CoreTermAliases::keyword_spellings().clone(), &[]);
    for geometry in [
        json!({"type": null, "coordinates": [1, 2]}),
        json!({"type": "Point", "coordinates": [1, null]}),
        json!({"type": "Point", "coordinates": [1, 2], "geometries": null}),
    ] {
        let text = json!({"id": "urn:ngsi-ld:T:1", "type": "T", "location": {"type": "GeoProperty", "value": geometry}}).to_string();
        let core = <Entity>::from_request_text(text.as_bytes(), ContextReading::keyword_spellings())
            .map(|_| ())
            .map_err(|error| error.to_string());
        let tags = <Entity>::from_request_text(text.as_bytes(), terms.reading())
            .map(|_| ())
            .map_err(|error| error.to_string());
        assert_eq!(tags, core, "{geometry}");
    }
}

/// Clause 5.5.7: Merge Entity reads an `objectList` entry written under the
/// term a context defines for `ngsi-ld:hasObject` as Create reads it, with and
/// without a `@set` container on the term.
#[test]
fn a_merge_reads_an_object_list_entry_through_the_term_for_has_object() {
    let mut aliases = CoreTermAliases::keyword_spellings().clone();
    aliases.alias("o", "object");
    let mut set_aliases = CoreTermAliases::keyword_spellings().clone();
    set_aliases.alias("objs", "object");
    let mut set_containers = ContainerTerms::none();
    set_containers.contain("objs", TermContainer::Set);
    for (terms, entry) in [
        (
            ContextTerms::new(aliases, ContainerTerms::none(), ExpansionKeyTerms::core().clone()),
            json!({"o": "urn:ngsi-ld:T:1"}),
        ),
        (
            ContextTerms::new(set_aliases, set_containers, ExpansionKeyTerms::core().clone()),
            json!({"objs": ["urn:ngsi-ld:T:1"]}),
        ),
    ] {
        let text = json!({"members": {"type": "ListRelationship", "objectList": [entry]}}).to_string();
        let merge = <EntityPatch<MergeMember>>::from_request_text(text.as_bytes(), terms.reading()).expect("the merge fragment reads");
        assert_eq!(
            sonic_rs::to_string(&merge)
                .and_then(|text| sonic_rs::from_str::<Value>(&text))
                .expect("the merge fragment renders")["members"]["objectList"],
            json!([{"object": "urn:ngsi-ld:T:1"}]),
            "{entry}"
        );
        assert!(
            <EntityPatch<MergeMember>>::from_request_text(text.as_bytes(), ContextReading::keyword_spellings()).is_err(),
            "{entry}"
        );
    }
}

/// Clause 5.2.1: a JSON `null` is no value of any member, so each of the
/// clause 5.2.4 geo-property members written as `null` is refused where it
/// stands, in a whole Entity and in a patch.
#[test]
fn a_json_null_written_as_a_geo_property_member_is_refused_at_the_member() {
    for member in ["location", "observationSpace", "operationSpace"] {
        let text = RawJson::validated(format!(r#"{{"id":"urn:ngsi-ld:T:1","type":"T","{member}":null}}"#)).expect("the entity is JSON");
        for read in [<Entity>::from_node(text.piece()).map(drop), <EntityPatch>::from_node(text.piece()).map(drop)] {
            let Err(NodeReadError::Refused(RefusedNode { path, refusal })) = read else {
                panic!("{member}: refused: {read:?}");
            };
            assert!(matches!(refusal, NodeRefusal::Null), "{member}: {refusal:?}");
            assert_eq!(path.to_string(), format!("/{member}"));
        }
    }
}
