//! The NGSI-LD value family (ETSI GS CIM 009 clause 4.6.3).

use crate::formed_string::FormedString;
use andromeda_json_literal::{JsonLiteral, admission::JsonLiteralError};
use andromeda_ngsi_ld_representation::{
    compact_node::CompactNode,
    string_literal::{StringForm, StringLiteral, string_literal},
};
use andromeda_ngsi_ld_vocabulary::ngsi_ld_null::{NULL_URI, is_ngsi_ld_null};
use derive_more::From;
use serde::Serialize;

/// NGSI-LD value family from clause 4.6.3.
///
/// Clause 4.6.4 requires that "implementations shall preserve the
/// representation of the content of the values provided by the context
/// information providers and return the original content when replying to
/// context consumption requests", so this type is the client's own document and
/// carries the value as the JSON it was written as: admitted text, its members
/// in written order, which expansion reads in place.
///
/// A value shaped as a `GeoJSON` geometry is JSON like any other. Clause 5.2.5
/// admits "any JSON value" for a Property, and the clause 4.7.1 geometry rules
/// bind a `GeoProperty` only; a value is read as one only where no `type` is
/// stated (clauses 4.5.2.3 and 4.7.3), which the concise reading decides before
/// a Property value is read.
///
/// What a value *is* under clause 4.6.3 is a separate question from how it is
/// written, and it is decided once, in the lexicon, where the write projection
/// and the clause 4.9 operand parser both read it. No string is sniffed into a
/// typed variant here for that reason: every such type canonicalises through
/// `Display`, so recognising one would rewrite the spelling the client wrote
/// (`URN:NGSI-LD:Building:001`, `2024-01-01T01:00:00+01:00`), which clause
/// 4.6.4 forbids.
#[derive(Debug, Clone, PartialEq, Serialize, From)]
#[serde(transparent)]
pub struct NgsiLdValue(JsonLiteral);

impl NgsiLdValue {
    /// The value a compact node is: the JSON value as written.
    ///
    /// # Errors
    ///
    /// Refuses JSON no literal admits.
    pub fn from_node<'n, N: CompactNode<'n>>(node: N) -> Result<NgsiLdValue, JsonLiteralError> {
        node.literal().map(NgsiLdValue)
    }

    /// The value a compact node written as a Property's `value`, or as an
    /// element of a `valueList`, holds: the JSON value as written, but for the
    /// NGSI-LD Null written as a value object, which is held as
    /// `{"@value": "urn:ngsi-ld:null"}` whatever alias of `@value`, and
    /// whatever language or direction, it was written with.
    ///
    /// Neither term has a type mapping, so a value object under it expands to
    /// the untagged Null (JSON-LD 1.1 section 4.1.6 and API section 6.3.2);
    /// the Null is no value (clause 5.5.4), so its spelling carries nothing
    /// clause 4.6.4 preserves, and the keyword spelling keeps it the Null to
    /// whoever reads the held value without the aliases it was read through.
    ///
    /// # Errors
    ///
    /// As [`NgsiLdValue::from_node`].
    pub fn of_value_member<'n, N: CompactNode<'n>>(node: N) -> Result<NgsiLdValue, JsonLiteralError> {
        let literal = node.literal()?;
        let text = literal.text();
        // A value object holding the Null spells its text, plainly or
        // escaped, so a value whose text holds neither the Null's nor an
        // escape is no such object and is not walked a second time.
        if (text.contains(NULL_URI.as_str()) || text.contains('\\')) && is_value_object_null(node) {
            return JsonLiteral::admit_value(&FormedString::new(NULL_URI.as_str(), StringForm::ValueObject)).map(NgsiLdValue);
        }
        Ok(NgsiLdValue(literal))
    }

    /// The value as the JSON literal it was written as.
    #[must_use]
    pub const fn literal(&self) -> &JsonLiteral {
        &self.0
    }
}

/// Whether `node` is a value object holding the NGSI-LD Null, read under the
/// keywords its context aliases.
fn is_value_object_null<'n, N: CompactNode<'n>>(node: N) -> bool {
    matches!(
        string_literal(node),
        Ok(Some(StringLiteral { text, form: StringForm::ValueObject })) if is_ngsi_ld_null(&text)
    )
}

#[cfg(test)]
mod tests;
