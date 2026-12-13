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
        identifier_length::IDENTIFIER_BYTE_LIMIT,
        reference::{NgsiLdReference, NgsiLdReferenceError},
    };
    use iri_rs::IriBuf;

    #[test]
    fn an_entity_type_name_accepts_terms_prefixes_and_expanded_iris() {
        for raw in ["Building", "schema:Place", "https://example.com/Vehicle"] {
            pretty_assertions::assert_eq!(raw.parse::<EntityTypeName>().expect(raw).as_str(), raw);
        }
    }

    #[test]
    fn an_entity_type_name_rejects_empty_and_whitespace_bearing_input() {
        assert!("".parse::<EntityTypeName>().is_err());
        assert!("two words".parse::<EntityTypeName>().is_err());
    }

    #[test]
    fn a_reference_is_the_type_name_of_the_same_text() {
        for raw in ["xsd:decimal", "https://example.com/Vehicle", "Building"] {
            let reference: NgsiLdReference = raw.parse().expect(raw);
            pretty_assertions::assert_eq!(EntityTypeName::from(&reference), raw.parse::<EntityTypeName>().expect(raw));
        }
    }

    #[test]
    fn an_attribute_name_is_the_type_name_of_the_same_text() {
        for raw in ["ex:Store", "https://example.com/Vehicle", "Building"] {
            let name: AttributeName = raw.parse().expect(raw);
            pretty_assertions::assert_eq!(EntityTypeName::from(&name), raw.parse::<EntityTypeName>().expect(raw));
        }
    }

    name_length_tests!(EntityTypeName);
}
