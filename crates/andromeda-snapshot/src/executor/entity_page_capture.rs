//! Selecting the entities a page of a snapshot entity capture gathered and
//! storing them in the Snapshot's branch (clause 5.16.1.4).

use crate::{
    error::SnapshotError,
    executor::{
        SnapshotExecutor,
        captured_page::{CandidateEntity, CaptureSelection, CapturedEntity},
        forwarded_capture::ForwardedCapture,
        materialized_entities::MaterializedEntities,
        page_outcome::PageOutcome,
        query_capture::Staging,
        source_shortfall::SourceShortfall,
    },
};
use andromeda_context_space::snapshot_target::SnapshotTarget;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::snapshot::{ExecutionResultDetails, ExecutionResultStatus};
use chrono::Utc;

/// One entity query of the Snapshot being prepared.
#[derive(Clone, Copy)]
pub(super) struct PreparedQuery<'q> {
    /// The Snapshot's staging branch.
    pub(super) branch: &'q SnapshotTarget,
    /// The Snapshot.
    pub(super) snapshot_id: &'q Identifier,
    /// The query's position in `snapshotQueries`.
    pub(super) index: usize,
    /// The context the query is expanded under.
    pub(super) context: &'q ContextSpec,
}

/// One snapshot entity query, as every page of its capture writes it.
pub(super) struct EntityCapture<'q> {
    /// The query.
    pub(super) query: PreparedQuery<'q>,
    /// What selects and narrows the entities the query captures.
    pub(super) selection: CaptureSelection<'q>,
    /// How the entities its Context Sources contributed to are recorded.
    pub(super) forwarded: ForwardedCapture,
}

/// What a capture came to so far, for the query and across the Snapshot.
pub(super) struct CaptureLedger<'a> {
    /// How many entities this query captured. No page repeats one: the local
    /// pages follow the identifiers, and a source entity a local page holds is
    /// captured there alone.
    pub(super) captured: usize,
    /// Every entity any query of the Snapshot has materialized so far.
    pub(super) materialized: &'a mut MaterializedEntities,
    /// Whether this query wrote into the staging branch.
    pub(super) staging: Staging,
    /// The Context Sources that failed for this query, asked for its entities or
    /// for the ones a hop of its `q` reaches.
    pub(super) shortfall: SourceShortfall,
}

impl SnapshotExecutor {
    /// Capture those of `candidates` the query selects, a page of them in one
    /// write, answering the failure recorded for the query when they could not be
    /// captured.
    ///
    /// # Errors
    ///
    /// Returns a transient store failure selecting or writing them met.
    pub(super) async fn capture_candidates(
        &self,
        capture: &EntityCapture<'_>,
        candidates: Vec<CandidateEntity>,
        ledger: &mut CaptureLedger<'_>,
    ) -> Result<Option<ExecutionResultDetails>, SnapshotError> {
        let selected = self
            .captured_page(candidates, &capture.selection, &capture.forwarded, Utc::now(), &mut ledger.shortfall)
            .await?;
        let mut selected = match selected {
            PageOutcome::Entities(entities) => entities.into_iter().peekable(),
            PageOutcome::Ended(detail) => return Ok(Some(detail)),
        };
        while selected.peek().is_some() {
            let page = selected.by_ref().take(self.capture_page_size as usize).collect();
            if let Some(failure) = self.capture_page(capture, page, ledger).await? {
                return Ok(Some(failure));
            }
        }
        Ok(None)
    }

    /// Persist one page of captured entities, those an earlier query of the
    /// Snapshot materialized settled with what the branch holds of them, and
    /// answering the failure recorded for the query when the page could not be
    /// written.
    ///
    /// # Errors
    ///
    /// Returns a transient store failure reading the branch or writing the page
    /// met.
    async fn capture_page(
        &self,
        capture: &EntityCapture<'_>,
        entities: Vec<CapturedEntity>,
        ledger: &mut CaptureLedger<'_>,
    ) -> Result<Option<ExecutionResultDetails>, SnapshotError> {
        let PreparedQuery {
            branch, snapshot_id, index, ..
        } = capture.query;
        let captured = entities.len();
        let (fresh, again): (Vec<CapturedEntity>, Vec<CapturedEntity>) = entities.into_iter().partition(|entity| !ledger.materialized.holds(entity.state.id()));
        let mut settled = fresh;
        match self.settle_with_branch(branch, again, ledger.materialized).await? {
            PageOutcome::Entities(again) => settled.extend(again),
            PageOutcome::Ended(detail) => return Ok(Some(detail)),
        }
        if !settled.is_empty() {
            ledger.staging = Staging::Written;
        }
        // clone: the ledger keeps the identifiers once the entities move into the branch write
        let stored = settled.iter().map(|entity| (entity.state.id().clone(), entity.times)).collect();
        let detail = self.persist_current_results(branch, snapshot_id, index, settled).await?;
        if detail.result_status == ExecutionResultStatus::Failure {
            return Ok(Some(detail));
        }
        ledger.materialized.store(stored);
        ledger.captured += captured;
        Ok(None)
    }
}
