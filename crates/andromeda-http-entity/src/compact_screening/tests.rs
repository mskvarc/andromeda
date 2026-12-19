//! What the decode of a request and the clause 4.6.4 screening of what it
//! holds do with each shape of attribute node and each key: a node or a member
//! the specification does not admit is refused by the decode where it stands, a
//! key JSON-LD expansion would drop is refused by the screening, and everything
//! else is admitted.

use crate::compact_screening::{screen_compact_attribute, screen_compact_entity, screen_compact_patch};
use andromeda_json_literal::{JsonLiteral, piece::JsonPiece};
use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, attribute_type::AttributeType};
use andromeda_ngsi_ld_model::{
    attribute::{instance::AttributeValue, member_reading::MemberReading, merge_member::MergeMember, written_attribute::WrittenAttribute},
    entity::{Entity, EntityPatch},
    request_body::RequestBody,
};
use andromeda_ngsi_ld_number::json_value::json_pointer::{JsonPointer, PathSegment};
use andromeda_ngsi_ld_representation::{
    compact_key_admission::compact_key_error::CompactKeyError,
    compact_node::context_reading::ContextReading,
    container_terms::ContainerTerms,
    context_terms::ContextTerms,
    core_term_aliases::CoreTermAliases,
    expansion_key_terms::{ExpansionKeyTerms, TermReading},
};
use jsonld_syntax::Keyword;
use pretty_assertions::assert_eq;
use sonic_rs::{JsonContainerTrait, JsonValueMutTrait, Value, json};

/// The refusal of a `type` token outside clause 5.2.4.
const NOT_AN_ATTRIBUTE_TYPE: &str = "declares a type that is not an NGSI-LD attribute type";

/// The refusal of a `type` that is not a string (Table 5.2.5-1).
const TYPE_NOT_A_STRING: &str = "declares a type that is not a string";

/// The refusal of a geometry type without coordinates (clause 4.7.1).
const GEOMETRY_WITHOUT_COORDINATES: &str = "names a GeoJSON geometry type without the member holding its coordinates";

/// The refusal of a typeless node carrying two families' value members.
const SEVERAL_VALUE_MEMBERS: &str = "declares no type and carries the value members of several attribute types";

/// The refusal of an array of instances and values (clause 4.5.5).
const MIXED_INSTANCES_AND_VALUES: &str = "mixes attribute instances with values in one array";

/// What the decode and the screening make of one payload.
#[derive(Debug, PartialEq)]
enum Outcome {
    /// The decode refused the payload, in these words.
    Refused(String),
    /// The decode admitted the payload and the screening found no key to refuse.
    Admitted,
    /// The decode admitted the payload and the screening refused this key.
    Keyed(CompactKeyError),
}

/// The decode refusal of the node at `path`, for `fault`.
fn refused_at(path: &str, fault: &str) -> Outcome {
    Outcome::Refused(format!("the value at {path} is refused: the attribute {fault}"))
}

/// The decode refusal of the node at `path` carrying the seal `member`.
fn sealed_at(path: &str, member: &str) -> Outcome {
    refused_at(
        path,
        &format!("carries the member {member}, which is admitted only on the ngsildproof Property"),
    )
}

/// The decode refusal of the member at `path`, named by no attribute name.
fn attribute_name_refused_at(path: &str) -> Outcome {
    Outcome::Refused(format!(
        "the value at {path} is refused: invalid attribute name: a name must be a term, a compact IRI or an absolute IRI"
    ))
}

/// The screening refusal of a keyword-form key at `path`.
fn keyword_form_at(path: &[PathSegment<'_>]) -> Outcome {
    Outcome::Keyed(CompactKeyError::KeywordFormKey {
        path: JsonPointer::from_walk(path),
    })
}

/// The screening refusal of an empty key at `path`.
fn empty_key_at(path: &[PathSegment<'_>]) -> Outcome {
    Outcome::Keyed(CompactKeyError::EmptyKey {
        path: JsonPointer::from_walk(path),
    })
}

/// The screening refusal of an empty type at `path`.
fn empty_type_at(path: &[PathSegment<'_>]) -> Outcome {
    Outcome::Keyed(CompactKeyError::EmptyType {
        path: JsonPointer::from_walk(path),
    })
}

/// The screening refusal of a key at `path` standing for the dropped
/// `keyword`.
fn dropped_at(path: &[PathSegment<'_>], keyword: Keyword) -> Outcome {
    Outcome::Keyed(CompactKeyError::DroppedKeyword {
        path: JsonPointer::from_walk(path),
        keyword,
    })
}

/// The screening refusal of a key at `path` whose term the context maps to
/// null.
fn null_mapped_at(path: &[PathSegment<'_>]) -> Outcome {
    Outcome::Keyed(CompactKeyError::NullMappedTerm {
        path: JsonPointer::from_walk(path),
    })
}

/// The screening refusal of a map entry at `path` holding no value.
fn empty_entry_at(path: &[PathSegment<'_>]) -> Outcome {
    Outcome::Keyed(CompactKeyError::EmptyMapEntry {
        path: JsonPointer::from_walk(path),
    })
}

/// The screening refusal of a JSON `null` at `path`.
fn null_at(path: &[PathSegment<'_>]) -> Outcome {
    Outcome::Keyed(CompactKeyError::NullValue {
        path: JsonPointer::from_walk(path),
    })
}

/// A Building whose attributes are `members`.
fn entity(members: &Value) -> Value {
    let mut object = json!({"id": "urn:ngsi-ld:Building:1", "type": "Building"});
    if let (Some(target), Some(members)) = (object.as_object_mut(), members.as_object()) {
        for (name, member) in members {
            target.insert(name, member.clone());
        }
    }
    object
}

/// The outcome of a screening that found nothing wrong or something.
fn screened(screening: Result<(), CompactKeyError>) -> Outcome {
    screening.map_or_else(Outcome::Keyed, |()| Outcome::Admitted)
}

/// What the request text of `payload` decodes and screens as, read as an Entity.
fn outcome(payload: &Value) -> Outcome {
    outcome_under(payload, ExpansionKeyTerms::core())
}

/// What the request text of `payload` decodes and screens as, read as an
/// Entity, its keys read through `terms`.
fn outcome_under(payload: &Value, terms: &ExpansionKeyTerms) -> Outcome {
    match <Entity>::from_request_text(payload.to_string().as_bytes(), ContextReading::keyword_spellings()) {
        Ok(entity) => screened(screen_compact_entity(&entity, terms)),
        Err(error) => Outcome::Refused(error.to_string()),
    }
}

/// The core terms, with `nada` aliased to `@none` and `l` to `@list`.
fn aliasing_terms() -> ExpansionKeyTerms {
    let mut terms = ExpansionKeyTerms::core().clone();
    terms.record("nada", TermReading::Keyword(Keyword::None));
    terms.record("l", TermReading::Keyword(Keyword::List));
    terms
}

/// What the request text of `payload` decodes and screens as, read as an
/// entity Fragment.
fn patch_outcome(payload: &Value) -> Outcome {
    match <EntityPatch>::from_request_text(payload.to_string().as_bytes(), ContextReading::keyword_spellings()) {
        Ok(patch) => screened(screen_compact_patch(&patch, ExpansionKeyTerms::core())),
        Err(error) => Outcome::Refused(error.to_string()),
    }
}

/// What the request text of `payload` decodes and screens as, read as a merge
/// fragment.
fn merge_outcome(payload: &Value) -> Outcome {
    match <EntityPatch<MergeMember>>::from_request_text(payload.to_string().as_bytes(), ContextReading::keyword_spellings()) {
        Ok(patch) => screened(screen_compact_patch(&patch, ExpansionKeyTerms::core())),
        Err(error) => Outcome::Refused(error.to_string()),
    }
}

/// What the request text of `node` decodes and screens as the Attribute
/// Fragment written to the attribute `name`.
fn attribute_outcome(name: &str, node: &Value) -> Outcome {
    let text = node.to_string();
    match <AttributeValue as MemberReading>::from_node(name, JsonPiece::new(&text)) {
        Ok(member) => screened(screen_compact_attribute(name, &member, ExpansionKeyTerms::core())),
        Err(error) => Outcome::Refused(error.to_string()),
    }
}

/// What the request text of `node` decodes and screens as, read as the
/// Partial Attribute Update fragment of clause 5.6.4 written to the attribute
/// `name`, as the route decodes it.
fn written_fragment_outcome(name: &str, node: &Value) -> Outcome {
    let attribute: AttributeName = name.parse().expect("a valid attribute name");
    let member = WrittenAttribute::from_request_text(node.to_string().as_bytes(), ContextReading::keyword_spellings())
        .map_err(|error| error.to_string())
        .and_then(|written| {
            written
                .read::<MergeMember>(&attribute, ContextReading::keyword_spellings())
                .map_err(|error| error.to_string())
        });
    match member {
        Ok(member) => screened(screen_compact_attribute(name, &member, ExpansionKeyTerms::core())),
        Err(error) => Outcome::Refused(error),
    }
}

/// The payloads each breaking, or narrowly keeping, one of the rules at a
/// different depth and in a different shape, and what they are met with.
fn corpus() -> Vec<(Value, Outcome)> {
    [seal_cases(), node_cases(), key_cases(), dropped_cases()].into_iter().flatten().collect()
}

/// The corpus payloads that carry the seals of clause 4.5.2.2.
fn seal_cases() -> Vec<(Value, Outcome)> {
    vec![
        (
            entity(&json!({
                "name": {"type": "Property", "value": "x", "unitCode": "CEL", "observedAt": "2025-01-01T00:00:00Z"},
                "owner": {"type": "Relationship", "object": "urn:ngsi-ld:P:1"},
                "location": {"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1.0, 2.0]}},
                "street": {"type": "LanguageProperty", "languageMap": {"en": "x"}},
                "config": {"type": "JsonProperty", "json": {"@context": "data, not a context"}},
                "list": {"type": "ListProperty", "valueList": [1, {"a": 2}]},
                "stops": {"type": "ListRelationship", "objectList": ["urn:ngsi-ld:S:1"]},
                "kind": {"type": "VocabProperty", "vocab": "x"}
            })),
            Outcome::Admitted,
        ),
        (
            entity(&json!({"belongsTo": {"type": "Relationship", "object": "urn:ngsi-ld:Site:1", "entityIdSealed": "urn:ngsi-ld:Building:1"}})),
            sealed_at("/belongsTo", "entityIdSealed"),
        ),
        (
            entity(&json!({"belongsTo": {"object": "urn:ngsi-ld:Site:1", "entityTypeSealed": "Building"}})),
            sealed_at("/belongsTo", "entityTypeSealed"),
        ),
        (
            entity(
                &json!({"ngsildproof": {"type": "Property", "value": {"cryptosuite": "eddsa-jcs-2022"}, "entityIdSealed": "urn:x:1", "entityTypeSealed": "Building"}}),
            ),
            Outcome::Admitted,
        ),
        (
            entity(&json!({"ngsildproof": {"type": "Relationship", "object": "urn:x:1", "entityIdSealed": "urn:x:1"}})),
            sealed_at("/ngsildproof", "entityIdSealed"),
        ),
        (
            entity(&json!({"temperature": {"type": "NotAnAttributeType", "value": 21.5}})),
            refused_at("/temperature", NOT_AN_ATTRIBUTE_TYPE),
        ),
        (
            entity(&json!({"speed": {"type": "Property", "value": 1, "accuracy": {"type": "Property", "value": 0.5, "entityIdSealed": "x"}}})),
            sealed_at("/speed/accuracy", "entityIdSealed"),
        ),
        (
            entity(&json!({"speed": {"type": "Property", "value": 1, "accuracy": {"value": 0.5, "entityTypeSealed": "x"}}})),
            sealed_at("/speed/accuracy", "entityTypeSealed"),
        ),
        (
            entity(&json!({"speed": {"type": "Property", "value": 1, "readings": [{"value": 1}, 7, {"value": 2, "entityIdSealed": "x"}]}})),
            refused_at("/speed/readings", MIXED_INSTANCES_AND_VALUES),
        ),
        (
            entity(
                &json!({"speed": {"type": "Property", "value": 1, "odd": {"type": "Bogus", "deeper": {"type": "Property", "value": 1, "entityIdSealed": "x"}}}}),
            ),
            refused_at("/speed/odd", NOT_AN_ATTRIBUTE_TYPE),
        ),
        (
            entity(&json!({"speed": [{"type": "Property", "value": 1}, {"type": "Property", "value": 2, "datasetId": "urn:ds:1", "entityTypeSealed": "x"}]})),
            sealed_at("/speed/1", "entityTypeSealed"),
        ),
        (
            entity(&json!({"speed": {"type": "Property", "value": 1, "entityTypeSealed": "x", "entityIdSealed": "y"}})),
            sealed_at("/speed", "entityIdSealed"),
        ),
        // A sub-attribute named `name` is read as the attribute clause 4.5.2.2
        // makes it, seals included.
        (
            entity(&json!({"speed": {"type": "Property", "value": 1, "name": {"type": "Property", "value": 1, "entityIdSealed": "x"}}})),
            sealed_at("/speed/name", "entityIdSealed"),
        ),
    ]
}

/// The corpus payloads that carry a node no clause admits where an attribute
/// stands, and the one that narrowly keeps a `type` inside a value.
fn node_cases() -> Vec<(Value, Outcome)> {
    vec![
        (
            entity(&json!({"speed": {"type": "Property", "value": 1, "accuracy": {"type": "Propertyy", "value": 0.5}}})),
            refused_at("/speed/accuracy", NOT_AN_ATTRIBUTE_TYPE),
        ),
        (
            entity(&json!({"speed": {"type": "Property", "value": 1, "accuracy": {"type": 7, "value": 0.5}}})),
            refused_at("/speed/accuracy", TYPE_NOT_A_STRING),
        ),
        (
            entity(&json!({"speed": {"type": "Property", "value": 1, "spot": {"type": "Point"}}})),
            refused_at("/speed/spot", GEOMETRY_WITHOUT_COORDINATES),
        ),
        (
            entity(&json!({"speed": {"type": "Property", "value": 1, "both": {"object": "urn:x:1", "vocab": "x"}}})),
            refused_at("/speed/both", SEVERAL_VALUE_MEMBERS),
        ),
        (
            entity(&json!({"speed": {"type": "Property", "value": 1, "readings": [{"value": 1, "datasetId": "urn:ds:1"}, 7]}})),
            refused_at("/speed/readings", MIXED_INSTANCES_AND_VALUES),
        ),
        (
            entity(&json!({"speed": {"type": "Property", "value": 1, "accuracy": {"type": "Property", "value": {"type": "Feature"}}}})),
            Outcome::Admitted,
        ),
    ]
}

/// The corpus payloads that stand keys clause 4.6.4 refuses or admits.
fn key_cases() -> Vec<(Value, Outcome)> {
    vec![
        (
            entity(&json!({"p": {"type": "Property", "value": {"opening hours": "9-5", "id": "abc", "type": "Postal Address"}}})),
            Outcome::Admitted,
        ),
        (
            entity(&json!({"p": {"type": "Property", "value": {"@foo": "x", "name": "y"}}})),
            keyword_form_at(&[PathSegment::Member("p"), PathSegment::Member("value"), PathSegment::Member("@foo")]),
        ),
        (
            entity(&json!({"p": {"type": "Property", "value": 1, "sub": {"value": {"a": [{"@Bar": 1}]}}}})),
            keyword_form_at(&[
                PathSegment::Member("p"),
                PathSegment::Member("sub"),
                PathSegment::Member("value"),
                PathSegment::Member("a"),
                PathSegment::Index(0),
                PathSegment::Member("@Bar"),
            ]),
        ),
        (
            entity(&json!({"p": {"type": "Property", "value": {"": "x"}}})),
            empty_key_at(&[PathSegment::Member("p"), PathSegment::Member("value"), PathSegment::Member("")]),
        ),
        (
            entity(&json!({"p": {"type": "ListProperty", "valueList": [1, {"": 2}]}})),
            empty_key_at(&[
                PathSegment::Member("p"),
                PathSegment::Member("valueList"),
                PathSegment::Index(1),
                PathSegment::Member(""),
            ]),
        ),
        (
            entity(&json!({"p": {"type": "Property", "value": {"type": ""}}})),
            empty_type_at(&[PathSegment::Member("p"), PathSegment::Member("value"), PathSegment::Member("type")]),
        ),
        (
            entity(&json!({"p": {"type": "Property", "value": {"@type": ["A", ""]}}, "q": {"type": "Property", "value": {"@foo": 1}}})),
            empty_type_at(&[PathSegment::Member("p"), PathSegment::Member("value"), PathSegment::Member("@type")]),
        ),
        (
            entity(&json!({"label": {"type": "LanguageProperty", "languageMap": {"en": "x", "@none": "y"}}})),
            Outcome::Admitted,
        ),
    ]
}

/// The corpus payloads that hold a key standing for a keyword JSON-LD expansion
/// drops, or a JSON `null`, inside a value, and the ones that keep a keyword
/// or a null where expansion keeps it.
fn dropped_cases() -> Vec<(Value, Outcome)> {
    let point = |members: Value| {
        let mut geometry = json!({"type": "Point", "coordinates": [1.0, 2.0]});
        if let (Some(target), Some(members)) = (geometry.as_object_mut(), members.as_object()) {
            for (name, member) in members {
                target.insert(name, member.clone());
            }
        }
        json!({"type": "GeoProperty", "value": geometry})
    };
    vec![
        (
            entity(&json!({"location": {"@none": {"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1.0, 2.0]}}}})),
            dropped_at(
                &[PathSegment::Member("location"), PathSegment::Member("value"), PathSegment::Member("@none")],
                Keyword::None,
            ),
        ),
        (
            entity(&json!({"p": {"type": "Property", "value": {"@vocab": "v", "name": "y"}}})),
            dropped_at(
                &[PathSegment::Member("p"), PathSegment::Member("value"), PathSegment::Member("@vocab")],
                Keyword::Vocab,
            ),
        ),
        (
            entity(&json!({"location": point(json!({"props": {"@none": 1}}))})),
            dropped_at(
                &[
                    PathSegment::Member("location"),
                    PathSegment::Member("value"),
                    PathSegment::Member("props"),
                    PathSegment::Member("@none"),
                ],
                Keyword::None,
            ),
        ),
        (
            entity(&json!({"location": point(json!({"": 1}))})),
            empty_key_at(&[PathSegment::Member("location"), PathSegment::Member("value"), PathSegment::Member("")]),
        ),
        (
            entity(&json!({"l": {"type": "ListProperty", "valueList": [1, {"@language": "en", "b": 1}]}})),
            dropped_at(
                &[
                    PathSegment::Member("l"),
                    PathSegment::Member("valueList"),
                    PathSegment::Index(1),
                    PathSegment::Member("@language"),
                ],
                Keyword::Language,
            ),
        ),
        (
            entity(&json!({"p": {"type": "Property", "value": 1, "q": {"type": "Property", "value": {"@none": 1}}}})),
            dropped_at(
                &[
                    PathSegment::Member("p"),
                    PathSegment::Member("q"),
                    PathSegment::Member("value"),
                    PathSegment::Member("@none"),
                ],
                Keyword::None,
            ),
        ),
        (
            entity(&json!({"tags": {"type": "Property", "value": [null]}})),
            null_at(&[PathSegment::Member("tags"), PathSegment::Member("value"), PathSegment::Index(0)]),
        ),
        (
            entity(&json!({"p": {"type": "Property", "value": {"a": null, "b": 1}}})),
            null_at(&[PathSegment::Member("p"), PathSegment::Member("value"), PathSegment::Member("a")]),
        ),
        (
            entity(&json!({"location": point(json!({"props": {"a": null}}))})),
            null_at(&[
                PathSegment::Member("location"),
                PathSegment::Member("value"),
                PathSegment::Member("props"),
                PathSegment::Member("a"),
            ]),
        ),
        (
            entity(&json!({
                "p": {"type": "Property", "value": {"languageMap": {"@none": "x", "en": "y"}, "nil": {"@type": "@json", "@value": null}}},
                "location": point(json!({"props": {"@value": {"a": null}, "@type": "@json"}}))
            })),
            Outcome::Admitted,
        ),
    ]
}

/// Each payload of the corpus is met with the refusal of the decode, or the
/// refusal or admission of the screening, the rules recorded for it.
#[test]
fn each_payload_of_the_corpus_reaches_the_recorded_outcome() {
    for (payload, expected) in corpus() {
        assert_eq!(outcome(&payload), expected, "{payload}");
    }
}

/// The corpus is not vacuous: it holds payloads the decode refuses, payloads
/// the key rule refuses and payloads both admit.
#[test]
fn the_corpus_holds_refusals_of_both_rules_and_admissions() {
    let outcomes: Vec<Outcome> = corpus().into_iter().map(|(_, expected)| expected).collect();
    assert!(outcomes.iter().any(|found| matches!(found, Outcome::Refused(_))));
    assert!(outcomes.iter().any(|found| matches!(found, Outcome::Keyed(_))));
    assert!(outcomes.iter().any(|found| matches!(found, Outcome::Admitted)));
}

/// An entity Fragment, and a merge fragment, are decoded and screened as the
/// entity they patch, their three geo-properties included.
#[test]
fn a_fragment_is_screened_as_the_entity_it_patches() {
    for (payload, _) in corpus() {
        let entity = outcome(&payload);
        assert_eq!(patch_outcome(&payload), entity, "{payload}");
        assert_eq!(merge_outcome(&payload), entity, "{payload}");
    }
}

/// A bare Attribute Fragment is screened from the attribute's name.
#[test]
fn an_attribute_fragment_is_screened_from_its_name() {
    assert_eq!(
        attribute_outcome("p", &json!({"type": "Property", "value": {"@foo": 1}})),
        keyword_form_at(&[PathSegment::Member("p"), PathSegment::Member("value"), PathSegment::Member("@foo")])
    );
}

/// JSON-LD 1.1 API Expansion step 13.10 drops a `null` inside a value, so the
/// partial update fragment holding one is refused where it stands, as an
/// Entity holding it is.
#[test]
fn a_null_inside_a_partial_update_fragment_value_is_refused_where_it_stands() {
    assert_eq!(
        written_fragment_outcome("address", &json!({"type": "Property", "value": {"street": null, "city": "y"}})),
        null_at(&[PathSegment::Member("address"), PathSegment::Member("value"), PathSegment::Member("street")])
    );
    assert_eq!(
        written_fragment_outcome("address", &json!({"type": "Property", "value": {"street": "a", "city": "y"}})),
        Outcome::Admitted
    );
}

/// Clause 4.5.2.3: a bare Attribute Fragment is read as the node itself.
#[test]
fn a_single_attribute_fragment_is_read_as_the_node_itself() {
    assert_eq!(attribute_outcome("speed", &json!({"value": 99})), Outcome::Admitted);
    assert_eq!(
        attribute_outcome("speed", &json!({"type": "Relationship", "object": "urn:ngsi-ld:X:1"})),
        Outcome::Admitted
    );
    assert_eq!(
        attribute_outcome("speed", &json!({"type": "Propertyy", "value": 1})),
        Outcome::Refused(format!("the value at / is refused: the attribute {NOT_AN_ATTRIBUTE_TYPE}"))
    );
}

/// Clause 5.2.4: every one of the eight attribute types is an attribute type,
/// read with the value member its own clause gives it.
#[test]
fn every_clause_5_2_4_attribute_type_is_admitted() {
    for attribute_type in AttributeType::ALL {
        let node = match attribute_type {
            AttributeType::Property => json!({"type": "Property", "value": 1}),
            AttributeType::GeoProperty => json!({"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1.0, 2.0]}}),
            AttributeType::ListProperty => json!({"type": "ListProperty", "valueList": [1]}),
            AttributeType::Relationship => json!({"type": "Relationship", "object": "urn:ngsi-ld:A:1"}),
            AttributeType::LanguageProperty => json!({"type": "LanguageProperty", "languageMap": {"en": "a"}}),
            AttributeType::VocabProperty => json!({"type": "VocabProperty", "vocab": "x"}),
            AttributeType::JsonProperty => json!({"type": "JsonProperty", "json": {"a": 1}}),
            AttributeType::ListRelationship => json!({"type": "ListRelationship", "objectList": ["urn:ngsi-ld:A:1"]}),
        };
        assert_eq!(outcome(&entity(&json!({"speed": node}))), Outcome::Admitted, "{attribute_type}");
    }
}

/// Entity members, concise values and geometries are no attribute
/// declarations; a payload that is no object is no entity.
#[test]
fn entity_members_concise_values_and_geometries_are_admitted_and_a_non_object_is_refused() {
    let payload = json!({
        "id": "urn:ngsi-ld:Vehicle:1",
        "type": "Vehicle",
        "scope": "/a",
        "speed": 42,
        "location": {"type": "Point", "coordinates": [1.0, 2.0]},
        "raw": {"other": 7, "value": 1}
    });
    assert_eq!(outcome(&payload), Outcome::Admitted);
    assert!(matches!(outcome(&json!("not an object")), Outcome::Refused(_)));
}

/// Clause 4.5.5: a multi-instance array is read instance by instance, each
/// refusal located at its element.
#[test]
fn a_multi_instance_array_is_read_instance_by_instance() {
    let payload = entity(&json!({"speed": [
        {"type": "Property", "value": 1, "datasetId": "urn:ngsi-ld:Dataset:a"},
        {"type": "Bogus", "value": 2, "datasetId": "urn:ngsi-ld:Dataset:b"}
    ]}));
    assert_eq!(outcome(&payload), refused_at("/speed/1", NOT_AN_ATTRIBUTE_TYPE));
}

/// Clause 4.5.2.2 makes a sub-attribute "the result of serializing a
/// Property", so a concise instance's sub-attribute is held to clause 5.2.4
/// where it stands.
#[test]
fn a_sub_attribute_of_a_concise_instance_is_read_too() {
    let payload = entity(&json!({"speed": {"value": 1, "accuracy": {"type": "Feature", "x": 1}}}));
    assert_eq!(outcome(&payload), refused_at("/speed/accuracy", NOT_AN_ATTRIBUTE_TYPE));
}

/// Clause 4.5.2.3 reads an object carrying a `type` as a normalized attribute,
/// whose `type` Table 5.2.5-1 makes a String.
#[test]
fn a_type_that_is_not_a_string_is_refused_at_every_depth() {
    assert_eq!(
        outcome(&entity(&json!({"raw": {"type": 7, "value": 1}}))),
        refused_at("/raw", TYPE_NOT_A_STRING)
    );
    assert_eq!(
        outcome(&entity(
            &json!({"speed": {"type": "Property", "value": 1, "accuracy": {"type": ["Property"], "value": 0.5}}})
        )),
        refused_at("/speed/accuracy", TYPE_NOT_A_STRING)
    );
}

/// Clause 4.7.1: a geometry type without its coordinates is no geometry.
#[test]
fn a_geometry_type_without_coordinates_is_refused() {
    assert_eq!(
        outcome(&entity(&json!({"location": {"type": "Point"}}))),
        refused_at("/location", GEOMETRY_WITHOUT_COORDINATES)
    );
}

/// Clause 4.5.2.3: a typeless node names its family by its value member, so
/// two families' value members name none.
#[test]
fn two_value_members_on_a_typeless_attribute_are_refused() {
    assert_eq!(
        outcome(&entity(&json!({"ambiguous": {"object": "urn:ngsi-ld:X:1", "languageMap": {"en": "x"}}}))),
        refused_at("/ambiguous", SEVERAL_VALUE_MEMBERS)
    );
}

/// Clause 4.5.5 writes several instances as an array of instances; an array
/// holding instances and values as well is neither that nor one value.
#[test]
fn an_array_mixing_instances_and_values_is_refused() {
    assert_eq!(
        outcome(&entity(&json!({"speed": [{"value": 25, "datasetId": "urn:ngsi-ld:Dataset:a"}, 30]}))),
        refused_at("/speed", MIXED_INSTANCES_AND_VALUES)
    );
    assert_eq!(
        outcome(&entity(&json!({"speed": [{"type": "Feature"}, 30]}))),
        refused_at("/speed/0", NOT_AN_ATTRIBUTE_TYPE)
    );
}

/// A value is data: a `type` member inside a Property's `value`, or inside an
/// object that is itself an implicit Property value, declares nothing.
#[test]
fn a_type_member_inside_a_value_is_data() {
    let payload = entity(&json!({
        "declared": {"type": "Property", "value": {"type": "Feature", "x": 1}},
        "implicit": {"a": {"type": "Feature", "x": 1}},
        "values": [{"a": {"type": "Feature"}}, 1]
    }));
    assert_eq!(outcome(&payload), Outcome::Admitted);
}

/// Clause 4.5.2.2: `entityIdSealed` and `entityTypeSealed` "shall never be
/// present, unless the Property name is `ngsildproof`".
#[test]
fn a_data_integrity_seal_on_an_attribute_that_is_not_ngsildproof_is_refused() {
    for member in ["entityIdSealed", "entityTypeSealed"] {
        let payload = entity(&json!({"speed": {"type": "Property", "value": 1, member: "urn:ngsi-ld:Vehicle:1"}}));
        assert_eq!(outcome(&payload), sealed_at("/speed", member), "{member}");
    }
}

/// Clause 4.5.3.2, "Prohibited": on a Relationship in the normalized
/// representation, "`entityIdSealed` and `entityTypeSealed` shall never be
/// present", without the `ngsildproof` exception clause 4.5.2.2 grants a
/// Property.
#[test]
fn a_data_integrity_seal_on_a_normalized_relationship_is_refused() {
    for member in ["entityIdSealed", "entityTypeSealed"] {
        let payload = entity(&json!({"belongsTo": {"type": "Relationship", "object": "urn:ngsi-ld:Site:1", member: "urn:ngsi-ld:Vehicle:1"}}));
        assert_eq!(outcome(&payload), sealed_at("/belongsTo", member), "{member}");
    }
}

/// Clause 4.5.3.3 repeats the same prohibition for the concise representation,
/// where a Relationship declares no `type` and its family is inferred from
/// `object`.
#[test]
fn a_data_integrity_seal_on_a_concise_relationship_is_refused_through_family_inference() {
    for member in ["entityIdSealed", "entityTypeSealed"] {
        let payload = entity(&json!({"belongsTo": {"object": "urn:ngsi-ld:Site:1", member: "urn:ngsi-ld:Vehicle:1"}}));
        assert_eq!(outcome(&payload), sealed_at("/belongsTo", member), "{member}");
    }
}

/// The name alone does not admit a seal: clauses 4.5.3.2 and 4.5.3.3 prohibit
/// both members on a Relationship with no exception, and clause 4.5.2.2 defines
/// `ngsildproof` as a Property.
#[test]
fn a_seal_on_an_ngsildproof_that_is_a_relationship_is_refused_in_both_representations() {
    for node in [
        json!({"type": "Relationship", "object": "urn:ngsi-ld:Proof:1", "entityIdSealed": "urn:ngsi-ld:Vehicle:1"}),
        json!({"object": "urn:ngsi-ld:Proof:1", "entityIdSealed": "urn:ngsi-ld:Vehicle:1"}),
    ] {
        assert_eq!(outcome(&entity(&json!({"ngsildproof": node}))), sealed_at("/ngsildproof", "entityIdSealed"));
    }
}

/// A seal forged on a concise Relationship written as a sub-attribute is
/// refused too: clause 4.5.2.2 makes a sub-attribute an attribute.
#[test]
fn a_seal_on_a_concise_relationship_sub_attribute_is_refused() {
    let payload = entity(&json!({"speed": {
        "type": "Property",
        "value": 1,
        "providedBy": {"object": "urn:ngsi-ld:Device:1", "entityTypeSealed": "Vehicle"}
    }}));
    assert_eq!(outcome(&payload), sealed_at("/speed/providedBy", "entityTypeSealed"));
}

/// The same two members under the `ngsildproof` Property clause 4.5.2.2
/// defines them for are the intended shape and are admitted, below an
/// attribute too.
#[test]
fn the_seals_of_the_ngsildproof_property_are_admitted() {
    let payload = entity(&json!({"speed": {
        "type": "Property",
        "value": 1,
        "ngsildproof": {
            "type": "Property",
            "value": {"type": "DataIntegrityProof", "cryptosuite": "eddsa-jcs-2022"},
            "entityIdSealed": "urn:ngsi-ld:Vehicle:1",
            "entityTypeSealed": "Vehicle"
        }
    }}));
    assert_eq!(outcome(&payload), Outcome::Admitted);
}

/// A seal is refused however deep it is buried, because a sub-attribute is
/// itself an attribute (clause 4.5.2.2) and carries the same prohibition.
#[test]
fn a_seal_on_a_sub_attribute_is_refused_under_the_sub_attributes_name() {
    let payload = entity(&json!({"speed": {
        "type": "Property",
        "value": 1,
        "accuracy": {"type": "Property", "value": 0.5, "entityIdSealed": "urn:ngsi-ld:Vehicle:1"}
    }}));
    assert_eq!(outcome(&payload), sealed_at("/speed/accuracy", "entityIdSealed"));
}

/// A Property's value is a value, not a nested attribute, so a member named
/// like a seal inside it is data rather than a forged seal.
#[test]
fn a_seal_name_inside_a_property_value_is_not_a_seal() {
    let payload = entity(&json!({"speed": {"type": "Property", "value": {"entityIdSealed": "urn:ngsi-ld:Vehicle:1"}}}));
    assert_eq!(outcome(&payload), Outcome::Admitted);
}

/// Clause 5.5.7, closing note: a `JsonProperty` "is designed to hold native
/// JSON values which are by definition not available for expansion and
/// compaction via an @context", so a key spelled `@context` inside its `json`
/// member is data, as is any other key there.
#[test]
fn any_key_inside_a_json_property_is_data_and_is_admitted() {
    let payload = entity(&json!({"config": {"type": "JsonProperty", "json": {
        "@context": {"anything": "at all"},
        "nested": {"@context": "https://example.org/ctx.jsonld"},
        "@foo": 1,
        "": {"type": ""}
    }}}));
    assert_eq!(outcome(&payload), Outcome::Admitted);
}

/// The core context coerces `previousJson`, `contextSourceExtras` and
/// `problemDetails` to `@type: "@json"` exactly as it does `json`, so the same
/// exemption reaches all four wherever they stand.
#[test]
fn every_core_native_json_member_is_exempt_at_any_depth() {
    for member in ["json", "previousJson", "contextSourceExtras", "problemDetails"] {
        let payload = entity(&json!({"config": {"type": "JsonProperty", "json": {"ok": true}, member: {"@foo": {"": 1}}}}));
        assert_eq!(outcome(&payload), Outcome::Admitted, "{member}");
    }
}

/// A `json` member standing inside a Property value is still the core `json`
/// term, whose content the processor keeps verbatim.
#[test]
fn a_keyword_form_key_under_a_json_member_nested_in_a_value_is_admitted() {
    let payload = entity(&json!({"speed": {"type": "Property", "value": {"json": {"@foo": {}}}}}));
    assert_eq!(outcome(&payload), Outcome::Admitted);
}

/// An ordinary entity, with every attribute family the eight of clause 5.2.4
/// admit, passes untouched; so does a structured value whose keys are no
/// attribute names, which clause 4.6.2 does not restrict.
#[test]
fn an_entity_carrying_no_refused_key_is_admitted() {
    let payload = entity(&json!({
        "scope": "/a/b",
        "speed": {"type": "Property", "value": 42, "unitCode": "KMH", "observedAt": "2024-01-01T00:00:00Z"},
        "address": {"type": "Property", "value": {"opening hours": "9-5", "id": "abc", "type": "Postal Address", "@id": "x", "@type": "y"}},
        "belongsTo": {"type": "Relationship", "object": "urn:ngsi-ld:Site:1"},
        "location": {"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1.0, 2.0]}},
        "label": {"type": "LanguageProperty", "languageMap": {"en": "hello", "de": "hallo", "@none": "hi"}},
        "category": {"type": "VocabProperty", "vocab": "Truck"},
        "config": {"type": "JsonProperty", "json": {"a": [1, 2, {"b": true}]}},
        "readings": {"type": "ListProperty", "valueList": [1, 2, 3]},
        "sites": {"type": "ListRelationship", "objectList": ["urn:ngsi-ld:Site:1"]}
    }));
    assert_eq!(outcome(&payload), Outcome::Admitted);
}

/// JSON-LD 1.1 expansion ignores a key that has the form of a keyword without
/// being one, so the member would vanish (clause 4.6.4); stood as an attribute
/// or a sub-attribute name it is no attribute name, and below a value it is
/// refused by the screening.
#[test]
fn a_keyword_form_key_is_refused_at_every_depth() {
    for (payload, expected) in [
        (entity(&json!({"@foo": 1})), attribute_name_refused_at("/@foo")),
        (
            entity(&json!({"p": {"type": "Property", "value": 1, "@foo": 1}})),
            attribute_name_refused_at("/p/@foo"),
        ),
        (
            entity(&json!({"p": {"type": "Property", "value": {"@foo": "x", "name": "y"}}})),
            keyword_form_at(&[PathSegment::Member("p"), PathSegment::Member("value"), PathSegment::Member("@foo")]),
        ),
        (
            entity(&json!({"p": {"type": "Property", "value": [{"a": {"@Bar": 1}}]}})),
            keyword_form_at(&[
                PathSegment::Member("p"),
                PathSegment::Member("value"),
                PathSegment::Index(0),
                PathSegment::Member("a"),
                PathSegment::Member("@Bar"),
            ]),
        ),
    ] {
        assert_eq!(outcome(&payload), expected, "{payload}");
    }
}

/// JSON-LD 1.1 section 4.1.6: a term the context aliases to a keyword is that
/// keyword, as an attribute name, a sub-attribute name or a key of a value;
/// expansion drops `@none` from a node object and `@list` from the top level
/// of a document.
#[test]
fn a_name_or_a_key_the_context_aliases_to_a_dropped_keyword_is_refused() {
    let terms = aliasing_terms();
    for (payload, expected) in [
        (
            entity(&json!({"nada": {"type": "Property", "value": 1}})),
            dropped_at(&[PathSegment::Member("nada")], Keyword::None),
        ),
        (
            entity(&json!({"l": {"type": "Property", "value": 1}})),
            Outcome::Keyed(CompactKeyError::DroppedTopLevelList {
                path: JsonPointer::from_walk(&[PathSegment::Member("l")]),
            }),
        ),
        (
            entity(&json!({"p": {"type": "Property", "value": 1, "nada": {"type": "Property", "value": 2}}})),
            dropped_at(&[PathSegment::Member("p"), PathSegment::Member("nada")], Keyword::None),
        ),
        (
            entity(&json!({"p": {"type": "Property", "value": {"nada": 1, "name": "y"}}})),
            dropped_at(
                &[PathSegment::Member("p"), PathSegment::Member("value"), PathSegment::Member("nada")],
                Keyword::None,
            ),
        ),
        (
            entity(&json!({"p": {"type": "Property", "value": 1, "l": {"type": "Property", "value": 2}}})),
            Outcome::Admitted,
        ),
    ] {
        assert_eq!(outcome_under(&payload, &terms), expected, "{payload}");
        assert_eq!(outcome(&payload), Outcome::Admitted, "{payload}");
    }
}

/// A member written under a term that redefines its core term is held as
/// written and read under that term: the keys of a value under a term whose
/// container is `@language` are tags, and a value under any other term is
/// read as JSON-LD, its dropped keys refused.
#[test]
fn a_redefined_member_is_screened_under_its_own_term() {
    let mut aliases = CoreTermAliases::keyword_spellings().clone();
    aliases.redefine("lv", "value");
    aliases.redefine("tv", "value");
    let mut keys = ExpansionKeyTerms::core().clone();
    keys.record("lv", TermReading::LanguageMap);
    let terms = ContextTerms::new(aliases, ContainerTerms::none(), keys);
    let screened_under_terms = |payload: &Value| match <Entity>::from_request_text(payload.to_string().as_bytes(), terms.reading()) {
        Ok(entity) => screened(screen_compact_entity(&entity, terms.key_terms())),
        Err(error) => Outcome::Refused(error.to_string()),
    };
    assert_eq!(
        screened_under_terms(&entity(&json!({"p": {"type": "Property", "lv": {"@none": "x", "en": "y"}}}))),
        Outcome::Admitted
    );
    assert_eq!(
        screened_under_terms(&entity(&json!({"p": {"type": "Property", "tv": {"@none": 1, "b": 2}}}))),
        dropped_at(
            &[PathSegment::Member("p"), PathSegment::Member("value"), PathSegment::Member("@none")],
            Keyword::None
        )
    );
}

/// The IRI of the core term `value`.
const HAS_VALUE: &str = "https://uri.etsi.org/ngsi-ld/hasValue";

/// What the request text of `payload` decodes and screens as, read as an
/// Entity under the user `@context` `context` processed with the Core
/// `@context`.
async fn outcome_under_context(context: &Value, payload: &Value) -> Outcome {
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the offline engine builds");
    let spec = ContextSpec::from_body(JsonLiteral::admit(&context.to_string()).expect("the context is JSON"));
    let processed = engine.expansion_context(&spec).await.expect("the context processes");
    let terms = processed.terms();
    match <Entity>::from_request_text(payload.to_string().as_bytes(), terms.reading()) {
        Ok(entity) => screened(screen_compact_entity(&entity, terms.key_terms())),
        Err(error) => Outcome::Refused(error.to_string()),
    }
}

/// A value written under a term that redefines `value` by a `@language` of
/// its own is held as written for the JSON-LD processor, which drops a key of
/// keyword form from it as from any value; the refusal is located at the core
/// member the term stands for.
#[tokio::test]
async fn a_value_held_under_a_redefining_term_is_screened_at_its_core_name() {
    let context = json!({"v": {"@id": HAS_VALUE, "@language": "fr"}});
    let payload = entity(&json!({"a": {"type": "Property", "v": {"@foo": 1, "k": "x"}}}));
    assert_eq!(
        outcome_under_context(&context, &payload).await,
        keyword_form_at(&[PathSegment::Member("a"), PathSegment::Member("value"), PathSegment::Member("@foo")])
    );
}

/// JSON-LD 1.1 API, Expansion Algorithm step 13.6: under a term whose type
/// mapping is `@json` the value is one JSON literal, its keys and nulls data,
/// and under a term whose container is `@language` its keys are tags.
#[tokio::test]
async fn a_value_held_under_a_json_or_language_map_term_keeps_its_keys() {
    let context = json!({
        "jv": {"@id": HAS_VALUE, "@type": "@json"},
        "lv": {"@id": HAS_VALUE, "@container": "@language"}
    });
    for payload in [
        entity(&json!({"a": {"type": "Property", "jv": {"@foo": 1, "@none": null, "": 2}}})),
        entity(&json!({"a": {"type": "Property", "lv": {"@none": "x", "en": "y"}}})),
    ] {
        assert_eq!(outcome_under_context(&context, &payload).await, Outcome::Admitted, "{payload}");
    }
}

/// An attribute an entity holds as written under a term that redefines a core
/// attribute is screened as an attribute member, located at the core member.
#[tokio::test]
async fn an_entity_attribute_held_under_a_redefining_term_is_screened_as_an_attribute() {
    let context = json!({"loc": {"@id": "https://uri.etsi.org/ngsi-ld/location", "@language": "fr"}});
    let payload = entity(&json!({"loc": {
        "type": "GeoProperty",
        "value": {"type": "Point", "coordinates": [1.0, 2.0], "props": {"@none": 1}}
    }}));
    assert_eq!(
        outcome_under_context(&context, &payload).await,
        dropped_at(
            &[
                PathSegment::Member("location"),
                PathSegment::Member("value"),
                PathSegment::Member("props"),
                PathSegment::Member("@none"),
            ],
            Keyword::None
        )
    );
}

/// JSON-LD 1.1 API, Expansion Algorithm step 13.3: a key whose term the
/// context maps to null expands to nothing and is dropped with its value. A
/// key of a value and a geometry's foreign member are value content, which
/// clause 4.6.4 has the broker preserve, so the screening refuses them.
#[tokio::test]
async fn a_key_of_a_value_or_a_foreign_member_the_context_maps_to_null_is_refused() {
    let context = json!({"dropped": null});
    for (payload, expected) in [
        (
            entity(&json!({"p": {"type": "Property", "value": {"dropped": 1, "name": "y"}}})),
            null_mapped_at(&[PathSegment::Member("p"), PathSegment::Member("value"), PathSegment::Member("dropped")]),
        ),
        (
            entity(&json!({"location": {"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1.0, 2.0], "dropped": 1}}})),
            null_mapped_at(&[PathSegment::Member("location"), PathSegment::Member("value"), PathSegment::Member("dropped")]),
        ),
        (
            entity(&json!({"p": {"type": "Property", "value": 1, "s": {"type": "Property", "value": {"a": {"dropped": 1}}}}})),
            null_mapped_at(&[
                PathSegment::Member("p"),
                PathSegment::Member("s"),
                PathSegment::Member("value"),
                PathSegment::Member("a"),
                PathSegment::Member("dropped"),
            ]),
        ),
    ] {
        assert_eq!(outcome_under_context(&context, &payload).await, expected, "{payload}");
        assert_eq!(outcome(&payload), Outcome::Admitted, "{payload}");
    }
}

/// ETSI GS CIM 009 clause 5.5.7: the name of an attribute or a sub-attribute
/// the context maps to null, by a `null` definition or a `null` `@id`, is no
/// value content, and the decode drops its member unread as expansion does,
/// so nothing is left for the screening to refuse.
#[tokio::test]
async fn an_attribute_or_sub_attribute_name_the_context_maps_to_null_is_dropped_before_the_screening() {
    let context = json!({"dropped": null, "nulled": {"@id": null}});
    for payload in [
        entity(&json!({"dropped": {"type": "Property", "value": 1}})),
        entity(&json!({"nulled": {"type": "Bogus", "value": {"@foo": null}}})),
        entity(&json!({"p": {"type": "Property", "value": 1, "dropped": {"type": "Property", "value": {"@none": 2}}}})),
        entity(&json!({"p": {"type": "Property", "value": 1, "s": {"type": "Property", "value": 2, "nulled": {"type": "Property"}}}})),
    ] {
        assert_eq!(outcome_under_context(&context, &payload).await, Outcome::Admitted, "{payload}");
    }
}

/// JSON-LD 1.1 API, Expansion Algorithm steps 13.7.4.2 and 13.8.3.7: a
/// language or index map keeps a key only for the items of its value, so an
/// entry holding none is dropped with its key, in a `LanguageProperty`, in a
/// merge of one, and in a map inside a value.
#[test]
fn a_map_entry_holding_no_value_is_refused() {
    let label = |segments: &[&'static str]| {
        let mut path = vec![PathSegment::Member("label")];
        path.extend(segments.iter().copied().map(PathSegment::Member));
        empty_entry_at(&path)
    };
    for (payload, expected) in [
        (
            entity(&json!({"label": {"type": "LanguageProperty", "languageMap": {"fr": "x", "en": []}}})),
            label(&["languageMap", "en"]),
        ),
        (entity(&json!({"label": {"languageMap": {"@none": []}}})), label(&["languageMap", "@none"])),
        (
            entity(&json!({"p": {"type": "Property", "value": {"languageMap": {"en": [], "fr": "x"}}}})),
            empty_entry_at(&[
                PathSegment::Member("p"),
                PathSegment::Member("value"),
                PathSegment::Member("languageMap"),
                PathSegment::Member("en"),
            ]),
        ),
        (
            entity(&json!({"p": {"type": "Property", "value": {"dataset": {"k": {"@set": []}}}}})),
            empty_entry_at(&[
                PathSegment::Member("p"),
                PathSegment::Member("value"),
                PathSegment::Member("dataset"),
                PathSegment::Member("k"),
            ]),
        ),
        (
            entity(&json!({"label": {"type": "LanguageProperty", "languageMap": {"en": ["a", "b"], "fr": "x"}}})),
            Outcome::Admitted,
        ),
    ] {
        assert_eq!(outcome(&payload), expected, "{payload}");
    }
    assert_eq!(
        merge_outcome(&json!({"label": {"type": "LanguageProperty", "languageMap": {"en": []}}})),
        label(&["languageMap", "en"])
    );
    assert_eq!(
        merge_outcome(&json!({"label": {"type": "LanguageProperty", "languageMap": []}})),
        label(&["languageMap"])
    );
}

/// A key starting with `@` that is no keyword form (it holds more than
/// letters) is an ordinary term expansion keeps.
#[test]
fn a_key_starting_with_an_at_sign_but_holding_more_than_letters_is_admitted() {
    let payload = entity(&json!({"p": {"type": "Property", "value": {"@foo-bar": 1, "@1": 2}}}));
    assert_eq!(outcome(&payload), Outcome::Admitted);
}

/// The keys of a language map are language tags, which the language rules
/// read; neither key rule applies to them, so a key that is no language tag is
/// refused by the decode as one, not by the screening as a term.
#[test]
fn the_keys_of_a_language_map_are_read_as_language_tags() {
    let payload = entity(&json!({"label": {"type": "LanguageProperty", "languageMap": {"": "x", "@foo": "y"}}}));
    assert_eq!(
        outcome(&payload),
        Outcome::Refused(
            "the value at /label/languageMap is refused: invalid 'languageMap' member: invalid BCP47 language tag '': empty input at byte 0".to_owned()
        )
    );
}

/// A bare Attribute Fragment reports a refused key under the attribute name
/// the request URI carries, through its instances too. A typeless object is
/// the `value` of an implicit Property (clause 4.5.2.3), which is where the
/// key stands.
#[test]
fn an_attribute_fragment_is_located_under_its_attribute_name() {
    assert_eq!(
        attribute_outcome(
            "speed",
            &json!({"type": "Property", "value": 42, "accuracy": {"type": "Property", "value": 0.5, "@foo": 1}})
        ),
        attribute_name_refused_at("/accuracy/@foo")
    );
    assert_eq!(
        attribute_outcome("speed", &json!([{"type": "Property", "value": 42, "unit": {"": 1}}])),
        empty_key_at(&[
            PathSegment::Member("speed"),
            PathSegment::Index(0),
            PathSegment::Member("unit"),
            PathSegment::Member("value"),
            PathSegment::Member(""),
        ])
    );
}
