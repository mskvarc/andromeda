//! The name of an entity type (ETSI GS CIM 009 clause 5.2.4, `type` member).

use crate::{
    attribute_name::AttributeName,
    parsed_text::ParsedText,
    reference::{NgsiLdReference, NgsiLdReferenceError, validate_ngsi_ld_name},
};
use compact_str::CompactString;
use derive_more::{AsRef, Deref, Display, Into};
use serde::{Deserialize, Serialize};
use std::{borrow::Borrow, str::FromStr};

validated_ngsi_name! {
    /// Name of an entity type (clause 5.2.4).
    ///
    /// Compact payloads name types by term or compact IRI; expanded payloads
    /// name them by full IRI. Both are accepted, because both reach this type
    /// depending on which side of JSON-LD expansion the payload sits on. The
    /// grammar is the one every named NGSI-LD member shares, checked by
    /// [`validate_ngsi_ld_name`].
    EntityTypeName,
    derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, AsRef, Display, Deref, Into),
    as_ref(str),
    borrow_str
}

// Hand-written: no derive converts between two newtypes. Total, because a
// reference and an entity type name are checked against one grammar
// (`validate_ngsi_ld_name`), so the `@type` IRIs a store interns beside entity
// types (a literal's datatype, a `valueType`, an `objectType`) are type names.
impl From<&NgsiLdReference> for EntityTypeName {
    fn from(reference: &NgsiLdReference) -> EntityTypeName {
        EntityTypeName(CompactString::from(reference.as_str()))
    }
}

// Hand-written: no derive converts between two newtypes. Total, because an
// attribute name and an entity type name are checked against one grammar
// (`validate_ngsi_ld_name`), so the type guard of a `q` hop, which the clause
// 4.9 grammar reads as names, is a list of type names.
impl From<&AttributeName> for EntityTypeName {
    fn from(name: &AttributeName) -> EntityTypeName {
        EntityTypeName(CompactString::from(name.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        attribute_name::AttributeName,
        entity_type_name::EntityTypeName,
        identifier_length::{IDENTIFIER_BYTE_LIMIT, IdentifierTooLong},
        reference::{NgsiLdReference, NgsiLdReferenceError},
    };
    use iri_rs::IriBuf;

    #[test]
    fn a_term_a_prefixed_name_and_an_absolute_iri_are_entity_type_names_as_written() {
        for row in ["Building", "schema:Place", "https://example.com/Vehicle", "M\u{fc}nchen", "urn:ngsi-ld:Type"] {
            pretty_assertions::assert_eq!(
                row.parse::<EntityTypeName>().map(|name| name.as_str().to_owned()),
                Ok(row.to_owned()),
                "{row:?}"
            );
        }
    }

    #[test]
    fn an_empty_text_is_no_entity_type_name() {
        pretty_assertions::assert_eq!("".parse::<EntityTypeName>(), Err(NgsiLdReferenceError::Empty));
    }

    #[test]
    fn a_text_outside_the_name_grammar_is_no_entity_type_name() {
        for row in ["two words", "bad-name"] {
            pretty_assertions::assert_eq!(row.parse::<EntityTypeName>(), Err(NgsiLdReferenceError::Invalid), "{row:?}");
        }
    }

    #[test]
    fn a_reference_is_the_type_name_of_the_same_text() {
        for raw in ["xsd:decimal", "https://example.com/Vehicle", "Building"] {
            let reference: NgsiLdReference = raw.parse().expect(raw);
            pretty_assertions::assert_eq!(Ok(EntityTypeName::from(&reference)), raw.parse::<EntityTypeName>(), "{raw:?}");
        }
    }

    #[test]
    fn an_attribute_name_is_the_type_name_of_the_same_text() {
        for raw in ["ex:Store", "https://example.com/Vehicle", "Building"] {
            let name: AttributeName = raw.parse().expect(raw);
            pretty_assertions::assert_eq!(Ok(EntityTypeName::from(&name)), raw.parse::<EntityTypeName>(), "{raw:?}");
        }
    }

    name_length_tests!(EntityTypeName);
}
