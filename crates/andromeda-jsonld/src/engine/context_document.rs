//! A context document as the JSON-LD processor reads it.
//!
//! The loader holds every document it resolves in the form the processor
//! reads, prepared once when the document enters the broker: every embedded
//! core context reference is removed, in every `@context` slot the document
//! holds, so the authoritative core the broker appends last stays the single
//! occurrence ([`crate::core_context_precedence`]). A reference is a core
//! context reference when it resolves, against the URL the document is
//! prepared under, to a release of the core context, so a relative or
//! network-path reference to it is removed as an absolute one is. The core
//! context document itself is left untouched: that one *is* the definition,
//! not a redundant import of it.
//!
//! A `@base` at the top of the document's `@context` that is `null` or an IRI
//! reference is left out of that form too. JSON-LD gives the `@base` of a
//! context read by reference no effect (JSON-LD 1.1 section 4.1.3), but merges
//! an imported context into the definition importing it, `@base` included
//! (section 4.1.10), and JSON-LD 1.1 API Context Processing step 5.7 then
//! applies that base to the definition, failing a relative one that has no
//! base to resolve against. An NGSI-LD document has no base IRI, so an
//! `@import` brings none in, as a reference brings none. A `@base` that is
//! neither an IRI reference nor `null` stays, for the processor to refuse.
//!
//! Relative references are kept as written. JSON-LD 1.1 API section 4.1.2
//! step 5.2.6 processes a remote context with "the documentUrl of context
//! document for base URL", the final URL of the loaded document after
//! redirects and a followed alternate, so each reader resolves them against
//! that URL: the processor through the URL the loader hands it the document
//! under, and the broker's own walks through the loaded entry, which knows
//! that URL.
//!
//! What the document as written leaves in force last is read before the core
//! references are removed, and kept beside it as its [`ContextTail`].

use crate::{
    context_graph::reference_iri,
    context_subtree::local_context_document,
    context_tail::ContextTail,
    context_value::written_without_base,
    core_context::is_ngsi_ld_core_context_url,
    core_context_precedence::defines_nothing_but_an_import,
    loader::remote_document::ld_json_media_type,
};
use andromeda_json_literal::{JsonLiteral, admission::JsonLiteralError};
use andromeda_ngsi_ld_vocabulary::keyword;
use iri_rs::IriBuf;
use jsonld::RemoteDocument;
use jstrict::{Object, Value};
use std::borrow::Cow;

/// A context document, prepared for the JSON-LD processor.
#[derive(Debug)]
pub struct ContextDocument {
    /// The document in the processor's own JSON form.
    json: Value,
}

/// A prepared context document beside what the document as written leaves in
/// force last.
#[derive(Debug)]
pub(crate) struct PreparedContext {
    /// The document as the processor reads it.
    pub(crate) document: ContextDocument,
    /// What the document as written leaves in force last (clause 4.4).
    pub(crate) tail: ContextTail,
}

impl ContextDocument {
    /// Prepare `written`, the document resolved under `url`, for the
    /// processor.
    ///
    /// # Errors
    ///
    /// Returns [`JsonLiteralError::ProcessorText`] when the processor's reader
    /// refuses the admitted text.
    pub(crate) fn prepared(url: &IriBuf, written: &JsonLiteral) -> Result<PreparedContext, JsonLiteralError> {
        let tail = ContextTail::of_document(written.piece());
        let mut json = document_without_base(written)?.to_processor_json()?;
        if !is_ngsi_ld_core_context_url(url.as_ref()) {
            remove_embedded_core_references(&mut json, url);
        }
        Ok(PreparedContext {
            document: ContextDocument { json },
            tail,
        })
    }

    /// The remote document the processor reads, based on `base`.
    pub(crate) fn remote_document(&self, base: IriBuf) -> RemoteDocument<IriBuf> {
        // clone: the processor consumes its copy while the loader keeps the document
        RemoteDocument::new(Some(base), Some(ld_json_media_type()), self.json.clone())
    }

    /// The references the document's `@context` names, each resolved against
    /// `base`, the URL the processor resolves them against, when the document
    /// was loaded from one: a string entry of the slot (JSON-LD 1.1 API
    /// section 4.1.2 step 5.2) and an `@import` value (step 5.6).
    pub(crate) fn context_references(&self, base: Option<&IriBuf>) -> Vec<IriBuf> {
        let mut references = Vec::new();
        if let Value::Object(members) = &self.json
            && let Ok(Some(slot)) = members.get_unique(keyword::CONTEXT)
        {
            collect_slot_references(slot, base, &mut references);
        }
        references
    }

    /// The document in the processor's own JSON form.
    pub(crate) const fn json(&self) -> &Value {
        &self.json
    }
}

/// `document` with its `@context` written without the `@base` members an
/// NGSI-LD document gives no effect, or `document` itself when it carries none.
///
/// # Errors
///
/// Returns the [`JsonLiteralError`] of a document written again that is not
/// admissible JSON, which one read from an admitted document never is.
pub(crate) fn document_without_base(document: &JsonLiteral) -> Result<Cow<'_, JsonLiteral>, JsonLiteralError> {
    let Some(written) = document.piece().member(keyword::CONTEXT).and_then(written_without_base) else {
        return Ok(Cow::Borrowed(document));
    };
    let context = JsonLiteral::admit(&written)?;
    local_context_document(context.piece()).map(Cow::Owned)
}

/// Collect the references of one `@context` slot.
fn collect_slot_references(slot: &Value, base: Option<&IriBuf>, references: &mut Vec<IriBuf>) {
    match slot {
        Value::String(reference) => references.extend(reference_iri(reference.as_str(), base)),
        Value::Array(entries) => entries.iter().for_each(|entry| collect_slot_references(entry, base, references)),
        Value::Object(definition) => {
            if let Ok(Some(Value::String(import))) = definition.get_unique(keyword::IMPORT) {
                references.extend(reference_iri(import.as_str(), base));
            }
        }
        Value::Null | Value::Boolean(_) | Value::Number(_) => {}
    }
}

/// Whether `reference`, resolved against `base`, names a release of the core
/// context.
fn names_core_context(reference: &str, base: &IriBuf) -> bool {
    reference_iri(reference, Some(base)).is_some_and(|iri| is_ngsi_ld_core_context_url(iri.as_ref()))
}

/// Walk a document read from `base` and drop core context references from
/// every `@context`.
fn remove_embedded_core_references(value: &mut Value, base: &IriBuf) {
    match value {
        Value::Object(members) => {
            if let Ok(Some(context)) = members.get_unique_mut(keyword::CONTEXT) {
                strip_core_references_from_context_slot(context, base);
            }
            for (_, inner) in members.iter_mut() {
                remove_embedded_core_references(inner, base);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|item| remove_embedded_core_references(item, base)),
        Value::Null | Value::Boolean(_) | Value::Number(_) | Value::String(_) => {}
    }
}

/// Drop core context references from one `@context` slot.
///
/// Every core reference is dropped, so a slot that names the core twice is left
/// with none: the broker supplies the one authoritative copy, last.
fn strip_core_references_from_context_slot(context: &mut Value, base: &IriBuf) {
    match context {
        Value::String(reference) if names_core_context(reference.as_str(), base) => {
            *context = Value::Array(Vec::new().into());
        }
        Value::Array(items) => {
            items.retain(|item| !item.as_str().is_some_and(|reference| names_core_context(reference, base)));
            for item in items.iter_mut() {
                if let Value::Object(definition) = item {
                    drop_core_import(definition, base);
                }
                remove_embedded_core_references(item, base);
            }
        }
        Value::Object(definition) => {
            drop_core_import(definition, base);
            remove_embedded_core_references(context, base);
        }
        Value::Null | Value::Boolean(_) | Value::Number(_) | Value::String(_) => {}
    }
}

/// Drop an `@import` of a core context from one context definition of a
/// document read from `base`, emptying a definition that defined nothing else
/// ([`defines_nothing_but_an_import`]).
fn drop_core_import(definition: &mut Object, base: &IriBuf) {
    let imports_core = matches!(definition.get_unique(keyword::IMPORT), Ok(Some(Value::String(import))) if names_core_context(import.as_str(), base));
    if !imports_core {
        return;
    }
    if defines_nothing_but_an_import(definition.iter().map(|entry| entry.key.as_str())) {
        *definition = Object::new();
    } else {
        // The admitted document names every member once, so this removes the
        // one import.
        definition.remove(keyword::IMPORT).for_each(drop);
    }
}

#[cfg(test)]
mod tests {
    use crate::{context_tail::ContextTail, engine::context_document::ContextDocument};
    use andromeda_json_literal::JsonLiteral;
    use andromeda_ngsi_ld_vocabulary::{
        NGSI_LD_CORE_CONTEXT_URL,
        core_context::{NGSI_LD_CORE_CONTEXT_V10_URL, NGSI_LD_CORE_CONTEXT_V13_URL, NGSI_LD_CORE_CONTEXT_V18_URL},
    };
    use iri_rs::IriBuf;
    use jstrict::Print;
    use sonic_rs::{JsonContainerTrait, Value, json};

    fn url(value: &str) -> IriBuf {
        IriBuf::new(value.to_owned()).expect("a valid URL")
    }

    /// Prepare `document` as if it were loaded from `url`, and read the
    /// prepared copy back as JSON.
    fn prepare(at: &str, document: &Value) -> (Value, ContextTail) {
        let written = JsonLiteral::admit(&document.to_string()).expect("an admissible document");
        let prepared = ContextDocument::prepared(&url(at), &written).expect("the document prepares");
        let read = sonic_rs::from_str(&prepared.document.json().compact_print().to_string()).expect("the prepared document is JSON");
        (read, prepared.tail)
    }

    #[test]
    fn a_user_context_importing_the_core_loses_only_that_redundant_import() {
        let (normalized, tail) = prepare(
            "https://example.com/compound.jsonld",
            &json!({ "@context": [NGSI_LD_CORE_CONTEXT_URL.as_str(), { "location": "https://example.com/location" }] }),
        );

        pretty_assertions::assert_eq!(normalized, json!({ "@context": [{ "location": "https://example.com/location" }] }));
        pretty_assertions::assert_eq!(tail, ContextTail::LocalDefinitions);
    }

    #[test]
    fn a_context_slot_naming_the_core_twice_is_left_with_none() {
        let (normalized, _) = prepare(
            "https://example.com/twice.jsonld",
            &json!({ "@context": [NGSI_LD_CORE_CONTEXT_URL.as_str(), NGSI_LD_CORE_CONTEXT_URL.as_str(), { "speed": "https://example.com/speed" }] }),
        );

        pretty_assertions::assert_eq!(normalized, json!({ "@context": [{ "speed": "https://example.com/speed" }] }));
    }

    /// Clause 4.4 and Annex C.8: what the document leaves in force last is read
    /// from the document as written, before its core reference is dropped for
    /// processing.
    #[test]
    fn a_document_ending_with_the_core_keeps_that_fact_although_the_reference_is_dropped() {
        let (normalized, tail) = prepare(
            "https://example.com/compound.jsonld",
            &json!({ "@context": ["https://example.com/terms.jsonld", NGSI_LD_CORE_CONTEXT_URL.as_str()] }),
        );

        pretty_assertions::assert_eq!(normalized, json!({ "@context": ["https://example.com/terms.jsonld"] }));
        pretty_assertions::assert_eq!(tail, ContextTail::CurrentCore);
    }

    /// JSON-LD 1.1 section 4.1.10 and clause 5.5.7: an imported core is an
    /// earlier, protected occurrence exactly as a referenced one is, so the
    /// import is dropped in every release.
    #[test]
    fn an_imported_core_of_any_release_is_dropped() {
        for core in [
            NGSI_LD_CORE_CONTEXT_V10_URL,
            NGSI_LD_CORE_CONTEXT_V13_URL,
            NGSI_LD_CORE_CONTEXT_V18_URL,
            NGSI_LD_CORE_CONTEXT_URL,
        ] {
            let (normalized, _) = prepare(
                "https://example.com/importing.jsonld",
                &json!({ "@context": { "@import": core.as_str(), "speed": "https://example.com/speed" } }),
            );

            pretty_assertions::assert_eq!(normalized, json!({ "@context": { "speed": "https://example.com/speed" } }), "{core}");
        }
        let (in_array, _) = prepare(
            "https://example.com/importing.jsonld",
            &json!({ "@context": ["https://example.com/a.jsonld", { "@import": NGSI_LD_CORE_CONTEXT_V18_URL.as_str() }] }),
        );
        pretty_assertions::assert_eq!(in_array, json!({ "@context": ["https://example.com/a.jsonld", {}] }));
    }

    /// A definition that imported the core and set nothing else but `@version`
    /// or `@protected` defined nothing of its own, so nothing of it remains
    /// once the import is dropped.
    #[test]
    fn a_definition_left_with_only_version_or_protected_after_its_core_import_is_emptied() {
        for remainder in [
            json!({ "@version": 1.1 }),
            json!({ "@protected": true }),
            json!({ "@version": 1.1, "@protected": true }),
        ] {
            let mut definition = remainder.as_object().expect("an object").clone();
            definition.insert("@import", json!(NGSI_LD_CORE_CONTEXT_V18_URL.as_str()));

            let (normalized, _) = prepare("https://example.com/importing.jsonld", &json!({ "@context": definition }));

            pretty_assertions::assert_eq!(normalized, json!({ "@context": {} }), "{remainder} should leave nothing behind");
        }
        let (with_a_term, _) = prepare(
            "https://example.com/importing.jsonld",
            &json!({ "@context": { "@import": NGSI_LD_CORE_CONTEXT_URL.as_str(), "@version": 1.1, "speed": "https://example.com/speed" } }),
        );
        pretty_assertions::assert_eq!(with_a_term, json!({ "@context": { "@version": 1.1, "speed": "https://example.com/speed" } }));
    }

    #[test]
    fn an_import_of_a_user_context_is_kept() {
        let document = json!({ "@context": { "@import": "https://example.com/base.jsonld", "speed": "https://example.com/speed" } });
        let (normalized, _) = prepare("https://example.com/importing.jsonld", &document);

        pretty_assertions::assert_eq!(normalized, document);
    }

    #[test]
    fn the_core_context_document_itself_is_left_alone() {
        let core_url = IriBuf::from(NGSI_LD_CORE_CONTEXT_URL);
        let payload = json!({ "@context": [core_url.as_str(), { "location": "https://example.com/location" }] });

        let (normalized, _) = prepare(core_url.as_str(), &payload);

        pretty_assertions::assert_eq!(normalized, payload);
    }

    /// JSON-LD 1.1 API section 4.1.2 step 5.2.6 resolves a remote context's
    /// relative references against the URL it was finally read from, which
    /// each reader knows, so the prepared document keeps them as written: in
    /// the top-level slot, in an `@import` and in a scoped context.
    #[test]
    fn relative_references_are_kept_as_written() {
        let document = json!({ "@context": [
            "base.jsonld",
            "https://other.example.com/absolute.jsonld",
            { "@import": "../shared.jsonld", "@vocab": "relative-vocab#", "scoped": { "@id": "https://example.com/scoped", "@context": "scoped.jsonld" } }
        ] });
        let (prepared, _) = prepare("https://example.com/terms.jsonld", &document);

        pretty_assertions::assert_eq!(prepared, document);
    }

    /// An NGSI-LD document has no base IRI, so the form the processor reads
    /// leaves out a `@base` that is `null` or an IRI reference, at the top of
    /// the `@context` and in an element of it, and reads what the document
    /// leaves in force last from the document as written.
    #[test]
    fn a_base_that_is_null_or_an_iri_reference_is_left_out() {
        let speed = json!({ "speed": "https://example.com/speed" });
        for base in [json!("things/"), json!(null), json!("https://example.com/things/")] {
            let (alone, tail) = prepare(
                "https://example.com/based.jsonld",
                &json!({ "@context": { "@base": base, "speed": "https://example.com/speed" } }),
            );
            pretty_assertions::assert_eq!(alone, json!({ "@context": speed }), "{base}");
            pretty_assertions::assert_eq!(tail, ContextTail::LocalDefinitions, "{base}");
            let (listed, _) = prepare(
                "https://example.com/based.jsonld",
                &json!({ "@context": ["https://example.com/terms.jsonld", { "@base": base }, speed] }),
            );
            pretty_assertions::assert_eq!(listed, json!({ "@context": ["https://example.com/terms.jsonld", {}, speed] }), "{base}");
        }
    }

    /// JSON-LD 1.1 section 9.15: a `@base` that is neither an IRI reference
    /// nor `null` stays, for the processor to refuse.
    #[test]
    fn a_base_that_is_no_iri_reference_stays() {
        for base in [json!(true), json!("a b")] {
            let document = json!({ "@context": { "@base": base, "speed": "https://example.com/speed" } });
            let (prepared, _) = prepare("https://example.com/based.jsonld", &document);

            pretty_assertions::assert_eq!(prepared, document, "{base}");
        }
    }

    /// A reference that resolves against the document's URL to the core
    /// context is that core reference however it is spelled: relative, as a
    /// network-path reference, or as an `@import`.
    #[test]
    fn a_relative_core_reference_is_dropped_as_the_absolute_one_is() {
        let location = json!({ "location": "https://example.org/loc" });
        for core in [
            "ngsi-ld-core-context-v1.9.jsonld",
            "//uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.9.jsonld",
            "./ngsi-ld-core-context-v1.8.jsonld",
        ] {
            let (normalized, _) = prepare("https://uri.etsi.org/ngsi-ld/v1/custom.jsonld", &json!({ "@context": [core, location] }));
            pretty_assertions::assert_eq!(normalized, json!({ "@context": [location] }), "{core}");
            let (alone, _) = prepare("https://uri.etsi.org/ngsi-ld/v1/custom.jsonld", &json!({ "@context": core }));
            pretty_assertions::assert_eq!(alone, json!({ "@context": [] }), "{core}");
        }
        let (imported, _) = prepare(
            "https://uri.etsi.org/ngsi-ld/v1/custom.jsonld",
            &json!({ "@context": { "@import": "ngsi-ld-core-context-v1.9.jsonld", "location": "https://example.org/loc" } }),
        );
        pretty_assertions::assert_eq!(imported, json!({ "@context": { "location": "https://example.org/loc" } }));
    }

    /// The same relative reference read from another directory names another
    /// document, which is kept.
    #[test]
    fn a_relative_reference_resolving_elsewhere_is_kept() {
        let document = json!({ "@context": ["ngsi-ld-core-context-v1.9.jsonld", { "location": "https://example.org/loc" }] });
        let (normalized, _) = prepare("https://example.com/contexts/custom.jsonld", &document);

        pretty_assertions::assert_eq!(normalized, document);
    }

    /// The reference walk follows the string entries and the `@import` of the
    /// document's own slot, resolved against the URL it was loaded from.
    #[test]
    fn the_references_of_the_slot_are_resolved_against_the_document_url() {
        let written = JsonLiteral::admit(&json!({ "@context": ["next.jsonld", { "@import": "https://example.com/imported.jsonld" }] }).to_string())
            .expect("an admissible document");
        let prepared = ContextDocument::prepared(&url("https://example.com/a/doc.jsonld"), &written).expect("prepares");

        let references = prepared.document.context_references(Some(&url("https://example.com/a/doc.jsonld")));

        pretty_assertions::assert_eq!(
            references,
            vec![url("https://example.com/a/next.jsonld"), url("https://example.com/imported.jsonld")]
        );
        pretty_assertions::assert_eq!(prepared.document.context_references(None), vec![url("https://example.com/imported.jsonld")]);
    }
}
