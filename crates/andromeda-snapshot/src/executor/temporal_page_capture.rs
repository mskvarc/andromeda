//! Capturing one page of a snapshot temporal query's entities (clause
//! 5.16.1.4).
//!
//! What the sources answered of the page's entities is merged with the
//! instances held here, which are read page after page to the end of their
//! window (clause 6.3.10), each stored in the Snapshot's branch as it is read.
//! Every read exempts the page's contributed entities from a split query's
//! filters, which their gathered parts decided (clause 5.7.4.4).
//!
//! A source is not asked to reduce its part, nor, of a split query, to select by
//! `attrs`, and one with a filter answers the instances of every dataset. The
//! merged entities are therefore selected by the first and narrowed to the
//! `datasetId`s (clause 5.7.4.4), and reduced to the members the query's lists
//! keep before they are stored (clause 5.7.4.5), and one left no member is not
//! captured. An entity a filter each holder decides for itself leaves no instance
//! is captured without one, as the query answers it.
//!
//! Under `lastN` each holder is held to it apart, which bounds what is read, and
//! the merged entity is held to it last (clause 5.7.4.4). Its instances settle
//! from the most recent end: a page stores those of the stretch every holder was
//! read for, and leaves the older ones to the next.

use crate::{
    error::SnapshotError,
    executor::{
        SnapshotExecutor,
        capture_progress::CaptureProgress,
        captured_pass::CapturePass,
        execution_failure::ExecutionFailure,
        instance_walk::{InstanceWalk, WalkProgress},
        status::{failure_detail, success_detail},
        temporal_capture::{TemporalCapture, capture_refused},
        temporal_failure::{TemporalStep, temporal_failure},
    },
};
use andromeda_federation::temporal_result::{emptied_at_a_source, listed_without_data, merge_temporal_query_results};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{
    snapshot::{ExecutionResultDetails, ExecutionResultStatus},
    temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory},
};
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    page_window::{PageStart, PageWindow},
    projection::expanded_projection::ExpandedProjection,
    temporal::{
        contributed_entities::ContributedEntities,
        window::{TemporalWindow, TimeInterval},
    },
};
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use andromeda_temporal::{
    dataset_narrowing::narrow_to_datasets,
    error::TemporalError,
    query_reading::QueryReading,
    service::{TemporalQueryResult, TemporalRange},
};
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

/// One page of a capture: its entities, and how the parts held here of them are
/// read.
pub(super) struct CapturePage {
    /// The entities.
    pub(super) entity_ids: Vec<Identifier>,
    /// The read of what this broker holds of them, `None` where it holds
    /// nothing the page is to store.
    pub(super) held_here: Option<HeldHereRead>,
}

/// How the parts held here of a page's entities are read.
pub(super) struct HeldHereRead {
    /// The window they are read over.
    pub(super) window: TimeInterval,
    /// Which read of them the page makes.
    pub(super) turn: ReadingTurn,
    /// The entities among them a split query's filters do not hold.
    pub(super) contributed: ContributedEntities,
}

/// Which read of the parts held here of its entities a page makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ReadingTurn {
    /// The first.
    First,
    /// One an earlier pass's read left the older instances to.
    Resumed,
}

impl SnapshotExecutor {
    /// Capture `page` of `pass`: what the sources answered of its entities, as
    /// `progress` holds it, merged with the instances held here, page after page
    /// until everything the pass settles is stored.
    ///
    /// Returns the query's failure, or `None` once the page is stored.
    pub(super) async fn capture_temporal_page(
        &self,
        capture: &TemporalCapture<'_>,
        pass: CapturePass<'_>,
        page: CapturePage,
        progress: &mut CaptureProgress,
    ) -> Result<Option<ExecutionResultDetails>, SnapshotError> {
        let timeproperty = pass.params.timeproperty_or_default();
        let CapturePage { entity_ids, held_here } = page;
        let held_here = held_here.filter(|_| !entity_ids.is_empty());
        // clone: the page's instances are read by a narrowed copy of the query while its identifier pages read the query as asked
        let mut narrowed = pass.params.clone();
        narrowed.select_only(entity_ids.clone()); // clone: the parts the sources answered are taken by the same identifiers
        let window = held_here.as_ref().map_or(pass.interval, |read| read.window);
        let mut walk = InstanceWalk::new(window, timeproperty, pass.params.last_n);
        if held_here.as_ref().is_some_and(|read| read.turn == ReadingTurn::Resumed) {
            walk = walk.holding(entity_ids.iter().cloned()); // clone: the walk remembers the entities beside the page
        }
        let answered = progress.parts.of(&entity_ids).chain(progress.selecting.of(&entity_ids));
        // The list selects over the window of the query, which a pass reads the rest of.
        let mut selected = match self.sources.temporal.selected_by_a_part(answered, capture.params, capture.context).await {
            Ok(selected) => selected,
            Err(error) => return temporal_failure(error, TemporalStep::Query).map(Some),
        };
        // clone: the identifiers outlive the parts, which the pages of the walk take
        selected.extend(listed_without_data(progress.parts.of(&entity_ids), capture.params, capture.split).cloned());
        loop {
            narrowed.set_interval(walk.interval());
            let (mut local, range, projection) = match &held_here {
                Some(read) => match self.local_instances(&narrowed, &read.contributed, capture).await {
                    Ok(page) => page,
                    Err(LocalReadFailure::Unreadable(id)) => {
                        return Ok(Some(failure_detail(ExecutionFailure::UnreadableEntity { id: &id }.problem())));
                    }
                    Err(LocalReadFailure::Read(error)) => {
                        warn!(snapshot_id = %capture.snapshot_id, query_index = capture.index, error = %error, "Snapshot temporal query failed");
                        return temporal_failure(error, TemporalStep::Query).map(Some);
                    }
                },
                None => match self.sources.temporal.request_projection(pass.params, capture.context).await {
                    Ok(projection) => (Vec::new(), None, projection),
                    Err(error) => return temporal_failure(error, TemporalStep::Query).map(Some),
                },
            };
            // The walk counts the broker's own instances alone: each source's
            // answer was held to the query's `lastN` by the source walk.
            walk.trim(&mut local);
            let walked = match walk.advance(range.as_ref()) {
                Ok(walked) => walked,
                Err(refusal) => return Ok(Some(capture_refused(capture, &ExecutionFailure::LocalWalkRefused(refusal)))),
            };
            let settled = match (&progress.last_n, walked) {
                (Some(_), WalkProgress::Resumed) => pass.settled.no_older_than(walk.edge()),
                (Some(_), WalkProgress::Complete) | (None, WalkProgress::Resumed | WalkProgress::Complete) => pass.settled,
            };
            if progress.last_n.is_some() {
                settled.keep_in(pass.interval, &mut local);
            }
            // clone: the local histories move into the merge `attrs` is applied after
            selected.extend(local.iter().filter_map(TemporalHistory::id).cloned());
            let mut histories = merge_temporal_query_results(
                local,
                progress.parts.take(&entity_ids, settled),
                TemporalWindow::builder().interval(pass.interval).timeproperty(timeproperty).build(),
                emptied_at_a_source(pass.params, capture.split),
            );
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
            let mut documents = match instance_documents(histories, capture) {
                Ok(documents) => documents,
                Err(failure) => return Ok(Some(failure)),
            };
            if let Some(last_n) = &mut progress.last_n {
                last_n.cut(&mut documents);
            }
            // clone: the query counts the entities after the page is stored
            progress.captured.extend(documents.iter().filter_map(TemporalDocument::id).cloned());
            let detail = self.persist_temporal_results(capture, documents).await?;
            if detail.result_status == ExecutionResultStatus::Failure {
                return Ok(Some(detail));
            }
            match walked {
                WalkProgress::Complete => return Ok(None),
                WalkProgress::Resumed if progress.last_n.is_some() && settled == pass.settled => return Ok(None),
                WalkProgress::Resumed => {}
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
