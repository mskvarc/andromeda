//! The name under which an attribute is keyed inside an entity.

use crate::{
    attribute_iri::AttributeIri,
    parsed_text::ParsedText,
    reference::{NgsiLdReference, NgsiLdReferenceError, validate_ngsi_ld_name},
};
use andromeda_ngsi_ld_vocabulary::expanded::properties;
use compact_str::CompactString;
use derive_more::{AsRef, Deref, Display, Into};
use serde::{Deserialize, Serialize};
use std::{borrow::Borrow, str::FromStr};

validated_ngsi_name! {
    /// Name under which an attribute is keyed in an entity or in another
    /// attribute's sub-attribute map (ETSI GS CIM 009 clause 5.2.4).
    ///
    /// Compact payloads key attributes by term or compact IRI; expanded payloads
    /// key them by full IRI. Both are accepted, because both reach this type
    /// depending on which side of JSON-LD expansion the payload sits on. The
    /// grammar is exactly the one [`NgsiLdReference`] uses, checked by
    /// [`validate_ngsi_ld_name`].
    ///
    /// [`NgsiLdReference`]: crate::reference::NgsiLdReference
    AttributeName,
    derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, AsRef, Display, Deref, Into),
    as_ref(str),
    borrow_str
}

impl AttributeName {
    /// Whether this is the expanded name of the Scope, under which a Temporal
    /// Evolution keys its reified Scope history (clause 4.18). The compact
    /// `scope` is another name.
    #[must_use]
    pub fn is_scope(&self) -> bool {
        self.as_str() == properties::SCOPE.as_str()
    }
}

// Hand-written: no derive converts between two newtypes. Total, because an
// attribute name and a reference are checked against one grammar
// (`validate_ngsi_ld_name`), so a reference naming a `GeoProperty` names the
// attribute that keys it.
impl From<&NgsiLdReference> for AttributeName {
    fn from(reference: &NgsiLdReference) -> AttributeName {
        AttributeName(CompactString::from(reference.as_str()))
    }
}

// Hand-written: no derive converts between two newtypes. Total, because an
// expanded attribute name is an absolute IRI within the identifier bound, which
// `validate_ngsi_ld_name` accepts.
impl From<AttributeIri> for AttributeName {
    fn from(iri: AttributeIri) -> AttributeName {
        AttributeName(CompactString::from(iri.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        attribute_iri::AttributeIri,
        attribute_name::AttributeName,
        identifier_length::{IDENTIFIER_BYTE_LIMIT, IdentifierTooLong},
        reference::{NgsiLdReference, NgsiLdReferenceError},
    };
    use indexmap::IndexMap;
    use iri_rs::IriBuf;
    use sonic_rs::error::Category;

    #[test]
    fn a_term_a_prefixed_name_and_an_absolute_iri_are_attribute_names_as_written() {
        for row in [
            "temperature",
            "ngsild:speed",
            "https://uri.etsi.org/ngsi-ld/default-context/speed",
            "M\u{fc}nchen",
        ] {
            pretty_assertions::assert_eq!(row.parse::<AttributeName>().map(|name| name.as_str().to_owned()), Ok(row.to_owned()), "{row:?}");
        }
    }

    #[test]
    fn only_the_expanded_name_of_the_scope_is_the_scope() {
        for (row, scope) in [
            ("https://uri.etsi.org/ngsi-ld/scope", true),
            ("https://uri.etsi.org/ngsi-ld/default-context/scope", false),
            ("scope", false),
        ] {
            pretty_assertions::assert_eq!(row.parse::<AttributeName>().map(|name| name.is_scope()), Ok(scope), "{row:?}");
        }
    }

    #[test]
    fn a_text_outside_the_name_grammar_is_no_attribute_name() {
        for (row, refused) in [
            ("", NgsiLdReferenceError::Empty),
            ("bad name", NgsiLdReferenceError::Invalid),
            ("9lives", NgsiLdReferenceError::Invalid),
            ("a-b", NgsiLdReferenceError::Invalid),
        ] {
            pretty_assertions::assert_eq!(row.parse::<AttributeName>(), Err(refused), "{row:?}");
        }
    }

    #[test]
    fn an_attribute_name_is_a_json_object_key_spelled_as_written() {
        let mut map: IndexMap<AttributeName, u8> = IndexMap::new();
        map.insert("temperature".parse().expect("name"), 25);
        pretty_assertions::assert_eq!(sonic_rs::to_string(&map).expect("serialises"), r#"{"temperature":25}"#);
        let decoded: IndexMap<AttributeName, u8> = sonic_rs::from_str(r#"{"temperature":25}"#).expect("deserialises");
        pretty_assertions::assert_eq!(decoded.get("temperature"), Some(&25));
    }

    #[test]
    fn a_json_object_key_outside_the_name_grammar_is_refused() {
        let refused = sonic_rs::from_str::<IndexMap<AttributeName, u8>>(r#"{"bad name": 1}"#).expect_err("no attribute name");
        pretty_assertions::assert_eq!(refused.classify(), Category::TypeUnmatched);
    }

    #[test]
    fn an_expanded_attribute_iri_is_the_attribute_name_of_the_same_text() {
        let iri: AttributeIri = "https://example.com/speed".parse().expect("an absolute IRI");
        let name = AttributeName::from(iri);
        pretty_assertions::assert_eq!(name, "https://example.com/speed".parse::<AttributeName>().expect("an attribute name"));
    }

    #[test]
    fn a_reference_is_the_attribute_name_of_the_same_text() {
        for raw in ["xsd:decimal", "https://example.com/speed", "speed"] {
            let reference: NgsiLdReference = raw.parse().expect(raw);
            pretty_assertions::assert_eq!(Ok(AttributeName::from(&reference)), raw.parse::<AttributeName>(), "{raw:?}");
        }
    }

    name_length_tests!(AttributeName);
}
