//! Capturing one page of a snapshot temporal query's entities (clause
//! 5.16.1.4).
//!
//! The first instances of the page's local entities are merged with what the
//! sources answered for the page, and the rest of the local instances are then
//! read to the end of the pass's window, page after page (clause 6.3.10), each
//! stored in the Snapshot's branch as it is read. Every read exempts the
//! page's contributed entities from a split query's filters, which their
//! gathered parts decided (clause 5.7.4.4).
//!
//! A source is not asked to reduce its part, nor, of a split query, to select by
//! `attrs` or to keep the instances of the `datasetId`s alone, so the merged
//! entities are selected by the first and narrowed to the second (clause
//! 5.7.4.4), and reduced to the members the query's lists keep before they are
//! stored (clause 5.7.4.5), and one left no member is not captured.
//!
//! Under `lastN` the broker's instances and each source's are held to it
//! apart, so the Snapshot holds every instance the merged answer keeps: Query
//! Temporal Evolution of Entities keeps, of the merged history, the most
//! recent `lastN` instances of each attribute (clause 5.7.4.4), and those are
//! among the most recent `lastN` of whoever held them.

use crate::{
    error::SnapshotError,
    executor::{
        SnapshotExecutor,
        execution_failure::ExecutionFailure,
        instance_walk::{InstanceWalk, WalkProgress},
        status::{failure_detail, success_detail},
        temporal_capture::{CapturePass, TemporalCapture, capture_refused},
        temporal_failure::{TemporalStep, temporal_failure},
    },
};
use andromeda_federation::{
    outcome::ForwardedTemporalEntities,
    temporal_result::{DatalessEntity, merge_temporal_query_results},
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{
    snapshot::{ExecutionResultDetails, ExecutionResultStatus},
    temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory},
};
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    page_window::{PageStart, PageWindow},
    projection::expanded_projection::ExpandedProjection,
    temporal::{contributed_entities::ContributedEntities, window::TemporalWindow},
};
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use andromeda_temporal::{
    dataset_narrowing::narrow_to_datasets,
    error::TemporalError,
    query_reading::QueryReading,
    service::{TemporalQueryResult, TemporalRange},
};
use std::collections::HashSet;
use thiserror::Error;
use tracing::{error, warn};

/// Why one page of the local instances is not captured.
#[derive(Debug, Error)]
enum LocalReadFailure {
    /// A matching entity's stored history does not read back, so a capture
    /// without it would not be the result of the query.
    #[error("the stored history of the entity {0} does not read back")]
    Unreadable(Identifier),
    /// The read itself failed.
    #[error(transparent)]
    Read(#[from] TemporalError),
}

impl SnapshotExecutor {
    /// Capture one page of entities of `pass`: the first instances of the
    /// local ones merged with what the sources answered, then the rest of the
    /// local instances, until the pass's window is exhausted.
    ///
    /// Returns the query's failure, or `None` once every instance of the page
    /// is stored.
    pub(super) async fn capture_temporal_page(
        &self,
        capture: &TemporalCapture<'_>,
        pass: CapturePass<'_>,
        entity_ids: Vec<Identifier>,
        forwarded: Vec<ForwardedTemporalEntities>,
        captured: &mut HashSet<Identifier>,
    ) -> Result<Option<ExecutionResultDetails>, SnapshotError> {
        let timeproperty = pass.params.timeproperty_or_default();
        let reads_local = !entity_ids.is_empty();
        let contributed = pass.verdict.contributed_among(&entity_ids);
        // clone: the page's instances are read by a narrowed copy of the query while its identifier pages read the query as asked
        let mut narrowed = pass.params.clone();
        narrowed.select_only(entity_ids);
        let mut walk = InstanceWalk::new(pass.interval, timeproperty, pass.params.last_n);
        let mut forwarded = Some(forwarded);
        loop {
            narrowed.set_interval(walk.interval());
            let (mut local, range, projection) = if reads_local {
                match self.local_instances(&narrowed, &contributed, capture).await {
                    Ok(page) => page,
                    Err(LocalReadFailure::Unreadable(id)) => {
                        return Ok(Some(failure_detail(ExecutionFailure::UnreadableEntity { id: &id }.problem())));
                    }
                    Err(LocalReadFailure::Read(error)) => {
                        warn!(snapshot_id = %capture.snapshot_id, query_index = capture.index, error = %error, "Snapshot temporal query failed");
                        return temporal_failure(error, TemporalStep::Query).map(Some);
                    }
                }
            } else {
                match self.sources.temporal.request_projection(pass.params, capture.context).await {
                    Ok(projection) => (Vec::new(), None, projection),
                    Err(error) => return temporal_failure(error, TemporalStep::Query).map(Some),
                }
            };
            // The walk counts the broker's own instances alone: each source's
            // answer was held to the query's `lastN` by the source walk.
            walk.trim(&mut local);
            let forwarded = forwarded.take();
            let answered = forwarded.iter().flatten().flat_map(|source| &source.entities);
            let mut selected = match self.sources.temporal.selected_by_a_part(answered, pass.params, capture.context).await {
                Ok(selected) => selected,
                Err(error) => return temporal_failure(error, TemporalStep::Query).map(Some),
            };
            // clone: the local histories move into the merge `attrs` is applied after
            selected.extend(local.iter().filter_map(TemporalHistory::id).cloned());
            let selected = selected;
            let mut histories = match forwarded {
                Some(forwarded) => merge_temporal_query_results(
                    local,
                    forwarded,
                    TemporalWindow::builder().interval(walk.interval()).timeproperty(timeproperty).build(),
                    DatalessEntity::of(pass.params),
                ),
                None => local,
            };
            let reduced = self
                .sources
                .temporal
                .select_by_attributes(&mut histories, pass.params, capture.context, &selected)
                .await;
            if let Err(error) = reduced {
                return temporal_failure(error, TemporalStep::Query).map(Some);
            }
            narrow_to_datasets(&mut histories, pass.params);
            if let Err(error) = self.sources.temporal.project_histories(&mut histories, &projection, capture.context).await {
                return temporal_failure(error, TemporalStep::Query).map(Some);
            }
            let documents = match instance_documents(histories, capture) {
                Ok(documents) => documents,
                Err(failure) => return Ok(Some(failure)),
            };
            // clone: the query counts the entities after the page is stored
            captured.extend(documents.iter().filter_map(TemporalDocument::id).cloned());
            let detail = self.persist_temporal_results(capture, documents).await?;
            if detail.result_status == ExecutionResultStatus::Failure {
                return Ok(Some(detail));
            }
            match walk.advance(range.as_ref()) {
                Ok(WalkProgress::Complete) => return Ok(None),
                Ok(WalkProgress::Resumed) => {}
                Err(refusal) => return Ok(Some(capture_refused(capture, &ExecutionFailure::LocalWalkRefused(refusal)))),
            }
        }
    }

    /// One page of the instances of the local entities `narrowed` lists, and
    /// the range a partial page ends at, beside the query's projection; the
    /// filters do not hold `contributed`.
    ///
    /// An entity left out because its history does not read back fails the read:
    /// the capture would not be the result of the query.
    ///
    /// The read is boxed: it is the largest future of the capture loop, which
    /// would otherwise carry it inline across every await.
    async fn local_instances(
        &self,
        narrowed: &AdmittedTemporalRequest,
        contributed: &ContributedEntities,
        capture: &TemporalCapture<'_>,
    ) -> Result<(Vec<TemporalHistory>, Option<TemporalRange>, ExpandedProjection), LocalReadFailure> {
        let window = PageWindow {
            limit: self.capture_page_size,
            start: PageStart::Cursor(None),
        };
        let TemporalQueryResult {
            entities,
            range,
            warnings,
            projection,
            ..
        } = Box::pin(self.sources.temporal.query(
            &self.sources.live_target,
            narrowed,
            &window,
            CountPolicy::Omit,
            QueryReading {
                context: capture.context,
                language_targeting: self.sources.temporal.language_targeting(),
            },
            // clone: every read of the page's instances is made under the same exemption
            contributed.clone(),
        ))
        .await?;
        match warnings.into_iter().next() {
            Some(unread) => Err(LocalReadFailure::Unreadable(unread.entity_id)),
            None => Ok((entities, range, projection)),
        }
    }

    /// Write captured temporal evolutions into the Snapshot's branch.
    ///
    /// The evolutions arrive in the expanded form, whatever context the query
    /// was spelled in, so what is stored is what clause 5.16.1.4 says to store.
    async fn persist_temporal_results(&self, capture: &TemporalCapture<'_>, documents: Vec<TemporalDocument>) -> Result<ExecutionResultDetails, SnapshotError> {
        let stored = documents.len();
        for document in documents {
            if let Err(error) = self.sources.temporal.record_history(capture.target, document).await {
                error!(snapshot_id = %capture.snapshot_id, query_index = capture.index, error = %error, "Failed to materialize temporal Snapshot results");
                return temporal_failure(error, TemporalStep::Store);
            }
        }
        Ok(success_detail(stored))
    }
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
