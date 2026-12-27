//! Reading on what the Context Sources of a temporal capture cut short.
//!
//! Every source page is walked again over the window resumed past the previous
//! pass, until a pass holds no partial answer. What a pass reads is stored before
//! the next one asks for more, so each pass is an operation of its own: the answers
//! of a long history count against the budget of answers one pass at a time.

use crate::{
    error::SnapshotError,
    executor::{
        SnapshotExecutor,
        capture_progress::CaptureProgress,
        captured_pass::CapturePass,
        source_instance_walk::SourceInstanceWalk,
        source_shortfall::SourceShortfall,
        split_verdict::SplitVerdict,
        status::failure_detail,
        temporal_capture::TemporalCapture,
    },
};
use andromeda_failure_classification::result_limit_failure::classify_result_budget_refusal;
use andromeda_federation::{linked_pages::LinkedPages, operation_answers::holding_answers, source_reach::SourceReach};
use andromeda_ngsi_ld_model::snapshot::ExecutionResultDetails;
use andromeda_ngsi_ld_query::temporal::window::TimeInterval;
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;

impl SnapshotExecutor {
    /// Walk every source page again over the rest of the window past the cut
    /// of the previous pass reached least far, until a pass holds no partial
    /// answer.
    ///
    /// Each pass is read whole before it is stored, and a pass holding a source
    /// entity is held to the entity limit with every entity met before it.
    /// The sources that fail in a pass are recorded in `shortfall`.
    ///
    /// Returns the query's failure, or `None` once the sources answered the
    /// whole window.
    pub(super) async fn capture_resumed_source_passes(
        &self,
        capture: &TemporalCapture<'_>,
        mut sources: SourceInstanceWalk,
        shortfall: &mut SourceShortfall,
        progress: &mut CaptureProgress,
    ) -> Result<Option<ExecutionResultDetails>, SnapshotError> {
        let mut resumed: Option<AdmittedTemporalRequest> = None;
        loop {
            let Some(interval) = sources.next_pass() else {
                return holding_answers(self.complete_late_scopes(capture, &sources, shortfall, progress)).await;
            };
            // clone: each pass asks the sources the query as asked, over a resumed window
            let params = resumed.get_or_insert_with(|| capture.params.clone());
            params.read_on_over(interval);
            let pass = self.capture_resumed_pass(capture, (params, interval), &mut sources, shortfall, progress);
            if let Some(failure) = holding_answers(pass).await? {
                return Ok(Some(failure));
            }
        }
    }

    /// Walk every source page over `interval`, the rest of the window `params` asks
    /// for, and store what it settles.
    ///
    /// Returns the query's failure, or `None` once the pass is stored.
    async fn capture_resumed_pass(
        &self,
        capture: &TemporalCapture<'_>,
        (params, interval): (&AdmittedTemporalRequest, TimeInterval),
        sources: &mut SourceInstanceWalk,
        shortfall: &mut SourceShortfall,
        progress: &mut CaptureProgress,
    ) -> Result<Option<ExecutionResultDetails>, SnapshotError> {
        // clone: the pass owns the names of the sources it holds to their word
        let promised = LinkedPages::after_a_cut(sources.cut_short().cloned());
        let mut pass = match self
            .gather_source_pass(capture, params, SourceReach::Excluding(sources.stopped()), promised)
            .await
        {
            Ok(pass) => pass,
            Err(failure) => return Ok(Some(failure)),
        };
        if pass.holds_entities()
            && let Err(exceeded) = pass.admit_collection(progress.met_with(&pass).len())
        {
            return Ok(Some(failure_detail(classify_result_budget_refusal(&exceeded).into_problem())));
        }
        pass.settle(sources);
        shortfall.record(pass.warnings());
        progress.gather(pass);
        let request = CapturePass {
            params,
            interval,
            settled: sources.settled(),
            verdict: &SplitVerdict::default(),
        };
        if let Some(failure) = self.capture_read_on(capture, request, progress).await? {
            return Ok(Some(failure));
        }
        self.capture_held_elsewhere(capture, request, progress).await
    }
}
