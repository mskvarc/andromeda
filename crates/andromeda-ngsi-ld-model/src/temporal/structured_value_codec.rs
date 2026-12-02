//! A structured value to and from the JSON a history row stores it as.
//!
//! The stored form of each family, and which form a family takes, belong to
//! the canonical codec of the entity model; a value converts one to one into
//! the form holding the same parts and back, so the model decides nothing
//! about the stored JSON.

use crate::temporal::structured_value::StructuredValue;
use andromeda_ngsi_ld_entity::codec::structured_value_codec::{StoredValueError, StructuredForm};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, attribute_type::AttributeType};
use serde_json::value::{RawValue, to_raw_value};
use std::borrow::Cow;

/// Written by hand because each variant maps to the form of another crate,
/// which no derive spells; every variant is borrowed as it is.
impl<'v> From<&'v StructuredValue> for StructuredForm<'v> {
    fn from(value: &'v StructuredValue) -> StructuredForm<'v> {
        match value {
            StructuredValue::Values(values) => StructuredForm::Values(Cow::Borrowed(values)),
            StructuredValue::Objects(targets) => StructuredForm::Objects(Cow::Borrowed(targets)),
            StructuredValue::Vocabs(terms) => StructuredForm::Vocabs(Cow::Borrowed(terms)),
            StructuredValue::LanguageMap(entries) => StructuredForm::LanguageMap(Cow::Borrowed(entries)),
            StructuredValue::Json(literal) => StructuredForm::Json(Cow::Borrowed(literal)),
            StructuredValue::List(items) => StructuredForm::List(Cow::Borrowed(items)),
            StructuredValue::ObjectList(targets) => StructuredForm::ObjectList(Cow::Borrowed(targets)),
        }
    }
}

/// Written by hand because each variant maps from the form of another crate,
/// which no derive spells. A form read from a row owns its parts, which move
/// into the value.
impl From<StructuredForm<'_>> for StructuredValue {
    fn from(form: StructuredForm<'_>) -> StructuredValue {
        match form {
            StructuredForm::Values(values) => StructuredValue::Values(values.into_owned()),
            StructuredForm::Objects(targets) => StructuredValue::Objects(targets.into_owned()),
            StructuredForm::Vocabs(terms) => StructuredValue::Vocabs(terms.into_owned()),
            StructuredForm::LanguageMap(entries) => StructuredValue::LanguageMap(entries.into_owned()),
            StructuredForm::Json(literal) => StructuredValue::Json(literal.into_owned()),
            StructuredForm::List(items) => StructuredValue::List(items.into_owned()),
            StructuredForm::ObjectList(targets) => StructuredValue::ObjectList(targets.into_owned()),
        }
    }
}

impl StructuredValue {
    /// The JSON a history row stores the value as.
    ///
    /// # Errors
    ///
    /// Returns the serializer's failure, which a value of the model never
    /// produces.
    pub fn to_stored_json(&self) -> Result<Box<RawValue>, serde_json::Error> {
        to_raw_value(&StructuredForm::from(self))
    }

    /// Read the structured value a row of `attribute`, recorded in `family`,
    /// stores as `json`.
    ///
    /// # Errors
    ///
    /// Returns [`StoredValueError`] when `json` is not the stored JSON of a
    /// value of `family`.
    pub fn from_stored(family: AttributeType, attribute: &AttributeName, json: &str) -> Result<StructuredValue, StoredValueError> {
        StructuredForm::from_stored(family, attribute, json).map(StructuredValue::from)
    }
}
