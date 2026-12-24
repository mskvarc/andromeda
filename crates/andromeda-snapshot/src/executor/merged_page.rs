//! What a page of a snapshot temporal capture stores of its entities, once what
//! every holder has of them is together (clauses 5.7.4.4, 5.7.4.5 and 5.16.1.4).
//!
//! The steps run in the order Query Temporal Evolution of Entities takes them.
//! The parts are merged, without the instances this broker holds a later version of
//! in what the query leaves out of its own part, and the instances the filters of a
//! split query leave out of the merged entities go first. A source is not asked to reduce its part,
//! nor, of a split query, to select by `attrs`, and one with a filter answers the
//! instances of every dataset. The entities are therefore selected by the first
//! and narrowed to the `datasetId`s next. One this broker has nothing else of is given
//! the Scope held here, before they are reduced to the members the query's lists keep
//! (clause 5.7.4.5), since one left no member is not captured. An entity
//! a filter leaves no instance is captured without one, as the query answers it.
//! `lastN` is last: it counts the instances every other step left.
//!
//! The history of this broker can hold two instances under one `instanceId`, and a
//! read of it answers both. The identifier names one (clause 4.5.2.2), so the part
//! held here comes to the merge with the more current of them, as the part of every
//! source does.
//!
//! A source that disregards `datasetId` can hold the more current version of an
//! instance in another dataset. The step that keeps the named ones leaves it out
//! after it took the place of the older version in the merge. The two can stand on
//! different pages, so each page leaves out the older one itself.
//!
//! The parts of an entity can take several pages, and several queries can retrieve
//! it. An instance the branch holds is stored again only in a more current version
//! (clause 4.5.5.3), and counts once towards `lastN`, where the pages of the query
//! met it first. An entity a page leaves nothing new of is not written again.

use crate::{
    error::SnapshotError,
    executor::{
        branch_histories::{SettledDocument, StoredBefore},
        captured_pass::CapturePass,
        execution_failure::ExecutionFailure,
        left_out_versions::LeftOutVersions,
        merged_last_n::MergedLastN,
        page_holders::PageHolders,
        scopes_held_here::{PageScopes, join_scopes_held_here},
        status::failure_detail,
        stored_entities::StoredEntities,
        temporal_capture::TemporalCapture,
        temporal_failure::{TemporalStep, temporal_failure},
    },
};
use andromeda_federation::{
    outcome::ForwardedTemporalEntities,
    temporal_result::{SourceNarrowing, merge_temporal_query_results},
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{
    snapshot::ExecutionResultDetails,
    temporal::{
        temporal_document::{TemporalDocument, held_versions::HeldVersions},
        temporal_history::TemporalHistory,
    },
};
use andromeda_ngsi_ld_query::{
    projection::expanded_projection::ExpandedProjection,
    temporal::{emptied_entity::EmptiedEntity, window::TemporalWindow},
};
use andromeda_temporal::{dataset_narrowing::narrow_to_datasets, service::TemporalService};
use std::collections::HashSet;
use tracing::warn;

/// What the holders have of the entities of one page.
pub(super) struct PageParts<'v> {
    /// What this broker holds of them.
    pub(super) held_here: Vec<TemporalHistory>,
    /// What the sources answered of them.
    pub(super) answered: Vec<ForwardedTemporalEntities>,
    /// What an entity stands for that a source answered without data.
    pub(super) emptied: EmptiedEntity,
    /// The versions this broker holds of the instances the sources answered, where
    /// what it holds of the page may lack one.
    pub(super) versions: Option<&'v HeldVersions>,
}

/// What of a page's entities the query keeps beside its filters.
#[derive(Clone, Copy)]
pub(super) struct PageSelection<'p> {
    /// The entities its `attrs` list selects, by a part no step has reduced.
    pub(super) selected: &'p HashSet<Identifier>,
    /// The members it keeps of each.
    pub(super) projection: &'p ExpandedProjection,
}

/// What the pages before this one stored of its entities.
pub(super) struct OtherPages<'p> {
    /// The `lastN` of a query a source contributed to, and how much of it is
    /// used up; `None` for every other query.
    pub(super) last_n: Option<&'p mut MergedLastN>,
    /// The entities stored so far.
    pub(super) entities: &'p mut StoredEntities,
    /// The versions left out of the query, whichever page they stand on.
    pub(super) left_out: &'p LeftOutVersions,
    /// Whether this page stores the Scopes of its entities.
    pub(super) scopes: PageScopes,
    /// What the branch holds.
    pub(super) before: StoredBefore<'p>,
}

/// What came of reducing a page to what it stores.
pub(super) enum ReducedPage {
    /// The evolutions to store.
    Stored(Vec<SettledDocument>),
    /// The query's failure.
    Ended(ExecutionResultDetails),
}

/// The evolutions a page of `pass` stores: `parts` merged, and reduced to what
/// the query of `capture` keeps of them beside what `others` stored.
///
/// # Errors
///
/// Returns a transient failure that resolving the names of the query or reading
/// the branch met, on which the preparation restarts.
pub(super) async fn reduced_page(
    temporal: &TemporalService,
    capture: &TemporalCapture<'_>,
    pass: CapturePass<'_>,
    mut parts: PageParts<'_>,
    selection: PageSelection<'_>,
    mut others: OtherPages<'_>,
) -> Result<ReducedPage, SnapshotError> {
    let timeproperty = pass.params.timeproperty_or_default();
    for history in &mut parts.held_here {
        match history {
            TemporalHistory::Instances(document) => document.settle_versions(timeproperty),
            TemporalHistory::Aggregates(_) => {}
        }
        others.left_out.leave_out_replaced(history);
    }
    others.left_out.leave_out_of_answers(&mut parts.answered);
    let page = PageHolders::of(&parts.answered, others.before.unsettled_on, others.before.holders);
    let mut merged = merge_temporal_query_results(
        parts.held_here,
        parts.answered,
        SourceNarrowing {
            window: TemporalWindow::builder().interval(pass.interval).timeproperty(timeproperty).build(),
            // A capture gathers instances alone.
            duration: None,
            emptied: parts.emptied,
            held: parts.versions,
        },
    );
    pass.verdict.narrow(&mut merged);
    if let Err(error) = temporal
        .select_by_attributes(&mut merged, pass.params, capture.context, selection.selected)
        .await
    {
        return temporal_failure(error, TemporalStep::Query).map(ReducedPage::Ended);
    }
    narrow_to_datasets(&mut merged, pass.params);
    if let Err(error) = join_scopes_held_here(temporal, capture, &others, &mut merged).await {
        return temporal_failure(error, TemporalStep::Query).map(ReducedPage::Ended);
    }
    if let Err(error) = temporal.project_histories(&mut merged, selection.projection, capture.context).await {
        return temporal_failure(error, TemporalStep::Query).map(ReducedPage::Ended);
    }
    let documents = match instance_documents(merged, capture) {
        Ok(documents) => documents,
        Err(failure) => return Ok(ReducedPage::Ended(failure)),
    };
    let mut settled = match others.before.settle(temporal, capture.branch, documents, &page, others.last_n).await {
        Ok(settled) => settled,
        Err(error) => return temporal_failure(error, TemporalStep::Query).map(ReducedPage::Ended),
    };
    settled.retain(|settled| others.entities.is_added_to_by(&settled.document));
    Ok(ReducedPage::Stored(settled))
}

/// The evolutions of `histories`, or the query's failure when one is an
/// aggregate: an aggregate records no instance, so there is no history of it
/// to capture.
fn instance_documents(histories: Vec<TemporalHistory>, capture: &TemporalCapture<'_>) -> Result<Vec<TemporalDocument>, ExecutionResultDetails> {
    let mut documents = Vec::with_capacity(histories.len());
    for history in histories {
        match history {
            TemporalHistory::Instances(document) if document.id().is_some() => documents.push(document),
            TemporalHistory::Instances(_) => {
                warn!(snapshot_id = %capture.snapshot_id, query_index = capture.index, "Temporal snapshot result carries no entity identifier");
            }
            TemporalHistory::Aggregates(_) => return Err(failure_detail(ExecutionFailure::AggregatedRepresentation.problem())),
        }
    }
    Ok(documents)
}

#[cfg(test)]
mod tests;
