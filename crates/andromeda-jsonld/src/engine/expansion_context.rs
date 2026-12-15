//! A request `@context`, processed once into the active context expansion
//! reads.
//!
//! The JSON-LD processor turns the `@context` a [`ContextSpec`] resolves to
//! (clause 5.5.7: the request's own context first, the core context appended
//! last, and processed over every context one that does not propagate rolls
//! back to) into an active context before it reads a single member of a
//! document.
//! Nothing of that depends on the document, so [`ExpansionContext`] does it
//! once and keeps the result: a typed expansion of the request decides every
//! term against [`ExpansionContext::active`], a single term is expanded
//! against it, and the processor, when a document
//! needs it, starts from the same active context instead of processing the
//! `@context` again ([`ExpansionContext::expand_text`]).
//!
//! JSON-LD 1.1 applies a term's property-scoped context to the object written
//! under that term. The one the core context declares (`ngsildproof`, clause
//! 4.5.2.2) and any a context source's context declares are processed here, on
//! top of the root active context, so a synchronous walker can descend into
//! them without a loader.

#[cfg(test)]
use crate::engine::processor::count_document_expansion;
use crate::{
    context_fault::FaultyContext,
    context_graph::check_context_graph,
    context_spec::ContextSpec,
    context_terms::context_terms,
    document_context::processed_context,
    engine::{
        context_syntax::context_syntax,
        document_base::without_base_iri,
        expansion_context_id::ExpansionContextId,
        processing_warning::LoggedWarnings,
        processor::JsonLdEngine,
        processor_text::ProcessorTextError,
        rolled_back_context::{RolledBackContextError, with_core_in_rolled_back_contexts},
    },
    error::{JsonLdError, context_error_of_processing},
    loader::http::HttpContextLoader,
};
use andromeda_ngsi_ld_representation::{compact_node::context_reading::ContextReading, context_terms::ContextTerms};
use iri_rs::IriBuf;
use jsonld::{
    Context as ActiveContext,
    ExpandError,
    ExpandedDocument,
    context::BindingRef,
    context_processing::{Options as ProcessingOptions, Process},
    expansion::{Options as ExpansionOptions, SliceExpansionError, expand_slice_in_document_context},
};
use moka::future::Cache;
use rdfx::{BlankIdBuf, vocabulary::no_vocabulary_mut};
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock},
};

/// How many distinct processed contexts are kept.
///
/// Only combinations of the released core contexts qualify, so the working
/// set is a handful of entries.
const CAPACITY: u64 = 16;

/// Processed contexts built only from documents embedded in the broker, keyed
/// by the resolved `@context` they were processed from.
///
/// Process-wide rather than per engine: an embedded core context is the same
/// document for every engine of the process, and no engine can make a core
/// context URL resolve to anything else. Kept for the life of the process: the
/// term memo of each kept context is capped, so its size does not grow with the
/// attribute names written.
static EMBEDDED_CONTEXTS: LazyLock<Cache<Arc<str>, Arc<ExpansionContext>>> = LazyLock::new(|| Cache::builder().max_capacity(CAPACITY).build());

/// The active context one request is expanded under.
#[derive(derive_more::Debug)]
pub struct ExpansionContext {
    /// This processing of the `@context`, distinct from every other one, so
    /// what was decided against it can be kept under it.
    id: ExpansionContextId,
    /// The active context the request's `@context` processed into.
    #[debug(skip)]
    active: ActiveContext<IriBuf, BlankIdBuf>,
    /// The property-scoped context of every root term that declares one,
    /// processed on top of [`ExpansionContext::active`].
    #[debug(skip)]
    property_scoped: HashMap<Box<str>, ActiveContext<IriBuf, BlankIdBuf>>,
    /// The terms [`ExpansionContext::active`] defines for core terms and the
    /// terms of it whose container reshapes what is written under them, which
    /// a compact document written under it is read through, and the terms the
    /// clause 4.6.4 key rule reads a value written under it through.
    terms: Arc<ContextTerms>,
}

impl ExpansionContext {
    /// The identity of this processed context.
    ///
    /// Two operations see the same identity only while the documents the
    /// context was processed from are still the ones the loader resolves.
    #[must_use]
    pub const fn id(&self) -> ExpansionContextId {
        self.id
    }

    /// The active context every term of the request is decided against.
    #[must_use]
    pub const fn active(&self) -> &ActiveContext<IriBuf, BlankIdBuf> {
        &self.active
    }

    /// The aliases and containers of the context, which a compact document
    /// written under it is read through, and its expansion key terms, which
    /// the clause 4.6.4 key rule reads a written value through.
    #[must_use]
    pub const fn terms(&self) -> &Arc<ContextTerms> {
        &self.terms
    }

    /// How a document compacted under the context is read: without the
    /// containers of its terms, through its aliases.
    #[must_use]
    pub fn reading(&self) -> ContextReading<'_> {
        self.terms.reading()
    }

    /// The active context JSON-LD 1.1 expansion switches to for an object
    /// written under `term`, when `term` is defined at the root of
    /// [`ExpansionContext::active`] with a property-scoped context.
    ///
    /// Valid only for an object reached through root-level terms alone: a
    /// scoped context entered on the way changes what the next one is
    /// processed on top of.
    #[must_use]
    pub fn property_scoped(&self, term: &str) -> Option<&ActiveContext<IriBuf, BlankIdBuf>> {
        self.property_scoped.get(term)
    }

    /// Expand the JSON text of a compact document with the JSON-LD processor,
    /// starting from this active context.
    ///
    /// The document is expected to carry no `@context` of its own: the
    /// request's context is the one this was processed from, and the document
    /// is expanded as it would be with that context written in it, so a
    /// context that does not propagate applies to the entity and is rolled back
    /// on every node object below it. One it does carry is processed on top, as
    /// the processor always does. The text is parsed by the processor's own
    /// non-recursive reader and dropped before this returns.
    ///
    /// # Errors
    ///
    /// Returns [`JsonLdError::ProcessorText`] for text that is not JSON, and
    /// the expansion failure, typed as the processor types it, otherwise.
    pub async fn expand_text(&self, engine: &JsonLdEngine, text: &[u8]) -> Result<ExpandedDocument<IriBuf, BlankIdBuf>, JsonLdError> {
        #[cfg(test)]
        count_document_expansion();
        expand_slice_in_document_context(
            text,
            no_vocabulary_mut(),
            self.active.clone(),
            None,
            engine.loader(),
            ExpansionOptions::default(),
            (),
        )
        .await
        .map_err(|error| match error {
            SliceExpansionError::Syntax(error) => JsonLdError::from(ProcessorTextError::from(error)),
            SliceExpansionError::Expansion(error) => JsonLdError::from(ExpandError::Expansion(error)),
        })
    }

    /// Resolve and process the `@context` a spec selects, as a document
    /// written under it is processed, into an active context with no base IRI:
    /// an NGSI-LD document has none, so a relative `@id` is expanded to the
    /// text it is written as. The property-scoped contexts kept beside it are
    /// processed on top of it and cleared of a base IRI alike. The processor
    /// route ([`ExpansionContext::expand_text`]) processes a scoped context
    /// again where a document enters it, with JSON-LD 1.1 API Context
    /// Processing step 5.7 in force, so a `@base` written in a scoped context
    /// would set a base there; none reaches it, since clause 5.5.7 refuses a
    /// user `@context` holding a scoped context at admission and the core
    /// context sets no `@base`.
    async fn prepare(spec: &ContextSpec, loader: &HttpContextLoader) -> Result<ExpansionContext, JsonLdError> {
        let resolved = processed_context(spec, loader.hosted_contexts());
        check_context_graph(loader, &resolved).await?;
        let unprocessed = context_syntax(&resolved)?;
        let processed = without_base_iri(
            unprocessed
                .process_full(
                    no_vocabulary_mut(),
                    &ActiveContext::new(None),
                    loader,
                    None,
                    processing_options(),
                    LoggedWarnings,
                )
                .await
                .map_err(|error| context_error_of_processing(&error, FaultyContext::named_by(spec)))?
                .into_processed(),
        );
        let active = with_core_in_rolled_back_contexts(processed, loader, processing_options(), without_base_iri)
            .await
            .map_err(|error| match error {
                RolledBackContextError::CoreSyntax(error) => *error,
                RolledBackContextError::Processing(error) => context_error_of_processing(&error, FaultyContext::named_by(spec)),
            })?;
        let property_scoped = property_scoped_contexts(&active, loader).await;
        let terms = Arc::new(context_terms(&active));
        Ok(ExpansionContext {
            id: ExpansionContextId::fresh(),
            active,
            property_scoped,
            terms,
        })
    }
}

impl JsonLdEngine {
    /// The active context a document written under `spec` is expanded under.
    ///
    /// A context built only from documents the broker embeds is kept for the
    /// whole process; any other is kept on this engine while every document
    /// it was processed from stays what the loader resolves.
    ///
    /// # Errors
    ///
    /// Returns [`JsonLdError::ContextGraph`] for references that cycle or nest
    /// too deep, the context-loading variant of a context that does not
    /// resolve, and the processing failure of one that does not process.
    pub async fn expansion_context(&self, spec: &ContextSpec) -> Result<Arc<ExpansionContext>, JsonLdError> {
        let Some(key) = spec.embedded_context_key() else {
            let loader = self.loader();
            return self
                .expansion_contexts()
                .get_or_prepare(spec.context_key(), loader, || ExpansionContext::prepare(spec, loader))
                .await;
        };
        if let Some(cached) = EMBEDDED_CONTEXTS.get(&key).await {
            return Ok(cached);
        }
        let prepared = Arc::new(ExpansionContext::prepare(spec, self.loader()).await?);
        EMBEDDED_CONTEXTS.insert(key, Arc::clone(&prepared)).await;
        Ok(prepared)
    }
}

/// The context processing options expansion processes a document's
/// `@context` with.
pub(crate) fn processing_options() -> ProcessingOptions {
    ProcessingOptions::from(ExpansionOptions::default())
}

/// Process the property-scoped context of every root term that declares one.
///
/// A scoped context that does not process is left out rather than failing the
/// request: expansion processes it only for an object actually written under
/// that term, and a walker meeting a term it holds no context for leaves the
/// document to the processor, which reports the failure where it occurs.
async fn property_scoped_contexts(
    active: &ActiveContext<IriBuf, BlankIdBuf>,
    loader: &HttpContextLoader,
) -> HashMap<Box<str>, ActiveContext<IriBuf, BlankIdBuf>> {
    let mut scoped = HashMap::new();
    for binding in active.definitions() {
        let BindingRef::Normal(term, definition) = binding else {
            continue;
        };
        let Some(local) = definition.context.as_deref() else {
            continue;
        };
        let base_url = definition.base_url().cloned();
        if let Ok(processed) = local
            .process_full(
                no_vocabulary_mut(),
                active,
                loader,
                base_url,
                processing_options().with_override(),
                LoggedWarnings,
            )
            .await
        {
            scoped.insert(Box::from(term.as_str()), without_base_iri(processed.into_processed()));
        }
    }
    scoped
}

#[cfg(test)]
mod tests {
    use crate::{
        context_cache::ContextCache,
        context_fault::{ContextFault, FaultyContext},
        context_spec::ContextSpec,
        engine::{key_expansion::expand_key, preloaded_engine::engine_preloading, processor::JsonLdEngine},
        error::JsonLdError,
        loader::replaceable_row::ReplaceableRow,
        operation_hit_scope::run_in_operation_scope,
        test_documents::literal,
    };
    use andromeda_ngsi_ld_vocabulary::NGSI_LD_CORE_CONTEXT_URL;
    use iri_rs::IriBuf;
    use jsonld::{
        Context,
        Environment,
        Id,
        NoLoader,
        Term,
        context::MAX_ENTRIES,
        context_processing::{
            Warning,
            algorithm::{Action, expand_iri_simple},
        },
        syntax::{ExpandableRef, IntoJsonWithContext, Nullable},
    };
    use jsonld_syntax::{ErrorCode, context::definition::KeyOrKeyword};
    use jstrict::Print;
    use rdfx::{
        BlankIdBuf,
        vocabulary::{no_vocabulary, no_vocabulary_mut},
    };
    use sonic_rs::json;
    use std::{sync::Arc, thread};

    /// An engine that resolves only what is embedded, never the network.
    fn offline_engine() -> JsonLdEngine {
        JsonLdEngine::builder().allow_remote(false).build().expect("engine builds")
    }

    /// The IRI `term` expands to as an expanded member key.
    fn key_iri(context: &Context<IriBuf, BlankIdBuf>, term: &str) -> String {
        let mut warnings = ();
        let mut environment = Environment {
            vocabulary: no_vocabulary_mut(),
            loader: &NoLoader,
            warnings: &mut warnings,
        };
        let expanded = expand_iri_simple::<Warning, _, _, _>(
            &mut environment,
            context,
            Nullable::Some(ExpandableRef::String(term)),
            false,
            Some(Action::Keep),
        )
        .expect("keep never rejects")
        .expect("keep never drops");
        match expanded.as_ref() {
            Term::Id(Id::Valid(id)) => id.to_string(),
            Term::Null | Term::Id(Id::Invalid(_)) | Term::Keyword(_) => panic!("{term} expands to no IRI"),
        }
    }

    #[tokio::test]
    async fn the_shared_core_contexts_term_memo_stays_capped_under_more_distinct_terms_than_the_cap() {
        let engine = offline_engine();
        let context = engine.expansion_context(&ContextSpec::none()).await.expect("the core context processes");

        for i in 0..2 * MAX_ENTRIES {
            key_iri(context.active(), &format!("attribute{i}"));
        }

        let memoised = context.active().term_resolution_cache().len();
        assert!(memoised > 0 && memoised <= MAX_ENTRIES, "the term memo holds {memoised} entries");
        pretty_assertions::assert_eq!(key_iri(context.active(), "location"), "https://uri.etsi.org/ngsi-ld/location");
    }

    #[tokio::test]
    async fn the_core_context_decides_a_core_term_and_the_default_vocabulary_the_rest() {
        let engine = offline_engine();
        let context = engine.expansion_context(&ContextSpec::none()).await.expect("the core context processes");

        pretty_assertions::assert_eq!(key_iri(context.active(), "location"), "https://uri.etsi.org/ngsi-ld/location");
        pretty_assertions::assert_eq!(key_iri(context.active(), "speed"), "https://uri.etsi.org/ngsi-ld/default-context/speed");
    }

    /// Clause 5.5.7: the core context is appended last, so a user context
    /// redefining a core term leaves the core definition in force.
    #[tokio::test]
    async fn a_user_context_cannot_redefine_a_core_term() {
        let engine = offline_engine();
        let spec = ContextSpec::from_body(literal(
            &json!({ "location": "https://example.org/location", "speed": "https://example.org/speed" }),
        ));
        let context = engine.expansion_context(&spec).await.expect("the context processes");

        pretty_assertions::assert_eq!(key_iri(context.active(), "location"), "https://uri.etsi.org/ngsi-ld/location");
        pretty_assertions::assert_eq!(key_iri(context.active(), "speed"), "https://example.org/speed");
    }

    #[tokio::test]
    async fn the_core_proof_term_carries_its_processed_scoped_context() {
        let engine = offline_engine();
        let context = engine.expansion_context(&ContextSpec::none()).await.expect("the core context processes");

        let scoped = context.property_scoped("ngsildproof").expect("ngsildproof declares a scoped context");
        pretty_assertions::assert_eq!(key_iri(scoped, "entityIdSealed"), "https://uri.etsi.org/ngsi-ld/entityIdSealed");
        assert!(context.property_scoped("location").is_none());
    }

    #[tokio::test]
    async fn a_context_preloaded_by_url_is_processed_before_the_core_context() {
        let engine = engine_preloading(&[(
            "https://example.org/ctx.jsonld".to_owned(),
            json!({ "@context": { "speed": "https://example.org/speed" } }),
        )]);
        let spec = ContextSpec::from_link(IriBuf::new("https://example.org/ctx.jsonld".to_owned()).expect("an IRI"));
        let context = engine.expansion_context(&spec).await.expect("the context processes");

        pretty_assertions::assert_eq!(key_iri(context.active(), "speed"), "https://example.org/speed");
    }

    /// An engine reading every context from one stored row it can replace.
    fn engine_over(row: &Arc<ReplaceableRow>) -> JsonLdEngine {
        JsonLdEngine::builder()
            .allow_remote(false)
            .with_l2_cache(Arc::clone(row) as Arc<dyn ContextCache>)
            .build()
            .expect("engine builds")
    }

    /// A context named by URL is processed once while the loader holds the
    /// same document, and processed again once the loader has read the
    /// document again (clause 6.3.16 lets the stored copy lapse).
    #[tokio::test]
    async fn a_context_named_by_url_is_processed_again_only_once_its_document_is_read_again() {
        let row = Arc::new(ReplaceableRow::new(&json!({ "@context": { "speed": "https://example.org/speed" } })));
        let engine = engine_over(&row);
        let url = IriBuf::new("https://example.org/stored.jsonld".to_owned()).expect("an IRI");
        let spec = ContextSpec::from_link(url.clone());

        let first = engine.expansion_context(&spec).await.expect("the context processes");
        let kept = engine.expansion_context(&spec).await.expect("the context processes");
        assert!(Arc::ptr_eq(&first, &kept), "an unchanged document keeps its processed context");

        row.replace(&json!({ "@context": { "speed": "https://example.org/velocity" } }));
        engine.invalidate_context(&url).await;
        let reprocessed = engine.expansion_context(&spec).await.expect("the context processes");

        pretty_assertions::assert_eq!(key_iri(reprocessed.active(), "speed"), "https://example.org/velocity");
    }

    /// Clause 5.13.3.5: an operation reusing a kept context finds the stored
    /// `@context` exactly as one processing it does, so each operation counts
    /// one hit.
    #[tokio::test]
    async fn every_operation_reusing_a_kept_context_counts_one_hit() {
        let row = Arc::new(ReplaceableRow::new(&json!({ "@context": { "speed": "https://example.org/speed" } })));
        let engine = engine_over(&row);
        let url = IriBuf::new("https://example.org/stored.jsonld".to_owned()).expect("an IRI");
        let spec = ContextSpec::from_link(url.clone());

        for _ in 0..3 {
            Box::pin(run_in_operation_scope(engine.expansion_context(&spec)))
                .await
                .expect("the context processes");
        }

        let counter = engine.hit_counter().expect("a durable cache attaches a hit counter");
        pretty_assertions::assert_eq!(counter.pending(&url), 3);
    }

    /// The URL of a user context that does not propagate.
    const UNPROPAGATED: &str = "https://example.org/unpropagated.jsonld";

    /// A Car whose `speed` Property holds a `speed` sub-attribute, expanded
    /// under a context naming [`UNPROPAGATED`] in `written`, as JSON.
    async fn expanded_under_unpropagated(written: &sonic_rs::Value) -> sonic_rs::Value {
        let engine = engine_preloading(&[(
            UNPROPAGATED.to_owned(),
            json!({ "@context": { "@propagate": false, "speed": "https://example.org/speed" } }),
        )]);
        let context = engine
            .expansion_context(&ContextSpec::from_body(literal(written)))
            .await
            .expect("the context processes");
        let text = r#"{"id": "urn:ngsi-ld:Car:1", "type": "Car", "speed": {"type": "Property", "value": 1, "speed": {"type": "Property", "value": 2}}}"#;
        let expanded = context
            .expand_text(&engine, text.as_bytes())
            .await
            .expect("the processor expands")
            .into_json_with(no_vocabulary())
            .compact_print()
            .to_string();
        sonic_rs::from_str(&expanded).expect("the expanded document is JSON")
    }

    /// Clauses 4.4 and 5.5.7: the core context is present in every active
    /// context with absolute precedence, so a node object below the entity,
    /// which JSON-LD 1.1 expands under the context in force before a
    /// non-propagated one (Expansion Algorithm step 7), still reads `type`
    /// and `value` as the core context defines them, while the request's own
    /// `speed` is rolled back there and the core vocabulary expands it. The
    /// entity reads its own members under the whole context, wherever the core
    /// context was named.
    #[tokio::test]
    async fn the_core_context_holds_in_every_node_object_below_a_context_that_does_not_propagate() {
        let expected = json!([{
            "@id": "urn:ngsi-ld:Car:1",
            "@type": ["https://uri.etsi.org/ngsi-ld/default-context/Car"],
            "https://example.org/speed": [{
                "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
                "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 1}],
                "https://uri.etsi.org/ngsi-ld/default-context/speed": [{
                    "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
                    "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 2}]
                }]
            }]
        }]);
        let core = NGSI_LD_CORE_CONTEXT_URL.as_str();
        for written in [json!([core, UNPROPAGATED]), json!(UNPROPAGATED), json!([UNPROPAGATED, core])] {
            pretty_assertions::assert_eq!(expanded_under_unpropagated(&written).await, expected, "{written}");
        }
    }

    /// The base the contexts below set.
    const BASE: &str = "http://example.org/things/";

    /// An NGSI-LD document has no base IRI: a body `@base`, absolute, relative
    /// or `null`, leaves none in the active context a document is expanded or
    /// compacted under, and the context processes whatever the value.
    #[tokio::test]
    async fn a_body_base_leaves_no_base_iri_in_the_processed_contexts() {
        let engine = offline_engine();
        for base in [json!(BASE), json!("things/"), json!(null)] {
            let spec = ContextSpec::from_body(literal(&json!([{"@base": base, "speed": "https://example.org/speed"}])));
            let expansion = engine.expansion_context(&spec).await.expect("the context processes");
            let compaction = engine.compactor(&spec).processed_context().await.expect("the context processes");

            assert!(expansion.active().base_iri().is_none(), "{base}");
            assert!(compaction.active_context().base_iri().is_none(), "{base}");
            pretty_assertions::assert_eq!(key_iri(expansion.active(), "speed"), "https://example.org/speed", "{base}");
        }
    }

    /// JSON-LD 1.1 section 4.1.10 merges an imported context into the
    /// definition importing it, `@base` included; the document the processor
    /// imports carries none, so an absolute, relative or `null` one leaves no
    /// base IRI and the context processes whatever the value.
    #[tokio::test]
    async fn a_base_an_inline_definition_imports_leaves_no_base_iri() {
        let documents = [("absolute", json!(BASE)), ("relative", json!("things/")), ("null", json!(null))].map(|(name, base)| {
            (
                format!("https://example.org/{name}.jsonld"),
                json!({ "@context": { "@base": base, "speed": "https://example.org/speed" } }),
            )
        });
        let engine = engine_preloading(&documents);
        for (url, _) in &documents {
            let spec = ContextSpec::from_body(literal(&json!({ "@import": url })));

            let expansion = engine.expansion_context(&spec).await.expect("the context processes");
            let compaction = engine.compactor(&spec).processed_context().await.expect("the context processes");

            assert!(expansion.active().base_iri().is_none(), "{url}");
            assert!(compaction.active_context().base_iri().is_none(), "{url}");
            pretty_assertions::assert_eq!(key_iri(expansion.active(), "speed"), "https://example.org/speed", "{url}");
        }
    }

    /// The property-scoped contexts kept beside the active context hold no
    /// base IRI, even one whose scoped context sets a `@base` of its own. The
    /// context is processed here without admission, which refuses a user
    /// `@context` holding a scoped context (clause 5.5.7), so this holds for
    /// the kept contexts only, not for a scoped context the processor route
    /// processes again.
    #[tokio::test]
    async fn a_kept_property_scoped_context_holds_no_base_iri() {
        let engine = offline_engine();
        let spec = ContextSpec::from_body(literal(&json!({
            "@base": BASE,
            "p": {"@id": "https://example.org/p", "@context": {"@base": BASE, "q": "https://example.org/q"}}
        })));
        let context = engine.expansion_context(&spec).await.expect("the context processes");

        let scoped = context.property_scoped("p").expect("p declares a scoped context");
        assert!(scoped.base_iri().is_none());
        pretty_assertions::assert_eq!(key_iri(scoped, "q"), "https://example.org/q");
    }

    /// Two contexts that differ only in their `@base` are processed once, for
    /// expansion and for compaction alike.
    #[tokio::test]
    async fn contexts_differing_only_in_their_base_share_one_processed_context() {
        let engine = offline_engine();
        let first = ContextSpec::from_body(literal(&json!([{"@base": "http://example.org/a/", "speed": "https://example.org/speed"}])));
        let second = ContextSpec::from_body(literal(&json!([{"@base": "http://example.org/b/", "speed": "https://example.org/speed"}])));

        let first_expansion = engine.expansion_context(&first).await.expect("the context processes");
        let second_expansion = engine.expansion_context(&second).await.expect("the context processes");
        let first_compaction = engine.compactor(&first).processed_context().await.expect("the context processes");
        let second_compaction = engine.compactor(&second).processed_context().await.expect("the context processes");

        assert!(Arc::ptr_eq(&first_expansion, &second_expansion));
        assert!(Arc::ptr_eq(&first_compaction, &second_compaction));
    }

    /// JSON-LD 1.1 section 9.15: a `@base` that is no IRI reference makes the
    /// context invalid, so it still refuses the request.
    #[tokio::test]
    async fn a_base_that_is_no_iri_reference_still_refuses_the_context() {
        let engine = offline_engine();
        for base in [json!(true), json!("a b")] {
            let spec = ContextSpec::from_body(literal(&json!({"@base": base, "speed": "https://example.org/speed"})));
            let refused = engine.expansion_context(&spec).await.expect_err("the context is invalid");
            assert!(matches!(refused, JsonLdError::ContextUnprocessable { .. }), "{base}: {refused}");
        }
    }

    /// The processor route expands a node reference inside a Property value
    /// under a body `@base` to the text it is written as.
    #[tokio::test]
    async fn the_processor_keeps_a_relative_node_reference_under_a_body_base_as_written() {
        let engine = offline_engine();
        let spec = ContextSpec::from_body(literal(&json!([{"@base": BASE}])));
        let text = r#"{"id": "urn:ngsi-ld:Shop:1", "type": "Shop", "p": {"type": "Property", "value": {"id": "abc"}}}"#;
        let context = engine.expansion_context(&spec).await.expect("the context processes");

        let written = context
            .expand_text(&engine, text.as_bytes())
            .await
            .expect("the processor expands")
            .into_json_with(no_vocabulary())
            .compact_print()
            .to_string();
        let expanded: sonic_rs::Value = sonic_rs::from_str(&written).expect("the expanded document is JSON");

        pretty_assertions::assert_eq!(
            expanded[0]["https://uri.etsi.org/ngsi-ld/default-context/p"][0]["https://uri.etsi.org/ngsi-ld/hasValue"],
            json!([{"@id": "abc"}]),
            "{written}"
        );
    }

    /// JSON-LD 1.1 API Context Processing step 5.8 expands a `@vocab` against
    /// the base IRI. A body `@base` has no effect, so a body context reads a
    /// document-relative `@vocab` as the same context read by reference does,
    /// where JSON-LD gives the `@base` none either: a term the empty `@vocab`
    /// maps is no IRI (JSON-LD 1.1 API, Create Term Definition step 14.2.3).
    #[tokio::test]
    async fn a_body_context_reads_a_relative_vocab_as_the_same_context_read_by_reference() {
        let definition = json!({"@base": "http://ex/", "@vocab": "", "speed": "fast"});
        let engine = engine_preloading(&[("https://example.org/vocab.jsonld".to_owned(), json!({ "@context": definition }))]);
        let body = ContextSpec::from_body(literal(&definition));
        let referenced = ContextSpec::from_link(IriBuf::new("https://example.org/vocab.jsonld".to_owned()).expect("an IRI"));

        let fault = async |spec: &ContextSpec| match engine.expansion_context(spec).await {
            Err(JsonLdError::ContextUnprocessable { context, fault }) => (context, fault),
            Err(other) => panic!("the context loads: {other}"),
            Ok(context) => panic!("speed expands to {:?}", expand_key(context.active(), "speed")),
        };

        let (body_context, body_fault) = fault(&body).await;
        let (_, referenced_fault) = fault(&referenced).await;
        pretty_assertions::assert_eq!(body_context, FaultyContext::Unnamed);
        assert!(
            matches!(&body_fault, ContextFault::TermDefinition { term: KeyOrKeyword::Key(term), reason: ErrorCode::InvalidIriMapping } if term.as_str() == "speed"),
            "{body_fault:?}"
        );
        pretty_assertions::assert_eq!(body_fault.to_string(), referenced_fault.to_string());
    }

    /// The processor reads the document text with its own reader, from the
    /// processed context, and keeps each number's exact text.
    #[tokio::test]
    async fn the_processor_expands_document_text_from_the_processed_context() {
        let engine = offline_engine();
        let text = r#"{"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "speed": {"type": "Property", "value": 0.100000000000000005}}"#;
        let context = engine.expansion_context(&ContextSpec::none()).await.expect("the core context processes");

        let expanded = context.expand_text(&engine, text.as_bytes()).await.expect("the processor expands");
        let written = expanded.into_json_with(no_vocabulary()).compact_print().to_string();

        assert!(written.contains("0.100000000000000005"), "{written}");
        assert!(written.contains("https://uri.etsi.org/ngsi-ld/default-context/speed"), "{written}");
    }

    /// The expanded tree of a deeply nested document drops level by level: a
    /// recursive drop of its 2,000 nested node objects overflows the 256 KiB
    /// stack of the thread it is dropped on.
    #[tokio::test]
    async fn a_deep_processor_document_drops_on_a_small_stack() {
        const LEVELS: usize = 2_000;
        let engine = offline_engine();
        let context = engine.expansion_context(&ContextSpec::none()).await.expect("the core context processes");
        let text = format!("{}{{}}{}", r#"{"https://e.org/p": "#.repeat(LEVELS), "}".repeat(LEVELS));

        let printed = context
            .expand_text(&engine, text.as_bytes())
            .await
            .expect("the deep document expands")
            .into_json_with(no_vocabulary())
            .compact_print()
            .to_string();
        pretty_assertions::assert_eq!(printed.matches("https://e.org/p").count(), LEVELS);
        let expanded = context.expand_text(&engine, text.as_bytes()).await.expect("the deep document expands");

        let dropped = thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(move || drop(expanded))
            .expect("the thread starts")
            .join();
        assert!(dropped.is_ok(), "the expanded tree dropped without overflowing");
    }
}
