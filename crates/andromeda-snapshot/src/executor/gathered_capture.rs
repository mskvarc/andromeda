//! Capturing a split temporal query whose filters are decided over the gathered
//! parts of every entity (clauses 5.7.4.4 and 5.16.1.4).
//!
//! Query Temporal Evolution of Entities gathers every source's history of the
//! window, decides the values filter, the geoquery and the Scope query over it
//! once, and holds what they leave of each merged entity to `lastN`. The capture
//! follows it in that order. Nothing is stored before the filters are decided, so
//! what they leave out never reaches the staging branch.
//!
//! An entity a source contributed to is read here over the whole window, a page
//! of entities at a time, and stored once with every part of it. The store
//! filters an entity no source contributed to as an unsplit query's, and its
//! instances are read page after page.

use crate::{
    error::SnapshotError,
    executor::{
        SnapshotExecutor,
        capture_progress::CaptureProgress,
        captured_pass::CapturePass,
        merged_last_n::MergedLastN,
        source_shortfall::SourceShortfall,
        split_verdict::PartsJudgement,
        temporal_capture::TemporalCapture,
        temporal_failure::{TemporalStep, temporal_failure},
        temporal_local_entities::{LocalAdmission, LocalEntities},
    },
};
use andromeda_ngsi_ld_model::snapshot::ExecutionResultDetails;

impl SnapshotExecutor {
    /// Capture the query of `capture` once its filters are decided over
    /// everything the sources and this broker hold of its window. The failed
    /// sources met are recorded in `shortfall`.
    ///
    /// Returns the query's failure, or `None` once its result is stored.
    ///
    /// # Errors
    ///
    /// Returns a transient failure a local read or a history write met, on which
    /// the preparation restarts.
    pub(super) async fn capture_over_gathered_parts(
        &self,
        capture: &TemporalCapture<'_>,
        shortfall: &mut SourceShortfall,
        progress: &mut CaptureProgress,
    ) -> Result<Option<ExecutionResultDetails>, SnapshotError> {
        let scope = match self.sources.temporal.gathered_scope(capture.params, capture.context).await {
            Ok(scope) => scope,
            Err(error) => return temporal_failure(error, TemporalStep::Query).map(Some),
        };
        let mut histories = match self.gather_histories(capture, scope).await {
            Ok(histories) => histories,
            Err(failure) => return Ok(Some(failure)),
        };
        shortfall.record(histories.warnings());
        let verdict = match self.judge_parts(capture, &histories, shortfall).await? {
            PartsJudgement::Judged(verdict) => verdict,
            PartsJudgement::Ended(failure) => return Ok(Some(failure)),
        };
        let admitted = if histories.holds_entities() {
            match self
                .admitted_local_entities(capture, &histories, histories.identifiers(), verdict.contributed())
                .await?
            {
                LocalAdmission::Admitted(identifiers) => Some(identifiers),
                LocalAdmission::Ended(failure) => return Ok(Some(failure)),
            }
        } else {
            None
        };
        progress.last_n = capture
            .params
            .last_n
            .filter(|_| !verdict.contributed().is_empty())
            .map(|last_n| MergedLastN::new(last_n, capture.timeproperty()));
        histories.keep_selected(&verdict);
        progress.gather(histories);
        let whole = CapturePass::whole(capture, &verdict);
        let held_here = LocalEntities::admitted_or_every(admitted, self.capture_page_size);
        if let Some(failure) = self.capture_held_here(capture, whole, held_here, progress).await? {
            return Ok(Some(failure));
        }
        self.capture_held_elsewhere(capture, whole, progress).await
    }
}
