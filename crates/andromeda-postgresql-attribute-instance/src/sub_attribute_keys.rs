//! The clause 4.9 equality keys of one instance's sub-attribute tree, which
//! its `current_attributes` row stores in `sub_eq_keys`.
//!
//! Each element is keyed at its own name path, the top-level attribute first,
//! which it reaches through `parent`. The keys come from the typed value
//! alone: a write keys an element from the value it flattens, and a stored
//! tree is decoded through the structured value codec first, so one
//! derivation, over the codec's stored form of each family, decides what an
//! element's members are.
//!
//! An element holding one scalar in its typed column has its value's key. A
//! structured value keys what its family's stored form writes as a member:
//!
//! - a Property of several values and a `ListProperty` key each member that
//!   is a scalar, a string under the element's `valueType`, which declares
//!   every primitive member (clause 4.5.2), and under its own datatype; a JSON
//!   literal member keys the scalar it is, which no datatype declares
//!   (JSON-LD 1.1 expansion algorithm step 13.6); a node or a list keys
//!   nothing;
//! - a Property of one structured value keys nothing unless it is a JSON
//!   literal, which keys the scalar it holds or each scalar of the array it
//!   holds;
//! - a Relationship, a `ListRelationship` and a `VocabProperty` key each
//!   target or term, and a `LanguageProperty` each text, as a String;
//! - a `JsonProperty`, whose value is one JSON literal that equals no scalar
//!   operand, and a geometry key nothing.
//!
//! A value declared as a time value is keyed under its kind, a String under
//! its own. A declared number keys as the number it names and a declared
//! Boolean as the Boolean, so an equality operand probes one key for either; a
//! number beyond the decimals equals no operand and has none.

use crate::{
    element_keys::ElementKeys,
    flatten::WrittenElement,
    name_keys::KeyNames,
    stored_json::StoredJson,
    stored_members::InstanceMembers,
    stored_value::StoredValue,
    sub_attribute::SubAttributeElement,
};
use andromeda_json_literal::held_scalars::HeldScalarError;
use andromeda_ngsi_ld_entity::codec::structured_value_codec::{StoredValueError, StructuredForm};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, datatype::recognised::DatatypeError, reference::NgsiLdReference};
use andromeda_postgresql_encoding::array_literal::IntegerArrayLiteral;
use andromeda_postgresql_stored_values::{
    attribute_kind::AttributeKind,
    attribute_kind_code::attribute_type_of,
    attribute_name_key::AttributeNameKey,
    sub_attribute_key::{key::SubAttributeKey, path_hash::PathHash},
};
use thiserror::Error;

/// A sub-attribute tree whose keys cannot be computed.
#[derive(Debug, Error)]
pub enum SubAttributeKeyError {
    /// An element names a parent that does not precede it.
    #[error("sub-attribute element {position} names parent {parent}, which does not precede it")]
    Parent {
        /// The 1-based array position of the element.
        position: usize,
        /// The parent it names.
        parent: i32,
    },
    /// An element holds a structured value given without its stored form.
    #[error("sub-attribute element {position} holds a structured value given without its stored form")]
    Unformed {
        /// The 1-based array position of the element.
        position: usize,
    },
    /// A stored element's attribute name key names no attribute the read
    /// resolved.
    #[error("sub-attribute element {position} holds the attribute name key {key}, which names no resolved attribute")]
    Attribute {
        /// The 1-based array position of the element.
        position: usize,
        /// The key it holds.
        key: i32,
    },
    /// A stored element's `valueType` key names no type the read resolved.
    #[error("sub-attribute element {position} holds the valueType key {key}, which names no resolved type")]
    ValueType {
        /// The 1-based array position of the element.
        position: usize,
        /// The key it holds.
        key: i32,
    },
    /// A stored structured value does not read as the value of its family.
    #[error("the stored value of the sub-attribute '{attribute}' does not read back: {source}")]
    Stored {
        /// The sub-attribute.
        attribute: AttributeName,
        /// Why the stored value does not read.
        source: Box<StoredValueError>,
    },
    /// A JSON literal's scalars do not read back.
    #[error(transparent)]
    Literal(#[from] HeldScalarError),
    /// A member is no value of the datatype it is declared as.
    #[error("a sub-attribute member is no value of its declared datatype: {0}")]
    Declared(#[from] DatatypeError),
}

/// The equality keys of one sub-attribute tree, taken element by element in
/// pre-order.
#[derive(Debug)]
pub struct TreeKeys {
    /// The name path of the top-level attribute.
    root: PathHash,
    /// The name path of each element taken, by array position.
    paths: Vec<PathHash>,
    /// The keys of the values taken.
    keys: Vec<SubAttributeKey>,
}

impl TreeKeys {
    /// No element taken yet of the tree of an instance of `attribute`.
    #[must_use]
    pub fn of(attribute: AttributeNameKey) -> TreeKeys {
        TreeKeys {
            root: PathHash::ROOT.child(attribute),
            paths: Vec::new(),
            keys: Vec::new(),
        }
    }

    /// Take the next element of the tree a write flattens, keyed from the
    /// value it was written from.
    ///
    /// # Errors
    ///
    /// Returns [`SubAttributeKeyError`] when the element names a parent that
    /// does not precede it, holds a structured value without the value it was
    /// written from, or a member is no value of its declared datatype.
    pub fn push_written(&mut self, written: WrittenElement<'_>) -> Result<(), SubAttributeKeyError> {
        let position = self.paths.len() + 1;
        let content = Content::of(
            &written.element.members,
            |_| written.structured.map(StructuredForm::from).ok_or(SubAttributeKeyError::Unformed { position }),
            || Ok(written.value_type),
        )?;
        self.push(written.element, &content)
    }

    /// Take the next element of a stored tree, its structured value decoded
    /// through the structured value codec, its keys named by `names`.
    ///
    /// # Errors
    ///
    /// Returns [`SubAttributeKeyError`] when the element names a parent that
    /// does not precede it or a key `names` does not hold, its stored value
    /// does not read as the value of its family, or a member is no value of its
    /// declared datatype.
    pub fn push_stored(&mut self, element: &SubAttributeElement, names: &KeyNames) -> Result<(), SubAttributeKeyError> {
        let position = self.paths.len() + 1;
        let members = &element.members;
        let content = Content::of(
            members,
            |json| {
                let key = members.attribute_name_key;
                let attribute = names.attribute(key).ok_or(SubAttributeKeyError::Attribute { position, key: key.get() })?;
                StructuredForm::from_stored(attribute_type_of(members.attribute_kind), attribute, json.get()).map_err(|source| {
                    SubAttributeKeyError::Stored {
                        attribute: attribute.clone(), // clone: the error outlives the borrowed name dictionary.
                        source: Box::new(source),
                    }
                })
            },
            || {
                members
                    .value_type_key
                    .map(|key| names.type_name(key).ok_or(SubAttributeKeyError::ValueType { position, key: key.get() }))
                    .transpose()
            },
        )?;
        self.push(element, &content)
    }

    /// Take `element`, which holds `content`.
    fn push(&mut self, element: &SubAttributeElement, content: &Content<'_>) -> Result<(), SubAttributeKeyError> {
        let position = self.paths.len() + 1;
        let parent = match element.parent {
            0 => Some(self.root),
            parent => usize::try_from(parent)
                .ok()
                .and_then(|parent| parent.checked_sub(1))
                .and_then(|parent_index| self.paths.get(parent_index).copied()),
        }
        .ok_or(SubAttributeKeyError::Parent {
            position,
            parent: element.parent,
        })?;
        let path = parent.child(element.members.attribute_name_key);
        self.paths.push(path);
        content.push_keys(&mut ElementKeys::at(path, &mut self.keys))
    }

    /// The keys taken, as the array literal `sub_eq_keys` is staged in;
    /// `None` when no element holds a keyed value.
    #[must_use]
    pub fn into_literal(self) -> Option<IntegerArrayLiteral> {
        (!self.keys.is_empty()).then(|| IntegerArrayLiteral::of(self.keys.into_iter().map(SubAttributeKey::get)))
    }
}

/// The equality keys of `elements`, the stored sub-attribute tree of an
/// instance of `attribute`, every structured value decoded through the
/// structured value codec and every key named by `names`; `None` when no
/// element holds a keyed value.
///
/// # Errors
///
/// Returns [`SubAttributeKeyError`] when an element names a parent that does
/// not precede it or a key `names` does not hold, its stored value does not
/// read as the value of its family, or a member is no value of its declared
/// datatype.
pub fn stored_tree_keys(
    attribute: AttributeNameKey,
    elements: &[SubAttributeElement],
    names: &KeyNames,
) -> Result<Option<IntegerArrayLiteral>, SubAttributeKeyError> {
    let mut tree = TreeKeys::of(attribute);
    for element in elements {
        tree.push_stored(element, names)?;
    }
    Ok(tree.into_literal())
}

/// What an element is keyed by. A value `value_object` holds is held only as
/// its family's stored form, so no element is keyed by the text it is stored
/// as.
enum Content<'v> {
    /// A `JsonProperty`, which keys nothing.
    Unkeyed,
    /// A value in its typed column or field, never `value_object`.
    Column(&'v StoredValue),
    /// A structured value in its family's stored form.
    Structured {
        /// The form.
        form: StructuredForm<'v>,
        /// The `valueType` declaring its members: the element's own on a
        /// Property and a `ListProperty`, none on any other family (clause
        /// 4.5.2).
        declaration: Option<&'v NgsiLdReference>,
    },
}

impl<'v> Content<'v> {
    /// What `members` is keyed by, its structured value read by `form` and
    /// its `valueType` by `value_type`, each only where the keys need it.
    fn of(
        members: &'v InstanceMembers,
        form: impl FnOnce(&'v StoredJson) -> Result<StructuredForm<'v>, SubAttributeKeyError>,
        value_type: impl FnOnce() -> Result<Option<&'v NgsiLdReference>, SubAttributeKeyError>,
    ) -> Result<Content<'v>, SubAttributeKeyError> {
        let StoredValue::Object(json) = &members.value else {
            return Ok(match members.attribute_kind {
                AttributeKind::JsonProperty => Content::Unkeyed,
                AttributeKind::Property
                | AttributeKind::Relationship
                | AttributeKind::GeoProperty
                | AttributeKind::VocabProperty
                | AttributeKind::LanguageProperty
                | AttributeKind::ListProperty
                | AttributeKind::ListRelationship => Content::Column(&members.value),
            });
        };
        Ok(match members.attribute_kind {
            AttributeKind::JsonProperty => Content::Unkeyed,
            AttributeKind::Property | AttributeKind::ListProperty => Content::Structured {
                form: form(json)?,
                declaration: value_type()?,
            },
            AttributeKind::Relationship
            | AttributeKind::GeoProperty
            | AttributeKind::VocabProperty
            | AttributeKind::LanguageProperty
            | AttributeKind::ListRelationship => Content::Structured {
                form: form(json)?,
                declaration: None,
            },
        })
    }

    /// Push the keys of the content onto `keying`.
    fn push_keys(&self, keys: &mut ElementKeys<'_>) -> Result<(), SubAttributeKeyError> {
        match self {
            Content::Unkeyed => {}
            Content::Column(value) => keys.column(value),
            Content::Structured { form, declaration } => keys.form(form, *declaration)?,
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        flatten::WrittenElement,
        name_keys::KeyNames,
        stored_json::StoredJson,
        stored_members::InstanceMembers,
        stored_value::{LiteralAnnotation, StoredValue},
        sub_attribute::SubAttributeElement,
        sub_attribute_keys::{SubAttributeKeyError, TreeKeys, stored_tree_keys},
    };
    use andromeda_json_literal::raw_json::RawJson;
    use andromeda_ngsi_ld_geometry::geometry::Geometry;
    use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, attribute_type::AttributeType, reference::NgsiLdReference};
    use andromeda_ngsi_ld_model::temporal::structured_value::StructuredValue;
    use andromeda_ngsi_ld_number::JsonNumber;
    use andromeda_postgresql_stored_values::{
        attribute_kind::AttributeKind,
        attribute_name_key::AttributeNameKey,
        entity_type_name_key::EntityTypeNameKey,
        sub_attribute_key::{
            key::{KeyedValue, SubAttributeKey, TextKind},
            path_hash::PathHash,
        },
    };
    use bigdecimal::BigDecimal;
    use chrono::{DateTime, TimeZone, Utc};
    use pretty_assertions::{assert_eq, assert_ne};
    use sonic_rs::json;

    /// The `attribute_names` key of the top-level attribute.
    const ATTRIBUTE: i32 = 2;

    /// The `entity_type_names` key of `xsd:integer` in [`names`].
    const INTEGER: i32 = 11;

    /// The `entity_type_names` key of `DateTime` in [`names`].
    const DATE_TIME: i32 = 12;

    /// The `entity_type_names` key of `xsd:boolean` in [`names`].
    const BOOLEAN: i32 = 13;

    /// The attribute name the key `key` stands for in [`names`].
    fn attribute(key: i32) -> AttributeName {
        format!("https://example.org/a{key}").parse().expect("an attribute name")
    }

    /// The names behind the attribute keys 1 to 20 and the `valueType` keys
    /// the tests declare.
    fn names() -> KeyNames {
        let typed = |key: i32, iri: &str| (EntityTypeNameKey::from(key), iri.parse::<NgsiLdReference>().expect("a type IRI"));
        KeyNames::from_pairs(
            (1..=20).map(|key| (AttributeNameKey::from(key), attribute(key))),
            [
                typed(INTEGER, "http://www.w3.org/2001/XMLSchema#integer"),
                typed(DATE_TIME, "https://uri.etsi.org/ngsi-ld/DateTime"),
                typed(BOOLEAN, "http://www.w3.org/2001/XMLSchema#boolean"),
            ],
        )
    }

    fn element(parent: i32, name: i32, value: StoredValue) -> SubAttributeElement {
        SubAttributeElement {
            parent,
            members: InstanceMembers {
                attribute_name_key: AttributeNameKey::from(name),
                dataset_id: None,
                attribute_kind: AttributeKind::Property,
                value,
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

    fn number(text: &str) -> StoredValue {
        StoredValue::Number {
            number: text.parse::<JsonNumber>().expect("a number"),
            datatype: None,
        }
    }

    fn string(text: &str) -> StoredValue {
        StoredValue::String {
            text: text.to_owned(),
            annotation: LiteralAnnotation::Plain,
        }
    }

    fn object(text: &str) -> StoredValue {
        StoredValue::Object(StoredJson::new(RawJson::validated(text.to_owned()).expect("JSON")))
    }

    /// `text` with each `~u` replaced by the backslash-u that opens a JSON
    /// unicode escape.
    fn escaped(text: &str) -> String {
        text.replace("~u", "\\u")
    }

    fn midnight() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2024, 1, 1, 0, 0, 0).single().expect("a valid instant")
    }

    /// An element holding `value` beside the `valueType` keyed `value_type`.
    fn declared(name: i32, value: StoredValue, value_type: i32) -> SubAttributeElement {
        let mut declared = element(0, name, value);
        declared.members.value_type_key = Some(EntityTypeNameKey::from(value_type));
        declared
    }

    /// `element` as an instance of the attribute family `kind`.
    fn of_kind(kind: AttributeKind, mut element: SubAttributeElement) -> SubAttributeElement {
        element.members.attribute_kind = kind;
        element
    }

    /// The keys an array literal holds.
    fn parsed(literal: &str) -> Vec<i64> {
        literal.trim_matches(['{', '}']).split(',').map(|key| key.parse().expect("a bigint")).collect()
    }

    /// The keys of the stored `elements`, read back from their array literal.
    fn keys(elements: &[SubAttributeElement]) -> Option<Vec<i64>> {
        stored_tree_keys(AttributeNameKey::from(ATTRIBUTE), elements, &names())
            .expect("the keys compute")
            .map(|literal| parsed(literal.as_str()))
    }

    /// The key `value` has at the name path `names` under the attribute.
    fn key_at(names: &[i32], value: KeyedValue<'_>) -> i64 {
        let path = PathHash::of(&[ATTRIBUTE].iter().chain(names).copied().map(AttributeNameKey::from).collect::<Vec<_>>());
        SubAttributeKey::of(path, value).get()
    }

    /// Clause 4.9 reads a JSON literal by the JSON it holds, which no
    /// `valueType` declares: the literal 5 keys as the number, each scalar of
    /// a literal array as itself, and a literal string as a String beside a
    /// `valueType` naming `DateTime`.
    #[test]
    fn a_json_literal_is_keyed_by_the_json_it_holds() {
        let (five, one) = (BigDecimal::from(5), BigDecimal::from(1));
        assert_eq!(
            keys(&[element(0, 5, object(r#"{"@value":5,"@type":"@json"}"#))]),
            Some(vec![key_at(&[5], KeyedValue::Number(&five))])
        );
        assert_eq!(
            keys(&[element(0, 5, object(r#"{"@value":[1,"a",[2]],"@type":"@json"}"#))]),
            Some(vec![
                key_at(&[5], KeyedValue::Number(&one)),
                key_at(&[5], KeyedValue::Text("a", TextKind::String))
            ])
        );
        assert_eq!(
            keys(&[declared(
                5,
                object(r#"[{"@value":"2024-01-01T00:00:00Z","@type":"@json"},"2024-01-01T00:00:00Z"]"#),
                DATE_TIME
            )]),
            Some(vec![
                key_at(&[5], KeyedValue::Text("2024-01-01T00:00:00Z", TextKind::String)),
                key_at(&[5], KeyedValue::Instant(midnight()))
            ])
        );
    }

    #[test]
    fn each_element_is_keyed_at_its_own_path() {
        let one = BigDecimal::from(1);
        let keys = keys(&[element(0, 5, number("1")), element(1, 9, number("1"))]).expect("keyed");
        assert_eq!(keys, vec![key_at(&[5], KeyedValue::Number(&one)), key_at(&[5, 9], KeyedValue::Number(&one))]);
        assert_ne!(keys[0], keys[1]);
    }

    #[test]
    fn a_number_element_carries_the_key_of_its_value() {
        let one = BigDecimal::from(1);
        assert_eq!(keys(&[element(0, 5, number("1.00"))]), Some(vec![key_at(&[5], KeyedValue::Number(&one))]));
    }

    /// Annex C.6: a string declared as no time value is a String.
    #[test]
    fn a_plain_string_in_a_time_value_form_carries_its_string_key_alone() {
        assert_eq!(
            keys(&[element(0, 5, string("12:00:00.000Z"))]),
            Some(vec![key_at(&[5], KeyedValue::Text("12:00:00.000Z", TextKind::String))])
        );
    }

    #[test]
    fn a_time_element_carries_the_time_key_of_its_fixed_width_encoding() {
        let value = StoredValue::Time {
            time: "12:00:00.5Z".parse().expect("a Time"),
            datatype: None,
        };
        assert_eq!(
            keys(&[element(0, 5, value)]),
            Some(vec![key_at(&[5], KeyedValue::Text("12:00:00.500000Z", TextKind::Time))])
        );
    }

    #[test]
    fn a_date_element_carries_the_date_key_of_its_text() {
        let value = StoredValue::Date {
            date: "2024-01-01".parse().expect("a Date"),
            datatype: None,
        };
        assert_eq!(
            keys(&[element(0, 5, value)]),
            Some(vec![key_at(&[5], KeyedValue::Text("2024-01-01", TextKind::Date))])
        );
    }

    #[test]
    fn a_date_time_element_carries_its_instant_key() {
        let value = StoredValue::DateTime {
            instant: midnight(),
            datatype: None,
        };
        assert_eq!(keys(&[element(0, 5, value)]), Some(vec![key_at(&[5], KeyedValue::Instant(midnight()))]));
    }

    #[test]
    fn a_typed_date_time_member_of_an_array_carries_its_instant_key_and_a_plain_one_its_text() {
        let keys = keys(&[element(
            0,
            5,
            object(r#"[{"@value":"2024-01-01T00:00:00Z","@type":"https://uri.etsi.org/ngsi-ld/DateTime"},"2024-01-01T00:00:00Z"]"#),
        )])
        .expect("keyed");
        assert_eq!(
            keys,
            vec![
                key_at(&[5], KeyedValue::Instant(midnight())),
                key_at(&[5], KeyedValue::Text("2024-01-01T00:00:00Z", TextKind::String)),
            ]
        );
    }

    /// Clause 4.5.2: a `valueType` declares every primitive member of the
    /// value beside it, before a member's own `@type`.
    #[test]
    fn an_array_member_declared_a_number_by_the_value_type_carries_its_number_key() {
        let (four, seven) = (BigDecimal::from(4), BigDecimal::from(7));
        assert_eq!(
            keys(&[declared(5, object(r#"["4",{"@value":"7"}]"#), INTEGER)]),
            Some(vec![key_at(&[5], KeyedValue::Number(&four)), key_at(&[5], KeyedValue::Number(&seven))])
        );
    }

    #[test]
    fn an_array_member_typed_as_a_number_carries_its_number_key() {
        let four = BigDecimal::from(4);
        assert_eq!(
            keys(&[element(
                0,
                5,
                object(r#"[{"@value":"4","@type":"http://www.w3.org/2001/XMLSchema#integer"},"x"]"#)
            )]),
            Some(vec![
                key_at(&[5], KeyedValue::Number(&four)),
                key_at(&[5], KeyedValue::Text("x", TextKind::String))
            ])
        );
    }

    #[test]
    fn an_array_member_declared_a_time_value_by_the_value_type_carries_its_instant_key() {
        let next_day = Utc.with_ymd_and_hms(2024, 1, 2, 0, 0, 0).single().expect("a valid instant");
        assert_eq!(
            keys(&[declared(5, object(r#"["2024-01-01T00:00:00Z","2024-01-02T00:00:00Z"]"#), DATE_TIME)]),
            Some(vec![key_at(&[5], KeyedValue::Instant(midnight())), key_at(&[5], KeyedValue::Instant(next_day))])
        );
    }

    #[test]
    fn an_array_member_declared_a_boolean_by_the_value_type_carries_its_boolean_key() {
        assert_eq!(
            keys(&[declared(5, object(r#"["true","false"]"#), BOOLEAN)]),
            Some(vec![key_at(&[5], KeyedValue::Boolean(true)), key_at(&[5], KeyedValue::Boolean(false))])
        );
    }

    /// A `ListProperty` stores its items as an array whatever their number.
    #[test]
    fn a_list_property_item_declared_a_number_by_the_value_type_carries_its_number_key() {
        let four = BigDecimal::from(4);
        assert_eq!(
            keys(&[of_kind(AttributeKind::ListProperty, declared(5, object(r#"[{"@value":"4"}]"#), INTEGER))]),
            Some(vec![key_at(&[5], KeyedValue::Number(&four))])
        );
    }

    /// A Property of one structured value stores it as itself, so a value
    /// written as a one-member array holds no member of an array.
    #[test]
    fn a_property_of_one_structured_value_has_no_key_unless_it_is_a_json_literal() {
        assert_eq!(
            keys(&[element(0, 5, object(r#"[{"@value":"4","@type":"http://www.w3.org/2001/XMLSchema#integer"}]"#))]),
            None
        );
        assert_eq!(keys(&[element(0, 5, object(r#"{"@value":"x","@direction":"ltr"}"#))]), None);
        assert_eq!(keys(&[element(0, 5, object(r#"{"@list":[{"@value":1}]}"#))]), None);
    }

    /// A `JsonProperty`'s value is one JSON literal, which its `valueType`
    /// does not declare and which equals no scalar operand.
    #[test]
    fn a_json_property_has_no_key_whatever_its_value_type() {
        assert_eq!(
            keys(&[of_kind(
                AttributeKind::JsonProperty,
                declared(5, object(r#"[{"@value":"abc"},{"@value":4}]"#), INTEGER)
            )]),
            None
        );
    }

    /// Clause 4.5.2: only a Property's and a `ListProperty`'s `valueType`
    /// declares their members, so a term no number is keyed as a String under
    /// a `valueType` naming `xsd:integer`.
    #[test]
    fn a_vocab_property_value_type_declares_no_member() {
        assert_eq!(
            keys(&[of_kind(
                AttributeKind::VocabProperty,
                declared(5, object(r#"["https://example.org/v1","https://example.org/v2"]"#), INTEGER)
            )]),
            Some(vec![
                key_at(&[5], KeyedValue::Text("https://example.org/v1", TextKind::String)),
                key_at(&[5], KeyedValue::Text("https://example.org/v2", TextKind::String))
            ])
        );
    }

    #[test]
    fn a_value_type_key_no_resolved_type_names_is_refused() {
        let refusal = stored_tree_keys(AttributeNameKey::from(ATTRIBUTE), &[declared(5, object(r#"["4",5]"#), 99)], &names());
        assert!(matches!(refusal, Err(SubAttributeKeyError::ValueType { position: 1, key: 99 })), "{refusal:?}");
    }

    #[test]
    fn an_attribute_key_no_resolved_name_names_is_refused() {
        let refusal = stored_tree_keys(AttributeNameKey::from(ATTRIBUTE), &[element(0, 99, object(r#"["4",5]"#))], &names());
        assert!(matches!(refusal, Err(SubAttributeKeyError::Attribute { position: 1, key: 99 })), "{refusal:?}");
    }

    /// The stored value is read as the value of its family, so a refusal
    /// names the sub-attribute it was stored under.
    #[test]
    fn a_stored_value_its_family_does_not_hold_is_refused_naming_the_sub_attribute() {
        let refusal = stored_tree_keys(
            AttributeNameKey::from(ATTRIBUTE),
            &[of_kind(AttributeKind::Relationship, element(0, 5, object("[5]")))],
            &names(),
        );
        assert!(
            matches!(&refusal, Err(SubAttributeKeyError::Stored { attribute: refused, .. }) if *refused == attribute(5)),
            "{refusal:?}"
        );
    }

    #[test]
    fn a_language_map_carries_the_key_of_each_text() {
        let keys = keys(&[element(
            0,
            5,
            object(r#"[{"@value":"Hallo","@language":"de"},{"@value":"Hello","@language":"en"}]"#),
        )])
        .expect("keyed");
        assert_eq!(
            keys,
            vec![
                key_at(&[5], KeyedValue::Text("Hallo", TextKind::String)),
                key_at(&[5], KeyedValue::Text("Hello", TextKind::String)),
            ]
        );
    }

    #[test]
    fn a_relationship_object_is_keyed_as_a_uri() {
        let uri = StoredValue::Uri("urn:ngsi-ld:Device:1".parse().expect("a URI"));
        assert_eq!(
            keys(&[element(0, 5, uri)]),
            Some(vec![key_at(&[5], KeyedValue::Text("urn:ngsi-ld:Device:1", TextKind::Uri))])
        );
    }

    #[test]
    fn a_tree_of_geometries_and_structured_values_has_no_key() {
        let point = StoredValue::Geometry {
            form: sonic_rs::from_value::<Geometry>(&json!({"type": "Point", "coordinates": [13.5, 52.25]}))
                .expect("a point")
                .into_parts()
                .0,
            members: None,
        };
        assert_eq!(
            keys(&[element(0, 5, point), element(0, 6, object(r#"[{"https://example.com/k":[{"@value":1}]}]"#))]),
            None
        );
    }

    /// A structured value is stored as its expanded node object, whose `@type`
    /// is an array of type IRIs.
    #[test]
    fn an_element_holding_a_typed_node_object_has_no_key() {
        let node = r#"{"@id":"urn:ngsi-ld:N:1","@type":["https://example.org/T"],"https://example.org/a":[{"@value":"x"}]}"#;
        assert_eq!(keys(&[element(0, 5, object(node))]), None);
        assert_eq!(keys(&[declared(5, object(&format!("[{node},{node}]")), INTEGER)]), None);
    }

    /// The keys of a tree holding every structured family, written as
    /// PostgreSQL prints the stored `jsonb` (a space after each `:` and `,`,
    /// keys ordered by length) and with escaped strings.
    #[test]
    fn the_keys_of_every_structured_family_are_pinned() {
        let tree = [
            element(
                0,
                5,
                object(&escaped(
                    r#"[1, "a", "q\"uote", "caf~u00e9", {"@value": "x", "@language": "en"}, true, {"@value": 2.5}]"#,
                )),
            ),
            element(
                0,
                6,
                object(r#"[{"@value": "Hallo", "@language": "de"}, {"@value": "line\nbreak", "@language": "en"}]"#),
            ),
            of_kind(
                AttributeKind::ListProperty,
                declared(7, object(r#"[{"@value": "4"}, {"@value": "8"}]"#), INTEGER),
            ),
            of_kind(
                AttributeKind::VocabProperty,
                element(0, 8, object(r#"["https://example.org/v1", "https://example.org/v2"]"#)),
            ),
            of_kind(
                AttributeKind::ListRelationship,
                element(0, 9, object(r#"["urn:ngsi-ld:A:1", "urn:ngsi-ld:A:2"]"#)),
            ),
            element(1, 10, object(r#"{"@type": "@json", "@value": ["a", " ", 1, true, null]}"#)),
            element(
                0,
                11,
                object(r#"[{"@type": "https://uri.etsi.org/ngsi-ld/Date", "@value": "2024-01-01"}, "tab\tbed"]"#),
            ),
            declared(12, object(r#"["2024-01-01T00:00:00Z", {"@value": "2024-01-01T00:00:00Z"}]"#), DATE_TIME),
        ];
        // The last two keys are one: both read as the declared instant. The
        // first element holds an escaped quote and an escaped character, and
        // keys as the characters they name.
        assert_eq!(
            keys(&tree),
            Some(vec![
                8_957_010_725_744_374_232,
                -4_372_680_632_310_412_795,
                6_754_865_174_806_853_518,
                -6_604_328_503_461_504_582,
                -6_175_804_486_847_394_145,
                2_545_754_936_756_788_258,
                -2_598_419_683_882_780_401,
                -9_190_964_149_064_343_374,
                8_168_357_767_828_192_508,
                8_831_385_314_930_087_254,
                3_745_628_651_205_553_497,
                -6_520_538_605_160_557_821,
                -8_724_134_601_488_251_899,
                -5_850_796_654_694_629_266,
                -5_435_960_479_841_092_493,
                2_193_274_994_565_641_107,
                -3_194_796_795_577_353_953,
                -8_108_963_995_040_516_134,
                -6_316_645_780_726_734_505,
                3_720_505_535_387_038_332,
                3_454_180_714_188_634_549,
                6_439_292_193_932_226_635,
                6_439_292_193_932_226_635,
            ])
        );
    }

    /// A unicode escape of the basic plane, one spelled as a surrogate pair and
    /// an escaped quote key as the character each names.
    #[test]
    fn an_escape_keys_as_the_character_it_names() {
        for (escape, character) in [
            (r#"["caf~u00e9",1]"#, r#"["café",1]"#),
            (r#"["~ud834~udd1e",1]"#, r#"["𝄞",1]"#),
            (r#"["a~u0022b",1]"#, r#"["a\"b",1]"#),
        ] {
            let escaped_key = keys(&[element(0, 5, object(&escaped(escape)))]);
            assert!(escaped_key.is_some(), "{escape}");
            assert_eq!(escaped_key, keys(&[element(0, 5, object(character))]), "{escape}");
        }
    }

    #[test]
    fn an_instance_without_sub_attributes_has_no_key() {
        assert_eq!(keys(&[]), None);
    }

    #[test]
    fn an_element_whose_parent_does_not_precede_it_is_refused() {
        let refusal = stored_tree_keys(AttributeNameKey::from(ATTRIBUTE), &[element(1, 5, number("1"))], &names());
        assert!(matches!(refusal, Err(SubAttributeKeyError::Parent { position: 1, parent: 1 })), "{refusal:?}");
    }

    /// A written element is keyed from the value it was written from, as the
    /// stored text of that value is keyed once decoded.
    #[test]
    fn a_written_element_is_keyed_as_its_stored_value_is() {
        let text = r#"[1,"x",{"@value":"2024-01-01T00:00:00Z","@type":"https://uri.etsi.org/ngsi-ld/DateTime"}]"#;
        let structured = StructuredValue::from_stored(AttributeType::Property, &attribute(5), text).expect("a stored value");
        let written = element(0, 5, object(text));
        let mut tree = TreeKeys::of(AttributeNameKey::from(ATTRIBUTE));
        tree.push_written(WrittenElement {
            element: &written,
            structured: Some(&structured),
            value_type: None,
        })
        .expect("the element keys");
        assert_eq!(tree.into_literal().map(|literal| parsed(literal.as_str())), keys(&[written]));
    }

    #[test]
    fn a_written_structured_element_without_its_value_is_refused() {
        let written = element(0, 5, object("[1,2]"));
        let mut tree = TreeKeys::of(AttributeNameKey::from(ATTRIBUTE));
        let refusal = tree.push_written(WrittenElement {
            element: &written,
            structured: None,
            value_type: None,
        });
        assert!(matches!(refusal, Err(SubAttributeKeyError::Unformed { position: 1 })), "{refusal:?}");
    }
}
