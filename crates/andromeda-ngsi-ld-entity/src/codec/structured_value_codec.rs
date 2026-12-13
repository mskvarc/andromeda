//! The JSON a history row stores a structured value as, both ways.
//!
//! `attribute_history.value_object` and `current_attributes.value_object` are
//! read inside PostgreSQL: the aggregation tells an array from an object
//! with `jsonb_typeof` and counts `jsonb_array_length`, `distinct` and
//! `aggrGroupBy` compare `value_object::text`, and the temporal `q` rebuilds an
//! expanded instance around it. The stored JSON is therefore a fixed contract,
//! one per family:
//!
//! | family | stored JSON |
//! |---|---|
//! | Property, one structured value | the expanded value: a node object, `{"@list": [..]}`, or `{"@value": .., "@type": "@json"}` |
//! | Property, several values | an array, a plain scalar value object as its bare scalar, any other value (a typed or tagged scalar included) as its expanded form |
//! | Relationship, several targets | `["urn:a", "urn:b"]` |
//! | `VocabProperty`, several terms | `["iri1", "iri2"]` |
//! | `LanguageProperty` | the expanded language map, `[{"@value": .., "@language": ..}]` |
//! | `JsonProperty` | the JSON literal itself |
//! | `ListProperty` | the `@list` body, `[{"@value": 1}, ..]` |
//! | `ListRelationship` | `["urn:a", "urn:b"]` |
//!
//! [`StructuredForm`] names the stored form of each family, and this module
//! alone decides which form a family takes, both ways: a value is written by
//! the form it is held in, and a stored text is read by the family the row
//! records, because the same JSON (an array of strings) means a different
//! value in different families. The expanded pieces of a Property, a
//! `LanguageProperty` and a `ListProperty` are read straight from the stored
//! text as the elements the instance reader reads under the member carrying
//! them, and decided by the same rules, so a stored value is refused exactly
//! where that member would be. A language map is written as its expanded form
//! and a JSON literal as itself, each by its own codec.

use crate::{
    codec::{
        carrier_decode::{is_removal, language_entries, values},
        decode_context::DecodeContext,
        element::{Decoded, ElementSeed, ElementsSeed, list_object_items},
        parsed_strings::ParsedStrings,
        stored_value_seed::{StoredElementSeed, StoredValuesSeed},
    },
    expanded_value::ExpandedValue,
    language_entries::LanguageEntries,
    literal::LiteralValue,
    non_empty::{EmptyCollection, NonEmpty},
    refusal::EntityRefusal,
    value_mode::Fragment,
};
use andromeda_json_literal::{JsonLiteral, admission::JsonLiteralError};
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    attribute_type::AttributeType,
    reference::{NgsiLdReference, NgsiLdReferenceError},
    uri::{Uri, UriParseError},
};
use andromeda_ngsi_ld_number::json_value::json_error_text::JsonErrorText;
use serde::{Serialize, Serializer, de::DeserializeSeed};
use std::borrow::Cow;
use thiserror::Error;

/// A structured value in the stored form of its family: borrowed from a value
/// to be written, owned when read back from a row.
#[derive(Clone, Debug, PartialEq)]
pub enum StructuredForm<'v> {
    /// The values of a Property or a `GeoProperty`: one structured value as
    /// itself, several as an array keeping plain scalars bare.
    Values(Cow<'v, [ExpandedValue<Fragment>]>),
    /// The targets of a Relationship naming several, an array of URIs.
    Objects(Cow<'v, NonEmpty<Uri>>),
    /// The terms of a `VocabProperty` naming several, an array of names.
    Vocabs(Cow<'v, NonEmpty<NgsiLdReference>>),
    /// The language map of a `LanguageProperty`, its expanded value objects.
    LanguageMap(Cow<'v, LanguageEntries<Fragment>>),
    /// The JSON literal of a `JsonProperty`, written as itself.
    Json(Cow<'v, JsonLiteral>),
    /// The items of a `ListProperty`, the body of its `@list`.
    List(Cow<'v, [ExpandedValue<Fragment>]>),
    /// The targets of a `ListRelationship`, an array of URIs.
    ObjectList(Cow<'v, [Uri]>),
}

impl StructuredForm<'static> {
    /// Read the structured value a row of `attribute`, recorded in `family`,
    /// stores as `json`.
    ///
    /// # Errors
    ///
    /// Returns [`StoredValueError`] when `json` is not the stored JSON of a
    /// value of `family`.
    pub fn from_stored(family: AttributeType, attribute: &AttributeName, json: &str) -> Result<StructuredForm<'static>, StoredValueError> {
        Ok(match family {
            AttributeType::Property | AttributeType::GeoProperty => StructuredForm::Values(Cow::Owned(read_values(attribute, json)?)),
            AttributeType::Relationship => StructuredForm::Objects(Cow::Owned(NonEmpty::try_from_vec(read_targets(json)?)?)),
            AttributeType::VocabProperty => StructuredForm::Vocabs(Cow::Owned(NonEmpty::try_from_vec(read_terms(json)?)?)),
            AttributeType::LanguageProperty => StructuredForm::LanguageMap(Cow::Owned(read_language_map(attribute, json)?)),
            AttributeType::JsonProperty => StructuredForm::Json(Cow::Owned(JsonLiteral::admit(json)?)),
            AttributeType::ListProperty => StructuredForm::List(Cow::Owned(read_list(attribute, json)?)),
            AttributeType::ListRelationship => StructuredForm::ObjectList(Cow::Owned(read_targets(json)?)),
        })
    }
}

/// Written by hand because each form is its family's stored JSON, which no
/// derive spells: a value is written bare in one form and expanded in another.
impl Serialize for StructuredForm<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            StructuredForm::Values(values) => write_values(values, serializer),
            StructuredForm::Objects(targets) => write_targets(targets.as_slice(), serializer),
            StructuredForm::Vocabs(terms) => write_terms(terms.as_slice(), serializer),
            StructuredForm::LanguageMap(entries) => write_language_map(entries, serializer),
            StructuredForm::Json(literal) => literal.serialize(serializer),
            StructuredForm::List(items) => write_list(items, serializer),
            StructuredForm::ObjectList(targets) => write_targets(targets, serializer),
        }
    }
}

/// A stored structured value that does not read as the value of its family.
#[derive(Debug, Error)]
pub enum StoredValueError {
    /// The stored text is not JSON, or not JSON of the shape the family stores.
    #[error("the stored structured value is not shaped as its family stores it: {}", JsonErrorText::new(.0))]
    Json(#[from] sonic_rs::Error),
    /// The stored JSON literal of a `JsonProperty` is not one the broker
    /// admits.
    #[error("the stored JSON literal is not admissible: {0}")]
    Literal(#[from] JsonLiteralError),
    /// The expanded pieces do not read as an expanded value.
    #[error(transparent)]
    Refused(#[from] EntityRefusal),
    /// The pieces read as the deletion of the value, the NGSI-LD Null alone.
    #[error("the stored structured value holds no value")]
    NoValue,
    /// A stored target is not a URI.
    #[error("a stored target is not a URI: {0}")]
    Target(#[from] UriParseError),
    /// A stored vocabulary term is not a name.
    #[error("a stored vocabulary term is not a name: {0}")]
    Term(#[from] NgsiLdReferenceError),
    /// The family holds at least one element and the stored array holds none.
    #[error("the stored structured value holds no element")]
    Empty(#[from] EmptyCollection),
}

/// Read the values a Property of `attribute` stores as `json`: one element, or
/// an array of elements in which a plain scalar value object is kept as its
/// bare scalar.
///
/// # Errors
///
/// Returns [`StoredValueError::Refused`] for a text that is not one JSON
/// value, an element not shaped as the expanded form shapes it, or the NGSI-LD
/// Null among values, and [`StoredValueError::NoValue`] for the Null alone.
fn read_values(attribute: &AttributeName, json: &str) -> Result<Vec<ExpandedValue<Fragment>>, StoredValueError> {
    let context = DecodeContext::default();
    let owner = Some(attribute);
    let elements = match json.trim_start().as_bytes().first() {
        Some(b'[') => decode(
            json,
            StoredValuesSeed {
                context: &context,
                attribute,
                text: json,
            },
        ),
        Some(b'{') => decode(json, ElementSeed { context: &context, owner }).map(|element| vec![element]),
        Some(_) | None => decode(
            json,
            StoredElementSeed {
                context: &context,
                attribute,
                text: json,
            },
        )
        .map(|element| vec![element]),
    }
    .map_err(|error| context.into_refusal(&error))?;
    if is_removal(&elements) {
        return Err(StoredValueError::NoValue);
    }
    Ok(values(elements, attribute)?)
}

/// Write the values of a Property as [`read_values`] reads them.
///
/// # Errors
///
/// Returns the serializer's failure.
fn write_values<S: Serializer>(values: &[ExpandedValue<Fragment>], serializer: S) -> Result<S::Ok, S::Error> {
    match values {
        [single] => single.serialize(serializer),
        several => serializer.collect_seq(several.iter().map(ArrayElement)),
    }
}

/// Read the items a `ListProperty` of `attribute` stores as `json`, the body
/// of its one `@list`.
///
/// # Errors
///
/// Returns [`StoredValueError::Refused`] for a text that is not an array of
/// expanded elements or the NGSI-LD Null among items, and
/// [`StoredValueError::NoValue`] for a list holding the Null alone, the
/// deletion encoding of clause 4.5.21.2.
fn read_list(attribute: &AttributeName, json: &str) -> Result<Vec<ExpandedValue<Fragment>>, StoredValueError> {
    list_object_items(stored_elements(attribute, json)?, Some(attribute))?.ok_or(StoredValueError::NoValue)
}

/// Write the items of a `ListProperty` as [`read_list`] reads them.
///
/// # Errors
///
/// Returns the serializer's failure.
fn write_list<S: Serializer>(items: &[ExpandedValue<Fragment>], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(items)
}

/// Read the language map a `LanguageProperty` of `attribute` stores as
/// `json`, the array of its value objects.
///
/// # Errors
///
/// Returns [`StoredValueError::Refused`] for a text that is not an array of
/// expanded elements or an entry that is no string of one language, and
/// [`StoredValueError::NoValue`] for the NGSI-LD Null alone.
fn read_language_map(attribute: &AttributeName, json: &str) -> Result<LanguageEntries<Fragment>, StoredValueError> {
    let elements = stored_elements(attribute, json)?;
    if is_removal(&elements) {
        return Err(StoredValueError::NoValue);
    }
    Ok(language_entries(elements, attribute)?)
}

/// Write a language map as [`read_language_map`] reads it: its expanded form,
/// as the map's own codec writes it inside a document.
///
/// # Errors
///
/// Returns the serializer's failure.
fn write_language_map<S: Serializer>(entries: &LanguageEntries<Fragment>, serializer: S) -> Result<S::Ok, S::Error> {
    entries.serialize(serializer)
}

/// Read the targets a Relationship or a `ListRelationship` stores as `json`.
///
/// # Errors
///
/// Returns [`StoredValueError::Json`] for a text that is no array of strings
/// and [`StoredValueError::Target`] for a string that is no URI.
fn read_targets(json: &str) -> Result<Vec<Uri>, StoredValueError> {
    Ok(decode(json, ParsedStrings::<Uri>::new())??)
}

/// Write targets as [`read_targets`] reads them.
///
/// # Errors
///
/// Returns the serializer's failure.
fn write_targets<S: Serializer>(targets: &[Uri], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(targets.iter().map(Uri::as_str))
}

/// Read the terms a `VocabProperty` stores as `json`.
///
/// # Errors
///
/// Returns [`StoredValueError::Json`] for a text that is no array of strings
/// and [`StoredValueError::Term`] for a string that is no name.
fn read_terms(json: &str) -> Result<Vec<NgsiLdReference>, StoredValueError> {
    Ok(decode(json, ParsedStrings::<NgsiLdReference>::new())??)
}

/// Write terms as [`read_terms`] reads them.
///
/// # Errors
///
/// Returns the serializer's failure.
fn write_terms<S: Serializer>(terms: &[NgsiLdReference], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(terms.iter().map(NgsiLdReference::as_str))
}

/// One element of an array-valued Property as the array stores it: a plain
/// scalar value object as its bare scalar, so an array of scalars is the plain
/// JSON array it was written as, and any other value, a typed or tagged scalar
/// included, in its expanded form. Clause 4.5.7 records each instance as the
/// Property it was, so a datatype or a language written on an element is part
/// of the value and survives the history.
struct ArrayElement<'a>(&'a ExpandedValue<Fragment>);

impl Serialize for ArrayElement<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            ExpandedValue::Literal(literal) if literal.datatype().is_none() && literal.language().is_none() && literal.direction().is_none() => {
                match literal.value() {
                    LiteralValue::Number(number) => number.serialize(serializer),
                    LiteralValue::String(text) => serializer.serialize_str(text),
                    LiteralValue::Boolean(flag) => serializer.serialize_bool(*flag),
                }
            }
            expanded @ (ExpandedValue::Literal(_) | ExpandedValue::Json(_) | ExpandedValue::Node(_) | ExpandedValue::List(_)) => expanded.serialize(serializer),
        }
    }
}

/// The expanded elements of the array `json`, read for `attribute`.
fn stored_elements(attribute: &AttributeName, json: &str) -> Result<Vec<Decoded>, EntityRefusal> {
    let context = DecodeContext::default();
    decode(
        json,
        ElementsSeed {
            context: &context,
            owner: Some(attribute),
        },
    )
    .map_err(|error| context.into_refusal(&error))
}

/// Decode the one JSON value `json` with `seed`, refusing text after it.
fn decode<'de, S: DeserializeSeed<'de>>(json: &'de str, seed: S) -> Result<S::Value, sonic_rs::Error> {
    let mut deserializer = sonic_rs::Deserializer::from_str(json);
    let value = seed.deserialize(&mut deserializer)?;
    deserializer.end()?;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use crate::{
        codec::structured_value_codec::{StoredValueError, StructuredForm, read_values},
        expanded_value::ExpandedValue,
        refusal::EntityRefusal,
        value_mode::Fragment,
    };
    use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, attribute_type::AttributeType};

    fn attribute() -> AttributeName {
        "https://example.org/speed".parse().expect("a valid attribute name")
    }

    fn stored_values(json: &str) -> Result<Vec<ExpandedValue<Fragment>>, StoredValueError> {
        read_values(&attribute(), json)
    }

    /// Each of `stored`, spelled as the writer spells it, read as a value of
    /// `family` and written back, is the same text byte for byte: the
    /// aggregation, `distinct` and `aggrGroupBy` compare the stored text.
    fn assert_rewritten_unchanged(family: AttributeType, stored: &[&str]) {
        for text in stored {
            let form = StructuredForm::from_stored(family, &attribute(), text).expect("the stored JSON reads as a value of its family");
            pretty_assertions::assert_eq!(sonic_rs::to_string(&form).expect("the form writes"), *text, "{family}");
        }
    }

    #[test]
    fn a_property_is_written_back_as_it_was_stored() {
        assert_rewritten_unchanged(
            AttributeType::Property,
            &[
                "[]",
                r#"{"@value":0}"#,
                r#"["a",2.5,true,0.100000000000000005,9007199254740993]"#,
                r#"["a\"b\\c\u0001😀",{"@value":"rot","@language":"de"}]"#,
                r#"["a",{"@type":"https://uri.etsi.org/ngsi-ld/DateTime","@value":"2024-01-01T00:00:00Z"}]"#,
                r#"[false,{"@type":"@json","@value":{"k":[1,2]}}]"#,
                r#"{"@type":"@json","@value":{"k":1}}"#,
                r#"{"@id":"urn:ngsi-ld:N:1","@type":["https://example.org/T"],"https://example.org/a":[{"@value":"x"}]}"#,
                r#"{"@list":[{"@value":1},{"@list":[{"@value":true}]}]}"#,
            ],
        );
    }

    #[test]
    fn a_geo_property_is_written_back_as_it_was_stored() {
        assert_rewritten_unchanged(AttributeType::GeoProperty, &[r#"["a","b"]"#, r#"{"https://example.org/a":[{"@value":1}]}"#]);
    }

    #[test]
    fn a_relationship_is_written_back_as_it_was_stored() {
        assert_rewritten_unchanged(
            AttributeType::Relationship,
            &[r#"["urn:ngsi-ld:A:1"]"#, r#"["urn:ngsi-ld:A:1","urn:ngsi-ld:A:2"]"#],
        );
    }

    #[test]
    fn a_vocab_property_is_written_back_as_it_was_stored() {
        assert_rewritten_unchanged(
            AttributeType::VocabProperty,
            &[r#"["https://example.org/a"]"#, r#"["https://example.org/a","https://example.org/b"]"#],
        );
    }

    #[test]
    fn a_language_property_is_written_back_as_it_was_stored() {
        assert_rewritten_unchanged(
            AttributeType::LanguageProperty,
            &[
                r#"[{"@value":"red","@language":"en"}]"#,
                r#"[{"@value":"red","@language":"en"},{"@value":"a\"b😀","@language":"de"},{"@value":"rouge"}]"#,
            ],
        );
    }

    #[test]
    fn a_json_property_is_written_back_as_it_was_stored() {
        assert_rewritten_unchanged(
            AttributeType::JsonProperty,
            &[r#"{"k":[1,{"x":null}],"@context":"data"}"#, r#"[1,"two"]"#, r#""a\"b""#, "null", "1"],
        );
    }

    #[test]
    fn a_list_property_is_written_back_as_it_was_stored() {
        assert_rewritten_unchanged(
            AttributeType::ListProperty,
            &[
                "[]",
                r#"[{"@value":1},{"@value":"a","@language":"de"},{"@list":[{"@value":true}]}]"#,
                r#"[{"@type":"@json","@value":null},{"https://example.org/a":[{"@value":"x"}]}]"#,
            ],
        );
    }

    #[test]
    fn a_list_relationship_is_written_back_as_it_was_stored() {
        assert_rewritten_unchanged(AttributeType::ListRelationship, &["[]", r#"["urn:ngsi-ld:A:1","urn:ngsi-ld:A:2"]"#]);
    }

    #[test]
    fn a_bare_scalar_reads_as_the_plain_value_object_holding_it() {
        pretty_assertions::assert_eq!(
            stored_values(r#"["a", 2, true, 0.5]"#).expect("bare scalars"),
            stored_values(r#"[{"@value": "a"}, {"@value": 2}, {"@value": true}, {"@value": 0.5}]"#).expect("value objects")
        );
        pretty_assertions::assert_eq!(
            stored_values(r#""a""#).expect("one bare scalar"),
            stored_values(r#"{"@value": "a"}"#).expect("one value object")
        );
    }

    /// The stored form keeps bare only the plain scalars of the array itself;
    /// inside a node every value stays the value object expansion wrote.
    #[test]
    fn a_bare_scalar_inside_a_node_is_refused() {
        assert!(matches!(
            stored_values(r#"[{"https://example.org/a": ["x"]}]"#),
            Err(StoredValueError::Refused(EntityRefusal::Syntax { .. }))
        ));
    }

    #[test]
    fn text_after_the_stored_value_is_refused() {
        assert!(matches!(stored_values("[1] x"), Err(StoredValueError::Refused(EntityRefusal::Syntax { .. }))));
        assert!(matches!(
            stored_values(r#"{"@value": 1} x"#),
            Err(StoredValueError::Refused(EntityRefusal::Syntax { .. }))
        ));
    }

    /// What the stored text `json` of a value of `family` reads as: the text
    /// the value writes back, or the text of its refusal. A `~u` in `json`
    /// stands for the start of a `\u` escape.
    fn stored_outcome(family: AttributeType, json: &str) -> String {
        match StructuredForm::from_stored(family, &attribute(), &json.replace("~u", "\\u")) {
            Ok(form) => sonic_rs::to_string(&form).expect("the form writes"),
            Err(refusal) => refusal.to_string(),
        }
    }

    /// PostgreSQL prints a `jsonb` value with a space after each `:` and
    /// `,`, its keys ordered by length, and a number at the scale it was
    /// written with, so the stored text of a JSON literal is not the
    /// literal's own text, which only its admission writes.
    #[test]
    fn a_stored_json_literal_in_the_column_print_form_reads_as_its_own_text() {
        let printed = r#"{"a": [1, 2.0, "x y"], "bb": {"c": null}}"#;
        let form = StructuredForm::from_stored(AttributeType::JsonProperty, &attribute(), printed).expect("a stored literal");
        pretty_assertions::assert_eq!(sonic_rs::to_string(&form).expect("the form writes"), r#"{"a":[1,2,"x y"],"bb":{"c":null}}"#);
    }

    #[test]
    fn golden_stored_targets_and_terms_read_as_their_values_or_their_first_refusal() {
        let cases = [
            (AttributeType::Relationship, r#"["urn:ngsi-ld:A:~u0031", "urn:ngsi-ld:A:2" ]"#),
            (AttributeType::Relationship, "[]"),
            (AttributeType::Relationship, r#""urn:ngsi-ld:A:1""#),
            (AttributeType::Relationship, "{}"),
            (AttributeType::Relationship, "[5]"),
            (AttributeType::Relationship, r#"["not a uri"]"#),
            (AttributeType::Relationship, r#"["urn:ngsi-ld:A:1","not a uri","also not"]"#),
            (AttributeType::Relationship, r#"["not a uri",5]"#),
            (AttributeType::Relationship, r#"["not a uri"] x"#),
            (AttributeType::Relationship, r#"["urn:ngsi-ld:A:1","#),
            (AttributeType::ListRelationship, r#"["urn:ngsi-ld:A:1","urn:ngsi-ld:A:1"]"#),
            (AttributeType::ListRelationship, r#"["urn:ngsi-ld:A:1",null]"#),
            (AttributeType::ListRelationship, r#"["", "urn:ngsi-ld:A:1"]"#),
            (AttributeType::VocabProperty, r#"["https://example.org/a","https://example.org/~u0062"]"#),
            (AttributeType::VocabProperty, r#"["https://example.org/a","not a name ?"]"#),
            (AttributeType::VocabProperty, r#"["not a name ?",true]"#),
            (AttributeType::VocabProperty, "[]"),
        ];
        let expected = [
            r#"["urn:ngsi-ld:A:1","urn:ngsi-ld:A:2"]"#,
            "the stored structured value holds no element",
            r#"the stored structured value is not shaped as its family stores it: invalid type: string "urn:ngsi-ld:A:1", expected a sequence at line 1 column 17"#,
            "the stored structured value is not shaped as its family stores it: invalid type: map, expected a sequence at line 1 column 2",
            "the stored structured value is not shaped as its family stores it: invalid type: integer `5`, expected a string at line 1 column 2",
            "a stored target is not a URI: invalid URI: not a valid URN, URL or IRI",
            "a stored target is not a URI: invalid URI: not a valid URN, URL or IRI",
            "the stored structured value is not shaped as its family stores it: invalid type: integer `5`, expected a string at line 1 column 14",
            "the stored structured value is not shaped as its family stores it: JSON has non-whitespace trailing characters after the value at line 1 column 15",
            "the stored structured value is not shaped as its family stores it: EOF while parsing at line 1 column 19",
            r#"["urn:ngsi-ld:A:1","urn:ngsi-ld:A:1"]"#,
            "the stored structured value is not shaped as its family stores it: invalid type: null, expected a string at line 1 column 23",
            "a stored target is not a URI: invalid URI: not a valid URN, URL or IRI",
            r#"["https://example.org/a","https://example.org/b"]"#,
            "a stored vocabulary term is not a name: a name must be a term, a compact IRI or an absolute IRI",
            "the stored structured value is not shaped as its family stores it: invalid type: boolean `true`, expected a string at line 1 column 20",
            "the stored structured value holds no element",
        ];
        pretty_assertions::assert_eq!(cases.map(|(family, json)| stored_outcome(family, json)), expected.map(str::to_owned));
    }
}
