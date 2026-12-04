//! Whether a `@context` document holds a valid JSON-LD context, before the
//! broker stores or uses it: one a client hands over to Add @context, or one
//! downloaded for a request or a reload.
//!
//! ETSI GS CIM 009 v1.9.1 applies the JSON and JSON-LD validation of clause
//! 5.5.4 to a `@context` a client adds (clause 5.13.2.4) and to one a reload
//! downloads (clause 5.13.5.4), and clause 5.5.6 refuses an invalid remote
//! `@context` a request names; each operation names the error type its own
//! refusal is answered with. The document's `@context` is read as the JSON-LD
//! processor reads a context document and, when that needs no other document,
//! processed as the processor processes it, against an empty active context,
//! with the result discarded.
//!
//! A `@context` that names another document, by URL or by `@import` at any
//! depth, is checked only as far as its syntax: processing it needs that
//! document, and the check retrieves nothing.
//!
//! Every document checked here is read by reference, and JSON-LD gives the
//! `@base` of a context it reads by reference no effect (JSON-LD 1.1 section
//! 4.1.3). A `@base` an NGSI-LD document gives no effect is therefore left out
//! of the definitions at the top of the `@context` before it is processed, so a
//! relative one is not resolved against a base no document has; any other
//! value stays and is refused as the context syntax it violates.

use crate::{
    context_subtree::local_context_document,
    context_value::written_without_base,
    engine::{
        context_fault_reading::{extraction_failure, processing_fault},
        expansion_context::processing_options,
        processing_warning::LoggedWarnings,
    },
    loader::error::InvalidContextDocument,
};
use andromeda_json_literal::{JsonLiteral, admission::JsonLiteralError};
use andromeda_ngsi_ld_vocabulary::keyword;
use jsonld::{
    Context as ActiveContext,
    ExtractContext,
    NoLoader,
    context_processing::{Process, algorithm::requires_loader},
};
use rdfx::vocabulary::no_vocabulary_mut;
use std::{borrow::Cow, sync::Arc};

/// Check that `document`, a JSON object with a top-level `@context` member,
/// holds a valid JSON-LD context.
///
/// # Errors
///
/// Returns [`InvalidContextDocument::InvalidContext`] when the `@context` is
/// not valid JSON-LD, naming the term, keyword or member it is wrong in, and
/// [`InvalidContextDocument::NotJson`] when the processor's reader refuses the
/// document.
pub async fn check_context_document(document: &JsonLiteral) -> Result<(), InvalidContextDocument> {
    let not_json = |error| InvalidContextDocument::NotJson(Arc::new(error));
    let document = without_base(document).map_err(not_json)?;
    let value = document.to_processor_json().map_err(not_json)?;
    let context = value.into_ld_context().map_err(|error| extraction_failure(&error))?;
    if requires_loader(&context) {
        return Ok(());
    }
    context
        .process_full(
            no_vocabulary_mut(),
            &ActiveContext::new(None),
            &NoLoader,
            None,
            processing_options(),
            LoggedWarnings,
        )
        .await
        .map(|_| ())
        .map_err(|error| InvalidContextDocument::InvalidContext(processing_fault(&error)))
}

/// `document` with its `@context` written without the `@base` members an
/// NGSI-LD document gives no effect, or `document` itself when it carries none.
fn without_base(document: &JsonLiteral) -> Result<Cow<'_, JsonLiteral>, JsonLiteralError> {
    let Some(written) = document.piece().member(keyword::CONTEXT).and_then(written_without_base) else {
        return Ok(Cow::Borrowed(document));
    };
    let context = JsonLiteral::admit(&written)?;
    local_context_document(context.piece()).map(Cow::Owned)
}

#[cfg(test)]
mod tests {
    use crate::{context_fault::ContextFault, engine::context_document_check::check_context_document, loader::error::InvalidContextDocument};
    use andromeda_json_literal::JsonLiteral;

    async fn checked(document: &str) -> Result<(), InvalidContextDocument> {
        check_context_document(&JsonLiteral::admit(document).expect("admissible")).await
    }

    /// The fault a refused document reports.
    async fn fault(document: &str) -> ContextFault {
        match checked(document).await {
            Err(InvalidContextDocument::InvalidContext(fault)) => fault,
            other => panic!("expected an invalid @context for {document}, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_valid_context_is_accepted() {
        for document in [
            r#"{"@context": {"speed": "https://example.org/speed"}}"#,
            r#"{"@context": {"speed": {"@id": "https://example.org/speed", "@type": "@id", "@container": "@set"}}}"#,
            r#"{"@context": null}"#,
            r#"{"@context": []}"#,
        ] {
            assert!(checked(document).await.is_ok(), "{document}");
        }
    }

    /// The check retrieves nothing, so a `@context` naming another document is
    /// processed no further than its syntax, however its own definitions would
    /// process once that document is read.
    #[tokio::test]
    async fn a_context_naming_another_document_is_checked_only_for_its_syntax() {
        for document in [
            r#"{"@context": "https://example.org/remote.jsonld"}"#,
            r#"{"@context": ["https://example.org/remote.jsonld", {"a": "b:x", "b": "a:y"}]}"#,
            r#"{"@context": {"@import": "https://example.org/remote.jsonld", "speed": "https://example.org/speed"}}"#,
            r#"{"@context": {"speed": {"@id": "https://example.org/speed", "@context": "https://example.org/scoped.jsonld"}}}"#,
        ] {
            assert!(checked(document).await.is_ok(), "{document}");
        }
        assert!(matches!(
            fault(r#"{"@context": ["https://example.org/remote.jsonld", {"speed": 5}]}"#).await,
            ContextFault::TermDefinitionKind { .. }
        ));
    }

    #[tokio::test]
    async fn every_invalid_context_is_refused() {
        for document in [
            r#"{"@context": {"speed": 5}}"#,
            r#"{"@context": {"speed": true}}"#,
            r#"{"@context": "not a url"}"#,
            r#"{"@context": {"@type": "https://example.org/t"}}"#,
            r#"{"@context": {"speed": {"@id": 5}}}"#,
            r#"{"@context": {"a": "b:x", "b": "a:y"}}"#,
            r#"{"@context": {"speed": {"@id": "https://example.org/speed", "@container": "@bogus"}}}"#,
        ] {
            assert!(matches!(checked(document).await, Err(InvalidContextDocument::InvalidContext(_))), "{document}");
        }
    }

    /// JSON-LD 1.1 section 4.1.3: a context read by reference has its `@base`
    /// given no effect, so a relative or `null` `@base` is admitted, at the
    /// top of the `@context` and in an element of it.
    #[tokio::test]
    async fn a_base_that_is_an_iri_reference_or_null_is_admitted() {
        for document in [
            r#"{"@context": {"@base": "things/"}}"#,
            r#"{"@context": {"@base": "things/", "speed": "https://example.org/speed"}}"#,
            r#"{"@context": [{"@base": "things/"}, {"speed": "https://example.org/speed"}]}"#,
            r#"{"@context": {"@base": null, "speed": "https://example.org/speed"}}"#,
            r#"{"@context": {"@base": "http://example.org/things/"}}"#,
        ] {
            assert!(checked(document).await.is_ok(), "{document}");
        }
    }

    /// JSON-LD 1.1 section 9.15: a `@base` that is neither an IRI reference
    /// nor `null` is refused as the context syntax it violates.
    #[tokio::test]
    async fn a_base_that_is_no_iri_reference_is_refused() {
        assert!(matches!(
            fault(r#"{"@context": {"@base": true, "speed": "https://example.org/speed"}}"#).await,
            ContextFault::MemberKind { .. }
        ));
        assert!(matches!(
            checked(r#"{"@context": {"@base": "a b"}}"#).await,
            Err(InvalidContextDocument::InvalidContext(_))
        ));
    }

    /// JSON-LD 1.1 API section 4.2.2, Create Term Definition step 4: a
    /// context may define `@type` with `@protected` alone.
    #[tokio::test]
    async fn a_protected_type_definition_without_a_container_is_accepted() {
        assert!(checked(r#"{"@context": {"@type": {"@protected": true}}}"#).await.is_ok());
    }

    #[tokio::test]
    async fn a_refusal_reads_as_a_statement_about_the_context() {
        let Err(refusal) = checked(r#"{"@context": {"a": "b:x", "b": "a:y"}}"#).await else {
            panic!("a cyclic IRI mapping is refused");
        };
        pretty_assertions::assert_eq!(refusal.to_string(), r#"the @context cannot define the term "a": cyclic IRI mapping"#);
    }
}
