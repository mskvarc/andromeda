//! The equality keys of the values one sub-attribute element holds, by the
//! stored form of its family (clause 4.9).
//!
//! A structured value keys what its family's stored form writes as a member:
//! a Property of several values and a `ListProperty` each scalar member, a
//! string read under the element's `valueType` and its own datatype, a JSON
//! literal member as the scalar it is; a Property of one structured value
//! nothing unless it is a JSON literal, which keys the scalar it holds or each
//! scalar of the array it holds; a Relationship, a `ListRelationship` and a
//! `VocabProperty` each target or term, and a `LanguageProperty` each text, as
//! a String.

use crate::{stored_value::StoredValue, sub_attribute_keys::SubAttributeKeyError};
use andromeda_json_literal::{
    JsonLiteral,
    held_scalars::{HeldScalar, HeldScalarError},
};
use andromeda_ngsi_ld_entity::{
    codec::structured_value_codec::StructuredForm,
    expanded_value::ExpandedValue,
    literal::{Literal, LiteralValue},
    value_mode::{Fragment, FragmentText},
};
use andromeda_ngsi_ld_lexicon::{
    datatype::{declaration::LiteralDeclaration, declared_value::DeclaredValue, recognised::DatatypeError},
    reference::NgsiLdReference,
    time::value::TimeValue,
};
use andromeda_ngsi_ld_number::declared_number::DeclaredNumber;
use andromeda_ngsi_ld_vocabulary::ngsi_ld_null::NULL_URI;
use andromeda_postgresql_stored_values::sub_attribute_key::{
    key::{KeyedValue, SubAttributeKey, TextKind},
    path_hash::PathHash,
};

/// The keys of the values of one element, at its name path.
pub(crate) struct ElementKeys<'k> {
    /// The element's name path.
    path: PathHash,
    /// The tree's keys, which the element's are pushed onto.
    keys: &'k mut Vec<SubAttributeKey>,
}

impl<'k> ElementKeys<'k> {
    /// The keys of an element at `path`, pushed onto `keys`.
    pub(crate) const fn at(path: PathHash, keys: &'k mut Vec<SubAttributeKey>) -> ElementKeys<'k> {
        ElementKeys { path, keys }
    }

    /// Push the key of `value`.
    fn push(&mut self, value: KeyedValue<'_>) {
        self.keys.push(SubAttributeKey::of(self.path, value));
    }

    /// Push the key of `text` as a String.
    fn string(&mut self, text: &str) {
        self.push(KeyedValue::Text(text, TextKind::String));
    }

    /// Push the key of the value one typed column holds.
    pub(crate) fn column(&mut self, value: &StoredValue) {
        match value {
            StoredValue::Number { number, .. }
            | StoredValue::DeclaredNumber {
                number: DeclaredNumber::Finite(number),
                ..
            } => self.push(KeyedValue::Number(number.decimal())),
            StoredValue::String { text, .. } => self.push(KeyedValue::Text(text, TextKind::String)),
            StoredValue::Boolean { flag, .. } | StoredValue::DeclaredBoolean { flag, .. } => self.push(KeyedValue::Boolean(*flag)),
            StoredValue::DateTime { instant, .. } => self.push(KeyedValue::Instant(*instant)),
            StoredValue::Date { date, .. } => self.push(KeyedValue::Text(&date.to_string(), TextKind::Date)),
            StoredValue::Time { time, .. } => self.push(KeyedValue::Text(&time.to_string(), TextKind::Time)),
            StoredValue::Uri(uri) => self.push(KeyedValue::Text(uri.as_str(), TextKind::Uri)),
            StoredValue::Object(_)
            | StoredValue::Geometry { .. }
            | StoredValue::Proof(_)
            | StoredValue::DeclaredNumber {
                number: DeclaredNumber::NonFinite(_),
                ..
            } => {}
        }
    }

    /// Push the keys of the members `form` writes, read under `declaration`.
    pub(crate) fn form(&mut self, form: &StructuredForm<'_>, declaration: Option<&NgsiLdReference>) -> Result<(), SubAttributeKeyError> {
        match form {
            StructuredForm::Values(values) => match values.as_ref() {
                [ExpandedValue::Json(literal)] => self.literal(literal)?,
                [ExpandedValue::Literal(_) | ExpandedValue::Node(_) | ExpandedValue::List(_)] => {}
                several => {
                    for value in several {
                        self.member(value, declaration)?;
                    }
                }
            },
            StructuredForm::List(items) => {
                for item in items.iter() {
                    self.member(item, declaration)?;
                }
            }
            StructuredForm::Objects(targets) => targets.as_slice().iter().for_each(|target| self.string(target.as_str())),
            StructuredForm::Vocabs(terms) => terms.as_slice().iter().for_each(|term| self.string(term.as_str())),
            StructuredForm::ObjectList(targets) => targets.iter().for_each(|target| self.string(target.as_str())),
            StructuredForm::LanguageMap(entries) => entries.entries().iter().for_each(|entry| match entry.text() {
                FragmentText::Text(text) => self.string(text.as_str()),
                FragmentText::Remove => self.string(NULL_URI.as_str()),
            }),
            StructuredForm::Json(_) => {}
        }
        Ok(())
    }

    /// Push the key of the member `value` of an array, read under
    /// `declaration`.
    fn member(&mut self, value: &ExpandedValue<Fragment>, declaration: Option<&NgsiLdReference>) -> Result<(), SubAttributeKeyError> {
        match value {
            ExpandedValue::Literal(literal) => self.literal_member(literal, declaration)?,
            ExpandedValue::Json(literal) => {
                if let Some(scalar) = literal.scalar()? {
                    self.held(&scalar);
                }
            }
            ExpandedValue::Node(_) | ExpandedValue::List(_) => {}
        }
        Ok(())
    }

    /// Push the key of the literal member `literal`, read under
    /// `declaration`.
    fn literal_member(&mut self, literal: &Literal, declaration: Option<&NgsiLdReference>) -> Result<(), DatatypeError> {
        match literal.value() {
            LiteralValue::Number(number) => self.push(KeyedValue::Number(number.decimal())),
            LiteralValue::Boolean(flag) => self.push(KeyedValue::Boolean(*flag)),
            LiteralValue::String(text) => self.declared_string(literal, text.as_str(), declaration)?,
        }
        Ok(())
    }

    /// Push the key of `text`, the string of `literal`, as the value its own
    /// datatype and `declaration` declare it.
    fn declared_string(&mut self, literal: &Literal, text: &str, declaration: Option<&NgsiLdReference>) -> Result<(), DatatypeError> {
        match DeclaredValue::of(LiteralDeclaration::new(literal.datatype(), declaration), literal.value().primitive()).transpose()? {
            None => self.string(text),
            Some(DeclaredValue::Time(TimeValue::DateTime(instant))) => self.push(KeyedValue::Instant(instant.get())),
            Some(DeclaredValue::Time(TimeValue::Date(date))) => self.push(KeyedValue::Text(&date.to_string(), TextKind::Date)),
            Some(DeclaredValue::Time(TimeValue::Time(time))) => self.push(KeyedValue::Text(&time.to_string(), TextKind::Time)),
            Some(DeclaredValue::Number {
                number: DeclaredNumber::Finite(number),
                ..
            }) => self.push(KeyedValue::Number(number.decimal())),
            Some(DeclaredValue::Number {
                number: DeclaredNumber::NonFinite(_),
                ..
            }) => {}
            Some(DeclaredValue::Boolean(flag)) => self.push(KeyedValue::Boolean(flag)),
        }
        Ok(())
    }

    /// Push the keys of the scalars the JSON literal `literal` holds.
    fn literal(&mut self, literal: &JsonLiteral) -> Result<(), HeldScalarError> {
        for scalar in literal.held_scalars()? {
            self.held(&scalar);
        }
        Ok(())
    }

    /// Push the key of the scalar `scalar` a JSON literal holds.
    fn held(&mut self, scalar: &HeldScalar<'_>) {
        match scalar {
            HeldScalar::Number(number) => self.push(KeyedValue::Number(number.decimal())),
            HeldScalar::String(text) => self.string(text),
            HeldScalar::Boolean(flag) => self.push(KeyedValue::Boolean(*flag)),
        }
    }
}
