//! Adding a compacted value under a key, as the JSON-LD 1.1 API "add value"
//! algorithm (section 9.4) does.
//!
//! A key that already holds a value becomes an array of both, an array value
//! is added element by element, and a key whose term keeps its values in an
//! array starts as one. The library applies the same rule inside its own
//! compaction; it is reproduced here because the walk writes its objects
//! itself.
//!
//! The JSON document of a `@json` literal is the one exception: it is added
//! whole (see [`add_whole_value`]).
//!
//! A key is shared with the object it is added to only when the entry is new,
//! so adding to an existing entry copies nothing.

use crate::{array_form::ArrayForm, compacted::Compacted, compacted_key::CompactedKey, compacted_object_builder::CompactedObjectBuilder};
use std::mem;

/// Add `value` under `key` in `object`, whose values are held as `form`
/// says.
pub(crate) fn add_value<'a>(object: &mut CompactedObjectBuilder<'a>, key: &CompactedKey, value: Compacted<'a>, form: ArrayForm) {
    match value {
        Compacted::Array(values) => {
            // The entry's shape is settled before the elements are added: an
            // existing single value becomes the first element of an array, and
            // an absent entry of an array-valued term starts as an empty array
            // so that an empty `values` still leaves one behind.
            match object.get_mut(key) {
                Some(existing) if !existing.is_array() => {
                    let previous = mem::replace(existing, Compacted::Array(Vec::new()));
                    if let Compacted::Array(items) = existing {
                        items.push(previous);
                    }
                }
                None if form.is_kept() => {
                    object.insert(key.clone(), Compacted::Array(Vec::new()));
                }
                Some(_) | None => {}
            }
            for value in values {
                add_value(object, key, value, ArrayForm::Collapsed);
            }
        }
        scalar @ (Compacted::Null
        | Compacted::Boolean(_)
        | Compacted::Number(_)
        | Compacted::String(_)
        | Compacted::Object(_)
        | Compacted::Geometry(_)
        | Compacted::Uri(_)
        | Compacted::TypeName(_)) => {
            add_whole_value(object, key, scalar, form);
        }
    }
}

/// Add `value` under `key` in `object` as one value, an array included,
/// whose values are held as `form` says.
///
/// The JSON document a `@json` literal compacts to is one value, whatever its
/// shape: an array there is the data, not a set of values to add one by one.
/// Adding it element by element, as the add-value rule does, would write a
/// one-element array as its element and lose what NGSI-LD keeps out of JSON-LD
/// processing altogether, since clause 4.5.24.2 makes the `json` of a
/// `JsonProperty` "a raw JSON object (or array of objects)" that is "never
/// subject to JSON-LD term expansion or compaction", and clause 4.6.4 returns
/// "the original content".
pub(crate) fn add_whole_value<'a>(object: &mut CompactedObjectBuilder<'a>, key: &CompactedKey, value: Compacted<'a>, form: ArrayForm) {
    match object.get_mut(key) {
        Some(Compacted::Array(items)) => items.push(value),
        Some(existing) => {
            let previous = mem::replace(existing, Compacted::Array(Vec::new()));
            if let Compacted::Array(items) = existing {
                items.push(previous);
                items.push(value);
            }
        }
        None if form.is_kept() => {
            object.insert(key.clone(), Compacted::Array(vec![value]));
        }
        None => {
            object.insert(key.clone(), value);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        array_form::ArrayForm,
        compacted::Compacted,
        compacted_key::CompactedKey,
        compacted_object_builder::CompactedObjectBuilder,
        member_insertion::{add_value, add_whole_value},
    };
    use std::sync::Arc;

    fn text(value: &str) -> Compacted<'static> {
        Compacted::String(Arc::from(value))
    }

    fn rendered(object: CompactedObjectBuilder<'_>) -> serde_json::Value {
        serde_json::to_value(Compacted::Object(object.finish())).expect("a compacted object renders")
    }

    #[test]
    fn a_first_value_is_written_bare_unless_the_term_keeps_an_array() {
        let mut bare = CompactedObjectBuilder::new();
        add_value(&mut bare, &CompactedKey::unchecked("a"), text("x"), ArrayForm::Collapsed);
        let mut kept = CompactedObjectBuilder::new();
        add_value(&mut kept, &CompactedKey::unchecked("a"), text("x"), ArrayForm::Kept);

        pretty_assertions::assert_eq!(rendered(bare), serde_json::json!({"a": "x"}));
        pretty_assertions::assert_eq!(rendered(kept), serde_json::json!({"a": ["x"]}));
    }

    #[test]
    fn a_second_value_turns_the_entry_into_an_array_of_both() {
        let mut object = CompactedObjectBuilder::new();
        add_value(&mut object, &CompactedKey::unchecked("a"), text("x"), ArrayForm::Collapsed);
        add_value(&mut object, &CompactedKey::unchecked("a"), text("y"), ArrayForm::Collapsed);
        add_value(&mut object, &CompactedKey::unchecked("a"), text("z"), ArrayForm::Collapsed);

        pretty_assertions::assert_eq!(rendered(object), serde_json::json!({"a": ["x", "y", "z"]}));
    }

    #[test]
    fn an_array_value_is_added_element_by_element() {
        let mut object = CompactedObjectBuilder::new();
        add_value(&mut object, &CompactedKey::unchecked("a"), text("x"), ArrayForm::Collapsed);
        add_value(
            &mut object,
            &CompactedKey::unchecked("a"),
            Compacted::Array(vec![text("y"), text("z")]),
            ArrayForm::Collapsed,
        );

        pretty_assertions::assert_eq!(rendered(object), serde_json::json!({"a": ["x", "y", "z"]}));
    }

    #[test]
    fn an_empty_array_leaves_an_empty_array_only_for_an_array_valued_term() {
        let mut kept = CompactedObjectBuilder::new();
        add_value(&mut kept, &CompactedKey::unchecked("a"), Compacted::Array(Vec::new()), ArrayForm::Kept);
        let mut bare = CompactedObjectBuilder::new();
        add_value(&mut bare, &CompactedKey::unchecked("a"), Compacted::Array(Vec::new()), ArrayForm::Collapsed);

        pretty_assertions::assert_eq!(rendered(kept), serde_json::json!({"a": []}));
        pretty_assertions::assert_eq!(rendered(bare), serde_json::json!({}));
    }

    #[test]
    fn a_new_entry_shares_its_key_and_an_existing_one_takes_no_copy() {
        let shared = CompactedKey::unchecked("a");
        let mut object = CompactedObjectBuilder::new();
        add_value(&mut object, &shared, text("x"), ArrayForm::Collapsed);
        let after_insert = Arc::strong_count(shared.text());
        add_value(&mut object, &shared, text("y"), ArrayForm::Collapsed);
        add_whole_value(&mut object, &shared, text("z"), ArrayForm::Collapsed);

        pretty_assertions::assert_eq!(after_insert, 2);
        pretty_assertions::assert_eq!(Arc::strong_count(shared.text()), 2);
        let stored = object.finish().iter().next().map(|(name, _)| Arc::clone(name.text())).expect("the entry");
        assert!(Arc::ptr_eq(&stored, shared.text()));
    }

    #[test]
    fn a_whole_value_keeps_its_array_as_one_value() {
        let mut bare = CompactedObjectBuilder::new();
        add_whole_value(
            &mut bare,
            &CompactedKey::unchecked("a"),
            Compacted::Array(vec![text("x")]),
            ArrayForm::Collapsed,
        );
        let mut empty = CompactedObjectBuilder::new();
        add_whole_value(&mut empty, &CompactedKey::unchecked("a"), Compacted::Array(Vec::new()), ArrayForm::Collapsed);
        let mut kept = CompactedObjectBuilder::new();
        add_whole_value(&mut kept, &CompactedKey::unchecked("a"), Compacted::Array(vec![text("x")]), ArrayForm::Kept);
        let mut second = CompactedObjectBuilder::new();
        add_whole_value(&mut second, &CompactedKey::unchecked("a"), text("x"), ArrayForm::Collapsed);
        add_whole_value(
            &mut second,
            &CompactedKey::unchecked("a"),
            Compacted::Array(vec![text("y")]),
            ArrayForm::Collapsed,
        );

        pretty_assertions::assert_eq!(rendered(bare), serde_json::json!({"a": ["x"]}));
        pretty_assertions::assert_eq!(rendered(empty), serde_json::json!({"a": []}));
        pretty_assertions::assert_eq!(rendered(kept), serde_json::json!({"a": [["x"]]}));
        pretty_assertions::assert_eq!(rendered(second), serde_json::json!({"a": ["x", ["y"]]}));
    }
}
