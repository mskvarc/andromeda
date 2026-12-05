//! The allocations of the clause 4.6.4 key screening of a value it admits.
//!
//! The screening reads each object and each array of the value once, as its
//! `shape()`, and reads each key of an object once, into a reading held in
//! place for an object of up to sixteen keys and allocated once for a wider
//! one. Where the walk stands is kept as steps borrowed on its own stack, so
//! an admitted value allocates what reading its objects and arrays allocates
//! and nothing per key or per member, and only a refusal spells a pointer.

use andromeda_json_literal::piece::JsonPiece;
use andromeda_ngsi_ld_representation::{
    compact_key_admission::screen_keys_in_nested_value,
    compact_node::{CompactNode, NodeShape},
    expansion_key_terms::ExpansionKeyTerms,
};
use serde_json::{Map, Value, json, value::RawValue};

/// Read every object and every array of `node` once, as the screening reads
/// them.
fn read_through<'n, N: CompactNode<'n>>(node: N) {
    match node.shape() {
        NodeShape::Array(items) => items.into_iter().for_each(read_through),
        NodeShape::Object(members) => members.iter().for_each(|(_, value)| read_through(value)),
        NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Geometry(_) => {}
    }
}

#[test]
fn an_admitted_value_allocates_what_reading_its_objects_and_arrays_allocates() {
    let wide: Map<String, Value> = (0..20).map(|index| (format!("k{index}"), json!(index))).collect();
    let value = json!({
        "name": "x",
        "tags": ["a", {"b": [1, 2], "c": {"d": true}}],
        "nested": {"id": "urn:ngsi-ld:A:1", "type": "T", "deeper": {"e": "f"}},
        "count": {"@value": 5, "@type": "T"},
        "labels": {"languageMap": {"en": "x", "fr": ["y", "z"]}},
        "keyed": {"dataset": {"k": {"g": 1}, "@none": {"h": 2}}},
        "wide": wide
    });
    let text = RawValue::from_string(value.to_string()).expect("the fixture is JSON");
    let terms = ExpansionKeyTerms::core();
    screen_keys_in_nested_value(JsonPiece::new(&text), terms).expect("the value is admitted");
    let screened = allocation_counter::measure(|| {
        screen_keys_in_nested_value(JsonPiece::new(&text), terms).expect("the value is admitted");
    })
    .count_total;
    let read = allocation_counter::measure(|| read_through(JsonPiece::new(&text))).count_total;
    // The one object of more than sixteen keys allocates its keys' reading.
    assert_eq!(screened, read + 1);
}
