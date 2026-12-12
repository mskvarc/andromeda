//! The JSON-LD processor, bound to this broker's context resolution.
//!
//! [`JsonLdEngine`] is the crate's public surface. Cloning it is cheap: the
//! loader and every cache are shared. Expanding is
//! [`crate::engine::expansion_context`]'s, compacting
//! [`crate::engine::context_compactor`]'s, and a single term is expanded by
//! [`crate::engine::term_lookup`]; every one of them hands the processor JSON
//! text it reads with its own non-recursive reader.

use crate::{
    context_cache::{ContextCache, DownloadedContext},
    context_spec::ContextSpec,
    engine::{
        builder::JsonLdEngineBuilder,
        compaction_context::CompactionContext,
        expansion_context::ExpansionContext,
        processed_context_cache::ProcessedContextCache,
        term_lookup::TermCache,
        user_context_scan::UserContextScanCache,
    },
    error::JsonLdError,
    hit_counter::HitCounter,
    loader::{cache_lifetime::CacheLifetime, http::HttpContextLoader},
    presented_context::{PresentedContext, notification_body_context},
};
use andromeda_json_literal::JsonLiteral;
use iri_rs::IriBuf;
#[cfg(test)]
use std::cell::Cell;
use std::sync::Arc;

/// The JSON-LD processor, bound to this broker's context resolution.
#[derive(Clone, Debug)]
pub struct JsonLdEngine {
    /// Where contexts come from.
    loader: Arc<HttpContextLoader>,
    /// Expanded single terms, keyed by term and context.
    term_cache: TermCache,
    /// Clause 5.13.3.5 access counts, when a durable cache is attached.
    hit_counter: Option<Arc<HitCounter>>,
    /// Scanned request contexts, kept per URL for the life of the engine.
    user_context_scans: Arc<UserContextScanCache>,
    /// Processed compaction contexts, kept while their documents stay current.
    compaction_contexts: Arc<ProcessedContextCache<CompactionContext>>,
    /// Processed expansion contexts naming a document the broker does not
    /// embed, kept while their documents stay current.
    expansion_contexts: Arc<ProcessedContextCache<ExpansionContext>>,
}

impl JsonLdEngine {
    /// Assemble an engine. Reached through [`JsonLdEngineBuilder`].
    pub(crate) fn assembled(loader: HttpContextLoader, term_cache: TermCache, hit_counter: Option<Arc<HitCounter>>) -> JsonLdEngine {
        JsonLdEngine {
            loader: Arc::new(loader),
            term_cache,
            hit_counter,
            user_context_scans: Arc::new(UserContextScanCache::default()),
            compaction_contexts: Arc::new(ProcessedContextCache::new()),
            expansion_contexts: Arc::new(ProcessedContextCache::new()),
        }
    }

    /// Start configuring an engine.
    #[must_use]
    pub fn builder() -> JsonLdEngineBuilder {
        JsonLdEngineBuilder::new()
    }

    /// This engine, reading and writing the durable `@context` cache through
    /// `l2_cache` instead of its own.
    ///
    /// Both answer from one memory: the loader's in-process cache, the term
    /// cache, the processed and scanned contexts and the hit counter are
    /// shared, so a context either resolves is held for the other, and only
    /// the reads and writes that reach the durable cache go to `l2_cache`.
    /// `l2_cache` holds the same rows, reached through other connections.
    #[must_use]
    pub fn through(&self, l2_cache: Arc<dyn ContextCache>) -> JsonLdEngine {
        JsonLdEngine {
            loader: Arc::new(self.loader.through(l2_cache)),
            term_cache: self.term_cache.clone(),
            hit_counter: self.hit_counter.clone(),
            user_context_scans: Arc::clone(&self.user_context_scans),
            compaction_contexts: Arc::clone(&self.compaction_contexts),
            expansion_contexts: Arc::clone(&self.expansion_contexts),
        }
    }

    /// The shared access counter, when one is attached.
    ///
    /// The broker's startup path takes this so a periodic task can fold the
    /// accumulated deltas into the durable cache. Absent when no durable
    /// cache was attached, because there would be nothing to fold them into.
    #[must_use]
    pub fn hit_counter(&self) -> Option<Arc<HitCounter>> {
        self.hit_counter.clone()
    }

    /// The context loader.
    pub(crate) fn loader(&self) -> &HttpContextLoader {
        &self.loader
    }

    /// How long this engine uses its copy of an `@context` the broker stores
    /// itself (clause 5.13.1 `"Hosted"` and `"ImplicitlyCreated"`) before
    /// reading the stored row again.
    ///
    /// The Serve operation advertises the same span as the `max-age` of such a
    /// document, so a remote party caching it is held to what this process is.
    #[must_use]
    pub fn hosted_context_revalidation(&self) -> CacheLifetime {
        self.loader.hosted_context_revalidation()
    }

    /// The processed compaction contexts kept on this engine.
    pub(crate) fn compaction_contexts(&self) -> &ProcessedContextCache<CompactionContext> {
        &self.compaction_contexts
    }

    /// The processed expansion contexts kept on this engine.
    pub(crate) fn expansion_contexts(&self) -> &ProcessedContextCache<ExpansionContext> {
        &self.expansion_contexts
    }

    /// The scanned request contexts kept on this engine.
    pub(crate) fn user_context_scans(&self) -> &UserContextScanCache {
        &self.user_context_scans
    }

    /// Invalidate every in-process cache entry for a context URL.
    ///
    /// Drops the URL from the moka document cache and from the scanned
    /// contexts, so a context that was just deleted or reloaded is re-resolved on
    /// next use rather than served from memory. The durable L2 cache is the
    /// caller's to update (a delete removes its row, a reload replaces its
    /// payload).
    pub async fn invalidate_context(&self, url: &IriBuf) {
        self.loader.invalidate(url).await;
        self.user_context_scans.remove(url);
    }

    /// The single-term expansion cache.
    pub(crate) const fn term_cache(&self) -> &TermCache {
        &self.term_cache
    }

    /// The `@context` a response to a request that supplied `context` names
    /// (clauses 5.2.3, 4.4 and 5.5.7).
    ///
    /// Reads what the documents the request named leave in force last through
    /// the same loading pipeline processing reads them through; see
    /// [`PresentedContext`].
    ///
    /// # Errors
    ///
    /// Returns the [`JsonLdError`] a named document cannot be loaded with.
    pub async fn presented_context(&self, context: &ContextSpec) -> Result<PresentedContext, JsonLdError> {
        PresentedContext::resolve(context, self.loader.as_ref()).await
    }

    /// The `@context` an `application/ld+json` or `application/geo+json`
    /// notification body names for a subscription's `jsonldContext`
    /// (clauses 5.8.1.4, 5.8.6 and 5.2.3).
    ///
    /// # Errors
    ///
    /// Returns the [`JsonLdError`] the `jsonldContext` document cannot be
    /// loaded with.
    pub async fn notification_body_context(&self, jsonld_context: Option<&IriBuf>) -> Result<JsonLiteral, JsonLdError> {
        notification_body_context(jsonld_context, self.loader.as_ref()).await
    }

    /// Fetch a context from its source, bypassing every cache.
    ///
    /// Used when the caller needs to know the source is still reachable, as
    /// delete-with-reload does. The answer is the document as downloaded and
    /// the URL it was finally read from, which is what a "Cached" row stores.
    ///
    /// # Errors
    ///
    /// Returns [`JsonLdError::ContextInvalid`] when the downloaded document is
    /// not a valid `@context` document, and another context-loading variant
    /// when the fetch fails.
    pub async fn fetch_remote_context(&self, url: &IriBuf) -> Result<DownloadedContext, JsonLdError> {
        self.loader.fetch_remote_value(url).await.map_err(|error| JsonLdError::from(&error))
    }
}

#[cfg(test)]
thread_local! {
    /// How many documents the JSON-LD processor expanded on this test thread.
    static DOCUMENT_EXPANSIONS: Cell<usize> = const { Cell::new(0) };
}

/// Count one document handed to the expansion algorithm.
#[cfg(test)]
pub(crate) fn count_document_expansion() {
    DOCUMENT_EXPANSIONS.with(|count| count.set(count.get() + 1));
}

/// How many documents the JSON-LD processor expanded on this test thread.
#[cfg(test)]
pub(crate) fn document_expansions() -> usize {
    DOCUMENT_EXPANSIONS.with(Cell::get)
}

#[cfg(test)]
mod tests {
    use crate::{
        context_spec::ContextSpec,
        engine::{
            expanded_document_text::expanded_document_text,
            expanded_text::ExpandedText,
            options::CompactOptions,
            preloaded_engine::engine_preloading,
            processor::JsonLdEngine,
        },
        error::JsonLdError,
        loader::{
            error::InvalidContextDocument,
            test_origin::{TestOrigin, ok, redirect},
        },
        test_documents::{as_value, expanded_document, literal},
    };
    use andromeda_ngsi_ld_vocabulary::{NGSI_LD_CORE_CONTEXT_URL, core_context::NGSI_LD_CORE_CONTEXT_V16_URL};
    use sonic_rs::{JsonValueTrait, Value, json};

    /// An engine that resolves only what is embedded, never the network.
    fn offline_engine() -> JsonLdEngine {
        JsonLdEngine::builder().allow_remote(false).build().expect("engine builds")
    }

    #[tokio::test]
    async fn expanding_an_entity_yields_an_array_whose_first_node_carries_the_identifier() {
        let expanded = expanded_document(
            &offline_engine(),
            &json!({ "@context": NGSI_LD_CORE_CONTEXT_URL, "id": "urn:ngsi-ld:Vehicle:001", "type": "Vehicle" }),
            &ContextSpec::none(),
        )
        .await
        .expect("expansion succeeds");

        assert!(expanded.is_array());
        pretty_assertions::assert_eq!(expanded[0].get("@id"), Some(&json!("urn:ngsi-ld:Vehicle:001")));
    }

    #[tokio::test]
    async fn an_array_document_expands_to_an_array() {
        let expanded = expanded_document(
            &offline_engine(),
            &json!([{ "@context": NGSI_LD_CORE_CONTEXT_URL, "id": "urn:ngsi-ld:Vehicle:001", "type": "Vehicle" }]),
            &ContextSpec::none(),
        )
        .await
        .expect("expansion succeeds");

        assert!(expanded.is_array());
    }

    #[tokio::test]
    async fn standards_expansion_and_compaction_preserve_exact_value_list_and_json_numbers() {
        let document = r#"{"id":"urn:ngsi-ld:Device:exact","type":"Device","reading":{"type":"Property","value":0.100000000000000005},"readings":{"type":"ListProperty","valueList":[0.100000000000000005]},"config":{"type":"JsonProperty","json":{"n":0.100000000000000005}}}"#;
        let engine = offline_engine();
        let context = ContextSpec::none();
        let expansion = engine.expansion_context(&context).await.expect("the context processes");
        let expanded_json = expanded_document_text(expansion.expand_text(&engine, document.as_bytes()).await.expect("expansion succeeds"));
        pretty_assertions::assert_eq!(expanded_json.matches("0.100000000000000005").count(), 3);
        assert!(!expanded_json.contains(r#""$"#), "{expanded_json}");

        let compacted = engine
            .compactor(&context)
            .compact(ExpandedText::Assembled(expanded_json.as_bytes()), CompactOptions::default())
            .await
            .expect("compaction succeeds");
        let compacted_json = compacted.text();
        pretty_assertions::assert_eq!(compacted_json.matches("0.100000000000000005").count(), 3);
        assert!(!compacted_json.contains(r#""$"#), "{compacted_json}");
    }

    #[tokio::test]
    async fn every_released_core_context_version_resolves_from_the_embedded_copies() {
        let expanded = expanded_document(
            &offline_engine(),
            &json!({ "@context": NGSI_LD_CORE_CONTEXT_V16_URL, "id": "urn:ngsi-ld:Vehicle:core-v16", "type": "Vehicle" }),
            &ContextSpec::none(),
        )
        .await;

        assert!(expanded.is_ok(), "a released core context must resolve offline: {:?}", expanded.err());
    }

    #[tokio::test]
    async fn a_term_that_is_already_an_iri_expands_to_itself() {
        let engine = offline_engine();
        let context = engine.prepare_term_context(&ContextSpec::none());
        let iri = engine.expand_type("http://example.com/Type", &context).await.expect("an IRI needs no context");

        pretty_assertions::assert_eq!(iri.as_str(), "http://example.com/Type");
    }

    /// A context document naming the core context relative to its own URL
    /// leaves the core to the copy the broker appends last, as one naming the
    /// absolute core URL does, so its definition of a core term is no
    /// redefinition of a protected term (clause 5.5.7).
    #[tokio::test]
    async fn a_context_naming_the_core_relatively_processes_as_one_naming_it_absolutely() {
        let relative = "https://uri.etsi.org/ngsi-ld/v1/custom-relative.jsonld";
        let absolute = "https://example.org/custom-absolute.jsonld";
        let location = json!({ "location": "https://example.org/loc" });
        let engine = engine_preloading(&[
            (relative.to_owned(), json!({ "@context": ["ngsi-ld-core-context-v1.9.jsonld", location] })),
            (absolute.to_owned(), json!({ "@context": [NGSI_LD_CORE_CONTEXT_URL.as_str(), location] })),
        ]);
        let building = json!({
            "id": "urn:ngsi-ld:Building:relative-core",
            "type": "Building",
            "location": { "type": "GeoProperty", "value": { "type": "Point", "coordinates": [1, 2] } }
        });

        let from_relative = expanded_document(&engine, &building, &ContextSpec::from_body(literal(&json!(relative)))).await;
        let from_absolute = expanded_document(&engine, &building, &ContextSpec::from_body(literal(&json!(absolute)))).await;

        let from_absolute = from_absolute.expect("the context naming the absolute core URL processes");
        pretty_assertions::assert_eq!(from_relative.expect("the context naming the core relatively processes"), from_absolute);
    }

    /// The first of two contexts that both define `speed`.
    const REPEATED_A: &str = "https://example.org/repeated-a.jsonld";
    /// The second of two contexts that both define `speed`.
    const REPEATED_B: &str = "https://example.org/repeated-b.jsonld";

    /// An engine preloading two contexts that define `speed` differently.
    fn engine_with_two_speeds() -> JsonLdEngine {
        engine_preloading(&[
            (REPEATED_A.to_owned(), json!({ "@context": { "speed": "https://example.org/a#speed" } })),
            (REPEATED_B.to_owned(), json!({ "@context": { "speed": "https://example.org/b#speed" } })),
        ])
    }

    /// A vehicle carrying one `speed` Property.
    fn vehicle_with_speed() -> Value {
        json!({ "id": "urn:ngsi-ld:Vehicle:repeated", "type": "Vehicle", "speed": { "type": "Property", "value": 1 } })
    }

    /// Clause 5.5.7 processes the context the call provided, and JSON-LD 1.1
    /// API section 4.1.2 step 5.2.2 skips a repeated context only while a
    /// scoped context is validated: `[A, B, A]` processes A again after B, so
    /// a term both define expands to A's IRI.
    #[tokio::test]
    async fn a_context_repeated_in_the_request_leaves_its_last_occurrence_in_force() {
        let engine = engine_with_two_speeds();
        let context = ContextSpec::from_body(literal(&json!([REPEATED_A, REPEATED_B, REPEATED_A])));

        let expanded = expanded_document(&engine, &vehicle_with_speed(), &context).await.expect("expansion succeeds");

        assert!(expanded[0].get("https://example.org/a#speed").is_some(), "{expanded}");
        assert!(expanded[0].get("https://example.org/b#speed").is_none(), "{expanded}");
    }

    /// The context a response presents for `[A, B, A]` keeps every entry the
    /// request named, repeat included, with the core context last (clause 4.4),
    /// and a client processing that presented context reads `speed` exactly
    /// as the broker did: as A's term.
    #[tokio::test]
    async fn a_repeated_context_is_presented_as_named_and_processed_under_its_last_occurrence() {
        let engine = engine_with_two_speeds();
        let context = ContextSpec::from_body(literal(&json!([REPEATED_A, REPEATED_B, REPEATED_A])));

        let presented = engine.presented_context(&context).await.expect("the context is presented").into_literal();
        let presented = as_value(&presented);
        pretty_assertions::assert_eq!(presented, json!([REPEATED_A, REPEATED_B, REPEATED_A, NGSI_LD_CORE_CONTEXT_URL]));

        let expanded = expanded_document(&engine, &vehicle_with_speed(), &ContextSpec::from_body(literal(&presented)))
            .await
            .expect("expansion under the presented context succeeds");
        assert!(expanded[0].get("https://example.org/a#speed").is_some(), "{expanded}");
        assert!(expanded[0].get("https://example.org/b#speed").is_none(), "{expanded}");
    }

    /// JSON-LD 1.1 API section 4.1.2 step 5.2.6 processes a remote context
    /// against "the documentUrl of context document", its final URL: a
    /// context reached through a redirect finds the document its relative
    /// reference names beside where it was read from, which the requested
    /// directory does not hold.
    #[tokio::test]
    async fn a_relative_reference_in_a_redirected_context_is_processed_against_the_final_url() {
        let origin = TestOrigin::start().await;
        origin.stage("/moved.jsonld", redirect("/contexts/v2/wrapper.jsonld")).await;
        origin
            .stage("/contexts/v2/wrapper.jsonld", ok("application/ld+json", r#"{"@context": "terms.jsonld"}"#, &[]))
            .await;
        origin
            .stage(
                "/contexts/v2/terms.jsonld",
                ok("application/ld+json", r#"{"@context": {"speed": "https://example.org/v2#speed"}}"#, &[]),
            )
            .await;
        let engine = JsonLdEngine::builder().allow_remote(true).build().expect("engine builds");

        let expanded = expanded_document(&engine, &vehicle_with_speed(), &ContextSpec::from_link(origin.url("/moved.jsonld")))
            .await
            .expect("expansion succeeds");

        assert!(expanded[0].get("https://example.org/v2#speed").is_some(), "{expanded}");
        pretty_assertions::assert_eq!(origin.requests("/terms.jsonld").await, 0);
        pretty_assertions::assert_eq!(origin.requests("/contexts/v2/terms.jsonld").await, 1);
    }

    /// JSON-LD 1.1 section 4.1.3: the `@base` of a context read by reference
    /// has no effect, so a downloaded context whose `@base` is a relative
    /// reference is admitted, and the processed context holds no base IRI.
    #[tokio::test]
    async fn a_downloaded_context_with_a_relative_base_is_admitted() {
        let origin = TestOrigin::start().await;
        origin
            .stage(
                "/based.jsonld",
                ok(
                    "application/ld+json",
                    r#"{"@context": {"@base": "things/", "speed": "https://example.org/speed"}}"#,
                    &[],
                ),
            )
            .await;
        let engine = JsonLdEngine::builder().allow_remote(true).build().expect("engine builds");
        let spec = ContextSpec::from_link(origin.url("/based.jsonld"));

        let context = engine.expansion_context(&spec).await.expect("the context loads and processes");

        assert!(context.active().base_iri().is_none());
        let expanded = expanded_document(&engine, &vehicle_with_speed(), &spec).await.expect("expansion succeeds");
        assert!(expanded[0].get("https://example.org/speed").is_some(), "{expanded}");
    }

    /// JSON-LD 1.1 section 4.1.10 merges an imported context into the
    /// definition importing it, `@base` included. An NGSI-LD document has no
    /// base IRI, so a relative, `null` or absolute `@base` the imported
    /// document sets is admitted and has no effect, as it has none in the
    /// same document named directly.
    #[tokio::test]
    async fn a_base_an_imported_document_sets_is_admitted_as_one_named_directly_is() {
        let origin = TestOrigin::start().await;
        let engine = JsonLdEngine::builder().allow_remote(true).build().expect("engine builds");
        for (path, base) in [
            ("/relative.jsonld", json!("things/")),
            ("/null.jsonld", json!(null)),
            ("/absolute.jsonld", json!("http://example.org/things/")),
        ] {
            let document = json!({ "@context": { "@base": base, "speed": "https://example.org/speed" } }).to_string();
            origin.stage(path, ok("application/ld+json", &document, &[])).await;
            let url = origin.url(path);
            let imported = ContextSpec::from_body(literal(&json!([{ "@import": url.as_str() }])));
            let referenced = ContextSpec::from_body(literal(&json!([url.as_str()])));

            let expansion = engine.expansion_context(&imported).await.expect("the imported context processes");
            let compaction = engine.compactor(&imported).processed_context().await.expect("the imported context processes");
            let named = engine.expansion_context(&referenced).await.expect("the referenced context processes");

            assert!(expansion.active().base_iri().is_none(), "{base}");
            assert!(compaction.active_context().base_iri().is_none(), "{base}");
            assert!(named.active().base_iri().is_none(), "{base}");
            let expanded = expanded_document(&engine, &vehicle_with_speed(), &imported).await.expect("expansion succeeds");
            assert!(expanded[0].get("https://example.org/speed").is_some(), "{base}: {expanded}");
        }
    }

    /// JSON-LD 1.1 section 9.15: a `@base` that is neither an IRI reference
    /// nor `null` makes the imported document no valid context.
    #[tokio::test]
    async fn an_imported_document_whose_base_is_no_iri_reference_is_refused() {
        let origin = TestOrigin::start().await;
        let engine = JsonLdEngine::builder().allow_remote(true).build().expect("engine builds");
        for (path, base) in [("/boolean.jsonld", json!(true)), ("/spaced.jsonld", json!("a b"))] {
            let document = json!({ "@context": { "@base": base, "speed": "https://example.org/speed" } }).to_string();
            origin.stage(path, ok("application/ld+json", &document, &[])).await;
            let imported = ContextSpec::from_body(literal(&json!([{ "@import": origin.url(path).as_str() }])));

            let refused = engine.expansion_context(&imported).await;

            assert!(
                matches!(
                    refused,
                    Err(JsonLdError::ContextInvalid {
                        source: InvalidContextDocument::InvalidContext(_),
                        ..
                    })
                ),
                "{base}: {refused:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_core_context_type_term_expands_through_the_default_vocabulary() {
        let engine = offline_engine();
        let context = engine.prepare_term_context(&ContextSpec::none());
        let iri = engine.expand_type("Vehicle", &context).await.expect("expansion");

        assert!(iri.as_str().contains("Vehicle"), "expected the term in the expanded IRI, got {iri}");
    }
}
