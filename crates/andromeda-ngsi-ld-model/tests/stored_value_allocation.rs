//! The allocations of decoding the stored structured values of an Entity's
//! Attributes. The current state and the history of an Attribute both read a
//! structured value by handing the text of its stored column, with the family
//! and the Attribute it belongs to, to `StructuredValue::from_stored`, so one
//! count pins both readers.
//!
//! The values of N and of 2N Attributes are decoded, so the cost per value is
//! pinned along with the fixed cost. The counts are those of the second decode
//! of every value; the first warms every cache. The measurement counts the
//! allocations of the calling thread alone, so the other tests of the binary
//! do not disturb it. Each value is read straight from its stored text, with no
//! text written around it and no member name read, so the counts are those of
//! the values themselves. A change that moves a count updates its pinned figure
//! in the same change.

#![expect(
    clippy::expect_used,
    reason = "clippy reaches only `#[test]` functions in a member crate's integration test, and these helpers fail the test by panicking"
)]
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, attribute_type::AttributeType};
use andromeda_ngsi_ld_model::temporal::structured_value::StructuredValue;

/// The Attributes of the smaller Entity.
const ATTRIBUTES: usize = 50;

/// Allocations decoding the stored values of 50 and of 100 Attributes.
const STORED_STRUCTURED_VALUE_ALLOCATIONS: [u64; 2] = [302, 600];

/// Allocations decoding the stored targets and terms of 50 and of 100
/// Attributes: the vector holding each value's targets or terms and the text
/// of each, and none for a string read on the way.
const STORED_TARGET_ALLOCATIONS: [u64; 2] = [201, 401];

/// One stored structured value: the family the row records, the Attribute,
/// and the stored JSON.
struct StoredValue {
    /// The family the row records.
    family: AttributeType,
    /// The Attribute the value belongs to.
    attribute: AttributeName,
    /// The JSON the row stores.
    json: String,
}

/// The stored value of Attribute `index`: in turn a Property holding an
/// object, a Property holding an array, a `LanguageProperty` map and a
/// `ListProperty` list, as their families store them (an object value as its
/// expanded node, an array's plain scalars bare, a language map as its
/// language-tagged values, a list as its items).
fn stored_value(index: usize) -> StoredValue {
    let (family, json) = match index % 4 {
        0 => (
            AttributeType::Property,
            format!(
                r#"{{"https://example.org/street":[{{"@value":"Main {index}"}}],"https://example.org/number":[{{"@value":{index}}}],"https://example.org/open":[{{"@value":true}}]}}"#
            ),
        ),
        1 => (
            AttributeType::Property,
            format!(r#"["a{index}",{index},false,{{"@value":"2026-01-01T00:00:00Z","@type":"https://uri.etsi.org/ngsi-ld/DateTime"}}]"#),
        ),
        2 => (
            AttributeType::LanguageProperty,
            format!(r#"[{{"@language":"en","@value":"red {index}"}},{{"@language":"de","@value":"rot {index}"}},{{"@value":"rouge {index}"}}]"#),
        ),
        _ => (
            AttributeType::ListProperty,
            format!(r#"[{{"@value":{index}}},{{"@value":"item {index}"}},{{"@value":2.5}},{{"@list":[{{"@value":true}}]}}]"#),
        ),
    };
    StoredValue {
        family,
        attribute: format!("https://example.org/a{index}").parse().expect("an attribute name"),
        json,
    }
}

/// The stored value of Attribute `index` that names targets or terms: in turn
/// a Relationship naming three targets, a `ListRelationship` naming three and
/// a `VocabProperty` naming two terms, as their families store them (an array
/// of their strings).
fn stored_targets(index: usize) -> StoredValue {
    let (family, json) = match index % 3 {
        0 => (
            AttributeType::Relationship,
            format!(r#"["urn:ngsi-ld:Device:{index}a","urn:ngsi-ld:Device:{index}b","https://example.org/devices/{index}"]"#),
        ),
        1 => (
            AttributeType::ListRelationship,
            format!(r#"["urn:ngsi-ld:Person:{index}a","urn:ngsi-ld:Person:{index}b","urn:ngsi-ld:Person:{index}c"]"#),
        ),
        _ => (
            AttributeType::VocabProperty,
            format!(r#"["https://example.org/vocab/{index}a","https://example.org/vocab/{index}b"]"#),
        ),
    };
    StoredValue {
        family,
        attribute: format!("https://example.org/a{index}").parse().expect("an attribute name"),
        json,
    }
}

/// The allocations of decoding the stored values of `attributes` Attributes
/// a second time, each made by `made` and dropped once decoded.
fn decoding_count(attributes: usize, made: fn(usize) -> StoredValue) -> u64 {
    let stored = (0..attributes).map(made).collect::<Vec<_>>();
    let decode = || {
        for value in &stored {
            drop(StructuredValue::from_stored(value.family, &value.attribute, &value.json).expect("the stored value decodes"));
        }
    };
    decode();
    allocation_counter::measure(decode).count_total
}

#[test]
fn decoding_the_stored_structured_values_of_an_entity_makes_the_pinned_allocations() {
    assert_eq!(
        [decoding_count(ATTRIBUTES, stored_value), decoding_count(2 * ATTRIBUTES, stored_value)],
        STORED_STRUCTURED_VALUE_ALLOCATIONS
    );
}

#[test]
fn decoding_the_stored_targets_and_terms_of_an_entity_makes_the_pinned_allocations() {
    assert_eq!(
        [decoding_count(ATTRIBUTES, stored_targets), decoding_count(2 * ATTRIBUTES, stored_targets)],
        STORED_TARGET_ALLOCATIONS
    );
}
