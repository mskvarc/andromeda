//! Compiled entity-query execution.

use crate::{error::EntityError, query_outcome::QueryOutcome};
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
/// Both reads are driven by the [`PageWindow`] the request boundary decided,
/// and both return the page in the order it is presented: ascending by
/// identifier for a cursor window, in the query's order for an offset one. A
/// store that reads a page descending to serve it from one index scan reverses
/// it before returning it.
pub trait EntityQueryStore: Send + Sync + 'static {
    /// Execute a compiled query for the stored states of the matching
    /// entities `window` selects, each with its entity-level clause 4.8 system
    /// times read by the same statement, counting every match when `count`
    /// asks for it (clause 6.3.13). Each Attribute instance carries its own
    /// system times unless `instance_times` lets the store leave them out.
    fn query_compiled<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        target: &'life1 ContextTarget,
        compiled: &'life2 CompiledEntityQuery,
        window: &'life3 PageWindow,
        count: CountPolicy,
        instance_times: InstanceSystemTimes,
    ) -> BoxFuture<'async_trait, Result<QueryOutcome, EntityError>>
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
