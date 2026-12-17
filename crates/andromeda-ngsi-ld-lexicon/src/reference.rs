//! The NGSI-LD compacted-name grammar and the reference type built on it.

use crate::{entity_type_name::EntityTypeName, identifier_length::IdentifierTooLong, name::grammar::Name, parsed_text::ParsedText};
use compact_str::CompactString;
use derive_more::{AsRef, Deref, Display, Into};
use iri_rs::{Iri, IriBuf};
use serde::{Deserialize, Serialize};
use std::str::FromStr;
use thiserror::Error;

/// Error returned when a compacted NGSI-LD reference string is invalid.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum NgsiLdReferenceError {
    /// The value was empty.
    #[error("a name must not be empty")]
    Empty,
    /// The value is longer than a name may be.
    #[error(transparent)]
    TooLong(#[from] IdentifierTooLong),
    /// The reference did not match any supported NGSI-LD compacted or expanded form.
    #[error("a name must be a term, a compact IRI or an absolute IRI")]
    Invalid,
    /// An expanded name that is not an absolute IRI.
    #[error("an expanded name must be an absolute IRI")]
    NotAbsolute,
}

/// Validate a value against the NGSI-LD compacted-name grammar (clause 4.6.2).
///
/// An accepted value is an absolute IRI (every URI is one), a JSON-LD term
/// (short name), or a compact IRI `prefix:suffix` whose prefix is itself a
/// term. This is the one
/// grammar every named NGSI-LD member shares, so both [`NgsiLdReference`] and
/// the attribute-name type validate through it rather than restating it.
///
/// # Errors
///
/// Returns [`NgsiLdReferenceError::Empty`] for an empty value,
/// [`NgsiLdReferenceError::TooLong`] for one longer than
/// [`IDENTIFIER_BYTE_LIMIT`], and [`NgsiLdReferenceError::Invalid`] when no
/// accepted form matches. The length is checked before the grammar, because the
/// IRI grammar admits a name of any length that the store would then refuse.
///
/// [`IDENTIFIER_BYTE_LIMIT`]: crate::identifier_length::IDENTIFIER_BYTE_LIMIT
pub fn validate_ngsi_ld_name(value: &str) -> Result<(), NgsiLdReferenceError> {
    if value.is_empty() {
        return Err(NgsiLdReferenceError::Empty);
    }
    IdentifierTooLong::check(value)?;
    // The three forms, a compact IRI, a clause 4.6.2 name and an absolute IRI,
    // are alternatives tried cheapest first: the first two are a grammar match
    // on the borrowed text, and they already accept every absolute IRI whose
    // scheme is a term (the expanded attribute names a stored payload is keyed
    // by) before the IRI parser, which builds a parsed value, is consulted.
    if is_compact_iri(value) || Name::new(value).is_ok() || IriBuf::from_str(value).is_ok() {
        return Ok(());
    }
    Err(NgsiLdReferenceError::Invalid)
}

/// Whether a value is a compact IRI `prefix:suffix` whose prefix is a term and
/// whose suffix is present and holds no whitespace.
fn is_compact_iri(value: &str) -> bool {
    value
        .split_once(':')
        .is_some_and(|(prefix, suffix)| Name::new(prefix).is_ok() && !suffix.is_empty() && !suffix.chars().any(char::is_whitespace))
}

validated_ngsi_name! {
    /// NGSI-LD reference value used by `vocab`, `valueType`, and `objectType`
    /// members.
    ///
    /// The compact wire form can be a short name, a compact IRI, or an expanded
    /// IRI/URI.
    NgsiLdReference,
    derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Display, AsRef, Deref, Into),
    as_ref(str, CompactString)
}

impl NgsiLdReference {
    /// The reference of a vocabulary IRI: a datatype or term the broker names
    /// itself. The grammar is checked at compile time by `iri!`, and an absolute
    /// IRI is one of the reference forms; the caller passing a literal it wrote
    /// is the guarantor that it is within the identifier bound.
    #[must_use]
    pub fn from_static(iri: Iri<&'static str>) -> NgsiLdReference {
        NgsiLdReference(CompactString::const_new(iri.into_inner()))
    }

    /// The reference an expanded `vocab`, `valueType` or `objectType` names.
    /// Each is "type coerced to a URI based on the supplied @context" (Tables
    /// 5.2.35-1, 5.2.5-1 and 5.2.6-1), so an expanded one is an absolute IRI
    /// (IETF RFC 3987), read by the one rule a write and a stored document
    /// share.
    ///
    /// # Errors
    ///
    /// Returns [`NgsiLdReferenceError::NotAbsolute`] for a text that is no
    /// absolute IRI, and the name grammar's refusal of one no reference is.
    pub fn expanded(text: &str) -> Result<NgsiLdReference, NgsiLdReferenceError> {
        Iri::parse(text).map_err(|_| NgsiLdReferenceError::NotAbsolute)?;
        text.parse()
    }
}

// Hand-written: no derive converts between two newtypes. Total, because an
// entity type name and a reference are checked against one grammar
// (`validate_ngsi_ld_name`), so an IRI a store interns as a type name reads
// back as the reference it was interned from.
impl From<&EntityTypeName> for NgsiLdReference {
    fn from(name: &EntityTypeName) -> NgsiLdReference {
        NgsiLdReference(CompactString::from(name.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        entity_type_name::EntityTypeName,
        identifier_length::{IDENTIFIER_BYTE_LIMIT, IdentifierTooLong},
        reference::{NgsiLdReference, NgsiLdReferenceError},
    };
    use iri_rs::IriBuf;

    /// `ngsi-ld:speed` is admitted by the IRI arm alone; `my_ns:thing-1` and
    /// `urn:x:{` by the compact arm alone, since `my_ns` is no URI scheme,
    /// `thing-1` no clause 4.6.2 name and `{` no IRI character.
    #[test]
    fn every_form_of_a_name_is_a_reference_as_written() {
        for row in [
            "Temperature",
            "schema:Vehicle",
            "https://example.com/Vehicle",
            "xsd:decimal",
            "urn:ngsi-ld:Vehicle:1",
            "ngsi-ld:speed",
            "my_ns:thing-1",
            "urn:x:{",
        ] {
            pretty_assertions::assert_eq!(row.parse::<NgsiLdReference>().map(String::from), Ok(row.to_owned()), "{row:?}");
        }
    }

    #[test]
    fn an_empty_text_is_no_reference() {
        pretty_assertions::assert_eq!("".parse::<NgsiLdReference>(), Err(NgsiLdReferenceError::Empty));
    }

    #[test]
    fn a_text_no_form_of_a_name_admits_is_an_invalid_reference() {
        for row in ["bad ref", "schema:Ve hicle", "ex:a b", "1x:y", "my_ns:", "a b:c"] {
            pretty_assertions::assert_eq!(row.parse::<NgsiLdReference>(), Err(NgsiLdReferenceError::Invalid), "{row:?}");
        }
    }

    #[test]
    fn a_type_name_is_the_reference_of_the_same_text() {
        for raw in ["xsd:decimal", "https://example.com/Vehicle", "Building"] {
            let name: EntityTypeName = raw.parse().expect(raw);
            pretty_assertions::assert_eq!(NgsiLdReference::from(&name), raw.parse::<NgsiLdReference>().expect(raw));
        }
    }

    #[test]
    fn an_expanded_reference_is_an_absolute_iri() {
        pretty_assertions::assert_eq!(
            NgsiLdReference::expanded("https://example.com/Vehicle").map(String::from),
            Ok("https://example.com/Vehicle".to_owned())
        );
        pretty_assertions::assert_eq!(NgsiLdReference::expanded("Integer"), Err(NgsiLdReferenceError::NotAbsolute));
        pretty_assertions::assert_eq!(NgsiLdReference::expanded(""), Err(NgsiLdReferenceError::NotAbsolute));
        let prefix = "https://example.com/";
        let long = format!("{prefix}{}", "a".repeat(IDENTIFIER_BYTE_LIMIT + 1 - prefix.len()));
        pretty_assertions::assert_eq!(
            NgsiLdReference::expanded(&long),
            Err(NgsiLdReferenceError::TooLong(IdentifierTooLong { length: 1025 }))
        );
    }

    name_length_tests!(NgsiLdReference);
}
