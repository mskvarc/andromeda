//! How one context compacts the `@id` values of a request's documents: an
//! Entity `id`, a Relationship `object`, a `datasetId`, an `instanceId` and
//! every other value IRI compaction takes with `vocab` false (JSON-LD 1.1 API,
//! IRI Compaction), as the request's [`IdentifierCompaction`] writes them.

use crate::{
    reserved_terms::IriTerm,
    term_context::{TermContext, confused},
    undecidable::Undecidable,
};
use andromeda_jsonld::engine::options::IdentifierCompaction;
use andromeda_ngsi_ld_lexicon::uri::Uri;
use jsonld::{compaction::compact_iri, rdfx::vocabulary::no_vocabulary};
use std::sync::Arc;

impl TermContext {
    /// What an `@id` value compacts to: the IRI it is, or, where identifiers
    /// are written as [`IdentifierCompaction::CompactIri`], a compact IRI a
    /// prefix term makes of it. The processed context holds no base IRI, so no
    /// `@id` is made relative.
    pub(crate) fn identifier(&self, id: &IriTerm) -> Result<Option<Arc<str>>, Undecidable> {
        compact_iri(no_vocabulary(), self.context(), id, false, false, self.options).map_err(confused)
    }

    /// Whether the `@id` value `id` is known to be its own IRI compaction with
    /// `vocab` false (JSON-LD 1.1 API, IRI Compaction): its scheme is no term,
    /// which the library refuses as an IRI confused with a prefix, and, where
    /// identifiers are written as [`IdentifierCompaction::CompactIri`], no
    /// prefix term's IRI mapping starts it, so no compact IRI is made of it.
    /// The processed context holds no base IRI to make it relative to. The
    /// check is sufficient, not necessary: an identifier it leaves out is
    /// compacted by the library.
    pub(crate) fn is_own_identifier_compaction(&self, id: &Uri) -> bool {
        let id = id.as_str();
        let context = self.context();
        let scheme_is_no_term = id.split_once(':').is_some_and(|(scheme, _)| !context.contains_term(scheme));
        scheme_is_no_term
            && match self.identifiers {
                IdentifierCompaction::Whole => true,
                IdentifierCompaction::CompactIri => !context
                    .prefix_terms()
                    .iter()
                    .any(|(_, mapping)| id.strip_prefix(mapping.as_str()).is_some_and(|suffix| !suffix.is_empty())),
            }
    }
}
