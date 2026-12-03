//! Completing a page the store cut from a prefix of the spatial index's
//! candidates and that came back short of its window.
//!
//! The index names the first candidates of a page past where it starts, and
//! the store reads every match among them up to the prefix's last candidate
//! and none past it ([`ReadThrough::LastCandidate`]). A page short of its
//! window there may miss matches past that candidate. The service that
//! narrowed the page continues it from the index: the candidates past the
//! last one, four times as many as the chunk before and at most
//! [`CONTINUED_CHUNK_AT_MOST`], read by the store as a cursor page past that
//! candidate whose limit is the rows still missing and whose total is not
//! counted, until the page is full or the index names every candidate there
//! is. The store's work stays in step with the candidates read, whatever the
//! number of Entities of the selection's types.
//!
//! Each statement reads one snapshot. Every row of the first lies at or before
//! the prefix's last candidate in the page's order and every row of a
//! continuation past it, so no row is read twice, and a match that matched
//! throughout is read by the statement whose candidates hold it. The rows of a
//! continuation follow the rows already read in the page's order, so the page
//! keeps the stable order clause 5.5.9 asks for. The total of a counted page
//! is the first statement's, which counted every match on its own.
//!
//! An offset page past its first match that comes back short is read again
//! without the narrowing: its statement does not say how many matches its
//! offset skipped, so no continuation can start where it left off.

use crate::{
    error::EntityError,
    query::{EntityQueryService, spatial_prefilter::chunk_size},
    query_outcome::QueryOutcome,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    cursor::PageCursor,
    entity::compiled::CompiledEntityQuery,
    geo::{default_location_narrowing::DefaultLocationNarrowing, read_through::ReadThrough},
    page_window::{PageStart, PageWindow},
    projection::instance_system_times::InstanceSystemTimes,
    read_order::ReadOrder,
};
use std::sync::Arc;

/// How many times the candidates of a continuation outnumber those of the
/// chunk before it.
const CHUNK_GROWTH: usize = 4;

/// The most candidates a continuation names.
///
/// The store binds an identifier in about 0.16 µs, so binding this many costs
/// about 2.6 ms against about 20 ms of probing them.
const CONTINUED_CHUNK_AT_MOST: usize = 16_000;

impl EntityQueryService {
    /// The page `window` selects of `narrowed`, the query `compiled`
    /// narrowed by the spatial index, each Attribute instance read with its
    /// clause 4.8 times unless `instance_times` lets the store leave them
    /// out, and completed when the store cut it from a prefix of the index's
    /// candidates and it came back short: continued from the index past the
    /// prefix's last candidate for a cursor page or an offset page from the
    /// first match, read again without the narrowing, its total counted as
    /// `count` asks, for an offset page past the first match.
    ///
    /// # Errors
    ///
    /// Reports [`EntityError::Persistence`] when the store could not answer
    /// the page, a continuation or the read again.
    pub(crate) async fn completed_page(
        &self,
        target: &ContextTarget,
        compiled: &Arc<CompiledEntityQuery>,
        narrowed: &CompiledEntityQuery,
        window: &PageWindow,
        count: CountPolicy,
        instance_times: InstanceSystemTimes,
    ) -> Result<QueryOutcome, EntityError> {
        let first = self.query_store.query_compiled(target, narrowed, window, count, instance_times).await?;
        if !short(&first, window) {
            return Ok(first);
        }
        let unnarrowed = || self.query_store.query_compiled(target, compiled, window, count, instance_times);
        match window.start {
            PageStart::Offset(0) | PageStart::Cursor(_) => {}
            PageStart::Offset(_) => return unnarrowed().await,
        }
        let Some(mut size) = chunk_size(window) else {
            return unnarrowed().await;
        };
        let order = window.start.read_order();
        let mut last = last_candidate(narrowed).cloned();
        let mut page = first;
        while short(&page, window) {
            let Some(past) = last else {
                return unnarrowed().await;
            };
            size = size.saturating_mul(CHUNK_GROWTH).min(CONTINUED_CHUNK_AT_MOST);
            let continued = PageWindow {
                limit: missing(&page, window),
                start: PageStart::Cursor(Some(past_cursor(past, order))),
            };
            let query = self.continued_prefilter(compiled, &continued.start, size);
            let next = self
                .query_store
                .query_compiled(target, query.as_ref().unwrap_or(compiled), &continued, CountPolicy::Omit, instance_times)
                .await?;
            last = query.as_deref().and_then(last_candidate).cloned();
            page = followed(page, next, order);
        }
        Ok(page)
    }
}

/// Whether `page`, read for `window`, holds fewer rows than the window's
/// limit and stops at the last candidate of a prefix, past which matches may
/// remain unread.
fn short(page: &QueryOutcome, window: &PageWindow) -> bool {
    page.read_through == ReadThrough::LastCandidate && missing(page, window) > 0
}

/// The rows `window` holds that `page` has not read.
fn missing(page: &QueryOutcome, window: &PageWindow) -> u32 {
    window.limit.saturating_sub(u32::try_from(page.rows.len()).unwrap_or(u32::MAX))
}

/// The last candidate the index named for `narrowed`, `None` when it named
/// none.
fn last_candidate(narrowed: &CompiledEntityQuery) -> Option<&Identifier> {
    match &narrowed.selection.default_location {
        DefaultLocationNarrowing::Candidates(candidates) => candidates.last(),
        DefaultLocationNarrowing::Unnarrowed => None,
    }
}

/// The cursor of a page read past `boundary` in `order`.
const fn past_cursor(boundary: Identifier, order: ReadOrder) -> PageCursor {
    match order {
        ReadOrder::Ascending => PageCursor::After(boundary),
        ReadOrder::Descending => PageCursor::Before(boundary),
    }
}

/// `page` with the rows of `next`, read past them in `order`, after its own
/// in that order: before them as rows are presented, ascending, when the
/// page is read descending.
fn followed(page: QueryOutcome, next: QueryOutcome, order: ReadOrder) -> QueryOutcome {
    let QueryOutcome { mut rows, total_count, .. } = page;
    match order {
        ReadOrder::Ascending => rows.extend(next.rows),
        ReadOrder::Descending => {
            let mut earlier = next.rows;
            earlier.extend(rows);
            rows = earlier;
        }
    }
    QueryOutcome {
        rows,
        total_count,
        read_through: next.read_through,
    }
}
