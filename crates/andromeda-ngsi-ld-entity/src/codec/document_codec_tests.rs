//! Round trips and readings of written documents: the deletions a fragment
//! may carry (clauses 5.5.8, 5.5.12) and the Temporal Evolution members
//! (clause 4.5.7).

use crate::{
    document::{
        EntityDocument,
        attribute_member::AttributeMember,
        instance_document::InstanceDocument,
        slot::Slot,
        value_carrier::ValueCarrier,
        written_value::{ValueSlot, WrittenValue},
    },
    entity_state::EntityState,
    expanded_value::ExpandedValue,
    language_entries::LanguageEntry,
    member_shape::MemberShape,
    refusal::EntityRefusal,
    syntax_category::SyntaxCategory,
    value_mode::{FragmentMember, FragmentText},
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, attribute_type::AttributeType, identifier::Identifier, reference::NgsiLdReferenceError};
use andromeda_ngsi_ld_vocabulary::expanded::properties;
use sonic_rs::{Value, json};

const NGSI: &str = "https://uri.etsi.org/ngsi-ld/";
const NULL: &str = "urn:ngsi-ld:null";

/// The expanded IRI of an NGSI-LD core term.
/// Leaked, so a `json!` key borrows it for the whole test.
fn ngsi(term: &str) -> &'static str {
    format!("{NGSI}{term}").leak()
}

/// Decode `document` as a written document.
fn decode(document: &Value) -> EntityDocument {
    EntityDocument::from_slice(&sonic_rs::to_vec(document).expect("JSON")).expect("a written document")
}

/// Decode, encode and parse back.
fn round_trip(document: &Value) -> Value {
    let encoded = decode(document).to_vec().expect("encodes");
    sonic_rs::from_slice(&encoded).expect("JSON")
}

/// The one written instance of `attribute`.
fn instance<'a>(document: &'a EntityDocument, attribute: &str) -> &'a InstanceDocument {
    document
        .attributes()
        .get(attribute)
        .and_then(|member| member.instances().first())
        .expect("a written instance")
}

#[test]
fn a_merge_fragment_with_every_deletion_round_trips() {
    let document = json!([{
        "@id": "urn:ngsi-ld:Building:1",
        ngsi("scope"): [{"@value": NULL}],
        ngsi("expiresAt"): [{"@type": ngsi("DateTime"), "@value": NULL}],
        "https://ex.org/gone": [{"@value": NULL}],
        "https://ex.org/address": [{
            "@type": [ngsi("Property")],
            ngsi("hasValue"): [{"https://ex.org/street": [{"@value": "Main"}], "https://ex.org/country": [{"@value": NULL}]}],
            ngsi("unitCode"): [{"@value": NULL}],
            ngsi("observedAt"): [{"@type": ngsi("DateTime"), "@value": NULL}],
            ngsi("hasValueType"): [{"@id": NULL}]
        }],
        "https://ex.org/name": [{
            "@type": [ngsi("LanguageProperty")],
            ngsi("hasLanguageMap"): [{"@value": "Station", "@language": "en"}, {"@value": NULL, "@language": "de"}]
        }],
        "https://ex.org/config": [{"@type": [ngsi("JsonProperty")], ngsi("hasJSON"): [{"@type": "@json", "@value": {"a": NULL, "b": null}}]}],
        "https://ex.org/route": [{"@type": [ngsi("ListRelationship")], ngsi("hasObjectList"): [{"@list": [{"@value": NULL}]}]}],
        "https://ex.org/owner": [{"@type": [ngsi("Relationship")], ngsi("hasObject"): [{"@id": NULL}]}],
        "https://ex.org/speed": [{"@type": [ngsi("Property")], ngsi("hasValue"): [{"@value": NULL}], ngsi("datasetId"): [{"@id": "urn:ngsi-ld:Dataset:a"}]}]
    }]);
    let written = decode(&document);
    assert!(matches!(written.scope(), Some(Slot::Remove)));
    assert!(matches!(written.expires_at(), Some(Slot::Remove)));
    assert!(matches!(written.attributes().get("https://ex.org/gone"), Some(AttributeMember::Remove)));
    let address = instance(&written, "https://ex.org/address");
    assert!(matches!(address.unit_code(), Some(Slot::Remove)));
    assert!(matches!(address.observed_at(), Some(Slot::Remove)));
    assert!(matches!(address.value_type(), Some(Slot::Remove)));
    let ValueSlot::Set(WrittenValue::Value(values)) = address.value() else {
        panic!("a written value");
    };
    let [ExpandedValue::Node(node)] = values.as_slice() else {
        panic!("a structured value");
    };
    assert!(matches!(node.members().get("https://ex.org/country"), Some(FragmentMember::Remove)));
    let ValueSlot::Set(WrittenValue::LanguageMap(entries)) = instance(&written, "https://ex.org/name").value() else {
        panic!("a language map");
    };
    assert!(matches!(entries.entries().get(1).map(LanguageEntry::text), Some(FragmentText::Remove)));
    assert!(matches!(
        instance(&written, "https://ex.org/route").value(),
        ValueSlot::Remove(ValueCarrier::ObjectList)
    ));
    assert!(matches!(
        instance(&written, "https://ex.org/owner").value(),
        ValueSlot::Remove(ValueCarrier::Object)
    ));
    pretty_assertions::assert_eq!(round_trip(&document), document);
}

#[test]
fn a_typeless_fragment_carries_its_value_by_its_member() {
    let document = json!([{"https://ex.org/name": [{ngsi("hasLanguageMap"): [{"@value": "Grand Place", "@language": "en"}, {"@value": "Gran Lugar", "@language": "es"}]}]}]);
    let written = decode(&document);
    let name = instance(&written, "https://ex.org/name");
    pretty_assertions::assert_eq!(name.family(), None);
    assert!(matches!(name.value(), ValueSlot::Set(WrittenValue::LanguageMap(_))));
    pretty_assertions::assert_eq!(round_trip(&document), document);
}

#[test]
fn a_temporal_evolution_fragment_keeps_repeated_datasets_instance_ids_and_deletions() {
    let observation = |value: i64, observed: &str, id: &str| {
        json!({
            "@type": [ngsi("Property")],
            ngsi("hasValue"): [{"@value": value}],
            ngsi("observedAt"): [{"@type": ngsi("DateTime"), "@value": observed}],
            ngsi("instanceId"): [{"@id": id}]
        })
    };
    let document = json!([{
        "@id": "urn:ngsi-ld:Vehicle:1",
        "@type": ["https://ex.org/Vehicle"],
        "https://ex.org/speed": [
            observation(1, "2026-01-01T00:00:00Z", "urn:ngsi-ld:Instance:1"),
            observation(2, "2026-01-01T00:01:00Z", "urn:ngsi-ld:Instance:2"),
            {"@type": [ngsi("Property")], ngsi("hasValue"): [{"@value": NULL}], ngsi("deletedAt"): [{"@type": ngsi("DateTime"), "@value": "2026-01-01T00:02:00Z"}]}
        ]
    }]);
    let written = decode(&document);
    pretty_assertions::assert_eq!(written.attributes().get("https://ex.org/speed").map(|member| member.instances().len()), Some(3));
    pretty_assertions::assert_eq!(round_trip(&document), document);
}

#[test]
fn a_bare_attribute_fragment_round_trips() {
    let attribute: AttributeName = "https://ex.org/speed".parse().expect("a name");
    let fragment = json!([{"@type": [ngsi("Property")], ngsi("hasValue"): [{"@value": 9}], ngsi("datasetId"): [{"@id": "urn:ngsi-ld:Dataset:a"}]}]);
    let written = InstanceDocument::from_slice(&attribute, &sonic_rs::to_vec(&fragment).expect("JSON")).expect("a fragment");
    pretty_assertions::assert_eq!(written.family(), Some(AttributeType::Property));
    pretty_assertions::assert_eq!(written.dataset_id().map(Identifier::as_str), Some("urn:ngsi-ld:Dataset:a"));
    let encoded: Value = sonic_rs::from_slice(&written.to_vec().expect("encodes")).expect("JSON");
    pretty_assertions::assert_eq!(encoded, fragment);
    let bare = InstanceDocument::from_slice(&attribute, &sonic_rs::to_vec(&fragment[0]).expect("JSON")).expect("a bare fragment");
    pretty_assertions::assert_eq!(bare, written);
}

#[test]
fn a_null_beside_data_in_one_member_is_refused() {
    let document = json!([{"https://ex.org/speed": [{"@type": [ngsi("Property")], ngsi("hasValue"): [{"@value": NULL}, {"@value": 5}]}]}]);
    let error = EntityDocument::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect_err("a null is no datum");
    assert!(matches!(error, EntityRefusal::NullBesideData { .. }), "{error:?}");
}

/// A language holding the NGSI-LD Null beside a string can be neither deleted
/// nor written (clause 5.5.12).
#[test]
fn a_language_holding_the_null_beside_a_string_is_refused() {
    let document = json!([{"https://ex.org/name": [{
        "@type": [ngsi("LanguageProperty")],
        ngsi("hasLanguageMap"): [{"@value": "x", "@language": "en"}, {"@value": NULL, "@language": "EN"}]
    }]}]);
    let error = EntityDocument::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect_err("a deletion beside a string");
    assert!(matches!(error, EntityRefusal::NullBesideData { .. }), "{error:?}");
}

/// Several strings of one language, and a deletion of another, decode as
/// written.
#[test]
fn several_strings_of_one_language_beside_a_deleted_language_decode() {
    let document = json!([{"https://ex.org/name": [{
        "@type": [ngsi("LanguageProperty")],
        ngsi("hasLanguageMap"): [{"@value": "x", "@language": "en"}, {"@value": "y", "@language": "en"}, {"@value": NULL, "@language": "de"}]
    }]}]);
    let written = decode(&document);
    let ValueSlot::Set(WrittenValue::LanguageMap(entries)) = instance(&written, "https://ex.org/name").value() else {
        panic!("a language map");
    };
    pretty_assertions::assert_eq!(entries.entries().len(), 3);
    assert!(matches!(entries.entries().get(2).map(LanguageEntry::text), Some(FragmentText::Remove)));
}

/// Clause 4.15 adds `lang` to an instance of an answer, so an instance does not
/// hold it, at any depth, while an attribute of that name an entity has is read
/// as any other.
#[test]
fn the_lang_of_an_instance_is_passed_over_and_an_attribute_named_lang_is_read() {
    let plain = json!({"@type": [ngsi("Property")], ngsi("hasValue"): [{"@value": "noord"}]});
    let mut with_lang = plain.clone();
    with_lang[ngsi("lang")] = json!([plain]);
    let mut nested = plain.clone();
    nested["https://ex.org/source"] = json!([with_lang.clone()]);
    nested[ngsi("lang")] = json!([{"@value": "nl"}]);
    let written = decode(&json!([{"https://ex.org/label": [nested], ngsi("lang"): [plain]}]));
    let label = instance(&written, "https://ex.org/label");
    pretty_assertions::assert_eq!(
        label.sub_attributes().keys().map(AttributeName::as_str).collect::<Vec<_>>(),
        vec!["https://ex.org/source"]
    );
    let Some([source]) = label.sub_attributes().get("https://ex.org/source").map(AttributeMember::instances) else {
        panic!("one source instance");
    };
    assert!(source.sub_attributes().is_empty());
    pretty_assertions::assert_eq!(instance(&written, ngsi("lang")).family(), Some(AttributeType::Property));
}

#[test]
fn an_output_only_member_is_refused() {
    let document = json!([{"https://ex.org/speed": [{"@type": [ngsi("Property")], ngsi("hasValue"): [{"@value": 1}], properties::PREVIOUS_VALUE.as_str(): [{"@value": 0}]}]}]);
    let error = EntityDocument::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect_err("previousValue is output-only");
    assert!(matches!(error, EntityRefusal::OutputOnlyMember { .. }), "{error:?}");
}

#[test]
fn an_instance_that_is_a_bare_value_is_refused() {
    let document = json!([{"https://ex.org/speed": [{"@value": 5}]}]);
    let error = EntityDocument::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect_err("a value is no instance");
    assert!(matches!(error, EntityRefusal::Malformed { .. }), "{error:?}");
}

/// Clause 4.5.0 spells each family's deletion in its own value member; each
/// spelling reads as the deletion of its carrier and is written back as the
/// spelling the expansion of a request produces.
#[test]
fn every_family_encodes_its_deletion_the_way_clause_4_5_0_spells_it() {
    for family in AttributeType::ALL {
        let deletion = match family {
            AttributeType::Relationship | AttributeType::VocabProperty => json!([{"@id": NULL}]),
            AttributeType::JsonProperty => json!([{"@type": "@json", "@value": NULL}]),
            AttributeType::Property | AttributeType::GeoProperty | AttributeType::LanguageProperty => json!([{"@value": NULL}]),
            AttributeType::ListProperty | AttributeType::ListRelationship => json!([{"@list": [{"@value": NULL}]}]),
        };
        let document = json!([{"https://ex.org/a": [{"@type": [family.iri().as_str()], family.value_key_str(): deletion}]}]);
        let written = decode(&document);
        assert!(
            matches!(instance(&written, "https://ex.org/a").value(), ValueSlot::Remove(carrier) if *carrier == ValueCarrier::of(family)),
            "{family}"
        );
        pretty_assertions::assert_eq!(round_trip(&document), document, "{family}");
    }
}

/// Clause 4.5.22.2: a normalized object list of one Null is the deletion too.
#[test]
fn a_normalized_object_list_of_one_null_is_a_list_relationship_deletion() {
    let document = json!([{"https://ex.org/a": [{
        "@type": [AttributeType::ListRelationship.iri().as_str()],
        properties::OBJECT_LIST.as_str(): [{"@list": [{properties::OBJECT.as_str(): [{"@id": NULL}]}]}]
    }]}]);
    assert!(matches!(
        instance(&decode(&document), "https://ex.org/a").value(),
        ValueSlot::Remove(ValueCarrier::ObjectList)
    ));
}

/// A list holding the Null beside data is neither a deletion nor data.
#[test]
fn a_list_that_is_not_a_single_null_is_not_a_deletion() {
    let document = json!([{"https://ex.org/a": [{
        "@type": [AttributeType::ListProperty.iri().as_str()],
        properties::VALUE_LIST.as_str(): [{"@list": [{"@value": NULL}, {"@value": 1}]}]
    }]}]);
    let error = EntityDocument::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect_err("a mixed list");
    assert!(matches!(error, EntityRefusal::NullBesideData { .. }), "{error:?}");
}

/// Clause 4.18: there is at most one deleted scope to state.
#[test]
fn a_repeated_null_scope_is_refused() {
    let document = json!([{properties::SCOPE.as_str(): [{"@value": NULL}, {"@value": NULL}]}]);
    let error = EntityDocument::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect_err("two deletions");
    assert!(error.to_string().contains("more than once"), "{error}");
}

/// Clause 3.1: a written `hasValue: []` is the empty array, set rather than
/// absent, and is written back as it was read.
#[test]
fn a_written_empty_array_value_is_set_and_round_trips() {
    let document = json!([{"https://ex.org/tags": [{"@type": [ngsi("Property")], ngsi("hasValue"): []}]}]);
    let written = decode(&document);
    pretty_assertions::assert_eq!(
        instance(&written, "https://ex.org/tags").value(),
        &ValueSlot::Set(WrittenValue::Value(Vec::new()))
    );
    pretty_assertions::assert_eq!(round_trip(&document), document);
}

/// An absolute IRI (RFC 3987) that no URL parser admits, such as one whose
/// port passes 65535, is admitted as an expanded `vocab`, `valueType` or
/// `objectType` on a write, so a stored one decodes too.
#[test]
fn an_absolute_iri_that_is_no_url_in_vocab_value_type_or_object_type_decodes() {
    let document = json!([{
        "https://ex.org/unit": [{"@type": [ngsi("VocabProperty")], ngsi("hasVocab"): [{"@id": "http://example.org:99999/Celsius"}]}],
        "https://ex.org/count": [{
            "@type": [ngsi("Property")],
            ngsi("hasValue"): [{"@value": 1}],
            properties::VALUE_TYPE.as_str(): [{"@id": "http://example.org:99999/Number"}]
        }],
        "https://ex.org/site": [{
            "@type": [ngsi("Relationship")],
            ngsi("hasObject"): [{"@id": "urn:x"}],
            properties::OBJECT_TYPE.as_str(): [{"@id": "http://example.org:99999/Building"}]
        }]
    }]);
    pretty_assertions::assert_eq!(round_trip(&document), document);
}

/// `vocab`, `valueType` and `objectType` are each "type coerced to a URI"
/// (Tables 5.2.35-1, 5.2.5-1 and 5.2.6-1), so an expanded one names an
/// absolute IRI; a term typed `@id` leaves a bare name a relative reference.
#[test]
fn a_relative_reference_in_vocab_value_type_or_object_type_is_refused() {
    let rows = [
        (
            json!([{"https://ex.org/unit": [{"@type": [ngsi("VocabProperty")], ngsi("hasVocab"): [{"@id": "Celsius"}]}]}]),
            MemberShape::Vocab,
        ),
        (
            json!([{"https://ex.org/unit": [{
                "@type": [ngsi("Property")],
                ngsi("hasValue"): [{"@value": 1}],
                properties::VALUE_TYPE.as_str(): [{"@id": "Number"}]
            }]}]),
            MemberShape::ValueType,
        ),
        (
            json!([{"https://ex.org/unit": [{
                "@type": [ngsi("Relationship")],
                ngsi("hasObject"): [{"@id": "urn:x"}],
                properties::OBJECT_TYPE.as_str(): [{"@id": "Building"}]
            }]}]),
            MemberShape::ObjectType,
        ),
    ];
    for (document, shape) in rows {
        let error = EntityDocument::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect_err("a relative reference is no name");
        assert!(
            matches!(
                &error,
                EntityRefusal::Reference { member, source: NgsiLdReferenceError::NotAbsolute, .. } if *member == shape
            ),
            "{shape:?}: {error:?}"
        );
    }
}

/// The same members naming an absolute IRI decode.
#[test]
fn an_absolute_reference_in_vocab_value_type_or_object_type_decodes() {
    let document = json!([{
        "https://ex.org/unit": [{"@type": [ngsi("VocabProperty")], ngsi("hasVocab"): [{"@id": "https://ex.org/Celsius"}]}],
        "https://ex.org/count": [{
            "@type": [ngsi("Property")],
            ngsi("hasValue"): [{"@value": 1}],
            properties::VALUE_TYPE.as_str(): [{"@id": "https://ex.org/Number"}]
        }],
        "https://ex.org/site": [{
            "@type": [ngsi("Relationship")],
            ngsi("hasObject"): [{"@id": "urn:x"}],
            properties::OBJECT_TYPE.as_str(): [{"@id": "https://ex.org/Building"}]
        }]
    }]);
    pretty_assertions::assert_eq!(round_trip(&document), document);
}

/// RFC 8259 section 8.1: JSON text is UTF-8; a stored document or fragment
/// holding bytes that are not, inside a string the reader skips or reads, is
/// refused as no well-formed JSON.
#[test]
fn a_document_holding_bytes_that_are_no_utf_8_is_refused_as_no_json() {
    let attribute: AttributeName = "speed".parse().expect("a name");
    for bytes in [&b"[{\"@id\":\"urn:ngsi-ld:T:1\",\"x\":\"\xff\xfe\"}]"[..], &b"{\"a\":\"\xff\xfe\"}"[..]] {
        assert!(matches!(
            EntityDocument::from_slice(bytes),
            Err(EntityRefusal::Syntax {
                category: SyntaxCategory::Syntax,
                ..
            })
        ));
        assert!(matches!(
            InstanceDocument::from_slice(&attribute, bytes),
            Err(EntityRefusal::Syntax {
                category: SyntaxCategory::Syntax,
                ..
            })
        ));
        assert!(matches!(
            EntityState::from_slice(bytes),
            Err(EntityRefusal::Syntax {
                category: SyntaxCategory::Syntax,
                ..
            })
        ));
    }
}
