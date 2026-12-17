//! What one literal is declared as: its own datatype and the `valueType` of
//! the attribute it is a value of.
//!
//! `valueType` declares the datatype of every primitive member of the value it
//! sits beside (ETSI GS CIM 009 v1.9.1 clause 4.5.2): the single value, each
//! value of a multi-valued Property, each item of a `ListProperty`. Inside a
//! structured value only a member's own `@type` declares anything, so a member
//! carries no `valueType` here.
//!
//! Clause 4.5.2 makes `valueType` "a non-reified alternative to the use of a
//! native JSON-LD @type for the Property value", so it states the literal's
//! datatype a second time, and RDF 1.1 Concepts section 3.3 makes the datatype
//! IRI part of the literal. The literal's own datatype therefore decides when
//! the broker recognises it, and the `valueType` only when the literal carries
//! none or one the broker does not recognise, which RDF 1.1 Concepts section
//! 5.3 accepts and gives nothing to check. Two recognised declarations that
//! give the literal two data types contradict each other.

use crate::{
    datatype::{
        data_type::DataType,
        recognised::{DatatypeError, RecognisedDatatype},
    },
    reference::NgsiLdReference,
};

/// The two declarations one literal carries.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LiteralDeclaration<'a> {
    /// The literal's JSON-LD `@type`, expanded.
    pub datatype: Option<&'a NgsiLdReference>,
    /// The `valueType` of the attribute, expanded.
    pub value_type: Option<&'a NgsiLdReference>,
}

impl<'a> LiteralDeclaration<'a> {
    /// The declaration of a literal carrying `datatype` in an attribute whose
    /// `valueType` is `value_type`.
    #[must_use]
    pub const fn new(datatype: Option<&'a NgsiLdReference>, value_type: Option<&'a NgsiLdReference>) -> LiteralDeclaration<'a> {
        LiteralDeclaration { datatype, value_type }
    }

    /// The recognised datatype that decides the literal's data type and its
    /// spelling: the literal's own datatype when the broker recognises it,
    /// else the `valueType` when the broker recognises it, `None` when it
    /// recognises neither.
    ///
    /// # Errors
    ///
    /// Returns [`DatatypeError::NotAnIri`] when a declaration it reads is not
    /// an absolute IRI.
    pub fn deciding(self) -> Result<Option<RecognisedDatatype>, DatatypeError> {
        match recognised(self.datatype)? {
            Some(own) => Ok(Some(own)),
            None => recognised(self.value_type),
        }
    }

    /// Hold the two declarations to one data type.
    ///
    /// # Errors
    ///
    /// Returns [`DatatypeError::ConflictingDeclarations`] when the literal's
    /// datatype and the `valueType` are both recognised and give the literal
    /// different data types, and [`DatatypeError::NotAnIri`] when either is
    /// not an absolute IRI.
    pub fn agree(self) -> Result<(), DatatypeError> {
        match (self.datatype, recognised(self.datatype)?, self.value_type, recognised(self.value_type)?) {
            (Some(datatype), Some(own), Some(value_type), Some(declared)) if DataType::of(own) != DataType::of(declared) => {
                Err(DatatypeError::ConflictingDeclarations {
                    // clone: the error must own the values it reports after the borrow ends.
                    datatype: datatype.clone(),
                    value_type: value_type.clone(),
                })
            }
            (Some(_) | None, Some(_) | None, Some(_) | None, Some(_) | None) => Ok(()),
        }
    }
}

/// The recognised datatype `declaration` names, `None` when there is none or
/// the broker does not recognise it.
fn recognised(declaration: Option<&NgsiLdReference>) -> Result<Option<RecognisedDatatype>, DatatypeError> {
    declaration.map_or(Ok(None), RecognisedDatatype::of)
}

#[cfg(test)]
mod tests {
    use crate::{
        datatype::{
            declaration::LiteralDeclaration,
            recognised::{DatatypeError, RecognisedDatatype},
        },
        reference::NgsiLdReference,
        time::value::TimeValueForm,
    };

    fn reference(iri: &str) -> NgsiLdReference {
        iri.parse().expect("a datatype IRI")
    }

    fn xsd(local: &str) -> NgsiLdReference {
        reference(&format!("http://www.w3.org/2001/XMLSchema#{local}"))
    }

    fn form(form: TimeValueForm) -> NgsiLdReference {
        reference(form.iri().as_str())
    }

    fn recognised(reference: &NgsiLdReference) -> RecognisedDatatype {
        RecognisedDatatype::of(reference).expect("an IRI").expect("a recognised datatype")
    }

    fn deciding(datatype: Option<&NgsiLdReference>, value_type: Option<&NgsiLdReference>) -> Option<RecognisedDatatype> {
        LiteralDeclaration::new(datatype, value_type).deciding().expect("absolute IRIs")
    }

    #[test]
    fn the_literal_datatype_decides_before_the_value_type() {
        let (integer, decimal) = (xsd("integer"), xsd("decimal"));
        pretty_assertions::assert_eq!(deciding(Some(&integer), Some(&decimal)), Some(recognised(&integer)));
        pretty_assertions::assert_eq!(deciding(Some(&integer), None), Some(recognised(&integer)));
        pretty_assertions::assert_eq!(deciding(None, Some(&decimal)), Some(recognised(&decimal)));
        pretty_assertions::assert_eq!(deciding(None, None), None);
    }

    /// RDF 1.1 Concepts section 3.3: the datatype IRI is part of the literal,
    /// so a `valueType` the broker does not recognise leaves it its own.
    #[test]
    fn a_recognised_literal_datatype_decides_beside_an_unrecognised_value_type() {
        let (integer, count) = (xsd("integer"), reference("https://uri.etsi.org/ngsi-ld/default-context/Count"));
        pretty_assertions::assert_eq!(deciding(Some(&integer), Some(&count)), Some(recognised(&integer)));
    }

    #[test]
    fn a_recognised_value_type_decides_beside_an_unrecognised_literal_datatype() {
        let (timestamp, date_time) = (
            reference("https://uri.etsi.org/ngsi-ld/default-context/Timestamp"),
            form(TimeValueForm::DateTime),
        );
        pretty_assertions::assert_eq!(deciding(Some(&timestamp), Some(&date_time)), Some(recognised(&date_time)));
    }

    #[test]
    fn neither_declaration_recognised_decides_nothing() {
        let (count, timestamp) = (
            reference("https://uri.etsi.org/ngsi-ld/default-context/Count"),
            reference("https://uri.etsi.org/ngsi-ld/default-context/Timestamp"),
        );
        pretty_assertions::assert_eq!(deciding(Some(&count), Some(&timestamp)), None);
    }

    #[test]
    fn a_declaration_that_is_no_absolute_iri_is_refused() {
        let relative = reference("Integer");
        let refusal = LiteralDeclaration::new(Some(&relative), None).deciding();
        assert!(
            matches!(&refusal, Err(DatatypeError::NotAnIri(datatype)) if *datatype == relative),
            "got {refusal:?}"
        );
    }

    #[test]
    fn two_datatypes_giving_two_data_types_conflict() {
        for (datatype, value_type) in [
            (xsd("integer"), xsd("string")),
            (xsd("string"), xsd("integer")),
            (xsd("boolean"), xsd("string")),
            (xsd("integer"), xsd("boolean")),
            (xsd("string"), form(TimeValueForm::DateTime)),
            (form(TimeValueForm::DateTime), xsd("string")),
            (form(TimeValueForm::Date), form(TimeValueForm::DateTime)),
            (xsd("date"), form(TimeValueForm::Date)),
        ] {
            let refusal = LiteralDeclaration::new(Some(&datatype), Some(&value_type)).agree();
            assert!(
                matches!(
                    &refusal,
                    Err(DatatypeError::ConflictingDeclarations { datatype: written, value_type: declared })
                        if *written == datatype && *declared == value_type
                ),
                "{datatype} beside {value_type}: {refusal:?}"
            );
        }
    }

    #[test]
    fn two_datatypes_giving_one_data_type_agree() {
        for (datatype, value_type) in [
            (xsd("integer"), xsd("integer")),
            (xsd("integer"), xsd("decimal")),
            (xsd("decimal"), xsd("double")),
            (xsd("string"), xsd("anyURI")),
            (form(TimeValueForm::DateTime), form(TimeValueForm::DateTime)),
        ] {
            let agreement = LiteralDeclaration::new(Some(&datatype), Some(&value_type)).agree();
            assert!(agreement.is_ok(), "{datatype} beside {value_type}: {agreement:?}");
        }
    }

    #[test]
    fn an_unrecognised_or_absent_declaration_contradicts_nothing() {
        let (integer, date_time, count) = (
            xsd("integer"),
            form(TimeValueForm::DateTime),
            reference("https://uri.etsi.org/ngsi-ld/default-context/Count"),
        );
        for (datatype, value_type) in [
            (Some(&integer), Some(&count)),
            (Some(&count), Some(&date_time)),
            (Some(&date_time), None),
            (None, Some(&integer)),
            (None, None),
        ] {
            let agreement = LiteralDeclaration::new(datatype, value_type).agree();
            assert!(agreement.is_ok(), "{datatype:?} beside {value_type:?}: {agreement:?}");
        }
    }
}
