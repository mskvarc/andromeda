//! Adding a compacted value under a key, as the JSON-LD 1.1 API "add value"
//! algorithm (section 9.4) does.
//!
//! A key that already holds a value becomes an array of both, an array value
//! is added element by element, and a key whose term keeps its values in an
//! array starts as one. The JSON-LD processor applies the same rule inside its
//! own compaction; it is reproduced here because the walk writes its objects
//! itself.
//!
//! The JSON a `@json` literal compacts to is added by a rule of its own, which
//! the processor applies as well (see [`add_json_literal`]): it is one value,
//! an array included.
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
            prepare_array_entry(object, key, form);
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
            add_one_value(object, key, scalar, form);
        }
    }
}

/// Add `json`, the JSON a `@json` literal compacts to, under `key` in
/// `object`, whose values are held as `form` says.
///
/// The JSON is one value whatever its shape: an array there is the data, not
/// a set of values to add one by one. Clause 4.5.24.2 makes the `json` of a
/// `JsonProperty` "a raw JSON object (or array of objects)" that is "never
/// subject to JSON-LD term expansion or compaction", and clause 4.6.4 returns
/// "the original content". Under a key that keeps its values in an array, an
/// array literal is the key's array, its elements added one level deep, each
/// as one value, which writes exactly the JSON; any other JSON is added as one
/// value, which such a key holds inside an array.
pub(crate) fn add_json_literal<'a>(object: &mut CompactedObjectBuilder<'a>, key: &CompactedKey, json: Compacted<'a>, form: ArrayForm) {
    match json {
        Compacted::Array(elements) if form.is_kept() => {
            prepare_array_entry(object, key, form);
            for element in elements {
                add_one_value(object, key, element, ArrayForm::Collapsed);
            }
        }
        json @ (Compacted::Array(_)
        | Compacted::Null
        | Compacted::Boolean(_)
        | Compacted::Number(_)
        | Compacted::String(_)
        | Compacted::Object(_)
        | Compacted::Geometry(_)
        | Compacted::Uri(_)
        | Compacted::TypeName(_)) => add_one_value(object, key, json, form),
    }
}

/// Ready the entry of `key` in `object` to take the elements of an array one
/// by one: an existing value that is not an array becomes the first element
/// of one, and an absent entry of a key that keeps its values in an array
/// starts as an empty array, so that no element still leaves one behind.
fn prepare_array_entry(object: &mut CompactedObjectBuilder<'_>, key: &CompactedKey, form: ArrayForm) {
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
}

/// Add `value` under `key` in `object` as one value, an array included:
/// appended to an existing array, paired with an existing value in a new
/// array, or inserted on its own, inside an array when `form` keeps one.
fn add_one_value<'a>(object: &mut CompactedObjectBuilder<'a>, key: &CompactedKey, value: Compacted<'a>, form: ArrayForm) {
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
        member_insertion::{add_json_literal, add_value},
    };
    use std::sync::Arc;

    fn text(value: &str) -> Compacted<'static> {
        Compacted::String(Arc::from(value))
    }

    fn rendered(object: CompactedObjectBuilder<'_>) -> sonic_rs::Value {
        sonic_rs::to_string(&Compacted::Object(object.finish()))
            .and_then(|text| sonic_rs::from_str::<sonic_rs::Value>(&text))
            .expect("a compacted object renders")
    }

    /// The entry `json` is written as under a key holding its values as
    /// `form` says, added to an object holding `existing` under the key.
    fn json_literal_entry(existing: Option<Compacted<'static>>, json: Compacted<'static>, form: ArrayForm) -> sonic_rs::Value {
        let key = CompactedKey::unchecked("a");
        let mut object = CompactedObjectBuilder::new();
        if let Some(existing) = existing {
            add_value(&mut object, &key, existing, ArrayForm::Collapsed);
        }
        add_json_literal(&mut object, &key, json, form);
        rendered(object)["a"].clone()
    }

    #[test]
    fn a_first_value_is_written_bare_unless_the_term_keeps_an_array() {
        let mut bare = CompactedObjectBuilder::new();
        add_value(&mut bare, &CompactedKey::unchecked("a"), text("x"), ArrayForm::Collapsed);
        let mut kept = CompactedObjectBuilder::new();
        add_value(&mut kept, &CompactedKey::unchecked("a"), text("x"), ArrayForm::Kept);

        pretty_assertions::assert_eq!(rendered(bare), sonic_rs::json!({"a": "x"}));
        pretty_assertions::assert_eq!(rendered(kept), sonic_rs::json!({"a": ["x"]}));
    }

    #[test]
    fn a_second_value_turns_the_entry_into_an_array_of_both() {
        let mut object = CompactedObjectBuilder::new();
        add_value(&mut object, &CompactedKey::unchecked("a"), text("x"), ArrayForm::Collapsed);
        add_value(&mut object, &CompactedKey::unchecked("a"), text("y"), ArrayForm::Collapsed);
        add_value(&mut object, &CompactedKey::unchecked("a"), text("z"), ArrayForm::Collapsed);

        pretty_assertions::assert_eq!(rendered(object), sonic_rs::json!({"a": ["x", "y", "z"]}));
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

        pretty_assertions::assert_eq!(rendered(object), sonic_rs::json!({"a": ["x", "y", "z"]}));
    }

    #[test]
    fn an_empty_array_leaves_an_empty_array_only_for_an_array_valued_term() {
        let mut kept = CompactedObjectBuilder::new();
        add_value(&mut kept, &CompactedKey::unchecked("a"), Compacted::Array(Vec::new()), ArrayForm::Kept);
        let mut bare = CompactedObjectBuilder::new();
        add_value(&mut bare, &CompactedKey::unchecked("a"), Compacted::Array(Vec::new()), ArrayForm::Collapsed);

        pretty_assertions::assert_eq!(rendered(kept), sonic_rs::json!({"a": []}));
        pretty_assertions::assert_eq!(rendered(bare), sonic_rs::json!({}));
    }

    #[test]
    fn a_new_entry_shares_its_key_and_an_existing_one_takes_no_copy() {
        let shared = CompactedKey::unchecked("a");
        let mut object = CompactedObjectBuilder::new();
        add_value(&mut object, &shared, text("x"), ArrayForm::Collapsed);
        let after_insert = Arc::strong_count(shared.text());
        add_value(&mut object, &shared, text("y"), ArrayForm::Collapsed);
        add_json_literal(&mut object, &shared, text("z"), ArrayForm::Collapsed);
        add_json_literal(&mut object, &shared, Compacted::Array(vec![text("w")]), ArrayForm::Kept);

        pretty_assertions::assert_eq!(after_insert, 2);
        pretty_assertions::assert_eq!(Arc::strong_count(shared.text()), 2);
        let stored = object.finish().iter().next().map(|(name, _)| Arc::clone(name.text())).expect("the entry");
        assert!(Arc::ptr_eq(&stored, shared.text()));
    }

    /// Under a key that writes a single value bare, the JSON of a literal is
    /// written as it is, an array of one element, an empty array and an array
    /// of arrays included.
    #[test]
    fn a_json_literal_under_a_key_writing_a_single_value_bare_is_written_as_it_is() {
        for json in [
            Compacted::Array(vec![text("x")]),
            Compacted::Array(Vec::new()),
            Compacted::Array(vec![Compacted::Array(vec![text("x"), text("y")])]),
            Compacted::Array(vec![text("x"), text("y")]),
            text("x"),
        ] {
            let written = sonic_rs::to_string(&json)
                .and_then(|text| sonic_rs::from_str::<sonic_rs::Value>(&text))
                .expect("the literal renders");
            pretty_assertions::assert_eq!(json_literal_entry(None, json, ArrayForm::Collapsed), written);
        }
    }

    /// Under a key that keeps its values in an array, an array literal is
    /// the key's array, so the key holds exactly the JSON.
    #[test]
    fn an_array_literal_under_a_key_keeping_an_array_is_the_keys_array() {
        for json in [
            Compacted::Array(vec![text("x")]),
            Compacted::Array(Vec::new()),
            Compacted::Array(vec![Compacted::Array(vec![text("x"), text("y")])]),
            Compacted::Array(vec![text("x"), text("y")]),
        ] {
            let written = sonic_rs::to_string(&json)
                .and_then(|text| sonic_rs::from_str::<sonic_rs::Value>(&text))
                .expect("the literal renders");
            pretty_assertions::assert_eq!(json_literal_entry(None, json, ArrayForm::Kept), written);
        }
    }

    /// A second literal joins the values the key already holds, each element
    /// of an array literal as one value under a key keeping an array, and the
    /// whole literal as one value under any other.
    #[test]
    fn a_json_literal_joins_the_values_a_key_already_holds() {
        let array = || Compacted::Array(vec![text("y"), text("z")]);
        pretty_assertions::assert_eq!(json_literal_entry(Some(text("x")), array(), ArrayForm::Kept), sonic_rs::json!(["x", "y", "z"]));
        pretty_assertions::assert_eq!(
            json_literal_entry(Some(text("x")), array(), ArrayForm::Collapsed),
            sonic_rs::json!(["x", ["y", "z"]])
        );
        pretty_assertions::assert_eq!(
            json_literal_entry(Some(text("x")), Compacted::Array(Vec::new()), ArrayForm::Kept),
            sonic_rs::json!(["x"])
        );
    }
}
