//! Compiled entity-query execution.

use crate::{
    error::EntityError,
    port::{
        linked_target::{ListedTargets, TargetListing},
        page_heads::{EntryStream, PageHead, PageHeads},
    },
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

/// What the read of a page through its window and the head past it came to.
pub enum PageOutcome {
    /// The page, with the Entities of the heads it keeps.
    Settled(PageRead),
    /// The heads of a page cut from a prefix of an in-memory index's
    /// candidates that came back short of the window it was read through
    /// ([`leaves_short`](andromeda_ngsi_ld_query::geo::read_through::ReadThrough::leaves_short)),
    /// so it may continue past the prefix's last candidate. None of its rows
    /// was read.
    Short(PageHeads),
}

/// A page of a compiled query read with the Entities of the heads it keeps.
///
/// The page was read through its window and the head past it, whose presence
/// says whether the collection continues; that head's rows were never read.
pub struct PageRead {
    /// How many heads the read took, the head past the page included when
    /// there is one: one more than the page's limit when the collection
    /// continues past the page, at most the limit when it ends there.
    pub heads_read: u32,
    /// The clause 6.3.13 total, present when the query asked for it.
    pub total_count: Option<i64>,
    /// The Entities of the heads the page keeps, one at a time in the order
    /// the page presents them.
    pub entries: EntryStream,
}

impl PageRead {
    /// The read of the page `window` selects from `page`, the heads a store
    /// read for it through [`PageWindow::with_lookahead`]: how many there
    /// were, their total, and the Entities of the heads the page keeps, which
    /// `store` reads for `compiled` in the branch `target` names, each
    /// instance's own system times read as `instance_times` asks.
    ///
    /// # Errors
    ///
    /// Reports what `store` reports when it cannot start the read of the
    /// Entities.
    pub async fn of_heads<S: EntityQueryStore + ?Sized>(
        store: &S,
        target: &ContextTarget,
        compiled: &CompiledEntityQuery,
        window: &PageWindow,
        page: PageHeads,
        instance_times: InstanceSystemTimes,
    ) -> Result<PageRead, EntityError> {
        let PageHeads { heads, total_count, .. } = page;
        let heads_read = u32::try_from(heads.len()).unwrap_or(u32::MAX);
        let (kept, _) = window.settle(heads);
        let entries = store.entities_of_heads(target, compiled, &kept, instance_times).await?;
        Ok(PageRead {
            heads_read,
            total_count,
            entries,
        })
    }
}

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
    /// Execute a compiled query for the page `window` selects, read through
    /// the window and the element past it, with the stored states of the
    /// Entities of the heads the page keeps, as
    /// [`entities_of_heads`](EntityQueryStore::entities_of_heads) reads them,
    /// counting every match when `count` asks for it (clause 6.3.13). The
    /// element past the page has none of its rows read.
    ///
    /// A store may read the heads and the rows in one statement, so the
    /// page's selection, every head's version and every row come from one
    /// snapshot. A page `compiled` was narrowed to a prefix of an in-memory
    /// index's candidates for, which came back short of that window, is
    /// answered by its heads alone ([`PageOutcome::Short`]): the service that
    /// narrowed it continues it past the prefix's last candidate before any
    /// row is read.
    fn query_page<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        target: &'life1 ContextTarget,
        compiled: &'life2 CompiledEntityQuery,
        window: &'life3 PageWindow,
        count: CountPolicy,
        instance_times: InstanceSystemTimes,
    ) -> BoxFuture<'async_trait, Result<PageOutcome, EntityError>>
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
    /// A page of the entities the last Relationship of a chain names that a
    /// context source may be asked for: those it declares of a type by its
    /// `objectType` and the store does not hold, and those the store holds
    /// where `listing` says so. The first Relationship is read on the entities
    /// `compiled` selects, as far as they alone decide it: the conjuncts of its
    /// `q` that follow a Relationship are left aside. Each further Relationship
    /// is read on the entities the one before names.
    fn linked_targets<'life0, 'life1, 'life2, 'life3, 'life4, 'async_trait>(
        &'life0 self,
        target: &'life1 ContextTarget,
        compiled: &'life2 CompiledEntityQuery,
        listing: &'life3 TargetListing<'life4>,
    ) -> BoxFuture<'async_trait, Result<ListedTargets, EntityError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        'life4: 'async_trait,
        Self: 'async_trait;
}
