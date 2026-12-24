//! Reading one page of a clause 5.7.2 entity query: its heads, then the
//! Entities of the heads its caller keeps.
//!
//! The heads come first, completed from the spatial index when the store cut
//! them from a prefix of its candidates, with the clause 6.3.13 count. The
//! Entities of the heads a caller keeps then come one at a time in the order of
//! the heads, each narrowed to the query's `attrs` and clause 4.21 projection
//! as it arrives, so a caller that writes each Entity as it comes holds one
//! Entity at a time. A caller that needs the whole page collects them.
//!
//! A caller that keeps every head of the page's window reads the page whole
//! instead: the store reads the heads and their Entities together, in one
//! statement where it can, and says how many heads it read, the element past
//! the window included. A page cut from a prefix of the spatial index's
//! candidates is read heads first even then, since only its heads say
//! whether it continues past the prefix.

use crate::{
    error::EntityError,
    port::{
        page_heads::{PageHead, PageHeads},
        query::PageRead,
        retrieved_entity::RetrievedEntity,
        stored_entry::StoredEntry,
    },
    query::{
        EntityQueryService,
        local_read::{LocalRead, MemberDatasets},
        state_projection::narrow_state,
    },
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_linked_retrieval::narrowing::list::ListInForce;
use andromeda_ngsi_ld_query::{
    candidate_filters::CandidateFilters,
    count_policy::CountPolicy,
    dataset_selector::DatasetFilter,
    entity::compiled::CompiledEntityQuery,
    geo::default_location_narrowing::{CandidateExtent, DefaultLocationNarrowing},
    page_window::PageWindow,
    projection::instance_system_times::InstanceSystemTimes,
};
use andromeda_telemetry::entity::{self, EntityOperation};
use futures::{Stream, StreamExt, TryStreamExt};
use std::sync::Arc;

impl EntityQueryService {
    /// The compiled query a read of the entities this broker holds runs: the
    /// request's own, or, for a read deferring the split filters, its local
    /// part that takes each Entity whole (clause 5.7.2.4).
    ///
    /// # Errors
    ///
    /// Reports [`EntityError::JsonLd`] when the request cannot be expanded
    /// against its context and [`EntityError::Query`] when the request's
    /// filter expressions are not well formed.
    pub async fn compiled_read(&self, read: LocalRead<'_>) -> Result<Arc<CompiledEntityQuery>, EntityError> {
        let compiled = self.compile_query_cached(read.query, read.context, read.language_targeting).await?;
        let compiled = match read.filters {
            CandidateFilters::Applied => match read.reached {
                Some(reached) => reached.applied_to(compiled),
                None => compiled,
            },
            CandidateFilters::Deferred => compiled,
        };
        Ok(match (read.filters, read.member_datasets) {
            (CandidateFilters::Applied, MemberDatasets::Named) => compiled,
            // The cached compilation is shared, so a read that alters it holds a
            // copy of its own.
            (CandidateFilters::Applied, MemberDatasets::Every) => {
                let mut compiled = Arc::unwrap_or_clone(compiled);
                compiled.selection.member_datasets = DatasetFilter::Unfiltered;
                Arc::new(compiled)
            }
            (CandidateFilters::Deferred, MemberDatasets::Named | MemberDatasets::Every) => Arc::new(Arc::unwrap_or_clone(compiled).held_to(read.filters)),
        })
    }

    /// The heads of the page `window` selects of the Entities `compiled`
    /// matches, with the clause 6.3.13 count when `count` asks for it.
    ///
    /// # Errors
    ///
    /// Reports [`EntityError::Persistence`] when the store could not answer
    /// the page.
    pub async fn page_heads(
        &self,
        target: &ContextTarget,
        compiled: &Arc<CompiledEntityQuery>,
        window: &PageWindow,
        count: CountPolicy,
    ) -> Result<PageHeads, EntityError> {
        // The spatial index narrows only the default `location` instances,
        // so the store still evaluates the geo-query over what it narrowed.
        let narrowed = self.spatial_prefilter(target, compiled, window).await;
        self.completed_page(target, compiled, &narrowed, window, count).await
    }

    /// The stored states of the Entities `heads` names, which a page of
    /// `compiled` answered, one at a time in the order of `heads`, each
    /// narrowed to the query's `attrs` and clause 4.21 projection and read
    /// with its entity-level clause 4.8 system times, each Attribute instance
    /// with its own unless `instance_times` lets the store leave them out.
    ///
    /// The states are what [`EntityQueryService::compact_versions`] writes:
    /// no expiry (clause 4.22), `datasetId` (clause 4.5.5) or system-time
    /// (clause 4.8) rule of the rendering has been applied to them yet. A
    /// matching entity whose stored rows no longer read back keeps its place
    /// as [`StoredEntry::Unreadable`], so the caller decides whether the page
    /// continues past it and how to report it.
    ///
    /// # Errors
    ///
    /// Reports [`EntityError::Persistence`] when the store could not start the
    /// read; the stream ends with it when the read fails part way.
    pub async fn page_entries(
        &self,
        target: &ContextTarget,
        compiled: &Arc<CompiledEntityQuery>,
        heads: &[PageHead],
        instance_times: InstanceSystemTimes,
    ) -> Result<impl Stream<Item = Result<StoredEntry<RetrievedEntity>, EntityError>> + Send + 'static, EntityError> {
        let entries = self.query_store.entities_of_heads(target, compiled, heads, instance_times).await?;
        let query = Arc::clone(compiled);
        Ok(entries.map_ok(move |entry| entry.map(|retrieved| narrowed_to_query(retrieved, &query))))
    }

    /// The page `window` selects of the Entities `compiled` matches, read
    /// through the window and the element past it, with the clause 6.3.13
    /// count when `count` asks for it, and the stored states of the Entities
    /// of the heads the page keeps, as
    /// [`EntityQueryService::page_entries`] reads them. The element past the
    /// page has none of its rows read; the read says how many heads it read,
    /// so whether the collection continues is settled before the first
    /// Entity.
    ///
    /// A page the spatial index cut from a prefix of its candidates is read
    /// heads first and completed past the prefix
    /// ([`EntityQueryService::page_heads`]); any other is the store's to read
    /// in one go.
    ///
    /// # Errors
    ///
    /// Reports [`EntityError::Persistence`] when the store could not start
    /// the read; the stream ends with it when the read fails part way.
    pub async fn page_read(
        &self,
        target: &ContextTarget,
        compiled: &Arc<CompiledEntityQuery>,
        window: &PageWindow,
        count: CountPolicy,
        instance_times: InstanceSystemTimes,
    ) -> Result<PageRead, EntityError> {
        let read_window = window.with_lookahead();
        let narrowed = self.spatial_prefilter(target, compiled, &read_window).await;
        let read = if cut_from_a_prefix(&narrowed) {
            let heads = self.completed_page(target, compiled, &narrowed, &read_window, count).await?;
            PageRead::of_heads(self.query_store.as_ref(), target, compiled, window, heads, instance_times).await?
        } else {
            self.query_store.query_page(target, &narrowed, window, count, instance_times).await?
        };
        let PageRead {
            heads_read,
            total_count,
            entries,
        } = read;
        let query = Arc::clone(compiled);
        Ok(PageRead {
            heads_read,
            total_count,
            entries: entries.map_ok(move |entry| entry.map(|retrieved| narrowed_to_query(retrieved, &query))).boxed(),
        })
    }

    /// Select the page `window` selects of the entity query `read` runs
    /// (clause 5.7.2) as the stored states it matched, read as
    /// [`EntityQueryService::page_entries`] reads them, with the optional
    /// clause 6.3.13 count. A read deferring the split filters takes each
    /// local part whole (clause 5.7.2.4).
    ///
    /// # Errors
    ///
    /// Reports [`EntityError::JsonLd`] when the request cannot be expanded
    /// against its context, [`EntityError::Query`] when the request's filter
    /// expressions are not well formed, and [`EntityError::Persistence`] when
    /// the store could not answer the query.
    pub async fn query_states(
        &self,
        target: &ContextTarget,
        read: LocalRead<'_>,
        window: &PageWindow,
        count: CountPolicy,
    ) -> Result<(Vec<StoredEntry<RetrievedEntity>>, Option<i64>), EntityError> {
        let timer = entity::start(EntityOperation::Query);
        let result: Result<(Vec<StoredEntry<RetrievedEntity>>, Option<i64>), EntityError> = async {
            let compiled = self.compiled_read(read).await?;
            let page = self.page_heads(target, &compiled, window, count).await?;
            let rows = self
                .page_entries(target, &compiled, &page.heads, read.instance_times)
                .await?
                .try_collect()
                .await?;
            Ok((rows, page.total_count))
        }
        .await;
        timer.finish_result(&result);
        result
    }

    /// Select the page `window` selects of the stored states an already
    /// compiled query matches, uncounted, read as
    /// [`EntityQueryService::query_states`] reads a request's, every
    /// Attribute instance with its clause 4.8 system times.
    ///
    /// A matching entity whose stored rows no longer read back keeps its
    /// place in the page as [`StoredEntry::Unreadable`], so a walk over
    /// several pages still continues after it.
    ///
    /// # Errors
    ///
    /// Reports [`EntityError::Persistence`] when the store could not answer
    /// the query.
    pub async fn compiled_states(
        &self,
        target: &ContextTarget,
        compiled: &Arc<CompiledEntityQuery>,
        window: &PageWindow,
    ) -> Result<Vec<StoredEntry<RetrievedEntity>>, EntityError> {
        let page = self.page_heads(target, compiled, window, CountPolicy::Omit).await?;
        self.page_entries(target, compiled, &page.heads, InstanceSystemTimes::Needed)
            .await?
            .try_collect()
            .await
    }
}

/// Whether the spatial index narrowed `narrowed` to a prefix of its
/// candidates, past whose last one the page may continue.
fn cut_from_a_prefix(narrowed: &CompiledEntityQuery) -> bool {
    match &narrowed.selection.default_location {
        DefaultLocationNarrowing::Candidates(candidates) => candidates.extent() == CandidateExtent::Prefix,
        DefaultLocationNarrowing::Unnarrowed => false,
    }
}

/// `retrieved` with the query's `attrs` (clause 5.7.2) and clause 4.21
/// projection applied to its state before it is compacted.
///
/// Clause 5.7.2.5 reduces "every Entity within the payload body" to the
/// members the projection defines; an entity it would reduce to none of them
/// was never selected (`EntitySelection::projected_members`), so every entity
/// here keeps one and the page stays the size the store cut it to.
fn narrowed_to_query(mut retrieved: RetrievedEntity, query: &CompiledEntityQuery) -> RetrievedEntity {
    // The store decoded each state into its own allocation, so this borrows it
    // mutably without a copy.
    narrow_state(
        Arc::make_mut(&mut retrieved.state),
        ListInForce::of(Some(&query.projection), &query.selection.attrs),
    );
    retrieved
}
