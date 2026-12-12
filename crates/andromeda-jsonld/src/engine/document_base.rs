//! An NGSI-LD document has no base IRI.
//!
//! JSON-LD 1.1 lets a context definition written in place set a base IRI, which
//! a relative `@id` is resolved against on expansion and an `@id` is made
//! relative to on compaction (JSON-LD 1.1 API, Context Processing step 5.7,
//! IRI Expansion step 8, IRI Compaction step 10). ETSI GS CIM 009 v1.9.1
//! restricts every identifier member to a "Valid URI" (Tables 5.2.4-1, 5.2.6-1,
//! 5.2.8-1, 5.2.33-1 and 5.2.37-1), which a relative reference is not, and
//! gives a user `@context` no other use for a base. A `@base` a user `@context`
//! writes is therefore admitted and has no effect, wherever the context is
//! written, as JSON-LD gives none to the `@base` of a context it reads by
//! reference (JSON-LD 1.1 section 4.1.3).
//!
//! This module owns both halves of the rule. [`is_removable_base`] decides
//! which `@base` member is left out, wherever the entries of a `@context`
//! value are read: the value a document is processed under, a context document
//! checked before it is used or stored, a context document as the processor
//! reads it, so that an `@import` merges no base into the definition importing
//! it, and the context a forwarded request carries inline.
//! [`without_base_iri`] clears the active context every document is expanded
//! and compacted under once it is processed, and each property-scoped context
//! processed on top of it, whose own `@base` the processing applies.

use andromeda_json_literal::piece::{JsonKind, JsonPiece};
use iri_rs::{IriBuf, IriRef};
use jsonld::Context as ActiveContext;
use rdfx::BlankIdBuf;

/// Whether `value`, the value of a `@base` member, is one the broker leaves
/// out: `null`, or a string that is an IRI reference (JSON-LD 1.1 section
/// 9.15).
///
/// Any other value stays where it is written, so the context is refused as
/// one that is not valid JSON-LD.
#[must_use]
pub(crate) fn is_removable_base(value: JsonPiece<'_>) -> bool {
    match value.kind() {
        JsonKind::Null => true,
        JsonKind::String => value.as_str().is_some_and(|text| IriRef::parse(text.as_ref()).is_ok()),
        JsonKind::Boolean | JsonKind::Number | JsonKind::Array | JsonKind::Object => false,
    }
}

/// `context` with no base IRI, so no `@id` is resolved against one or made
/// relative to one.
#[must_use]
pub(crate) fn without_base_iri(mut context: ActiveContext<IriBuf, BlankIdBuf>) -> ActiveContext<IriBuf, BlankIdBuf> {
    context.set_base_iri(None);
    context
}

#[cfg(test)]
mod tests {
    use crate::engine::document_base::{is_removable_base, without_base_iri};
    use andromeda_json_literal::JsonLiteral;
    use iri_rs::IriBuf;
    use jsonld::Context;
    use rdfx::BlankIdBuf;

    /// Whether the `@base` value written as `text` is left out.
    fn removable(text: &str) -> bool {
        is_removable_base(JsonLiteral::admit(text).expect("admissible JSON").piece())
    }

    /// JSON-LD 1.1 section 9.15: "its value MUST be an IRI reference, or null".
    #[test]
    fn null_and_every_iri_reference_are_left_out() {
        for text in ["null", r#""http://example.org/things/""#, r#""urn:ngsi-ld:""#, r#""things/""#, r#""""#] {
            assert!(removable(text), "{text}");
        }
        let backslash = char::from(0x5C_u8);
        assert!(removable(&format!(r#""{backslash}u0074hings/""#)), "an escaped spelling of things/");
    }

    /// A value no `@base` takes stays, for the context to be refused.
    #[test]
    fn a_value_that_is_no_iri_reference_stays() {
        for text in ["true", "5", "[]", "{}", r#""a b""#, r#""http://example.org/a b""#] {
            assert!(!removable(text), "{text}");
        }
    }

    #[test]
    fn a_context_cleared_of_its_base_iri_has_none() {
        let base = IriBuf::new("http://example.org/things/".to_owned()).expect("an IRI");
        let context: Context<IriBuf, BlankIdBuf> = Context::new(Some(base));
        assert!(without_base_iri(context).base_iri().is_none());
    }
}
