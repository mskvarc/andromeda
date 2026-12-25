//! The data type a literal's declaration gives it, and the one spelling the
//! broker holds and serves a declared value in.
//!
//! ETSI GS CIM 009 v1.9.1 clause 4.9 compares a target only with an operand of
//! its own data type. A value's data type is the one its deciding datatype
//! gives it ([`LiteralDeclaration::deciding`]), the literal's own `@type`
//! before the attribute's `valueType`, and its JSON type when neither is a
//! datatype the broker recognises. A JSON string declared as one of the XSD
//! numeric datatypes (`xsd:decimal`, every datatype derived from it,
//! `xsd:float` and `xsd:double`) is a number, one declared as `xsd:boolean` a
//! Boolean, and one declared as a clause 4.6.3 time value that time value.
//! Every other declaration leaves it a String.
//!
//! A declared value keeps what makes it a typed literal, so it is served as a
//! JSON string with its datatype, never as a JSON number or boolean (a JSON-LD
//! native number is another literal). A decimal or an integer is spelled in
//! its canonical form (XML Schema Definition Language 1.1 Part 2 section
//! 3.3.3, `decimalCanonicalMap`): plain decimal notation with no exponent, no
//! leading `+`, no leading zeros and no trailing fractional zeros. A float or
//! a double is spelled in the broker's number spelling, or `INF`, `-INF` or
//! `NaN`, which is not the XSD canonical form of either. A Boolean is spelled
//! `true` or `false`.

use crate::{
    datatype::{
        declaration::LiteralDeclaration,
        primitive_literal::PrimitiveLiteral,
        recognised::{DatatypeError, RecognisedDatatype},
    },
    time::value::{TimeValue, TimeValueError},
};
use andromeda_ngsi_ld_number::declared_number::DeclaredNumber;
use derive_more::Display;
use iri_rs::Iri;
use xsd_rs::{
    Datatype,
    XSD_BOOLEAN,
    XSD_BYTE,
    XSD_DECIMAL,
    XSD_DOUBLE,
    XSD_FLOAT,
    XSD_INT,
    XSD_INTEGER,
    XSD_LONG,
    XSD_NEGATIVE_INTEGER,
    XSD_NON_NEGATIVE_INTEGER,
    XSD_NON_POSITIVE_INTEGER,
    XSD_POSITIVE_INTEGER,
    XSD_SHORT,
    XSD_UNSIGNED_BYTE,
    XSD_UNSIGNED_INT,
    XSD_UNSIGNED_LONG,
    XSD_UNSIGNED_SHORT,
};

/// The IRI of every XSD numeric datatype: `xsd:decimal`, the datatypes
/// derived from it (XML Schema Definition Language 1.1 Part 2, section 3.4),
/// `xsd:float` and `xsd:double`.
///
/// A store that reads a declaration from the datatype IRI it holds beside a
/// value, rather than from the literal, names them all.
pub const NUMERIC_DATATYPES: [Iri<&'static str>; 16] = [
    XSD_DECIMAL,
    XSD_INTEGER,
    XSD_LONG,
    XSD_INT,
    XSD_SHORT,
    XSD_BYTE,
    XSD_NON_NEGATIVE_INTEGER,
    XSD_POSITIVE_INTEGER,
    XSD_NON_POSITIVE_INTEGER,
    XSD_NEGATIVE_INTEGER,
    XSD_UNSIGNED_LONG,
    XSD_UNSIGNED_INT,
    XSD_UNSIGNED_SHORT,
    XSD_UNSIGNED_BYTE,
    XSD_FLOAT,
    XSD_DOUBLE,
];

/// The IRI of `xsd:boolean`, the one datatype that declares a Boolean.
pub const BOOLEAN_DATATYPE: Iri<&'static str> = XSD_BOOLEAN;

/// The canonical lexical form a declared number is spelled in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumberSpelling {
    /// `xsd:decimal` and the integer datatypes derived from it: plain decimal
    /// notation.
    Decimal,
    /// `xsd:float` and `xsd:double`: the broker's number spelling, or the XSD
    /// lexical form of a value beyond the decimals.
    Floating,
}

impl NumberSpelling {
    /// The spelling of a number `declaration` declares: that of its deciding
    /// datatype ([`LiteralDeclaration::deciding`]), `None` when that is no
    /// numeric datatype.
    #[must_use]
    pub fn declared_by(declaration: LiteralDeclaration<'_>) -> Option<NumberSpelling> {
        match declaration.deciding() {
            Ok(Some(RecognisedDatatype::Xsd(xsd))) => NumberSpelling::of_xsd(xsd),
            Ok(Some(RecognisedDatatype::Time(_) | RecognisedDatatype::LangString | RecognisedDatatype::Json) | None) | Err(_) => None,
        }
    }

    /// The spelling of the XSD datatype `xsd`, `None` when it is not numeric.
    const fn of_xsd(xsd: Datatype) -> Option<NumberSpelling> {
        match xsd {
            Datatype::Decimal(_) => Some(NumberSpelling::Decimal),
            Datatype::Float | Datatype::Double => Some(NumberSpelling::Floating),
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
            | Datatype::QName => None,
        }
    }

    /// `number` in this spelling.
    #[must_use]
    pub fn spell(self, number: &DeclaredNumber) -> String {
        match (self, number) {
            (NumberSpelling::Decimal, DeclaredNumber::Finite(finite)) => finite.decimal().to_plain_string(),
            (NumberSpelling::Floating, DeclaredNumber::Finite(_)) | (NumberSpelling::Decimal | NumberSpelling::Floating, DeclaredNumber::NonFinite(_)) => {
                number.to_string()
            }
        }
    }
}

/// A literal read as the data type its declaration gives it, displayed in
/// the one spelling the broker holds and serves it in.
#[derive(Debug, Clone, PartialEq, Eq, Display)]
pub enum DeclaredValue {
    /// A clause 4.6.3 time value.
    #[display("{_0}")]
    Time(TimeValue),
    /// A number, declared by an XSD numeric datatype.
    #[display("{}", spelling.spell(number))]
    Number {
        /// The number.
        number: DeclaredNumber,
        /// The canonical lexical form of its datatype.
        spelling: NumberSpelling,
    },
    /// A Boolean, declared as `xsd:boolean`.
    #[display("{_0}")]
    Boolean(bool),
}

impl DeclaredValue {
    /// The value `literal` is under `declaration`, `None` when the declaration
    /// gives it no data type of its own and it is the plain JSON value it is.
    ///
    /// The deciding datatype ([`LiteralDeclaration::deciding`]) declares it. A
    /// time value form is declared on a JSON string, and a number or a Boolean
    /// on a JSON string only: a JSON number or boolean already is one.
    ///
    /// A declared datatype is what the client said the value is, so a literal
    /// it reads no value from is an error, never a string.
    #[must_use]
    pub fn of(declaration: LiteralDeclaration<'_>, literal: PrimitiveLiteral<'_>) -> Option<Result<DeclaredValue, DatatypeError>> {
        let xsd = match declaration.deciding() {
            Ok(Some(RecognisedDatatype::Xsd(xsd))) => xsd,
            Ok(Some(RecognisedDatatype::Time(form))) => {
                return Some(match literal {
                    PrimitiveLiteral::String(text) => form.parse(text).map(DeclaredValue::Time).map_err(DatatypeError::Time),
                    PrimitiveLiteral::Number(_) | PrimitiveLiteral::Boolean(_) => Err(DatatypeError::Time(TimeValueError::NotAString)),
                });
            }
            Ok(Some(RecognisedDatatype::LangString | RecognisedDatatype::Json) | None) => return None,
            Err(refusal) => return Some(Err(refusal)),
        };
        let PrimitiveLiteral::String(text) = literal else {
            return None;
        };
        if let Some(spelling) = NumberSpelling::of_xsd(xsd) {
            return Some(numeric(xsd, text).map(|number| DeclaredValue::Number { number, spelling }));
        }
        match xsd {
            Datatype::Boolean => Some(boolean(text)),
            Datatype::Decimal(_)
            | Datatype::Float
            | Datatype::Double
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
            | Datatype::QName => None,
        }
    }
}

/// The number `text` names under the numeric datatype `xsd`.
fn numeric(xsd: Datatype, text: &str) -> Result<DeclaredNumber, DatatypeError> {
    xsd.parse(text).map_err(|_| DatatypeError::NotAValue(xsd.iri()))?;
    Ok(DeclaredNumber::from_xsd_lexical(text)?)
}

/// The Boolean `text` names under `xsd:boolean`, whose lexical space is
/// `true`, `false`, `1` and `0`.
fn boolean(text: &str) -> Result<DeclaredValue, DatatypeError> {
    match text {
        "true" | "1" => Ok(DeclaredValue::Boolean(true)),
        "false" | "0" => Ok(DeclaredValue::Boolean(false)),
        _ => Err(DatatypeError::NotAValue(Datatype::Boolean.iri())),
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        datatype::{
            declaration::LiteralDeclaration,
            declared_value::{BOOLEAN_DATATYPE, DeclaredValue, NUMERIC_DATATYPES, NumberSpelling},
            primitive_literal::PrimitiveLiteral,
            recognised::DatatypeError,
        },
        reference::NgsiLdReference,
        time::value::{TimeValue, TimeValueError, TimeValueForm},
    };
    use andromeda_ngsi_ld_number::{
        JsonNumber,
        declared_number::{DeclaredNumber, NonFinite},
    };
    use iri_rs::Iri;
    use std::collections::BTreeSet;

    fn reference(iri: &str) -> NgsiLdReference {
        iri.parse().expect("a datatype IRI")
    }

    fn xsd(local: &str) -> NgsiLdReference {
        reference(&format!("http://www.w3.org/2001/XMLSchema#{local}"))
    }

    fn declared(datatype: Option<&NgsiLdReference>, value_type: Option<&NgsiLdReference>, text: &str) -> Option<Result<DeclaredValue, DatatypeError>> {
        DeclaredValue::of(LiteralDeclaration::new(datatype, value_type), PrimitiveLiteral::String(text))
    }

    fn spelled(datatype: &NgsiLdReference, text: &str) -> String {
        declared(Some(datatype), None, text).expect("declared").expect("a value").to_string()
    }

    #[test]
    fn a_decimal_or_an_integer_is_spelled_in_plain_decimal_notation() {
        for (local, written, canonical) in [
            ("integer", "01", "1"),
            ("decimal", "+1.50", "1.5"),
            ("decimal", "1.0", "1"),
            ("decimal", "100", "100"),
            ("decimal", "0.0000001", "0.0000001"),
            ("decimal", "-0", "0"),
            ("decimal", "5.", "5"),
            ("decimal", ".5", "0.5"),
            ("decimal", "-.5", "-0.5"),
            ("nonPositiveInteger", "-0", "0"),
            ("long", "+42", "42"),
            ("unsignedByte", "007", "7"),
        ] {
            pretty_assertions::assert_eq!(spelled(&xsd(local), written), canonical, "{local} {written}");
        }
    }

    #[test]
    fn a_float_or_a_double_is_spelled_as_the_broker_spells_a_number() {
        for (local, written, canonical) in [
            ("double", "1.0E2", "100"),
            ("double", "0.0000001", "1E-7"),
            ("float", "1.5", "1.5"),
            ("double", "INF", "INF"),
            ("double", "-INF", "-INF"),
            ("float", "NaN", "NaN"),
        ] {
            pretty_assertions::assert_eq!(spelled(&xsd(local), written), canonical, "{local} {written}");
        }
    }

    #[test]
    fn a_declared_boolean_is_spelled_true_or_false() {
        let boolean = xsd("boolean");
        for (written, canonical) in [("1", "true"), ("true", "true"), ("0", "false"), ("false", "false")] {
            pretty_assertions::assert_eq!(spelled(&boolean, written), canonical, "{written}");
        }
    }

    #[test]
    fn the_literal_datatype_declares_a_number_before_the_value_type() {
        let (string, integer) = (xsd("string"), xsd("integer"));
        let value = declared(Some(&integer), Some(&string), "4").expect("declared").expect("a number");
        pretty_assertions::assert_eq!(
            value,
            DeclaredValue::Number {
                number: DeclaredNumber::Finite(JsonNumber::from(4)),
                spelling: NumberSpelling::Decimal,
            }
        );
        assert!(declared(Some(&string), Some(&integer), "4").is_none(), "its own datatype makes it a String");
    }

    #[test]
    fn a_literal_datatype_beside_an_unrecognised_value_type_declares_its_value() {
        let count = reference("https://uri.etsi.org/ngsi-ld/default-context/Count");
        let value = declared(Some(&xsd("integer")), Some(&count), "04").expect("declared").expect("a number");
        pretty_assertions::assert_eq!(value.to_string(), "4");
        let flag = declared(Some(&xsd("boolean")), Some(&count), "1").expect("declared").expect("a Boolean");
        pretty_assertions::assert_eq!(flag, DeclaredValue::Boolean(true));
    }

    /// A `valueType` the broker does not recognise contradicts no literal, so
    /// the literal's own `DateTime` decides (annex C.6).
    #[test]
    fn a_date_time_beside_an_unrecognised_value_type_is_a_date_time() {
        let (date_time, timestamp) = (
            reference(TimeValueForm::DateTime.iri().as_str()),
            reference("https://uri.etsi.org/ngsi-ld/default-context/Timestamp"),
        );
        let value = declared(Some(&date_time), Some(&timestamp), "2024-01-01T00:00:00Z")
            .expect("declared")
            .expect("a DateTime");
        assert!(matches!(value, DeclaredValue::Time(TimeValue::DateTime(_))), "{value:?}");
    }

    #[test]
    fn a_time_value_type_declares_a_literal_whose_datatype_is_unrecognised() {
        let (timestamp, date) = (
            reference("https://uri.etsi.org/ngsi-ld/default-context/Timestamp"),
            reference(TimeValueForm::Date.iri().as_str()),
        );
        let value = declared(Some(&timestamp), Some(&date), "2024-01-01").expect("declared").expect("a Date");
        assert!(matches!(value, DeclaredValue::Time(TimeValue::Date(_))), "{value:?}");
    }

    /// XML Schema Definition Language 1.1 Part 2 section 3.3.3: the lexical
    /// space of `xsd:decimal` has no exponent, so the literal's own decimal
    /// spells it, beside a `valueType` of `xsd:double` as anywhere.
    #[test]
    fn the_literal_datatype_decides_the_spelling_of_a_number() {
        let (decimal, double) = (xsd("decimal"), xsd("double"));
        let plain = declared(Some(&decimal), Some(&double), "0.0000001").expect("declared").expect("a number");
        pretty_assertions::assert_eq!(plain.to_string(), "0.0000001");
        let floating = declared(Some(&double), Some(&decimal), "0.0000001").expect("declared").expect("a number");
        pretty_assertions::assert_eq!(floating.to_string(), "1E-7");
    }

    #[test]
    fn a_value_type_double_reads_negative_infinity_as_a_non_finite_number() {
        pretty_assertions::assert_eq!(
            declared(None, Some(&xsd("double")), "-INF").expect("declared").expect("a number"),
            DeclaredValue::Number {
                number: DeclaredNumber::NonFinite(NonFinite::NegativeInfinity),
                spelling: NumberSpelling::Floating,
            }
        );
    }

    #[test]
    fn a_string_outside_the_lexical_space_of_its_datatype_is_refused() {
        for (datatype, text) in [
            (xsd_rs::XSD_INTEGER, "1.5"),
            (xsd_rs::XSD_DECIMAL, "INF"),
            (xsd_rs::XSD_DECIMAL, "."),
            (xsd_rs::XSD_NEGATIVE_INTEGER, "-0"),
            (xsd_rs::XSD_BOOLEAN, "yes"),
            (xsd_rs::XSD_DOUBLE, "abc"),
        ] {
            let refusal = declared(Some(&reference(datatype.as_str())), None, text).expect("declared");
            assert!(
                matches!(refusal, Err(DatatypeError::NotAValue(iri)) if iri == datatype),
                "{datatype} {text}: {refusal:?}"
            );
        }
    }

    #[test]
    fn another_datatype_or_none_leaves_a_string_a_string() {
        for datatype in [
            None,
            Some(xsd("string")),
            Some(reference("https://uri.etsi.org/ngsi-ld/default-context/Integer")),
        ] {
            assert!(declared(datatype.as_ref(), None, "4").is_none(), "{datatype:?}");
        }
    }

    #[test]
    fn a_json_number_or_boolean_is_no_declared_value() {
        let integer = xsd("integer");
        let number = JsonNumber::from(4);
        assert!(DeclaredValue::of(LiteralDeclaration::new(Some(&integer), None), PrimitiveLiteral::Number(&number)).is_none());
        assert!(DeclaredValue::of(LiteralDeclaration::new(Some(&xsd("boolean")), None), PrimitiveLiteral::Boolean(true)).is_none());
    }

    #[test]
    fn a_literal_typed_date_time_is_a_date_time_in_its_served_spelling() {
        let date_time = reference(TimeValueForm::DateTime.iri().as_str());
        let value = declared(Some(&date_time), None, "2024-01-01T00:00:00.5Z")
            .expect("declared")
            .expect("a DateTime");
        assert!(matches!(value, DeclaredValue::Time(TimeValue::DateTime(_))), "{value:?}");
        pretty_assertions::assert_eq!(value.to_string(), "2024-01-01T00:00:00.500Z");
    }

    /// Annex C.6: a value is a time value only when it is declared as one.
    #[test]
    fn an_undeclared_string_in_date_time_form_is_no_time_value() {
        assert!(declared(None, None, "2024-01-01T00:00:00Z").is_none());
        assert!(declared(None, None, "12:00:00Z").is_none());
    }

    #[test]
    fn a_json_number_or_boolean_declared_a_date_time_is_refused_as_not_a_string() {
        let date_time = reference(TimeValueForm::DateTime.iri().as_str());
        let number = JsonNumber::from(123);
        for literal in [PrimitiveLiteral::Number(&number), PrimitiveLiteral::Boolean(true)] {
            let refusal = DeclaredValue::of(LiteralDeclaration::new(Some(&date_time), None), literal).expect("declared");
            assert!(matches!(refusal, Err(DatatypeError::Time(TimeValueError::NotAString))), "{refusal:?}");
        }
    }

    fn spelling(datatype: Option<&NgsiLdReference>, value_type: Option<&NgsiLdReference>) -> Option<NumberSpelling> {
        NumberSpelling::declared_by(LiteralDeclaration::new(datatype, value_type))
    }

    #[test]
    fn a_numeric_datatype_declares_its_spelling() {
        pretty_assertions::assert_eq!(spelling(Some(&xsd("int")), None), Some(NumberSpelling::Decimal));
        pretty_assertions::assert_eq!(spelling(None, Some(&xsd("double"))), Some(NumberSpelling::Floating));
        pretty_assertions::assert_eq!(spelling(Some(&xsd("boolean")), None), None);
        pretty_assertions::assert_eq!(spelling(Some(&reference("http://example.org/Integer")), None), None);
    }

    #[test]
    fn the_literal_datatype_declares_the_spelling_before_the_value_type() {
        let (decimal, double, count) = (xsd("decimal"), xsd("double"), reference("http://example.org/Count"));
        pretty_assertions::assert_eq!(spelling(Some(&decimal), Some(&double)), Some(NumberSpelling::Decimal));
        pretty_assertions::assert_eq!(spelling(Some(&double), Some(&decimal)), Some(NumberSpelling::Floating));
        pretty_assertions::assert_eq!(spelling(Some(&count), Some(&double)), Some(NumberSpelling::Floating));
        pretty_assertions::assert_eq!(spelling(Some(&xsd("string")), Some(&double)), None);
    }

    /// XML Schema Definition Language 1.1 Part 2, section 3.4: the datatypes
    /// derived from `xsd:decimal` are the thirteen integer datatypes.
    #[test]
    fn every_numeric_datatype_names_its_spelling() {
        let numeric = [
            ("decimal", NumberSpelling::Decimal),
            ("integer", NumberSpelling::Decimal),
            ("long", NumberSpelling::Decimal),
            ("int", NumberSpelling::Decimal),
            ("short", NumberSpelling::Decimal),
            ("byte", NumberSpelling::Decimal),
            ("nonNegativeInteger", NumberSpelling::Decimal),
            ("positiveInteger", NumberSpelling::Decimal),
            ("nonPositiveInteger", NumberSpelling::Decimal),
            ("negativeInteger", NumberSpelling::Decimal),
            ("unsignedLong", NumberSpelling::Decimal),
            ("unsignedInt", NumberSpelling::Decimal),
            ("unsignedShort", NumberSpelling::Decimal),
            ("unsignedByte", NumberSpelling::Decimal),
            ("float", NumberSpelling::Floating),
            ("double", NumberSpelling::Floating),
        ];
        for (local, expected) in numeric {
            pretty_assertions::assert_eq!(spelling(Some(&xsd(local)), None), Some(expected), "{local}");
        }
        for other in [BOOLEAN_DATATYPE.as_str(), "https://uri.etsi.org/ngsi-ld/default-context/Integer"] {
            pretty_assertions::assert_eq!(spelling(Some(&reference(other)), None), None, "{other}");
        }
        let listed: BTreeSet<&str> = NUMERIC_DATATYPES.iter().map(Iri::as_str).collect();
        let named: BTreeSet<String> = numeric.iter().map(|(local, _)| format!("http://www.w3.org/2001/XMLSchema#{local}")).collect();
        pretty_assertions::assert_eq!(listed, named.iter().map(String::as_str).collect::<BTreeSet<_>>());
    }

    #[test]
    fn a_non_finite_number_is_spelled_alike_in_either_spelling() {
        let infinity = DeclaredNumber::NonFinite(NonFinite::PositiveInfinity);
        pretty_assertions::assert_eq!(NumberSpelling::Decimal.spell(&infinity), "INF");
        pretty_assertions::assert_eq!(NumberSpelling::Floating.spell(&infinity), "INF");
    }
}
