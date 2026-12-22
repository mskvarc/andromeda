//! The datatypes a value has without declaring them, or whose values it is
//! one of as it stands.
//!
//! A JSON-LD literal always has a datatype: a JSON string that declares none is
//! an `xsd:string`, a JSON boolean an `xsd:boolean`, a JSON number an
//! `xsd:integer` or an `xsd:double` (JSON-LD 1.1 Processing Algorithms and API
//! section 8.2.2), a string with a language an `rdf:langString` and a JSON
//! literal an `rdf:JSON`. The value space of an XSD datatype derived from
//! another is a subset of it (XML Schema Definition Language 1.1 Part 2,
//! section 2.4.2.1), so an `xsd:token` is the `xsd:string` of its text, and
//! ETSI GS CIM 009 v1.9.1 clause 4.5.2 makes a number "equivalent to either an
//! integer or floating-point number", so every numeric datatype has one Number.
//!
//! Any other datatype is part of what the value is: RDF 1.1 Concepts section
//! 3.3 makes two literals one only when their datatype IRIs compare equal, so
//! `"x"` of a datatype of its own is another value than `"x"`.

use crate::datatype::declared_value::{BOOLEAN_DATATYPE, NUMERIC_DATATYPES};
use iri_rs::Iri;
use rdfx::{RDF_JSON, RDF_LANG_STRING};
use xsd_rs::{XSD_LANGUAGE, XSD_NAME, XSD_NC_NAME, XSD_NMTOKEN, XSD_NORMALIZED_STRING, XSD_STRING, XSD_TOKEN};

/// The IRI of `xsd:string` and of every datatype derived from it the broker
/// recognises.
const STRING_DATATYPES: [Iri<&'static str>; 7] = [XSD_STRING, XSD_NORMALIZED_STRING, XSD_TOKEN, XSD_LANGUAGE, XSD_NMTOKEN, XSD_NAME, XSD_NC_NAME];

/// The IRI of every datatype that adds nothing to the JSON value declared as
/// it.
///
/// A store that tells values apart by the datatype IRI it holds beside them,
/// rather than from the literals, leaves these out.
pub fn implied_datatypes() -> impl Iterator<Item = Iri<&'static str>> {
    STRING_DATATYPES
        .into_iter()
        .chain(NUMERIC_DATATYPES)
        .chain([BOOLEAN_DATATYPE, RDF_LANG_STRING, RDF_JSON])
}

#[cfg(test)]
mod tests {
    use crate::{
        datatype::{data_type::DataType, implied_datatype::implied_datatypes, recognised::RecognisedDatatype},
        reference::NgsiLdReference,
    };
    use pretty_assertions::assert_eq;

    fn implied(iri: &str) -> bool {
        implied_datatypes().any(|datatype| datatype.as_str() == iri)
    }

    #[test]
    fn the_datatype_a_json_value_has_without_declaring_it_is_implied() {
        for local in ["string", "token", "integer", "double", "unsignedByte", "boolean"] {
            assert!(implied(&format!("http://www.w3.org/2001/XMLSchema#{local}")), "{local}");
        }
        assert!(implied("http://www.w3.org/1999/02/22-rdf-syntax-ns#langString"));
        assert!(implied("http://www.w3.org/1999/02/22-rdf-syntax-ns#JSON"));
    }

    #[test]
    fn a_datatype_whose_values_are_no_json_values_is_not_implied() {
        for iri in [
            "http://www.w3.org/2001/XMLSchema#anyURI",
            "http://www.w3.org/2001/XMLSchema#duration",
            "http://www.w3.org/2001/XMLSchema#date",
            "https://uri.etsi.org/ngsi-ld/Date",
            "https://example.com/Colour",
        ] {
            assert!(!implied(iri), "{iri}");
        }
    }

    /// The broker recognises every implied datatype, and none of them makes a
    /// value a time value.
    #[test]
    fn every_implied_datatype_is_recognised_and_gives_a_json_data_type() {
        for iri in implied_datatypes() {
            let reference: NgsiLdReference = iri.as_str().parse().expect("a datatype IRI");
            let recognised = RecognisedDatatype::of(&reference).expect("an IRI").expect("a recognised datatype");
            let time_value = match DataType::of(recognised) {
                DataType::Time(_) => true,
                DataType::Number | DataType::Boolean | DataType::String => false,
            };
            assert_eq!(time_value, false, "{iri}");
        }
    }
}
