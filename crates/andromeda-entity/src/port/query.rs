//! Compiled entity-query execution.

use crate::{
    error::EntityError,
    port::page_heads::{EntryStream, PageHead, PageHeads},
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    entity::compiled::CompiledEntityQuery,
    page_window::PageWindow,
    projection::instance_system_times::InstanceSystemTimes,
};
use futures::future::BoxFuture;

/// Executes compiled entity and identifier queries.
///
/// Every read is driven by the [`PageWindow`] the request boundary decided,
/// and returns the page in the order it is presented: ascending by identifier
/// for a cursor window, in the query's order for an offset one. A store that
/// reads a page descending to serve it from one index scan reverses it before
/// returning it.
pub trait EntityQueryStore: Send + Sync + 'static {
    /// Execute a compiled query for the heads of the matching entities
    /// `window` selects, counting every match when `count` asks for it
    /// (clause 6.3.13).
    fn query_heads<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        target: &'life1 ContextTarget,
        compiled: &'life2 CompiledEntityQuery,
        window: &'life3 PageWindow,
        count: CountPolicy,
    ) -> BoxFuture<'async_trait, Result<PageHeads, EntityError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait;
    /// The stored states of the Entities `heads` names, which a read of
    /// `compiled` answered, in the order of `heads`, each with its
    /// entity-level clause 4.8 system times and holding the Attributes the
    /// query's `attrs` or clause 4.21 projection can return. Each Attribute
    /// instance carries its own system times unless `instance_times` lets the
    /// store leave them out.
    fn entities_of_heads<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        target: &'life1 ContextTarget,
        compiled: &'life2 CompiledEntityQuery,
        heads: &'life3 [PageHead],
        instance_times: InstanceSystemTimes,
    ) -> BoxFuture<'async_trait, Result<EntryStream, EntityError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait;
    /// Execute a compiled query for the identifiers of the matching entities
    /// `window` selects.
    fn query_ids<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        target: &'life1 ContextTarget,
        compiled: &'life2 CompiledEntityQuery,
        window: &'life3 PageWindow,
    ) -> BoxFuture<'async_trait, Result<Vec<Identifier>, EntityError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait;
}
