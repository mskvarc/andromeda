//! Completing the Scopes of the entities a source first answered in a later pass
//! of a capture (clauses 4.18, 5.7.4.4, 5.16.1.4 and 6.3.10).
//!
//! A later pass asks over the rest of the window, and is answered with a part of
//! the Scope of an entity no earlier one brought. Its source is asked for the
//! whole of it once for each page of such entities, and not at all where it named
//! every entity on its first pages or the query keeps no Scope. The events are
//! charged to `federation.query.max_instances` (clause 4.12), as every Scope
//! history asked for apart is.

use crate::{
    error::SnapshotError,
    executor::{
        SnapshotExecutor,
        capture_progress::CaptureProgress,
        source_instance_walk::SourceInstanceWalk,
        source_pass::{forwarded_outcome, forwarded_request},
        source_shortfall::SourceShortfall,
        temporal_capture::TemporalCapture,
        temporal_failure::{TemporalStep, temporal_failure},
    },
};
use andromeda_federation::{instance_budget::InstanceBudget, result_budget::ResultBudget, source_paging::SourcePaging, source_reach::SourceReach};
use andromeda_ngsi_ld_model::snapshot::ExecutionResultDetails;
use andromeda_ngsi_ld_query::temporal::scope_standing::ScopeStanding;

impl SnapshotExecutor {
    /// Complete the Scopes `progress` holds apart by those of the entities a
    /// source first answered in a later pass of `sources`. A source that fails is
    /// recorded in `shortfall`, and leaves what its pass brought.
    ///
    /// Returns the query's failure, or `None` once every such source is asked.
    ///
    /// # Errors
    ///
    /// Returns a transient failure that reading the lists of the query met, on
    /// which the preparation restarts.
    pub(super) async fn complete_late_scopes(
        &self,
        capture: &TemporalCapture<'_>,
        sources: &SourceInstanceWalk,
        shortfall: &mut SourceShortfall,
        progress: &mut CaptureProgress,
    ) -> Result<Option<ExecutionResultDetails>, SnapshotError> {
        let mut late = sources.met_late().peekable();
        if late.peek().is_none() {
            return Ok(None);
        }
        let Some(scopes) = progress.scopes.apart() else {
            return Ok(None);
        };
        match self.sources.temporal.scope_standing(capture.params, capture.context).await {
            Ok(ScopeStanding::Kept) => {}
            Ok(ScopeStanding::LeftOut) => return Ok(None),
            Err(error) => return temporal_failure(error, TemporalStep::Query).map(Some),
        }
        let forwarding = &self.sources.forwarding;
        let instances = InstanceBudget::new(forwarding.max_query_instances());
        // The paging is that of the request for the Scopes alone.
        let budget = ResultBudget::new(forwarding.result_limits());
        for (registration, entity_ids) in late {
            for page in entity_ids.chunks(self.capture_page_size.max(1) as usize) {
                let request = forwarded_request(
                    capture,
                    (capture.params, capture.split),
                    SourcePaging::Walk(&budget),
                    SourceReach::Only(registration),
                );
                let forwarded = forwarding
                    .late_scopes(&self.sources.live_target, request, registration, page.to_vec(), &instances)
                    .await;
                let answers = match forwarded_outcome(capture, forwarded) {
                    Ok(outcome) => outcome.results,
                    Err(failure) => return Ok(Some(failure)),
                };
                for answer in answers {
                    shortfall.record(&answer.warnings);
                    for history in answer.entities {
                        scopes.complete(registration, answer.mode, history);
                    }
                }
            }
        }
        Ok(None)
    }
}
