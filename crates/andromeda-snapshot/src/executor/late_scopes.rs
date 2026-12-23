//! Asking a source for the Scope history of the entities it first answered over
//! the rest of the window (clauses 4.18, 5.7.4.4, 5.16.1.4 and 6.3.10).
//!
//! A partial answer may leave out an entity without an instance before its cut.
//! The later pass that brings it is asked over the rest of the window, and
//! answers the Scopes in force there: the ones set and removed or replaced
//! before, which were in force inside the window all the same, are not among
//! them. Under `lastN` the rest lies before the cut, and the Scopes set after it
//! are missing.
//!
//! The query over the whole window names those entities and asks for the latest
//! instance of each Attribute alone, so their answer isn't cut short again.
//! `lastN` counts Attribute instances (clause 5.7.4.4) and a Scope is none
//! (clause 4.18), so the Scope comes whole beside them. A source that counts it all
//! the same answers the latest one, so what the pass brought stays beside it. A
//! source is asked once for each page of such entities, and not at all where it
//! named every entity on its first pages or the query keeps no Scope.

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
use andromeda_federation::{result_budget::ResultBudget, source_paging::SourcePaging, source_reach::SourceReach};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::snapshot::ExecutionResultDetails;
use andromeda_temporal::scope_standing::ScopeStanding;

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
        let mut whole = capture.params.latest_listed_in_window();
        for (registration, entity_ids) in late {
            for page in entity_ids.chunks(self.capture_page_size.max(1) as usize) {
                whole.select_only(page.to_vec());
                let budget = ResultBudget::new(forwarding.result_limits());
                let request = forwarded_request(capture, (&whole, capture.split), SourcePaging::Walk(&budget), SourceReach::Only(registration));
                let forwarded = forwarding.forward_temporal_query(&self.sources.live_target, request).await;
                let answers = match forwarded_outcome(capture, forwarded) {
                    Ok(outcome) => outcome.results,
                    Err(failure) => return Ok(Some(failure)),
                };
                for answer in answers {
                    shortfall.record(&answer.warnings);
                    let asked = answer
                        .entities
                        .into_iter()
                        .filter(|history| history.id().is_some_and(|entity_id: &Identifier| page.contains(entity_id)));
                    for history in asked {
                        scopes.complete(registration, answer.mode, history);
                    }
                }
            }
        }
        Ok(None)
    }
}
