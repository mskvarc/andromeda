//! The allocations of computing the clause 4.9 equality keys of a
//! sub-attribute whose stored value is an array of N and of 2N strings, half of
//! them written bare and half as value nodes, as PostgreSQL prints the stored
//! `jsonb`, so the cost per string is pinned along with the fixed cost.
//!
//! The counts are those of the second computation; the first warms every
//! cache. The measurement counts the allocations of the calling thread alone,
//! so the other tests of the binary do not disturb it. A change that moves a
//! count updates its pinned figure in the same change.

#![expect(
    clippy::expect_used,
    reason = "clippy reaches only `#[test]` functions in a member crate's integration test, and these helpers fail the test by panicking"
)]
use andromeda_json_literal::raw_json::RawJson;
use andromeda_postgresql_attribute_instance::{
    name_keys::NameKeys,
    stored_json::StoredJson,
    stored_members::InstanceMembers,
    stored_value::StoredValue,
    sub_attribute::SubAttributeElement,
    sub_attribute_keys::sub_attribute_keys,
};
use andromeda_postgresql_stored_values::{attribute_kind::AttributeKind, attribute_name_key::AttributeNameKey, resolved_names::ResolvedNames};

/// The strings of the smaller array.
const STRINGS: usize = 50;

/// Allocations computing the keys of the array of 50 and of 100 strings: what
/// holds the array's elements, its members, the keys and their array literal,
/// grown a few times more for the larger array, and nothing for a string,
/// which is hashed where the stored text holds it.
const STRING_KEY_ALLOCATIONS: [u64; 2] = [24, 28];

/// The sub-attribute holding the array of `strings` strings, every other one
/// a value node, printed as PostgreSQL prints `jsonb`.
fn element(strings: usize) -> SubAttributeElement {
    let members = (0..strings)
        .map(|index| {
            if index % 2 == 0 {
                format!(r#""text {index}""#)
            } else {
                format!(r#"{{"@value": "text {index}"}}"#)
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    SubAttributeElement {
        parent: 0,
        members: InstanceMembers {
            attribute_name_key: AttributeNameKey::from(5),
            dataset_id: None,
            attribute_kind: AttributeKind::Property,
            value: StoredValue::Object(StoredJson::new(RawJson::validated(format!("[{members}]")).expect("JSON"))),
            value_type_key: None,
            object_type_keys: Vec::new(),
            unit_code: None,
            observed_at: None,
            expires_at: None,
        },
        created_at: None,
        modified_at: None,
    }
}

/// The allocations of computing the keys of the array of `strings` strings a
/// second time.
fn counted(strings: usize) -> u64 {
    let elements = [element(strings)];
    let names = NameKeys::new(ResolvedNames::default(), ResolvedNames::default());
    let compute = || sub_attribute_keys(AttributeNameKey::from(2), &elements, &names).expect("the keys compute");
    drop(compute());
    let mut keys = None;
    let measured = allocation_counter::measure(|| keys = Some(compute()));
    assert!(keys.is_some_and(|keys| keys.is_some()), "the strings are keyed");
    measured.count_total
}

#[test]
fn computing_the_keys_of_an_array_of_strings_makes_the_pinned_allocations() {
    assert_eq!([counted(STRINGS), counted(2 * STRINGS)], STRING_KEY_ALLOCATIONS);
}
