//! A request `@context`, processed once into the active context compaction
//! reads.
//!
//! Processing a context is the expensive half of compaction: every term the
//! core context declares becomes a term definition, and the inverse context
//! compaction selects terms through is derived from them. None of that depends
//! on the document being compacted, so [`CompactionContext`] does it once and
//! every document of the operation is compacted against the result. The terms
//! a compacted document is read through (the context's aliases of core terms
//! and its container terms), and the terms that decide which keys of a value
//! written under the context expansion keeps, are read off every one of those
//! definitions, so they are read once too, when the context is processed, and
//! held beside it.

use crate::{
    context_graph::check_context_graph,
    context_spec::ContextSpec,
    context_terms::context_terms,
    document_context::processed_context,
    engine::{
        context_syntax::context_syntax,
        core_iri_terms::without_core_iri_terms,
        document_base::without_base_iri,
        options::IdentifierCompaction,
        processing_warning::LoggedWarnings,
        rolled_back_context::{RolledBackContextError, with_core_in_rolled_back_contexts},
    },
    error::JsonLdError,
    loader::{error::LoaderError, http::HttpContextLoader},
};
use andromeda_ngsi_ld_representation::context_terms::ContextTerms;
use iri_rs::IriBuf;
use jsonld::{
    Compact,
    CompactError,
    Context as ActiveContext,
    ErrorChain,
    ExpandedDocument,
    Options,
    context_processing::{Options as ProcessingOptions, Process, ProcessedRef},
    syntax::Context as JsonLdContext,
};
use rdfx::{BlankIdBuf, vocabulary::no_vocabulary_mut};
use thiserror::Error;

/// A request `@context` and the active context it processed into.
///
/// [`ContextCompactor::processed_context`] hands it out, so a compaction that
/// selects terms itself reads the same processed context the processor
/// compacts against.
///
/// [`ContextCompactor::processed_context`]: crate::engine::context_compactor::ContextCompactor::processed_context
#[derive(derive_more::Debug)]
pub struct CompactionContext {
    /// The `@context` as the request resolved it, which a compacted document
    /// that keeps its context carries verbatim.
    unprocessed: JsonLdContext,
    /// The active context compaction selects terms from.
    #[debug(skip)]
    processed: ActiveContext<IriBuf, BlankIdBuf>,
    /// The terms [`CompactionContext::processed`] defines for core terms, the
    /// terms of it whose container reshapes what is compacted under them, and
    /// the terms that decide which keys of a value written under it expansion
    /// keeps.
    terms: ContextTerms,
}

impl CompactionContext {
    /// Resolve and process the `@context` a spec selects, its references to
    /// the tenant's own stored `@context`s read as expansion reads them.
    ///
    /// The context is processed against an empty active context, as the
    /// processor does before compacting a document, and the result holds no
    /// base IRI: an NGSI-LD document has none, so compaction writes every
    /// `@id` it does not shorten to a term or a compact IRI as the IRI it is.
    /// Nor does it hold a term the request defines for a Core term's IRI
    /// ([`without_core_iri_terms`]): the Core term compacts that IRI. Every
    /// context it rolls back to for a context that does not propagate holds
    /// the Core context too, and is held the same way.
    ///
    /// # Errors
    ///
    /// Returns [`CompactionContextError::Invalid`] holding
    /// [`JsonLdError::ContextUnprocessable`] when the resolved `@context` is
    /// not a JSON-LD context, the [`JsonLdError::ContextGraph`] of references
    /// that cycle or nest too deep, or the failure a referenced document cannot
    /// be loaded with, and
    /// [`CompactionContextError::Processing`] with the failure typed as the
    /// processor types it when a context does not resolve or does not process.
    pub(crate) async fn prepare(spec: &ContextSpec, loader: &HttpContextLoader) -> Result<CompactionContext, CompactionContextError> {
        let resolved = processed_context(spec, loader.hosted_contexts());
        check_context_graph(loader, &resolved).await.map_err(CompactionContextError::Invalid)?;
        let unprocessed = context_syntax(&resolved).map_err(CompactionContextError::Invalid)?;
        let options = Options::<IriBuf>::default().context_processing_options();
        let finish = |context| without_core_iri_terms(without_base_iri(context));
        let processed = finish(
            unprocessed
                .process_full(no_vocabulary_mut(), &ActiveContext::new(None), loader, None, options, LoggedWarnings)
                .await
                .map_err(|error| CompactionContextError::Processing(Box::new(CompactError::ContextProcessing(error))))?
                .into_processed(),
        );
        let processed = with_core_in_rolled_back_contexts(processed, loader, options, finish)
            .await
            .map_err(|error| match error {
                RolledBackContextError::CoreSyntax(error) => CompactionContextError::Invalid(*error),
                RolledBackContextError::Processing(error) => CompactionContextError::Processing(Box::new(CompactError::ContextProcessing(*error))),
            })?;
        let terms = context_terms(&processed);
        Ok(CompactionContext { unprocessed, processed, terms })
    }

    /// The context the scoped `@context` of `term` makes of this one, processed
    /// as compaction processes it below a property or a type of that term
    /// (JSON-LD 1.1 API section 6.1.2), with the base URL of the term's
    /// definition; `None` when the term carries no scoped context.
    ///
    /// # Errors
    ///
    /// Returns [`CompactionContextError::Processing`] when the scoped context
    /// does not resolve or does not process.
    pub(crate) async fn scoped(
        &self,
        term: &str,
        scope: ContextScope,
        loader: &HttpContextLoader,
    ) -> Result<Option<CompactionContext>, CompactionContextError> {
        let Some(definition) = self.processed.get(term) else {
            return Ok(None);
        };
        let Some(local) = definition.context() else {
            return Ok(None);
        };
        let options = ProcessingOptions::from(Options::<IriBuf>::default().compaction_options());
        let options = match scope {
            ContextScope::Property => options.with_override(),
            ContextScope::Type => options.without_propagation(),
        };
        let processed = local
            .process_full(
                no_vocabulary_mut(),
                &self.processed,
                loader,
                definition.base_url().cloned(),
                options,
                LoggedWarnings,
            )
            .await
            .map_err(|error| CompactionContextError::Processing(Box::new(CompactError::ContextProcessing(error))))?
            .into_processed();
        let terms = context_terms(&processed);
        Ok(Some(CompactionContext {
            unprocessed: self.unprocessed.clone(), // clone: a scoped context is never embedded, but every context holds the one it stands under
            processed,
            terms,
        }))
    }

    /// The active context: the term definitions and the inverse context IRI
    /// compaction selects terms from (JSON-LD 1.1 API section 6.2).
    #[must_use]
    pub const fn active_context(&self) -> &ActiveContext<IriBuf, BlankIdBuf> {
        &self.processed
    }

    /// The aliases and containers of the context, which a document compacted
    /// under it is read through, and its expansion key terms.
    #[must_use]
    pub const fn terms(&self) -> &ContextTerms {
        &self.terms
    }

    /// Compact an expanded document against this context, writing its
    /// identifiers as `identifiers` says.
    ///
    /// The document is borrowed, so a caller whose compaction failed can try
    /// again against another context without having kept a copy of it.
    ///
    /// # Errors
    ///
    /// Returns the compaction failure, typed as the processor types it.
    pub(crate) async fn compact(
        &self,
        document: &ExpandedDocument<IriBuf, BlankIdBuf>,
        loader: &HttpContextLoader,
        embedding: ContextEmbedding,
        identifiers: IdentifierCompaction,
    ) -> Result<jstrict::Value, Box<CompactError<LoaderError>>> {
        // The compaction algorithm writes whatever `@context` it is handed into
        // the output. A document that is about to lose it is handed the empty
        // one instead, which the algorithm leaves out, so the context is
        // neither copied into the output nor removed from it again.
        let empty = JsonLdContext::default();
        let embedded = match embedding {
            ContextEmbedding::Embed => &self.unprocessed,
            ContextEmbedding::Omit => &empty,
        };
        document
            .compact_full(
                no_vocabulary_mut(),
                ProcessedRef::new(embedded, &self.processed),
                loader,
                identifiers.compaction_options(),
                LoggedWarnings,
            )
            .await
            .map_err(|error| Box::new(CompactError::Compaction(error)))
    }
}

/// The kind of term a scoped `@context` belongs to, which decides how
/// compaction processes it over the active context (JSON-LD 1.1 API section
/// 6.1.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContextScope {
    /// The context of a property term, in force for the value compacted under
    /// the term and processed so it may redefine a protected term.
    Property,
    /// The context of a type term, in force for the members of a node of that
    /// type and processed so it does not propagate to the node objects below
    /// them.
    Type,
}

/// Whether a compacted document carries the `@context` it was compacted with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ContextEmbedding {
    /// Write the `@context` into the compacted document.
    Embed,
    /// Leave it out.
    Omit,
}

/// Why a request `@context` could not be prepared for compaction.
#[derive(Debug, Error)]
pub(crate) enum CompactionContextError {
    /// The resolved `@context` is not a JSON-LD context at all, or its
    /// references form a cycle or nest too deep.
    #[error(transparent)]
    Invalid(JsonLdError),
    /// A context did not resolve, or did not process, written with every
    /// cause below it.
    #[error("{}", ErrorChain(.0.as_ref()))]
    Processing(#[source] Box<CompactError<LoaderError>>),
}
