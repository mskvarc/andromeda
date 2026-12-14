//! The allocations of computing the clause 4.9 equality keys of a
//! sub-attribute holding a Property of N and of 2N strings, keyed from the
//! typed value a write flattens, so the cost per string is pinned along with
//! the fixed cost.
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
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, attribute_type::AttributeType};
use andromeda_ngsi_ld_model::temporal::structured_value::StructuredValue;
use andromeda_postgresql_attribute_instance::{
    flatten::WrittenElement,
    stored_json::StoredJson,
    stored_members::InstanceMembers,
    stored_value::StoredValue,
    sub_attribute::SubAttributeElement,
    sub_attribute_keys::TreeKeys,
};
use andromeda_postgresql_stored_values::{attribute_kind::AttributeKind, attribute_name_key::AttributeNameKey};

/// The strings of the smaller array.
const STRINGS: usize = 50;

/// Allocations keying the Property of 50 and of 100 strings: the paths, the
/// keys grown to hold every string and their array literal grown to hold its
/// text, each grown once more for the larger array, and nothing for a string,
/// which is hashed where the typed value holds it.
const STRING_KEY_ALLOCATIONS: [u64; 2] = [14, 16];

/// The sub-attribute holding a Property of `strings` strings, beside the
/// structured value it is written from.
fn written(strings: usize) -> (SubAttributeElement, StructuredValue) {
    let members = (0..strings).map(|index| format!(r#""text {index}""#)).collect::<Vec<_>>().join(",");
    let text = format!("[{members}]");
    let name = "https://example.org/reading".parse::<AttributeName>().expect("an attribute name");
    let structured = StructuredValue::from_stored(AttributeType::Property, &name, &text).expect("a stored value");
    let element = SubAttributeElement {
        parent: 0,
        members: InstanceMembers {
            attribute_name_key: AttributeNameKey::from(5),
            dataset_id: None,
            attribute_kind: AttributeKind::Property,
            value: StoredValue::Object(StoredJson::new(RawJson::validated(text).expect("JSON"))),
            value_type_key: None,
            object_type_keys: Vec::new(),
            unit_code: None,
            observed_at: None,
            expires_at: None,
        },
        created_at: None,
        modified_at: None,
    };
    (element, structured)
}

/// The allocations of keying the Property of `strings` strings a second
/// time.
fn counted(strings: usize) -> u64 {
    let (element, structured) = written(strings);
    let compute = || {
        let mut tree = TreeKeys::of(AttributeNameKey::from(2));
        tree.push_written(WrittenElement {
            element: &element,
            structured: Some(&structured),
            value_type: None,
        })
        .expect("the element keys");
        tree.into_literal()
    };
    drop(compute());
    let mut keys = None;
    let measured = allocation_counter::measure(|| keys = Some(compute()));
    assert!(keys.is_some_and(|keys| keys.is_some()), "the strings are keyed");
    measured.count_total
}

#[test]
fn keying_a_property_of_strings_makes_the_pinned_allocations() {
    assert_eq!([counted(STRINGS), counted(2 * STRINGS)], STRING_KEY_ALLOCATIONS);
}
