//! How many values the document census counts for the members whose expansion
//! does not map one to one onto them.
//!
//! The census counts one value per `object` target, one per `vocab` term, one
//! plus one per entry for a `languageMap` and an `objectList`, and one per
//! scope (the NGSI-LD Null that deletes the scope counts once). Counting the
//! items an expansion makes instead would refuse entities the limit admits: an
//! `objectList` entry expands to a node holding a node reference, two items,
//! while the census counts it once.
//!
//! A member written under a term that redefines its core term has no decoded
//! value, so the same rules are applied to the text it was written as, read
//! token by token into the census's tally: nothing is built and the count
//! stops at the first value past the limit. `null` is no element, an array is
//! its elements with nested arrays flattened, as JSON-LD 1.1 expansion
//! flattens an array outside a list, and any other value is one element.

use andromeda_ngsi_ld_entity::document::slot::Slot;
use andromeda_ngsi_ld_model::{
    attribute::{language_property::LanguageMap, merge_value::LanguageMapPatch, object_list::RelationshipObjectList, one_or_many::OneOrMany},
    scope_member::ScopeMember,
};
use andromeda_ngsi_ld_number::json_value::{
    json_tokens::{JsonToken, JsonTokens},
    value_census::{ValueCensusError, ValueLimitExceeded, ValueTally},
};

/// The values of a Relationship `object` or a `VocabProperty` `vocab`: one per
/// element.
pub(crate) fn listed<T>(elements: &OneOrMany<T>) -> usize {
    elements.iter().len()
}

/// The values of a `ListRelationship` `objectList`: the list and each entry.
pub(crate) const fn object_list(list: &RelationshipObjectList) -> usize {
    list.0.len().saturating_add(1)
}

/// The values of a `LanguageProperty` `languageMap`: the map and each string.
pub(crate) fn language_map(map: &LanguageMap) -> usize {
    map.string_count().saturating_add(1)
}

/// The values of the `languageMap` a merge fragment writes: the map and each
/// string, the strings written untagged included.
pub(crate) fn language_map_patch(patch: &LanguageMapPatch) -> usize {
    match patch {
        LanguageMapPatch::Map(map) => language_map(map),
        LanguageMapPatch::Untagged(value) => value.string_count().saturating_add(1),
    }
}

/// The values of an entity `scope`: one per scope, one for its deletion.
pub(crate) fn scope(member: &ScopeMember) -> usize {
    match member.slot() {
        Slot::Set(scopes) => scopes.as_slice().len(),
        Slot::Remove => 1,
    }
}

/// Count the values of a Relationship `object`, a `VocabProperty` `vocab` or
/// an entity `scope` written as `text` into `tally`: one per element, the
/// NGSI-LD Null that deletes a scope being one.
///
/// # Errors
///
/// Returns [`ValueCensusError::OverLimit`] at the first value past the limit
/// of `tally`, and [`ValueCensusError::Syntax`] for a text that is no JSON.
pub(crate) fn listed_text(tally: &ValueTally, text: &str) -> Result<(), ValueCensusError> {
    written_count(tally, text, WrittenShape::Elements)
}

/// Count the values of a `ListRelationship` `objectList` written as `text`
/// into `tally`: the list and each entry, nothing for `null`.
///
/// # Errors
///
/// As [`listed_text`].
pub(crate) fn object_list_text(tally: &ValueTally, text: &str) -> Result<(), ValueCensusError> {
    written_count(tally, text, WrittenShape::List)
}

/// Count the values of a `LanguageProperty` `languageMap` written as `text`
/// into `tally`: the map and the elements of each of its members, nothing for
/// `null`.
///
/// # Errors
///
/// As [`listed_text`].
pub(crate) fn language_map_text(tally: &ValueTally, text: &str) -> Result<(), ValueCensusError> {
    written_count(tally, text, WrittenShape::LanguageMap)
}

/// Count the values of the member written as `text` by the rule `shape` names,
/// reading the text to its end.
fn written_count(tally: &ValueTally, text: &str, shape: WrittenShape) -> Result<(), ValueCensusError> {
    let mut tokens = JsonTokens::of_text(text);
    let first = tokens.next_token()?.map_or(WrittenToken::Close, WrittenToken::of);
    match (shape, first) {
        (WrittenShape::Elements | WrittenShape::List | WrittenShape::LanguageMap, WrittenToken::Null) => {}
        (WrittenShape::Elements, first) => count_elements(tally, &mut tokens, first)?,
        (WrittenShape::LanguageMap, WrittenToken::Object) => {
            admit(tally, 1)?;
            count_member_elements(tally, &mut tokens)?;
        }
        (WrittenShape::List | WrittenShape::LanguageMap, first) => {
            admit(tally, 1)?;
            count_elements(tally, &mut tokens, first)?;
        }
    }
    while tokens.next_token()?.is_some() {}
    Ok(())
}

/// The census rule a written member is counted by.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WrittenShape {
    /// One value per element.
    Elements,
    /// The list, and one value per element.
    List,
    /// The map, and one value per element of each member.
    LanguageMap,
}

/// A token as the written counts read it, without its text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WrittenToken {
    /// `null`: no element.
    Null,
    /// A string, number or boolean: one element.
    Scalar,
    /// The opening of an array, whose elements are counted.
    Array,
    /// The opening of an object: one element, whatever it holds.
    Object,
    /// The name of an object member.
    MemberName,
    /// The end of a container.
    Close,
}

impl WrittenToken {
    /// What `token` is to a written count.
    const fn of(token: JsonToken<'_, '_>) -> WrittenToken {
        match token {
            JsonToken::Null => WrittenToken::Null,
            JsonToken::Boolean(_) | JsonToken::Number(_) | JsonToken::String(_) => WrittenToken::Scalar,
            JsonToken::ArrayStart => WrittenToken::Array,
            JsonToken::ObjectStart => WrittenToken::Object,
            JsonToken::MemberName(_) => WrittenToken::MemberName,
            JsonToken::ArrayEnd | JsonToken::ObjectEnd => WrittenToken::Close,
        }
    }
}

/// Count one value per element of the value `first` began: nothing for
/// `null`, one for a scalar or an object, and the elements of an array with
/// nested arrays flattened.
fn count_elements(tally: &ValueTally, tokens: &mut JsonTokens<'_>, first: WrittenToken) -> Result<(), ValueCensusError> {
    match first {
        WrittenToken::Null | WrittenToken::MemberName | WrittenToken::Close => Ok(()),
        WrittenToken::Scalar => admit(tally, 1),
        WrittenToken::Object => {
            admit(tally, 1)?;
            pass_over(tokens)
        }
        WrittenToken::Array => {
            let floor = tokens.depth().saturating_sub(1);
            while tokens.depth() > floor {
                let Some(token) = tokens.next_token()? else {
                    break;
                };
                match WrittenToken::of(token) {
                    WrittenToken::Scalar => admit(tally, 1)?,
                    WrittenToken::Object => {
                        admit(tally, 1)?;
                        pass_over(tokens)?;
                    }
                    WrittenToken::Null | WrittenToken::Array | WrittenToken::MemberName | WrittenToken::Close => {}
                }
            }
            Ok(())
        }
    }
}

/// Count the elements of each member of the object just opened, to its end.
fn count_member_elements(tally: &ValueTally, tokens: &mut JsonTokens<'_>) -> Result<(), ValueCensusError> {
    let floor = tokens.depth().saturating_sub(1);
    while tokens.depth() > floor {
        let Some(token) = tokens.next_token()? else {
            break;
        };
        match WrittenToken::of(token) {
            WrittenToken::MemberName => {
                let value = tokens.next_token()?.map_or(WrittenToken::Close, WrittenToken::of);
                count_elements(tally, tokens, value)?;
            }
            WrittenToken::Null | WrittenToken::Scalar | WrittenToken::Array | WrittenToken::Object | WrittenToken::Close => {}
        }
    }
    Ok(())
}

/// Read the container just opened to its end without counting what it holds.
fn pass_over(tokens: &mut JsonTokens<'_>) -> Result<(), ValueCensusError> {
    let floor = tokens.depth().saturating_sub(1);
    while tokens.depth() > floor && tokens.next_token()?.is_some() {}
    Ok(())
}

/// Count `values` values into `tally`.
fn admit(tally: &ValueTally, values: usize) -> Result<(), ValueCensusError> {
    tally
        .admit(values)
        .map_err(|ValueLimitExceeded { limit }| ValueCensusError::OverLimit { limit })
}

#[cfg(test)]
mod tests {
    use crate::typed_walk::member_census::{language_map, language_map_patch, language_map_text, listed, listed_text, object_list, object_list_text, scope};
    use andromeda_ngsi_ld_model::{
        attribute::{
            language_property::{LanguageMap, LanguageMapValue},
            merge_value::LanguageMapPatch,
            object_list::RelationshipObjectList,
            one_or_many::OneOrMany,
        },
        scope_member::ScopeMember,
    };
    use andromeda_ngsi_ld_number::json_value::value_census::{JsonValueLimit, ValueCensusError, ValueTally};
    use serde::de::DeserializeOwned;
    use std::num::NonZeroUsize;

    fn decoded<T: DeserializeOwned>(written: &str) -> T {
        sonic_rs::from_str(written).expect("the written member decodes")
    }

    #[test]
    fn one_element_or_several_count_one_per_element() {
        pretty_assertions::assert_eq!(listed(&decoded::<OneOrMany<String>>(r#""urn:a""#)), 1);
        pretty_assertions::assert_eq!(listed(&decoded::<OneOrMany<String>>(r#"["urn:a","urn:b","urn:c"]"#)), 3);
    }

    #[test]
    fn an_object_list_counts_itself_and_each_entry() {
        pretty_assertions::assert_eq!(object_list(&decoded::<RelationshipObjectList>(r#"["urn:ngsi-ld:T:1","urn:ngsi-ld:T:2"]"#)), 3);
        pretty_assertions::assert_eq!(object_list(&decoded::<RelationshipObjectList>("[]")), 1);
    }

    #[test]
    fn a_language_map_counts_itself_and_each_string_over_every_tag() {
        let map = decoded::<LanguageMap>(r#"{"en":"a","fr":["b","c"],"@none":"d"}"#);
        pretty_assertions::assert_eq!(language_map(&map), 5);
        pretty_assertions::assert_eq!(language_map_patch(&LanguageMapPatch::Map(map)), 5);
    }

    #[test]
    fn untagged_strings_of_a_merge_count_like_a_map_of_them() {
        let strings = LanguageMapValue::Multiple(vec!["x".to_owned(), "y".to_owned()]);
        pretty_assertions::assert_eq!(language_map_patch(&LanguageMapPatch::Untagged(strings)), 3);
    }

    #[test]
    fn a_scope_counts_one_per_scope_and_one_for_its_deletion() {
        pretty_assertions::assert_eq!(scope(&decoded::<ScopeMember>(r#"["/a","/b","/c"]"#)), 3);
        pretty_assertions::assert_eq!(scope(&decoded::<ScopeMember>(r#""/a""#)), 1);
        pretty_assertions::assert_eq!(scope(&decoded::<ScopeMember>(r#""urn:ngsi-ld:null""#)), 1);
    }

    /// The values `count` counts for `text` under no limit.
    fn counted(count: fn(&ValueTally, &str) -> Result<(), ValueCensusError>, text: &str) -> usize {
        let tally = ValueTally::new(JsonValueLimit::new(NonZeroUsize::MAX));
        count(&tally, text).expect("JSON");
        tally.counted().get()
    }

    #[test]
    fn a_written_scalar_is_one_element_and_null_is_none() {
        for (text, elements) in [
            ("1", 1),
            ("\"urn:a\"", 1),
            ("true", 1),
            ("1.5", 1),
            ("123456789012345678901234567890", 1),
            ("null", 0),
        ] {
            pretty_assertions::assert_eq!(counted(listed_text, text), elements, "{text}");
        }
    }

    #[test]
    fn a_written_array_counts_its_elements_with_nested_arrays_flattened_and_nulls_dropped() {
        pretty_assertions::assert_eq!(counted(listed_text, r#"["urn:a","urn:b","urn:c"]"#), 3);
        pretty_assertions::assert_eq!(counted(listed_text, r#"["urn:a",["urn:b",["urn:c"]],[]]"#), 3);
        pretty_assertions::assert_eq!(counted(listed_text, r#"[null,"urn:a",[null]]"#), 1);
        pretty_assertions::assert_eq!(counted(listed_text, "[]"), 0);
    }

    #[test]
    fn a_written_object_is_one_element() {
        pretty_assertions::assert_eq!(counted(listed_text, r#"{"object":["urn:a","urn:b"]}"#), 1);
        pretty_assertions::assert_eq!(counted(listed_text, r#"[{"object":"urn:a"},{"object":"urn:b"}]"#), 2);
    }

    #[test]
    fn the_ngsi_ld_null_written_as_a_scope_is_one_element() {
        pretty_assertions::assert_eq!(counted(listed_text, r#""urn:ngsi-ld:null""#), 1);
    }

    #[test]
    fn a_written_object_list_counts_itself_and_each_entry() {
        pretty_assertions::assert_eq!(counted(object_list_text, r#"[{"object":"urn:a"},{"object":"urn:b"}]"#), 3);
        pretty_assertions::assert_eq!(counted(object_list_text, r#"["urn:a",["urn:b"]]"#), 3);
        pretty_assertions::assert_eq!(counted(object_list_text, r#"{"object":"urn:a"}"#), 2);
        pretty_assertions::assert_eq!(counted(object_list_text, "[]"), 1);
        pretty_assertions::assert_eq!(counted(object_list_text, "null"), 0);
    }

    #[test]
    fn a_written_language_map_counts_itself_and_each_string_over_every_tag() {
        pretty_assertions::assert_eq!(counted(language_map_text, r#"{"en":"a","fr":["b","c",null],"@none":"d"}"#), 5);
        pretty_assertions::assert_eq!(counted(language_map_text, "{}"), 1);
        pretty_assertions::assert_eq!(counted(language_map_text, r#"["a","b"]"#), 3);
        pretty_assertions::assert_eq!(counted(language_map_text, "null"), 0);
    }

    #[test]
    fn a_written_text_that_is_no_json_fails_to_read() {
        let tally = ValueTally::new(JsonValueLimit::new(NonZeroUsize::MAX));
        for refused in [listed_text(&tally, "[1,"), language_map_text(&tally, r#"{"en":"a"} 1"#)] {
            assert!(matches!(refused, Err(ValueCensusError::Syntax(_))), "{refused:?}");
        }
    }

    #[test]
    fn a_written_member_over_the_limit_is_refused_at_the_first_value_past_it() {
        let limit = JsonValueLimit::new(NonZeroUsize::new(3).expect("a positive limit"));
        let tally = ValueTally::new(limit);
        let refused = object_list_text(&tally, r#"["urn:a","urn:b","urn:c","urn:d","urn:e"]"#);
        assert!(
            matches!(refused, Err(ValueCensusError::OverLimit { limit: refused }) if refused == limit),
            "{refused:?}"
        );
        pretty_assertions::assert_eq!(tally.counted().get(), 4);
    }
}
