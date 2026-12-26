//! Completing a page the store cut from a prefix of the spatial index's
//! candidates and that came back short of its window.
//!
//! The index names the first candidates of a page past where it starts, and
//! the store reads every match among them up to the prefix's last candidate
//! and none past it
//! ([`ReadThrough::LastCandidate`](andromeda_ngsi_ld_query::geo::read_through::ReadThrough::LastCandidate)).
//! A page short of its window there may miss matches past that candidate. The
//! service that narrowed the page continues it from the index: the candidates
//! past the last one, four times as many as the chunk before and at most
//! [`CONTINUED_CHUNK_AT_MOST`], read by the store as a cursor page past that
//! candidate whose limit is the rows still missing and whose total is not
//! counted, until the page is full or the index names every candidate there
//! is. The store's work stays in step with the candidates read, whatever the
//! number of Entities of the selection's types.
//!
//! Each statement reads one snapshot. Every head of the first lies at or
//! before the prefix's last candidate in the page's order and every head of a
//! continuation past it, so no head is read twice, and a match that matched
//! throughout is read by the statement whose candidates hold it. The heads of
//! a continuation follow the heads already read in the page's order, so the
//! page keeps the stable order clause 5.5.9 asks for. The total of a counted
//! page is the first statement's, which counted every match on its own. Only
//! heads are read here: the rows of the Entities the completed page keeps are
//! read once, after it. A page the store reads together with its rows comes
//! back as its heads alone when it is short
//! ([`PageOutcome::Short`](crate::port::query::PageOutcome::Short)), and is
//! completed from them.
//!
//! An offset page past its first match that comes back short is read again
//! without the narrowing: its statement does not say how many matches its
//! offset skipped, so no continuation can start where it left off.

use crate::{
    error::EntityError,
    port::page_heads::PageHeads,
    query::{EntityQueryService, spatial_prefilter::chunk_size},
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    cursor::PageCursor,
    entity::compiled::CompiledEntityQuery,
    geo::default_location_narrowing::DefaultLocationNarrowing,
    page_window::{PageStart, PageWindow},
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
    /// The heads of the page `window` selects of the query `compiled`, whose
    /// first read, of the query `narrowed` by the spatial index, took `first`:
    /// completed when the store cut them from a prefix of the index's
    /// candidates and they came back short, and `first` otherwise. A cursor
    /// page or an offset page from the first match is continued from the index
    /// past the prefix's last candidate; an offset page past the first match
    /// is read again without the narrowing, its total counted as `count` asks.
    ///
    /// # Errors
    ///
    /// Reports [`EntityError::Persistence`] when the store could not answer a
    /// continuation or the read again.
    pub(crate) async fn completed_page(
        &self,
        target: &ContextTarget,
        compiled: &Arc<CompiledEntityQuery>,
        narrowed: &CompiledEntityQuery,
        window: &PageWindow,
        count: CountPolicy,
        first: PageHeads,
    ) -> Result<PageHeads, EntityError> {
        if !short(&first, window) {
            return Ok(first);
        }
        let unnarrowed = || self.query_store.query_heads(target, compiled, window, count);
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
                .query_heads(target, query.as_ref().unwrap_or(compiled), &continued, CountPolicy::Omit)
                .await?;
            last = query.as_deref().and_then(last_candidate).cloned();
            page = followed(page, next, order);
        }
        Ok(page)
    }
}

/// Whether `page`, read for `window`, came back short of it at the last
/// candidate of a prefix, past which matches may remain unread.
fn short(page: &PageHeads, window: &PageWindow) -> bool {
    page.read_through.leaves_short(read(page), window)
}

/// The heads `window` holds that `page` has not read.
fn missing(page: &PageHeads, window: &PageWindow) -> u32 {
    window.limit.saturating_sub(read(page))
}

/// How many heads `page` read.
fn read(page: &PageHeads) -> u32 {
    u32::try_from(page.heads.len()).unwrap_or(u32::MAX)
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

/// `page` with the heads of `next`, read past them in `order`, after its own
/// in that order: before them as heads are presented, ascending, when the
/// page is read descending.
fn followed(page: PageHeads, next: PageHeads, order: ReadOrder) -> PageHeads {
    let PageHeads { mut heads, total_count, .. } = page;
    match order {
        ReadOrder::Ascending => heads.extend(next.heads),
        ReadOrder::Descending => {
            let mut earlier = next.heads;
            earlier.extend(heads);
            heads = earlier;
        }
    }
    PageHeads {
        heads,
        total_count,
        read_through: next.read_through,
    }
}
