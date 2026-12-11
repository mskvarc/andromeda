//! A page of Query Temporal Evolution of Entities (clause 5.7.4) whose
//! instance page has a direction, answered one Entity at a time at its common
//! cut (clause 6.3.10).
//!
//! The cut, the refusal of an edge group above the bound, the range and the
//! continuation are settled from the edge of every stream before any value is
//! read, so the response's head is known before its first Entity, and the
//! history is read bounded by the cut and rendered one Entity at a time. A
//! page refused for its size while it is written therefore holds at most its
//! ceiling and one Entity. A page refused before its first Entity finishes its
//! read, which hands the read's connection back to its pool.
//!
//! The head is settled before any Entity's history is read, which makes an
//! Entity whose edges read back but whose history then fails to decode differ
//! from the same page read whole in three ways. Its edges still shape the
//! common cut, the fewest instances a backward cut keeps of any stream, and
//! the refusal of an edge group above the bound; it is answered with a warning
//! after its instants already counted in the range the head reports. Its rows
//! beyond the cut are never read, so a row there that fails to decode does not
//! make it a warning. And a page every Entity of which fails to decode answers
//! 206 with the range its edges settled, where the same page read whole
//! answers 200 without one.
//!
//! An Entity whose edges do not read back takes no part in the cut, the range
//! or the refusal, and its history is not read: it is answered with a warning,
//! whether the other Entities' streams are cut or not. An Entity whose kept
//! counts of a backward cut do not read back is answered the same way: it
//! takes no part in the fewest instances the continuation counts from, and its
//! history is not read, while its edges, which did read back, still shape the
//! cut and the range.

use crate::{
    error::TemporalError,
    port::{
        paged_history::{EntityStreams, OpenedPagedHistory, PagedHistoryRead},
        read_scope::TemporalReadScope,
    },
    read::{
        edge_settlement::{EdgeSettlement, emptied_families, fewest_kept, parted_streams},
        response_cut::ResponseCut,
    },
    result_bound::ResultBound,
    service::TemporalService,
    streamed_page::{PageCutting, SelectedPage, StreamedTemporalPage, UnreadAttributes},
    temporal_invariant::TemporalInvariant,
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_query::temporal::{
    compiled::CompiledTemporalQuery,
    instance_page::{DirectedPage, PageDirection},
};
use andromeda_ngsi_ld_render::temporal::page_cut::largest_kept_edge_group;
use std::{borrow::Cow, collections::HashMap};

impl TemporalService {
    /// Open the page `selected` names, whose instance page walks every stream
    /// as `page` does, for its Entities to be read one at a time at the cut
    /// its streams' edges settle.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::TooManyResults`] when the cut keeps more
    /// instances of one stream sharing one instant than
    /// `temporal.query.max_edge_group` (clause 5.5.6 leaves the threshold to
    /// the implementation), before any Entity is read, and
    /// [`TemporalError::Persistence`] when the edges or what the cut needs
    /// cannot be read, or the read cannot be ended.
    pub(crate) async fn open_cut_page(
        &self,
        scope: &TemporalReadScope<'_>,
        compiled: CompiledTemporalQuery,
        selected: SelectedPage,
        page: DirectedPage,
    ) -> Result<StreamedTemporalPage, TemporalError> {
        let bound = self.limits.instance_limits.edge_group;
        let OpenedPagedHistory { mut read, edges } = self.reader.open_paged_history(scope, &selected.entity_ids, &compiled, page, bound).await?;
        let (edges, mut unread) = parted_streams(edges);
        let direction = page.direction;
        let settled = EdgeSettlement::of(&edges, direction, u64::from(bound));
        if let Some(entity_id) = &settled.refused {
            let exact = read.exact_edges(entity_id, &compiled).await?;
            let matched = largest_kept_edge_group(&exact, settled.cut);
            read.finish().await?;
            return Err(TemporalError::too_many_results(matched, u64::from(bound), ResultBound::EdgeGroup));
        }
        let readable = readable_entities(&selected.entity_ids, &unread);
        let Some(cut) = settled.cut else {
            let history = read.history(&readable, &compiled, None).await?;
            return Ok(StreamedTemporalPage::new(history, compiled, selected, None, unread));
        };
        let fewest = match direction {
            PageDirection::Forward => None,
            PageDirection::Backward { requested } => {
                let (counts, uncounted) = parted_streams(read.kept_counts(&readable, &compiled, cut.boundary, requested).await?);
                unread.extend(uncounted);
                fewest_kept(&edges, &counts)
            }
        };
        let response_cut = ResponseCut::of_edges(cut, fewest);
        let range = response_cut.range(compiled.window.interval, settled.observed);
        let emptied = settled.emptied.into_iter().filter(|(entity_id, _)| !unread.contains_key(entity_id)).collect();
        unread.extend(unread_attributes(read.as_mut(), &compiled, emptied).await?);
        let readable = readable_entities(&selected.entity_ids, &unread);
        let history = read.history(&readable, &compiled, Some(cut.boundary)).await?;
        let cutting = PageCutting { cut: response_cut, range };
        Ok(StreamedTemporalPage::new(history, compiled, selected, Some(cutting), unread))
    }
}

/// The Entities of `entity_ids` whose reads so far read back, in their order:
/// those `unread` holds no failure of. An attribute `unread` holds without a
/// failure belongs to an Entity whose history is still read.
fn readable_entities<'ids>(entity_ids: &'ids [Identifier], unread: &UnreadAttributes) -> Cow<'ids, [Identifier]> {
    let failed = |entity_id: &Identifier| unread.get(entity_id).is_some_and(Result::is_err);
    if !entity_ids.iter().any(failed) {
        return Cow::Borrowed(entity_ids);
    }
    // clone: the reads that follow name the readable Entities, while the page keeps every identifier.
    Cow::Owned(entity_ids.iter().filter(|entity_id| !failed(entity_id)).cloned().collect())
}

/// The attributes `emptied` names of each Entity with the family of the first
/// instance of their page, or the failure that kept the Entity's streams from
/// reading back.
///
/// # Errors
///
/// Returns [`TemporalError::Persistence`] when the read itself fails.
async fn unread_attributes(
    read: &mut dyn PagedHistoryRead,
    compiled: &CompiledTemporalQuery,
    emptied: Vec<(Identifier, Vec<AttributeName>)>,
) -> Result<UnreadAttributes, TemporalError> {
    if emptied.is_empty() {
        return Ok(HashMap::new());
    }
    // clone: the read names the Entities whose attributes it settles, which keep their identifiers.
    let entity_ids: Vec<Identifier> = emptied.iter().map(|(entity_id, _)| entity_id.clone()).collect();
    let mut openings: HashMap<Identifier, Result<_, TemporalError>> = read
        .openings(&entity_ids, compiled)
        .await?
        .into_iter()
        .map(|EntityStreams { entity_id, streams }| (entity_id, streams))
        .collect();
    Ok(emptied
        .into_iter()
        .map(|(entity_id, names)| {
            let families = match openings.remove(&entity_id) {
                Some(Ok(streams)) => emptied_families(names, &streams),
                Some(Err(error)) => Err(error),
                None => Err(TemporalError::from(TemporalInvariant::UnopenedStream)),
            };
            (entity_id, families)
        })
        .collect())
}
