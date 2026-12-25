//! The recognised datatypes, and the check a literal declared as one is held to.
//!
//! The NGSI-LD `DateTime`, `Date` and `Time` are read by the clause 4.6.3
//! readers of [`crate::time`]. An XSD datatype is read by its XSD 1.1 lexical
//! space. `xsd:dateTime`, `xsd:date` and `xsd:time` are XSD datatypes with
//! their own, wider lexical spaces (a zone offset, a fraction to the nanosecond): the
//! NGSI-LD core context names `ngsi-ld:DateTime`, `ngsi-ld:Date` and
//! `ngsi-ld:Time` and maps none of them to XSD, so a literal declared as one
//! of those XSD datatypes is held to XSD and is no NGSI-LD time value.

use crate::{
    datatype::primitive_literal::PrimitiveLiteral,
    reference::NgsiLdReference,
    time::value::{TimeValueError, TimeValueForm},
};
use andromeda_ngsi_ld_number::JsonNumberError;
use iri_rs::Iri;
use rdfx::{RDF_JSON, RDF_LANG_STRING};
use strum::IntoEnumIterator;
use thiserror::Error;
use xsd_rs::{
    Datatype,
    NCNameDatatype,
    NameDatatype,
    NormalizedStringDatatype,
    StringDatatype,
    TokenDatatype,
    XSD_ANY_URI,
    XSD_BASE64_BINARY,
    XSD_BOOLEAN,
    XSD_BYTE,
    XSD_DATE,
    XSD_DATE_TIME,
    XSD_DATE_TIME_STAMP,
    XSD_DAY_TIME_DURATION,
    XSD_DECIMAL,
    XSD_DOUBLE,
    XSD_DURATION,
    XSD_FLOAT,
    XSD_G_DAY,
    XSD_G_MONTH,
    XSD_G_MONTH_DAY,
    XSD_G_YEAR,
    XSD_G_YEAR_MONTH,
    XSD_HEX_BINARY,
    XSD_INT,
    XSD_INTEGER,
    XSD_LANGUAGE,
    XSD_LONG,
    XSD_NAME,
    XSD_NC_NAME,
    XSD_NEGATIVE_INTEGER,
    XSD_NMTOKEN,
    XSD_NON_NEGATIVE_INTEGER,
    XSD_NON_POSITIVE_INTEGER,
    XSD_NORMALIZED_STRING,
    XSD_POSITIVE_INTEGER,
    XSD_SHORT,
    XSD_STRING,
    XSD_TIME,
    XSD_TOKEN,
    XSD_UNSIGNED_BYTE,
    XSD_UNSIGNED_INT,
    XSD_UNSIGNED_LONG,
    XSD_UNSIGNED_SHORT,
    XSD_YEAR_MONTH_DURATION,
};

/// The IRI of every XSD datatype the broker recognises: the XSD 1.1 built-in
/// datatypes RDF 1.1 Concepts section 5.1 lists as compatible.
pub const RECOGNISED_XSD_DATATYPES: [Iri<&'static str>; 39] = [
    XSD_STRING,
    XSD_BOOLEAN,
    XSD_DECIMAL,
    XSD_INTEGER,
    XSD_DOUBLE,
    XSD_FLOAT,
    XSD_DATE,
    XSD_TIME,
    XSD_DATE_TIME,
    XSD_DATE_TIME_STAMP,
    XSD_G_YEAR,
    XSD_G_MONTH,
    XSD_G_DAY,
    XSD_G_YEAR_MONTH,
    XSD_G_MONTH_DAY,
    XSD_DURATION,
    XSD_YEAR_MONTH_DURATION,
    XSD_DAY_TIME_DURATION,
    XSD_BYTE,
    XSD_SHORT,
    XSD_INT,
    XSD_LONG,
    XSD_UNSIGNED_BYTE,
    XSD_UNSIGNED_SHORT,
    XSD_UNSIGNED_INT,
    XSD_UNSIGNED_LONG,
    XSD_POSITIVE_INTEGER,
    XSD_NON_NEGATIVE_INTEGER,
    XSD_NEGATIVE_INTEGER,
    XSD_NON_POSITIVE_INTEGER,
    XSD_HEX_BINARY,
    XSD_BASE64_BINARY,
    XSD_ANY_URI,
    XSD_LANGUAGE,
    XSD_NORMALIZED_STRING,
    XSD_TOKEN,
    XSD_NMTOKEN,
    XSD_NAME,
    XSD_NC_NAME,
];

/// The IRI of every datatype the broker recognises: the three NGSI-LD time
/// value data types, the recognised XSD datatypes, `rdf:langString` and
/// `rdf:JSON`.
///
/// A store that decides which of two datatypes held beside a value decides
/// its data type names them all.
pub fn recognised_datatypes() -> impl Iterator<Item = Iri<&'static str>> {
    TimeValueForm::iter()
        .map(TimeValueForm::iri)
        .chain(RECOGNISED_XSD_DATATYPES)
        .chain([RDF_LANG_STRING, RDF_JSON])
}

/// A datatype whose values the broker can tell from other literals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecognisedDatatype {
    /// An NGSI-LD time value data type (clause 4.6.3).
    Time(TimeValueForm),
    /// An XSD datatype RDF 1.1 Concepts section 5.1 lists as compatible.
    Xsd(Datatype),
    /// `rdf:langString`, the datatype of a language-tagged string.
    LangString,
    /// `rdf:JSON`, the datatype of a JSON literal.
    Json,
}

impl RecognisedDatatype {
    /// The recognised datatype `datatype` names, `None` for any other datatype
    /// IRI, which is valid and carries nothing to check (RDF 1.1 Concepts
    /// section 5.3).
    ///
    /// # Errors
    ///
    /// Returns [`DatatypeError::NotAnIri`] when `datatype` is not an absolute
    /// IRI, which every datatype is (clause 4.5.2: `valueType` "shall be type
    /// coerced into a datatype URI").
    pub fn of(datatype: &NgsiLdReference) -> Result<Option<RecognisedDatatype>, DatatypeError> {
        // clone: the error must own the value it reports after the borrow ends.
        let iri = Iri::parse(datatype.as_str()).map_err(|_| DatatypeError::NotAnIri(datatype.clone()))?;
        if let Some(form) = TimeValueForm::named_by(iri.as_str()) {
            return Ok(Some(RecognisedDatatype::Time(form)));
        }
        if iri == RDF_LANG_STRING {
            return Ok(Some(RecognisedDatatype::LangString));
        }
        if iri == RDF_JSON {
            return Ok(Some(RecognisedDatatype::Json));
        }
        Ok(Datatype::from_iri(&iri).filter(|xsd| is_rdf_compatible(*xsd)).map(RecognisedDatatype::Xsd))
    }

    /// Whether `literal` is a value of this datatype.
    ///
    /// A string is read as the datatype's lexical form. A number is a value of
    /// a numeric datatype when its exact decimal is in the value space, so
    /// `1.5` is no `xsd:integer`. A boolean is a value of `xsd:boolean` only.
    ///
    /// # Errors
    ///
    /// Returns [`DatatypeError`] naming why the literal is not a value of this
    /// datatype.
    pub fn admits(self, literal: PrimitiveLiteral<'_>) -> Result<(), DatatypeError> {
        match self {
            RecognisedDatatype::Time(form) => match literal {
                PrimitiveLiteral::String(text) => form.parse(text).map(drop).map_err(DatatypeError::Time),
                PrimitiveLiteral::Number(_) | PrimitiveLiteral::Boolean(_) => Err(DatatypeError::Time(TimeValueError::NotAString)),
            },
            RecognisedDatatype::Xsd(xsd) => admits_xsd(xsd, literal),
            RecognisedDatatype::LangString => match literal {
                PrimitiveLiteral::String(_) => Ok(()),
                PrimitiveLiteral::Number(_) | PrimitiveLiteral::Boolean(_) => Err(DatatypeError::NotAValue(RDF_LANG_STRING)),
            },
            RecognisedDatatype::Json => Ok(()),
        }
    }
}

/// Hold the `valueType` of a `LanguageProperty`, which "shall be equal to
/// `langString`" (Table 5.2.32-1).
///
/// # Errors
///
/// Returns [`DatatypeError::NotLangString`] for any other datatype, and
/// [`DatatypeError::NotAnIri`] for a `valueType` that is not an IRI.
pub fn admit_language_map_value_type(value_type: &NgsiLdReference) -> Result<(), DatatypeError> {
    match RecognisedDatatype::of(value_type)? {
        Some(RecognisedDatatype::LangString) => Ok(()),
        Some(RecognisedDatatype::Time(_) | RecognisedDatatype::Xsd(_) | RecognisedDatatype::Json) | None => {
            // clone: the error must own the value it reports after the borrow ends.
            Err(DatatypeError::NotLangString(value_type.clone()))
        }
    }
}

/// Whether RDF 1.1 Concepts section 5.1 lists `xsd` as compatible with RDF:
/// every XSD 1.1 built-in datatype except `xsd:QName`, `xsd:ID` and
/// `xsd:IDREF`, which "are not suitable for use in RDF".
const fn is_rdf_compatible(xsd: Datatype) -> bool {
    !matches!(
        xsd,
        Datatype::QName
            | Datatype::String(StringDatatype::NormalizedString(NormalizedStringDatatype::Token(TokenDatatype::Name(
                NameDatatype::NCName(NCNameDatatype::Id | NCNameDatatype::IdRef)
            ))))
    )
}

/// [`RecognisedDatatype::admits`] for an XSD datatype.
fn admits_xsd(xsd: Datatype, literal: PrimitiveLiteral<'_>) -> Result<(), DatatypeError> {
    let lexical = match literal {
        PrimitiveLiteral::String(text) => xsd.parse(text),
        PrimitiveLiteral::Number(number) => match xsd {
            Datatype::Decimal(_) | Datatype::Float | Datatype::Double => xsd.parse(&number.decimal().to_plain_string()),
            Datatype::Boolean
            | Datatype::String(_)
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
            | Datatype::QName => return Err(DatatypeError::NotAValue(xsd.iri())),
        },
        PrimitiveLiteral::Boolean(_) => {
            return match xsd {
                Datatype::Boolean => Ok(()),
                Datatype::Float
                | Datatype::Double
                | Datatype::Decimal(_)
                | Datatype::String(_)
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
                | Datatype::QName => Err(DatatypeError::NotAValue(xsd.iri())),
            };
        }
    };
    lexical.map(drop).map_err(|_| DatatypeError::NotAValue(xsd.iri()))
}

/// Ways a literal fails the datatype it is declared as.
#[derive(Debug, Error)]
pub enum DatatypeError {
    /// The declared datatype is not an absolute IRI.
    #[error("the datatype '{0}' is not an absolute IRI")]
    NotAnIri(NgsiLdReference),
    /// The literal is declared an NGSI-LD time value and is not one.
    #[error(transparent)]
    Time(#[from] TimeValueError),
    /// The literal is not a value of the recognised datatype.
    #[error("the value is not a {0}")]
    NotAValue(Iri<&'static str>),
    /// The literal names a number the broker cannot hold.
    #[error(transparent)]
    Number(#[from] JsonNumberError),
    /// A `LanguageProperty` declares a `valueType` other than `rdf:langString`.
    #[error("the valueType of a LanguageProperty is langString, not '{0}'")]
    NotLangString(NgsiLdReference),
    /// The literal's own datatype and the attribute's `valueType` are both
    /// recognised and give the literal two data types.
    #[error("the value's datatype '{datatype}' and the attribute's valueType '{value_type}' give the value two data types")]
    ConflictingDeclarations {
        /// The literal's own datatype.
        datatype: NgsiLdReference,
        /// The attribute's `valueType`.
        value_type: NgsiLdReference,
    },
}

#[cfg(test)]
mod tests {
    use crate::{
        datatype::{
            primitive_literal::PrimitiveLiteral,
            recognised::{DatatypeError, RECOGNISED_XSD_DATATYPES, RecognisedDatatype, admit_language_map_value_type, recognised_datatypes},
        },
        reference::NgsiLdReference,
        time::{
            date_time::NgsiLdDateTimeError,
            lexical::LexicalError,
            value::{TimeValueError, TimeValueForm},
        },
    };
    use andromeda_ngsi_ld_number::JsonNumber;
    use iri_rs::Iri;

    fn reference(iri: &str) -> NgsiLdReference {
        iri.parse().expect("a datatype IRI")
    }

    fn recognised(iri: &str) -> RecognisedDatatype {
        RecognisedDatatype::of(&reference(iri)).expect("an IRI").expect("a recognised datatype")
    }

    fn xsd(local: &str) -> RecognisedDatatype {
        recognised(&format!("http://www.w3.org/2001/XMLSchema#{local}"))
    }

    fn number(text: &str) -> JsonNumber {
        sonic_rs::from_str(text).expect("a number")
    }

    #[test]
    fn an_integer_admits_whole_numbers_and_their_lexical_form() {
        let integer = xsd("integer");
        assert!(integer.admits(PrimitiveLiteral::Number(&number("42"))).is_ok());
        assert!(integer.admits(PrimitiveLiteral::Number(&number("4.2e1"))).is_ok());
        assert!(integer.admits(PrimitiveLiteral::String("42")).is_ok());
        for refused in [
            PrimitiveLiteral::Number(&number("1.5")),
            PrimitiveLiteral::String("abc"),
            PrimitiveLiteral::Boolean(true),
        ] {
            assert!(
                matches!(integer.admits(refused), Err(DatatypeError::NotAValue(iri)) if iri == xsd_rs::XSD_INTEGER),
                "{refused:?}"
            );
        }
    }

    #[test]
    fn a_bounded_integer_holds_a_number_to_its_range() {
        let byte = xsd("byte");
        for admitted in ["127", "-128"] {
            assert!(byte.admits(PrimitiveLiteral::Number(&number(admitted))).is_ok(), "{admitted}");
        }
        for refused in ["128", "-129"] {
            assert!(
                matches!(byte.admits(PrimitiveLiteral::Number(&number(refused))), Err(DatatypeError::NotAValue(iri)) if iri == xsd_rs::XSD_BYTE),
                "{refused}"
            );
        }
        let unsigned = xsd("unsignedByte");
        assert!(unsigned.admits(PrimitiveLiteral::Number(&number("255"))).is_ok());
        assert!(matches!(
            unsigned.admits(PrimitiveLiteral::Number(&number("256"))),
            Err(DatatypeError::NotAValue(iri)) if iri == xsd_rs::XSD_UNSIGNED_BYTE
        ));
    }

    #[test]
    fn a_boolean_admits_json_booleans_and_its_lexical_form_only() {
        let boolean = xsd("boolean");
        assert!(boolean.admits(PrimitiveLiteral::Boolean(true)).is_ok());
        assert!(boolean.admits(PrimitiveLiteral::String("false")).is_ok());
        for refused in [PrimitiveLiteral::Number(&number("1")), PrimitiveLiteral::String("yes")] {
            assert!(
                matches!(boolean.admits(refused), Err(DatatypeError::NotAValue(iri)) if iri == xsd_rs::XSD_BOOLEAN),
                "{refused:?}"
            );
        }
    }

    #[test]
    fn a_string_admits_any_text_and_no_number() {
        let string = xsd("string");
        assert!(string.admits(PrimitiveLiteral::String("2024-01-01T00:00:00Z")).is_ok());
        assert!(matches!(
            string.admits(PrimitiveLiteral::Number(&number("42"))),
            Err(DatatypeError::NotAValue(iri)) if iri == xsd_rs::XSD_STRING
        ));
    }

    /// `xsd:dateTime` admits a zone offset; `ngsi-ld:DateTime` does not
    /// (clause 4.6.3).
    #[test]
    fn an_xsd_date_time_admits_an_offset_the_ngsi_ld_date_time_refuses() {
        let offset = PrimitiveLiteral::String("2024-01-01T01:00:00+01:00");
        assert!(xsd("dateTime").admits(offset).is_ok());
        let ngsi_ld = recognised("https://uri.etsi.org/ngsi-ld/DateTime");
        assert_eq!(ngsi_ld, RecognisedDatatype::Time(TimeValueForm::DateTime));
        assert!(matches!(
            ngsi_ld.admits(offset),
            Err(DatatypeError::Time(TimeValueError::DateTime(NgsiLdDateTimeError::Lexical(
                LexicalError::ZoneDesignator
            ))))
        ));
    }

    #[test]
    fn a_time_datatype_on_a_number_is_refused() {
        let time = recognised("https://uri.etsi.org/ngsi-ld/Time");
        let number = number("123");
        for literal in [PrimitiveLiteral::Number(&number), PrimitiveLiteral::Boolean(true)] {
            assert!(
                matches!(time.admits(literal), Err(DatatypeError::Time(TimeValueError::NotAString))),
                "{literal:?}"
            );
        }
    }

    /// Annex C's `"valueType": "Integer"` expands into the default context and
    /// C.10's `PostalAddress` into a user vocabulary; RDF 1.1 Concepts section
    /// 5.3 gives an unrecognised datatype nothing to check.
    #[test]
    fn an_unrecognised_datatype_iri_carries_no_check() {
        for iri in [
            "https://uri.etsi.org/ngsi-ld/default-context/Integer",
            "http://example.org/PostalAddress",
            "http://www.w3.org/2001/XMLSchema#String",
            "http://www.w3.org/2001/XMLSchema#QName",
        ] {
            assert!(RecognisedDatatype::of(&reference(iri)).expect("an IRI").is_none(), "{iri}");
        }
    }

    /// RDF 1.1 Concepts section 5.1: every XSD 1.1 built-in datatype is
    /// compatible except `xsd:QName`, `xsd:ID`, `xsd:IDREF` and the list and
    /// union datatypes.
    #[test]
    fn the_recognised_xsd_datatypes_are_every_xsd_datatype_the_broker_recognises() {
        for iri in [
            xsd_rs::XSD_DURATION,
            xsd_rs::XSD_DAY_TIME_DURATION,
            xsd_rs::XSD_YEAR_MONTH_DURATION,
            xsd_rs::XSD_DATE_TIME,
            xsd_rs::XSD_DATE_TIME_STAMP,
            xsd_rs::XSD_TIME,
            xsd_rs::XSD_DATE,
            xsd_rs::XSD_G_YEAR_MONTH,
            xsd_rs::XSD_G_YEAR,
            xsd_rs::XSD_G_MONTH_DAY,
            xsd_rs::XSD_G_DAY,
            xsd_rs::XSD_G_MONTH,
            xsd_rs::XSD_STRING,
            xsd_rs::XSD_BOOLEAN,
            xsd_rs::XSD_BASE64_BINARY,
            xsd_rs::XSD_HEX_BINARY,
            xsd_rs::XSD_FLOAT,
            xsd_rs::XSD_DECIMAL,
            xsd_rs::XSD_DOUBLE,
            xsd_rs::XSD_ANY_URI,
            xsd_rs::XSD_Q_NAME,
            xsd_rs::XSD_NOTATION,
            xsd_rs::XSD_NORMALIZED_STRING,
            xsd_rs::XSD_TOKEN,
            xsd_rs::XSD_LANGUAGE,
            xsd_rs::XSD_NAME,
            xsd_rs::XSD_NMTOKEN,
            xsd_rs::XSD_NC_NAME,
            xsd_rs::XSD_NMTOKENS,
            xsd_rs::XSD_ID,
            xsd_rs::XSD_IDREF,
            xsd_rs::XSD_ENTITY,
            xsd_rs::XSD_IDREFS,
            xsd_rs::XSD_ENTITIES,
            xsd_rs::XSD_INTEGER,
            xsd_rs::XSD_NON_POSITIVE_INTEGER,
            xsd_rs::XSD_NEGATIVE_INTEGER,
            xsd_rs::XSD_LONG,
            xsd_rs::XSD_INT,
            xsd_rs::XSD_SHORT,
            xsd_rs::XSD_BYTE,
            xsd_rs::XSD_NON_NEGATIVE_INTEGER,
            xsd_rs::XSD_UNSIGNED_LONG,
            xsd_rs::XSD_UNSIGNED_INT,
            xsd_rs::XSD_UNSIGNED_SHORT,
            xsd_rs::XSD_UNSIGNED_BYTE,
            xsd_rs::XSD_POSITIVE_INTEGER,
        ] {
            let recognised = RecognisedDatatype::of(&reference(iri.as_str())).expect("an IRI").is_some();
            pretty_assertions::assert_eq!(RECOGNISED_XSD_DATATYPES.contains(&iri), recognised, "{iri}");
        }
    }

    #[test]
    fn every_recognised_datatype_iri_names_a_recognised_datatype() {
        let recognised: Vec<Iri<&'static str>> = recognised_datatypes().collect();
        pretty_assertions::assert_eq!(recognised.len(), 3 + RECOGNISED_XSD_DATATYPES.len() + 2);
        for iri in [
            "https://uri.etsi.org/ngsi-ld/DateTime",
            "https://uri.etsi.org/ngsi-ld/Date",
            "https://uri.etsi.org/ngsi-ld/Time",
            "http://www.w3.org/2001/XMLSchema#integer",
            "http://www.w3.org/1999/02/22-rdf-syntax-ns#langString",
            "http://www.w3.org/1999/02/22-rdf-syntax-ns#JSON",
        ] {
            assert!(recognised.iter().any(|held| held.as_str() == iri), "{iri}");
        }
        for iri in recognised {
            assert!(RecognisedDatatype::of(&reference(iri.as_str())).expect("an IRI").is_some(), "{iri}");
        }
    }

    #[test]
    fn a_datatype_that_is_no_absolute_iri_is_refused() {
        assert!(matches!(RecognisedDatatype::of(&reference("Integer")), Err(DatatypeError::NotAnIri(datatype)) if datatype == reference("Integer")));
    }

    /// Table 5.2.32-1: the `valueType` of a `LanguageProperty` "shall be equal
    /// to `langString`".
    #[test]
    fn a_language_map_value_type_is_lang_string_only() {
        assert!(admit_language_map_value_type(&reference("http://www.w3.org/1999/02/22-rdf-syntax-ns#langString")).is_ok());
        assert!(matches!(
            admit_language_map_value_type(&reference("http://www.w3.org/2001/XMLSchema#string")),
            Err(DatatypeError::NotLangString(_))
        ));
    }
}
