//! The port the stored Contexts are listed, counted, deleted and reloaded
//! through.

use crate::{context_page::ContextPage, list_query::ContextListQuery, mutation::ContextMutation, store::ContextRegistryFuture};
use andromeda_jsonld::context_cache::DownloadedContext;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;

/// Lists stored Contexts and keeps each one's lifecycle: its access count, its
/// deletion and a Cached one's reload, without exposing a backend.
pub trait ContextEntryUpkeep: Send + Sync + 'static {
    /// The page `query.window` selects of the stored Contexts, ordered by
    /// local identifier.
    fn list<'a>(&'a self, query: ContextListQuery<'a>) -> ContextRegistryFuture<'a, ContextPage>;

    /// Record a direct hosted-context access.
    fn record_access<'a>(&'a self, identifier: &'a Identifier) -> ContextRegistryFuture<'a, ContextMutation>;

    /// Delete a stored Context.
    fn delete<'a>(&'a self, identifier: &'a Identifier) -> ContextRegistryFuture<'a, ContextMutation>;

    /// Replace a "Cached" Context's document, by local identifier, with a new
    /// download of it and the URL that download was finally read from (clause
    /// 5.13.5.4).
    fn replace_download<'a>(&'a self, identifier: &'a Identifier, download: &'a DownloadedContext) -> ContextRegistryFuture<'a, ContextMutation>;
}
