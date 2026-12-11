//! The stored JSON of structured values and metadata, pinned against the
//! shapes rows already hold.

use crate::temporal::{observation_metadata::ObservationMetadata, structured_value::StructuredValue};
use andromeda_ngsi_ld_entity::{
    codec::structured_value_codec::StoredValueError,
    document::instance_document::InstanceDocument,
    expanded_value::ExpandedValue,
    expanded_value_name::ExpandedValueName,
    literal::LiteralValue,
    member_shape::MemberShape,
    refusal::EntityRefusal,
    value_mode::{Fragment, FragmentMember, FragmentText},
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, attribute_type::AttributeType};
use andromeda_ngsi_ld_number::JsonNumber;
use andromeda_ngsi_ld_representation::attribute_nesting::AttributeNestingLimit;
use cefact_units::UnitCode;
use sonic_rs::{JsonValueTrait, Value, json};

/// The most containers the JSON reader nests in a text no admission reads.
const STORED_NESTING_LIMIT: usize = 254;

fn attribute() -> AttributeName {
    "https://example.org/speed".parse().expect("a valid attribute name")
}

/// The metadata the expanded members `json` of a Property instance of
/// `attribute()` carry.
fn read_metadata(json: &str) -> Result<Option<ObservationMetadata>, EntityRefusal> {
    let members = json.trim().strip_prefix('{').expect("an object of expanded members").trim_start();
    let separator = if members.starts_with('}') { "" } else { "," };
    let instance = format!(r#"{{"@type":["https://uri.etsi.org/ngsi-ld/Property"]{separator}{members}"#);
    ObservationMetadata::admit(InstanceDocument::from_slice(&attribute(), instance.as_bytes())?.into_parts())
}

/// The text of the expanded members `metadata` renders as.
fn written_text(metadata: &ObservationMetadata) -> String {
    sonic_rs::to_string(&InstanceDocument::from(metadata.clone())).expect("metadata writes")
}

/// The expanded members `metadata` renders as.
fn written(metadata: &ObservationMetadata) -> Value {
    sonic_rs::from_str(&written_text(metadata)).expect("the written metadata is JSON")
}

/// `inner` wrapped `levels` times between `open` and `close`, as text: a deep
/// chain held as a JSON tree costs stack at every level.
fn wrapped(levels: usize, open: &str, inner: &str, close: &str) -> String {
    format!("{}{inner}{}", open.repeat(levels), close.repeat(levels))
}

/// Decode `stored` as a value of `family` and write it back.
fn round_trip(family: AttributeType, stored: &Value) -> Value {
    sonic_rs::from_str(&round_trip_text(family, &stored.to_string())).expect("the written JSON parses")
}

/// Decode the stored text `stored` as a value of `family` and write it back.
fn round_trip_text(family: AttributeType, stored: &str) -> String {
    let value = StructuredValue::from_stored(family, &attribute(), stored).expect("the stored JSON reads as a value of its family");
    value.to_stored_json().expect("the value writes").text().to_owned()
}

/// Every stored shape the history and the current-attribute projection hold
/// reads back and writes out byte-equivalent (key order aside, which `jsonb`
/// does not keep): the aggregation, `distinct`, `aggrGroupBy` and the temporal
/// `q` read inside it.
#[test]
fn every_stored_shape_reads_and_writes_back_unchanged() {
    let cases = [
        (AttributeType::Property, json!(["a", "b"])),
        (AttributeType::Property, json!([])),
        (AttributeType::Property, json!([1, 2.5, true])),
        (AttributeType::Property, json!([1, {"https://example.org/a": [{"@value": 1}]}])),
        (AttributeType::Property, json!([3, {"@value": {"k": [1, 2]}, "@type": "@json"}])),
        (
            AttributeType::Property,
            json!(["a", {"@value": "2024-01-01T00:00:00Z", "@type": "https://uri.etsi.org/ngsi-ld/DateTime"}]),
        ),
        (AttributeType::Property, json!(["a", {"@value": "rot", "@language": "de"}])),
        (
            AttributeType::Property,
            json!({"https://uri.etsi.org/ngsi-ld/default-context/unit": [{"@value": "km"}]}),
        ),
        (AttributeType::Property, json!({"@list": [{"@value": 1}, {"@value": 2}]})),
        (AttributeType::Property, json!({"@value": {"k": 1}, "@type": "@json"})),
        (AttributeType::GeoProperty, json!(["a", "b"])),
        (AttributeType::Relationship, json!(["urn:ngsi-ld:Device:1", "urn:ngsi-ld:Device:2"])),
        (AttributeType::VocabProperty, json!(["https://example.org/a", "https://example.org/b"])),
        (
            AttributeType::LanguageProperty,
            json!([{"@language": "en", "@value": "red"}, {"@language": "de", "@value": "rot"}, {"@value": "rouge"}]),
        ),
        (AttributeType::JsonProperty, json!({"k": [1, {"x": null}], "@context": "data"})),
        (AttributeType::JsonProperty, json!([1, "two"])),
        (
            AttributeType::ListProperty,
            json!([{"@value": 1}, {"@value": "a"}, {"@list": [{"@value": true}]}]),
        ),
        (AttributeType::ListProperty, json!([])),
        (AttributeType::ListRelationship, json!(["urn:ngsi-ld:Room:1", "urn:ngsi-ld:Room:2"])),
    ];
    for (family, stored) in cases {
        pretty_assertions::assert_eq!(round_trip(family, &stored), stored, "{family}");
    }
}

/// An array-valued Property keeps every element and the order it was written
/// in (clause 4.9 makes the whole array the target value).
#[test]
fn an_array_valued_property_keeps_every_element_in_order() {
    let value = StructuredValue::from_stored(AttributeType::Property, &attribute(), r#"["a", 2, false]"#).expect("a stored array");
    let StructuredValue::Values(values) = value else {
        panic!("a Property reads as its values: {value:?}");
    };
    let scalars = values
        .iter()
        .map(|value| match value {
            ExpandedValue::Literal(literal) => literal.value().clone(),
            other @ (ExpandedValue::Json(_) | ExpandedValue::Node(_) | ExpandedValue::List(_)) => panic!("a scalar element reads as a literal: {other:?}"),
        })
        .collect::<Vec<_>>();
    pretty_assertions::assert_eq!(
        scalars,
        vec![
            LiteralValue::String("a".into()),
            LiteralValue::Number(JsonNumber::from(2)),
            LiteralValue::Boolean(false)
        ]
    );
}

/// The same array of strings is a different value in each family that stores
/// one, which is why reading needs the family.
#[test]
fn an_array_of_strings_reads_as_the_value_of_its_family() {
    let stored = r#"["urn:ngsi-ld:A", "urn:ngsi-ld:B"]"#;
    assert!(matches!(
        StructuredValue::from_stored(AttributeType::Relationship, &attribute(), stored),
        Ok(StructuredValue::Objects(_))
    ));
    assert!(matches!(
        StructuredValue::from_stored(AttributeType::ListRelationship, &attribute(), stored),
        Ok(StructuredValue::ObjectList(_))
    ));
    assert!(matches!(
        StructuredValue::from_stored(AttributeType::Property, &attribute(), stored),
        Ok(StructuredValue::Values(_))
    ));
}

/// A stored target that is no URI is a broken row, not a value.
#[test]
fn a_target_that_is_no_uri_is_refused() {
    assert!(matches!(
        StructuredValue::from_stored(AttributeType::Relationship, &attribute(), r#"["not a uri"]"#),
        Err(StoredValueError::Target(_))
    ));
    assert!(matches!(
        StructuredValue::from_stored(AttributeType::Relationship, &attribute(), "[]"),
        Err(StoredValueError::Empty(_))
    ));
}

/// The metadata object reads back and writes out unchanged, nested
/// sub-attributes and companion members included.
#[test]
fn metadata_reads_and_writes_back_unchanged() {
    let stored = json!({
        "https://uri.etsi.org/ngsi-ld/unitCode": [{"@value": "CEL"}],
        "https://uri.etsi.org/ngsi-ld/expiresAt": [{"@value": "2030-01-01T00:00:00Z", "@type": "https://uri.etsi.org/ngsi-ld/DateTime"}],
        "https://example.org/accuracy": [{
            "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
            "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 0.5}]
        }]
    });
    let metadata = read_metadata(&stored.to_string())
        .expect("stored metadata reads")
        .expect("the members are metadata");
    pretty_assertions::assert_eq!(written(&metadata), stored);
}

/// The members a history row keeps in columns of their own never stay in its
/// metadata, whatever a stored row carries there.
#[test]
fn column_members_are_not_metadata() {
    let stored = json!({
        "https://uri.etsi.org/ngsi-ld/createdAt": [{"@value": "2024-01-01T00:00:00.000000Z", "@type": "https://uri.etsi.org/ngsi-ld/DateTime"}],
        "https://uri.etsi.org/ngsi-ld/observedAt": [{"@value": "2024-01-01T00:00:00Z", "@type": "https://uri.etsi.org/ngsi-ld/DateTime"}]
    });
    pretty_assertions::assert_eq!(read_metadata(&stored.to_string()).expect("readable"), None);
}

/// The unit is a member of its own beside the sub-attributes, and the whole
/// metadata writes back exactly as it was read.
#[test]
fn the_unit_code_is_held_apart_from_the_sub_attributes() {
    let stored = json!({
        "https://uri.etsi.org/ngsi-ld/unitCode": [{"@value": "KGM"}],
        "https://example.org/accuracy": [{"@type": ["https://uri.etsi.org/ngsi-ld/Property"], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 1}]}]
    });
    let metadata = read_metadata(&stored.to_string()).expect("readable").expect("metadata");
    pretty_assertions::assert_eq!(written(&metadata), stored);
    let mut members = metadata.into_members();
    pretty_assertions::assert_eq!(members.unit_code.take(), Some(UnitCode::Kgm));
    let rest_json = written(&ObservationMetadata::new(members).expect("the sub-attribute remains"));
    assert!(rest_json.get("https://uri.etsi.org/ngsi-ld/unitCode").is_none(), "{rest_json}");

    let mut unit_only = read_metadata(r#"{"https://uri.etsi.org/ngsi-ld/unitCode": [{"@value": "MTR"}]}"#)
        .expect("readable")
        .expect("metadata")
        .into_members();
    unit_only.unit_code = None;
    pretty_assertions::assert_eq!(ObservationMetadata::new(unit_only), None, "metadata holding only the unit holds nothing else");
}

/// A single JSON literal is stored as its value object, so it reads back as
/// the literal rather than as a node its keys would not make.
#[test]
fn a_single_json_literal_reads_back_as_the_literal() {
    let value = StructuredValue::from_stored(AttributeType::Property, &attribute(), r#"{"@value": {"k": 1}, "@type": "@json"}"#).expect("a stored literal");
    let StructuredValue::Values(values) = value else {
        panic!("a Property reads as its values: {value:?}");
    };
    assert!(matches!(values.as_slice(), [ExpandedValue::Json(_)]), "{values:?}");
}

/// JSON-LD 1.1 section 4.2.2: a JSON literal holding a scalar is a value of
/// its own datatype, so its stored value object reads back as the literal, not
/// as the plain scalar it holds, and writes out unchanged.
#[test]
fn a_single_json_literal_holding_a_scalar_reads_back_as_the_literal() {
    for scalar in [json!(5), json!("text"), json!(true), json!(null)] {
        let stored = json!({"@value": scalar, "@type": "@json"});
        let value = StructuredValue::from_stored(AttributeType::Property, &attribute(), &stored.to_string()).expect("a stored literal");
        let StructuredValue::Values(values) = &value else {
            panic!("a Property reads as its values: {value:?}");
        };
        assert!(matches!(values.as_slice(), [ExpandedValue::Json(_)]), "{scalar}: {values:?}");
        pretty_assertions::assert_eq!(round_trip(AttributeType::Property, &stored), stored, "{scalar}");
    }
}

/// Clause 3.1 makes the empty array a Property value: it is stored as `[]`
/// and reads back as a Property holding no value, not as a broken row.
#[test]
fn an_empty_array_valued_property_is_stored_as_the_empty_array() {
    let written = StructuredValue::Values(Vec::new()).to_stored_json().expect("the value writes");
    pretty_assertions::assert_eq!(written.text(), "[]");
    pretty_assertions::assert_eq!(
        StructuredValue::from_stored(AttributeType::Property, &attribute(), "[]").expect("a stored empty array"),
        StructuredValue::Values(Vec::new())
    );
}

/// Every structured value and every metadata object a write is admitted with
/// reads back from its history row: at the deepest nesting any limit may
/// admit, the value of each nesting family and the metadata of a chain of
/// sub-attributes decode and write back unchanged. A stored value nesting more
/// containers than the reader takes is refused rather than read.
#[test]
fn values_and_metadata_at_the_decodable_ceiling_read_back() {
    // A chain of `levels` expanded nodes ending in a string value object.
    let node_chain = |levels: usize| wrapped(levels, r#"{"https://example.org/inner":["#, r#"{"@value":"leaf"}"#, "]}");
    // The body of a chain of `levels` list objects, the innermost holding one
    // number.
    let list_body = |levels: usize| format!("[{}]", wrapped(levels.saturating_sub(1), r#"{"@list":["#, r#"{"@value":1}"#, "]}"));
    // A chain of `levels` JSON objects ending in a string.
    let object_chain = |levels: usize| wrapped(levels, r#"{"k":"#, r#""leaf""#, "}");

    let ceiling = AttributeNestingLimit::DECODABLE_CEILING.get();
    pretty_assertions::assert_eq!(round_trip_text(AttributeType::Property, &node_chain(ceiling)), node_chain(ceiling));
    pretty_assertions::assert_eq!(round_trip_text(AttributeType::ListProperty, &list_body(ceiling)), list_body(ceiling));
    pretty_assertions::assert_eq!(round_trip_text(AttributeType::JsonProperty, &object_chain(ceiling)), object_chain(ceiling));
    // A stored value is read by the JSON reader alone, which takes at most
    // 254 nested containers; a node chain of `levels` spells 2 * levels + 1
    // containers and a list body 2 * levels, so this many levels pass it in
    // both.
    let past_the_limit = STORED_NESTING_LIMIT / 2 + 1;
    assert!(StructuredValue::from_stored(AttributeType::Property, &attribute(), &node_chain(past_the_limit)).is_err());
    assert!(StructuredValue::from_stored(AttributeType::ListProperty, &attribute(), &list_body(past_the_limit)).is_err());

    // The metadata of a Property carrying a chain of `ceiling` sub-attributes,
    // each a stored Property of a scalar.
    let sub_attribute = |inner: Option<String>| {
        let inner = inner.map_or_default(|inner| format!(r#","https://example.org/inner":[{inner}]"#));
        format!(
            r#"{{"@type":["https://uri.etsi.org/ngsi-ld/Property"],"https://uri.etsi.org/ngsi-ld/hasValue":[{{"@value":1}}],"https://uri.etsi.org/ngsi-ld/createdAt":[{{"@type":"https://uri.etsi.org/ngsi-ld/DateTime","@value":"2026-01-01T00:00:00Z"}}],"https://uri.etsi.org/ngsi-ld/modifiedAt":[{{"@type":"https://uri.etsi.org/ngsi-ld/DateTime","@value":"2026-01-01T00:00:00Z"}}]{inner}}}"#
        )
    };
    let chain = (1..ceiling).fold(sub_attribute(None), |inner, _| sub_attribute(Some(inner)));
    let members = format!(r#"{{"https://example.org/inner":[{chain}]}}"#);
    let metadata = read_metadata(&members)
        .expect("the stored metadata reads")
        .expect("the sub-attributes are metadata");
    let reread = read_metadata(&written_text(&metadata)).expect("the written metadata reads");
    pretty_assertions::assert_eq!(reread, Some(metadata));
}

/// Numbers past every double keep their exact spelling through the stored
/// form.
#[test]
fn exact_numbers_read_and_write_back_unchanged() {
    let stored = "[0.100000000000000005,9007199254740993]";
    pretty_assertions::assert_eq!(round_trip_text(AttributeType::Property, stored), stored);
}

/// Decode `stored` as a value of `family`.
fn read(family: AttributeType, stored: &str) -> Result<StructuredValue, StoredValueError> {
    StructuredValue::from_stored(family, &attribute(), stored)
}

/// The values a Property stores as `stored`.
fn property_values(stored: &str) -> Vec<ExpandedValue<Fragment>> {
    match read(AttributeType::Property, stored) {
        Ok(StructuredValue::Values(values)) => values,
        other => panic!("a Property reads as its values: {other:?}"),
    }
}

/// Clauses 3.1 and 4.5.0: the NGSI-LD Null standing alone, as a bare string,
/// as a value object's `@value` or as a node's `@id`, is the deletion encoding
/// of the value (clause 4.5.2.2), which a recorded value never is.
#[test]
fn the_null_alone_holds_no_value() {
    for stored in [
        r#""urn:ngsi-ld:null""#,
        r#"["urn:ngsi-ld:null"]"#,
        r#"[{"@value": "urn:ngsi-ld:null"}]"#,
        r#"[{"@id": "urn:ngsi-ld:null"}]"#,
    ] {
        assert!(matches!(read(AttributeType::Property, stored), Err(StoredValueError::NoValue)), "{stored}");
    }
    assert!(matches!(
        read(AttributeType::LanguageProperty, r#"[{"@value": "urn:ngsi-ld:null"}]"#),
        Err(StoredValueError::NoValue)
    ));
}

/// Clause 4.5.21.2: a list holding only the Null, tagged with a language or
/// not, is the deletion encoding of a `ListProperty`.
#[test]
fn a_list_holding_only_the_null_holds_no_value() {
    for stored in [r#"[{"@value": "urn:ngsi-ld:null"}]"#, r#"[{"@value": "urn:ngsi-ld:null", "@language": "en"}]"#] {
        assert!(matches!(read(AttributeType::ListProperty, stored), Err(StoredValueError::NoValue)), "{stored}");
    }
}

/// Whether reading `stored` as a value of `family` refuses the NGSI-LD Null
/// where it deletes nothing.
fn refuses_the_null(family: AttributeType, stored: &str) -> bool {
    matches!(
        read(family, stored),
        Err(StoredValueError::Refused(EntityRefusal::NullBesideData { attribute: Some(name) })) if name == attribute()
    )
}

/// Clause 4.5.0: the Null beside other values, and a list holding the Null
/// among items, delete nothing and are no value either.
#[test]
fn the_null_beside_values_is_refused() {
    assert!(refuses_the_null(AttributeType::Property, r#"[1, "urn:ngsi-ld:null"]"#));
    assert!(refuses_the_null(
        AttributeType::ListProperty,
        r#"[{"@value": 1}, {"@value": "urn:ngsi-ld:null"}]"#
    ));
}

/// Clause 4.5.21.2: a list holding only the Null is the deletion encoding of a
/// `ListProperty`; as the value of a Property it deletes nothing and is no
/// value either.
#[test]
fn a_list_holding_the_null_alone_is_refused_as_a_property_value() {
    assert!(refuses_the_null(AttributeType::Property, r#"[{"@list": [{"@value": "urn:ngsi-ld:null"}]}]"#));
}

/// Clause 4.5.0: the Null tagged with a language deletes one language of a
/// language map; standing alone as the value of a Property it deletes nothing
/// and is no value either.
#[test]
fn the_null_tagged_with_a_language_is_refused_as_a_value() {
    assert!(refuses_the_null(
        AttributeType::Property,
        r#"[{"@value": "urn:ngsi-ld:null", "@language": "en"}]"#
    ));
    assert!(refuses_the_null(
        AttributeType::Property,
        r#"{"@value": "urn:ngsi-ld:null", "@language": "en"}"#
    ));
}

/// A value object holds one scalar and nothing beside it (clause 4.6.3, the
/// JSON-LD 1.1 expanded form); any other shape is malformed.
#[test]
fn an_element_not_shaped_as_expansion_shapes_it_is_malformed() {
    for stored in ["[null]", "[[1, 2]]", r#"[{"@value": 1, "@id": "urn:ngsi-ld:A"}]"#, r#"[{"@value": {"k": 1}}]"#] {
        assert!(
            matches!(
                read(AttributeType::Property, stored),
                Err(StoredValueError::Refused(EntityRefusal::Malformed {
                    attribute: Some(_),
                    member: MemberShape::NestedValue,
                }))
            ),
            "{stored}"
        );
    }
    for stored in [r#"[{"@value": 1}]"#, r#"[{"@id": "urn:ngsi-ld:A"}]"#] {
        assert!(
            matches!(
                read(AttributeType::LanguageProperty, stored),
                Err(StoredValueError::Refused(EntityRefusal::Malformed {
                    attribute: Some(_),
                    member: MemberShape::LanguageMap,
                }))
            ),
            "{stored}"
        );
    }
}

/// A stored value is one JSON value of its family's framing; anything else is
/// not a value the reader takes.
#[test]
fn a_text_that_is_not_one_stored_value_is_refused() {
    for (family, stored) in [
        (AttributeType::Property, "[1] x"),
        (AttributeType::Property, "{"),
        (AttributeType::LanguageProperty, r#"{"@value": "a"}"#),
        (AttributeType::ListProperty, r#"{"@value": 1}"#),
    ] {
        assert!(
            matches!(read(family, stored), Err(StoredValueError::Refused(EntityRefusal::Syntax { .. }))),
            "{family} {stored}"
        );
    }
}

/// Clause 4.6.3: a string reads back as the text it was written as, escapes
/// resolved (a surrogate pair as its one character, RFC 8259 section 7),
/// short or long.
#[test]
fn strings_read_back_as_written() {
    let strings = [
        r#"["plain", "with \"escape\" and é", "a string longer than twenty-four bytes"]"#,
        "[\"pair \\ud83d\\ude00\"]",
    ]
    .into_iter()
    .flat_map(property_values)
    .map(|value| match value {
        ExpandedValue::Literal(literal) => literal.value().clone(),
        other @ (ExpandedValue::Json(_) | ExpandedValue::Node(_) | ExpandedValue::List(_)) => panic!("a string reads as a literal: {other:?}"),
    })
    .collect::<Vec<_>>();
    pretty_assertions::assert_eq!(
        strings,
        vec![
            LiteralValue::String("plain".into()),
            LiteralValue::String("with \"escape\" and \u{e9}".into()),
            LiteralValue::String("a string longer than twenty-four bytes".into()),
            LiteralValue::String("pair \u{1F600}".into()),
        ]
    );
}

/// Clause 4.5.24: a JSON literal inside a value is held in its canonical
/// spelling.
#[test]
fn a_json_literal_inside_a_value_is_held_canonically() {
    let values = property_values(r#"{"@value": {"k": 1.50}, "@type": "@json"}"#);
    let [ExpandedValue::Json(literal)] = values.as_slice() else {
        panic!("a JSON literal: {values:?}");
    };
    pretty_assertions::assert_eq!(literal.text(), r#"{"k":1.5}"#);
}

/// A node keeps its `@type` entries and its members (clause 4.5.2, the
/// JSON-LD 1.1 expanded node).
#[test]
fn a_typed_node_keeps_its_types_and_members() {
    let values = property_values(r#"{"https://example.org/a": [{"@value": "x"}], "@type": ["https://example.org/T"]}"#);
    let [ExpandedValue::Node(node)] = values.as_slice() else {
        panic!("a node: {values:?}");
    };
    pretty_assertions::assert_eq!(
        node.types().iter().map(ExpandedValueName::as_str).collect::<Vec<_>>(),
        vec!["https://example.org/T"]
    );
    assert!(matches!(
        node.members().get("https://example.org/a"),
        Some(FragmentMember::Values(values)) if matches!(values.as_slice(), [ExpandedValue::Literal(literal)] if *literal.value() == LiteralValue::String("x".into()))
    ));
}

/// Clause 4.5.18: a language map reads back entry by entry, the untagged
/// string as the `@none` entry.
#[test]
fn a_language_map_reads_back_entry_by_entry() {
    let Ok(StructuredValue::LanguageMap(entries)) = read(
        AttributeType::LanguageProperty,
        r#"[{"@value": "red", "@language": "en"}, {"@value": "rouge"}]"#,
    ) else {
        panic!("a language map");
    };
    let entries = entries
        .into_entries()
        .into_iter()
        .map(|entry| {
            let (language, text) = entry.into_parts();
            (language.map(|tag| tag.as_str().to_owned()), text)
        })
        .collect::<Vec<_>>();
    pretty_assertions::assert_eq!(
        entries,
        vec![
            (Some("en".to_owned()), FragmentText::Text("red".into())),
            (None, FragmentText::Text("rouge".into()))
        ]
    );
}

/// Clause 4.5.21: a list keeps its items in order, a nested list as a list.
#[test]
fn a_list_keeps_its_items_in_order() {
    let Ok(StructuredValue::List(items)) = read(AttributeType::ListProperty, r#"[{"@value": 1}, {"@list": [{"@value": true}]}]"#) else {
        panic!("a list");
    };
    assert!(
        matches!(
            items.as_slice(),
            [ExpandedValue::Literal(first), ExpandedValue::List(nested)]
                if *first.value() == LiteralValue::Number(JsonNumber::from(1))
                    && matches!(nested.as_slice(), [ExpandedValue::Literal(flag)] if *flag.value() == LiteralValue::Boolean(true))
        ),
        "{items:?}"
    );
}
