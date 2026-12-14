//! The data type a recognised datatype gives a literal.
//!
//! ETSI GS CIM 009 v1.9.1 clause 4.9 compares a target only with an operand of
//! its own data type. A literal has one: a number, a Boolean, one of the three
//! clause 4.6.3 time values, or a String. An XSD numeric datatype gives a
//! number, `xsd:boolean` a Boolean, an NGSI-LD time datatype its time value,
//! and every other recognised datatype a String.

use crate::{datatype::recognised::RecognisedDatatype, time::value::TimeValueForm};
use xsd_rs::Datatype;

/// The data type of a literal, as clause 4.9 compares it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataType {
    /// A number.
    Number,
    /// A Boolean.
    Boolean,
    /// A clause 4.6.3 time value of one form.
    Time(TimeValueForm),
    /// A String.
    String,
}

impl DataType {
    /// The data type `datatype` gives a literal declared as it.
    #[must_use]
    pub const fn of(datatype: RecognisedDatatype) -> DataType {
        match datatype {
            RecognisedDatatype::Time(form) => DataType::Time(form),
            RecognisedDatatype::Xsd(xsd) => DataType::of_xsd(xsd),
            RecognisedDatatype::LangString | RecognisedDatatype::Json => DataType::String,
        }
    }

    /// The data type the XSD datatype `xsd` gives a literal: a number for
    /// `xsd:decimal`, every datatype derived from it, `xsd:float` and
    /// `xsd:double` (XML Schema Definition Language 1.1 Part 2, section 3.4).
    const fn of_xsd(xsd: Datatype) -> DataType {
        match xsd {
            Datatype::Decimal(_) | Datatype::Float | Datatype::Double => DataType::Number,
            Datatype::Boolean => DataType::Boolean,
            Datatype::String(_)
            | Datatype::Duration(_)
            | Datatype::DateTime(_)
            | Datatype::Time
            | Datatype::Date
            | Datatype::GYearMonth
            | Datatype::GYear
            | Datatype::GMonthDay
            | Datatype::GDay
            | Datatype::GMonth
            | Datatype::Base64Binary
            | Datatype::HexBinary
            | Datatype::AnyUri
            | Datatype::QName => DataType::String,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        datatype::{data_type::DataType, recognised::RecognisedDatatype},
        reference::NgsiLdReference,
        time::value::TimeValueForm,
    };

    fn data_type(iri: &str) -> DataType {
        let reference: NgsiLdReference = iri.parse().expect("a datatype IRI");
        DataType::of(RecognisedDatatype::of(&reference).expect("an IRI").expect("a recognised datatype"))
    }

    fn xsd(local: &str) -> DataType {
        data_type(&format!("http://www.w3.org/2001/XMLSchema#{local}"))
    }

    #[test]
    fn every_xsd_numeric_datatype_gives_a_number() {
        for local in ["decimal", "integer", "long", "unsignedByte", "float", "double"] {
            pretty_assertions::assert_eq!(xsd(local), DataType::Number, "{local}");
        }
    }

    #[test]
    fn xsd_boolean_gives_a_boolean() {
        pretty_assertions::assert_eq!(xsd("boolean"), DataType::Boolean);
    }

    #[test]
    fn an_ngsi_ld_time_datatype_gives_its_time_value() {
        for form in [TimeValueForm::DateTime, TimeValueForm::Date, TimeValueForm::Time] {
            pretty_assertions::assert_eq!(data_type(form.iri().as_str()), DataType::Time(form), "{form:?}");
        }
    }

    /// The XSD date and time datatypes have their own lexical spaces, so a
    /// literal declared as one is no NGSI-LD time value.
    #[test]
    fn every_other_recognised_datatype_gives_a_string() {
        for local in ["string", "anyURI", "date", "dateTime", "time", "duration", "token"] {
            pretty_assertions::assert_eq!(xsd(local), DataType::String, "{local}");
        }
        pretty_assertions::assert_eq!(data_type("http://www.w3.org/1999/02/22-rdf-syntax-ns#langString"), DataType::String);
        pretty_assertions::assert_eq!(data_type("http://www.w3.org/1999/02/22-rdf-syntax-ns#JSON"), DataType::String);
    }
}
