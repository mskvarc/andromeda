//! What a page of a snapshot temporal capture stores of its entities, once what
//! every holder has of them is together (clauses 5.7.4.4, 5.7.4.5 and 5.16.1.4).
//!
//! The steps run in the order Query Temporal Evolution of Entities takes them.
//! The parts are merged, and the instances the filters of a split query leave out
//! of the merged entities go first. A source is not asked to reduce its part,
//! nor, of a split query, to select by `attrs`, and one with a filter answers the
//! instances of every dataset. The entities are therefore selected by the first
//! and narrowed to the `datasetId`s next, then reduced to the members the query's
//! lists keep (clause 5.7.4.5), and one left no member is not captured. An entity
//! a filter leaves no instance is captured without one, as the query answers it.
//! `lastN` is last: it counts the instances every other step left.
//!
//! The parts of an entity can take several pages, which hold two versions of an
//! instance apart. One an earlier page stored is the same instance (clause
//! 4.5.5.3): it is stored again only in a more current version, and counts once
//! towards `lastN`, where the pages met it first. An entity a page leaves
//! nothing new of is not written again.

use crate::{
    error::SnapshotError,
    executor::{
        captured_pass::CapturePass,
        execution_failure::ExecutionFailure,
        merged_last_n::MergedLastN,
        status::failure_detail,
        stored_entities::StoredEntities,
        stored_versions::{LaterVersions, StoredVersions},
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
    temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory},
};
use andromeda_ngsi_ld_query::{
    projection::expanded_projection::ExpandedProjection,
    temporal::{emptied_entity::EmptiedEntity, window::TemporalWindow},
};
use andromeda_temporal::{dataset_narrowing::narrow_to_datasets, service::TemporalService};
use std::collections::HashSet;
use tracing::warn;

/// What the holders have of the entities of one page.
pub(super) struct PageParts {
    /// What this broker holds of them.
    pub(super) held_here: Vec<TemporalHistory>,
    /// What the sources answered of them.
    pub(super) answered: Vec<ForwardedTemporalEntities>,
    /// What an entity stands for that a source answered without data.
    pub(super) emptied: EmptiedEntity,
}

/// What of a page's entities the query keeps beside its filters.
#[derive(Clone, Copy)]
pub(super) struct PageSelection<'p> {
    /// The entities its `attrs` list selects, by a part no step has reduced.
    pub(super) selected: &'p HashSet<Identifier>,
    /// The members it keeps of each.
    pub(super) projection: &'p ExpandedProjection,
}

/// What the pages before this one stored of its entities, and what the ones after
/// it have to know of this one.
pub(super) struct OtherPages<'p> {
    /// The `lastN` of a query a source contributed to, and how much of it is
    /// used up; `None` for every other query.
    pub(super) last_n: Option<&'p mut MergedLastN>,
    /// The entities stored so far.
    pub(super) entities: &'p mut StoredEntities,
    /// The versions stored so far.
    pub(super) versions: &'p mut StoredVersions,
    /// Which of the versions this page stores are remembered.
    pub(super) later: LaterVersions<'p>,
}

/// What came of reducing a page to what it stores.
pub(super) enum ReducedPage {
    /// The evolutions to store.
    Stored(Vec<TemporalDocument>),
    /// The query's failure.
    Ended(ExecutionResultDetails),
}

/// The evolutions a page of `pass` stores: `parts` merged, and reduced to what
/// the query of `capture` keeps of them beside what `others` stored.
///
/// # Errors
///
/// Returns a transient failure resolving the names of the query met, on which
/// the preparation restarts.
pub(super) async fn reduced_page(
    temporal: &TemporalService,
    capture: &TemporalCapture<'_>,
    pass: CapturePass<'_>,
    parts: PageParts,
    selection: PageSelection<'_>,
    others: OtherPages<'_>,
) -> Result<ReducedPage, SnapshotError> {
    let mut merged = merge_temporal_query_results(
        parts.held_here,
        parts.answered,
        SourceNarrowing {
            window: TemporalWindow::builder()
                .interval(pass.interval)
                .timeproperty(pass.params.timeproperty_or_default())
                .build(),
            // A capture gathers instances alone.
            duration: None,
            emptied: parts.emptied,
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
    if let Err(error) = temporal.project_histories(&mut merged, selection.projection, capture.context).await {
        return temporal_failure(error, TemporalStep::Query).map(ReducedPage::Ended);
    }
    let mut documents = match instance_documents(merged, capture) {
        Ok(documents) => documents,
        Err(failure) => return Ok(ReducedPage::Ended(failure)),
    };
    let replacing = others.versions.settle(&mut documents);
    if let Some(last_n) = others.last_n {
        last_n.cut(&mut documents);
    }
    others.entities.keep_adding(&mut documents);
    documents.extend(replacing);
    others.versions.remember(&documents, others.later);
    Ok(ReducedPage::Stored(documents))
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
