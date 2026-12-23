//! Capturing the whole answer of one snapshot temporal query (clause
//! 5.16.1.4).
//!
//! The context sources are asked first: every offset page of the window the
//! query asked for is read whole, charged to one budget as Query Temporal
//! Evolution of Entities charges the sources of one request (clause 4.12), and
//! what they answered is gathered by entity. The local entities are then paged,
//! each page stored with what the sources answered of its entities, and the
//! entities the sources alone hold follow. The instances of each page of local
//! entities are read to the end of the window, page after page (clause
//! 6.3.10). What the sources cut short is read in further passes over every
//! source page, each over the window resumed past the previous pass.
//!
//! Under `lastN` those passes run backwards, and an instance one source answers
//! in a later pass can be among the last n of an Attribute another holder was
//! read to the end of. Once a source answered an entity, each pass therefore
//! settles the stretch every holder was read for and no more: the parts held
//! here are read over that stretch, in every pass, and what a source answered
//! before it waits for the next one. No pass stores an instance that a later one
//! would leave out, and what waits is part of one page of each source.
//!
//! Once a source answered an entity, Query Temporal Evolution of Entities
//! refuses a merged collection past the entity limit (clause 4.12), counting
//! an entity once however many sources and pages answer it. The capture then
//! reads the identifier of every local entity before it stores anything, and
//! refuses the query when they and the sources' entities together pass the
//! limit; a later pass holding a source entity is held to it with every entity
//! met before. A capture no source answered an entity for pages its local
//! entities unbounded, as Query Temporal Evolution of Entities pages them,
//! unless a source stopped short of its `lastN` and may answer one past the cut.
//!
//! Under `splitEntities` each pass decides the query's values filter,
//! geoquery and Scope query over the gathered parts of every entity its
//! sources answered, and stores none of an entity those filters drop (clause
//! 5.7.4.4). A later pass may keep an entity the capture holds nothing of yet:
//! its part held here is then read over that pass's window, as Query Temporal
//! Evolution of Entities reads it for a client following the range.
//!
//! A Context Source that fails does not fail the query, as it does not fail
//! Query Temporal Evolution of Entities: the capture holds what the broker and
//! the other sources answered, and its execution result names every source
//! that failed in any pass, one that answers the same page to every offset
//! among them.
//!
//! A failure met after a page was stored leaves that page in the staging
//! branch: the query's capture says it wrote, and the Snapshot is captured
//! again without the query.

use crate::{
    error::SnapshotError,
    executor::{
        SnapshotExecutor,
        capture_progress::CaptureProgress,
        captured_pass::{CapturePass, HeldHere},
        execution_failure::ExecutionFailure,
        merged_last_n::MergedLastN,
        query_capture::{QueryCapture, Staging},
        settled_stretch::SettledStretch,
        source_instance_walk::SourceInstanceWalk,
        source_shortfall::SourceShortfall,
        split_verdict::{FilterGathering, PassJudgement},
        status::{answered_detail, failure_detail},
        temporal_local_entities::{LocalAdmission, LocalEntities},
        temporal_page_capture::ReadingTurn,
        translation::temporal_parameters,
    },
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_failure_classification::{
    parameter_failure::classify_parameter_error,
    query_failure::classify_query_error,
    result_limit_failure::classify_result_budget_refusal,
};
use andromeda_federation::{expanded_registration_filters::ExpandedRegistrationFilters, split_entities::SplitEntities};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{query::body::Query, snapshot::ExecutionResultDetails};
use andromeda_ngsi_ld_query::{query_error::QueryError, temporal::window::TimeInterval};
use andromeda_ngsi_ld_request::query::temporal::{TemporalQueryParameters, admitted::AdmittedTemporalRequest, operation::TemporalQueryOperation};
use tracing::warn;

/// One snapshot temporal query, as every page of its capture reads it.
pub(super) struct TemporalCapture<'q> {
    /// The Snapshot's staging branch.
    pub(super) target: &'q ContextTarget,
    /// The Snapshot being prepared.
    pub(super) snapshot_id: &'q Identifier,
    /// The query's position in `snapshotTemporalQueries`.
    pub(super) index: usize,
    /// The query as the Snapshot asked it.
    pub(super) params: &'q AdmittedTemporalRequest,
    /// The window the query asked for.
    pub(super) interval: TimeInterval,
    /// The context the query is expanded under.
    pub(super) context: &'q ContextSpec,
    /// The query's context source filter and geoquery, which select the
    /// registrations it reaches.
    pub(super) filters: &'q ExpandedRegistrationFilters,
    /// Whether an entity may be spread over several sources, as the query or the
    /// deployment says.
    pub(super) split: SplitEntities,
    /// Where the query's values filter, geoquery and Scope query are decided.
    pub(super) gathering: FilterGathering,
}

impl SnapshotExecutor {
    /// Execute one snapshot temporal query and capture its whole result,
    /// paging the local history and the forwarded sources side by side.
    ///
    /// # Errors
    ///
    /// Returns a transient failure a local page read or a history write met,
    /// on which the preparation restarts; the query's own failures are
    /// recorded in the returned capture.
    pub(super) async fn run_temporal_query(
        &self,
        target: &ContextTarget,
        snapshot_id: &Identifier,
        query: Query,
        index: usize,
        context: &ContextSpec,
    ) -> Result<QueryCapture, SnapshotError> {
        let mut progress = CaptureProgress::default();
        // Boxed: the round that captures every query would carry it inline.
        let detail = Box::pin(self.capture_temporal_result(target, snapshot_id, query, index, context, &mut progress)).await?;
        // Every captured entity was handed to the staging branch with the page
        // it came in.
        let staging = if progress.captured.is_empty() { Staging::Untouched } else { Staging::Written };
        Ok(QueryCapture::of(detail, staging))
    }

    /// Capture the whole result of one snapshot temporal query, `progress`
    /// saying what of it was stored.
    ///
    /// # Errors
    ///
    /// As [`SnapshotExecutor::run_temporal_query`].
    async fn capture_temporal_result(
        &self,
        target: &ContextTarget,
        snapshot_id: &Identifier,
        query: Query,
        index: usize,
        context: &ContextSpec,
        progress: &mut CaptureProgress,
    ) -> Result<ExecutionResultDetails, SnapshotError> {
        let params = match temporal_parameters(query) {
            Ok(params) => params,
            Err(error) => return Ok(failure_detail(classify_parameter_error(&error).into_problem())),
        };
        let interval = match TimeInterval::from_parts(params.timerel, params.time_at, params.end_time_at) {
            Ok(interval) => interval,
            Err(error) => return Ok(failure_detail(classify_query_error(&QueryError::from(error)).into_problem())),
        };
        let temporal = &self.sources.temporal;
        let params = match params.admit(TemporalQueryOperation::Query, temporal.linked_retrieval(), temporal.filter_admission()) {
            Ok(params) => params,
            Err(error) => return Ok(failure_detail(classify_parameter_error(&error).into_problem())),
        };
        let filters = match self.temporal_registration_filters(&params, context).await {
            Ok(filters) => filters,
            Err(error) => return Ok(failure_detail(classify_query_error(&error).into_problem())),
        };
        let split = self.sources.forwarding.split_entities(params.split_entities);
        let capture = TemporalCapture {
            target,
            snapshot_id,
            index,
            params: &params,
            interval,
            context,
            filters: &filters,
            split,
            gathering: FilterGathering::of(&params, split),
        };
        let mut sources = SourceInstanceWalk::new(interval, params.timeproperty_or_default(), params.last_n);
        let mut shortfall = SourceShortfall::default();
        if let Some(failure) = self.capture_first_pass(&capture, &mut sources, &mut shortfall, progress).await? {
            return Ok(failure);
        }
        if let Some(failure) = self.capture_resumed_source_passes(&capture, sources, &mut shortfall, progress).await? {
            return Ok(failure);
        }
        if let Some(failure) = self.capture_selected_alone(&capture, progress).await? {
            return Ok(failure);
        }
        Ok(answered_detail(progress.captured.len(), &shortfall))
    }

    /// The query's context source filter and geoquery expanded under `context`,
    /// which select the registrations the query reaches exactly as Query
    /// Temporal Evolution of Entities selects them (clauses 4.3.6.1, 4.9 and
    /// 5.10.2.4). A query limited to the local scope reaches none.
    async fn temporal_registration_filters(&self, params: &TemporalQueryParameters, context: &ContextSpec) -> Result<ExpandedRegistrationFilters, QueryError> {
        if params.is_local() {
            return Ok(ExpandedRegistrationFilters::default());
        }
        let temporal = &self.sources.temporal;
        ExpandedRegistrationFilters::expand(temporal.engine(), context, params.csf.as_ref(), params.geo.0.as_ref(), temporal.geo_admission()).await
    }

    /// Capture the first pass over the window the query asked for: every
    /// local entity with what the sources answered of it, then the entities
    /// the sources alone hold. The failed sources it met are recorded in
    /// `shortfall`.
    ///
    /// Returns the query's failure, or `None` once the pass is stored.
    async fn capture_first_pass(
        &self,
        capture: &TemporalCapture<'_>,
        sources: &mut SourceInstanceWalk,
        shortfall: &mut SourceShortfall,
        progress: &mut CaptureProgress,
    ) -> Result<Option<ExecutionResultDetails>, SnapshotError> {
        let mut pass = match self.gather_source_pass(capture, capture.params, sources.repeating()).await {
            Ok(pass) => pass,
            Err(failure) => return Ok(Some(failure)),
        };
        shortfall.record(pass.warnings());
        let verdict = match self.judge_pass(capture, capture.params, &pass, shortfall).await? {
            PassJudgement::Judged(verdict) => verdict,
            PassJudgement::Ended(failure) => return Ok(Some(failure)),
        };
        progress.selecting = match self.selecting_answers(capture, &pass, shortfall).await {
            Ok(selecting) => selecting,
            Err(failure) => return Ok(Some(failure)),
        };
        let timeproperty = capture.params.timeproperty_or_default();
        let elsewhere = progress.met_with(&pass);
        // Query Temporal Evolution of Entities holds every entity of a collection
        // a source contributed to to `lastN` once merged, those held here alone
        // among them, and a source that cut its answer short may contribute one
        // past the cut.
        let contributed_to = !elsewhere.is_empty() || pass.is_partial() || !verdict.contributed().is_empty();
        let merged = capture.params.last_n.filter(|_| contributed_to);
        let admitted = if !elsewhere.is_empty() || (merged.is_some() && pass.is_partial()) {
            match self.admitted_local_entities(capture, &pass, elsewhere, verdict.contributed()).await? {
                LocalAdmission::Admitted(identifiers) => Some(identifiers),
                LocalAdmission::Ended(failure) => return Ok(Some(failure)),
            }
        } else {
            None
        };
        progress.last_n = merged.map(|last_n| MergedLastN::new(last_n, timeproperty));
        pass.settle(&verdict, sources);
        progress.parts.gather(pass.into_answers());
        let cut = merged.and_then(|_| sources.pass_cut());
        if let (Some(_), Some(admitted)) = (cut, &admitted) {
            // clone: the later passes read the same entities on
            let kept = admitted.iter().filter(|entity_id| verdict.keeps(entity_id)).cloned().collect();
            progress.read_on.extend(kept, &verdict);
        }
        let request = CapturePass {
            params: capture.params,
            interval: capture.interval,
            settled: SettledStretch::new(cut, timeproperty),
        };
        let held_here = HeldHere {
            entities: admitted.map_or_else(
                || LocalEntities::from_first(self.capture_page_size),
                |identifiers| LocalEntities::Admitted(identifiers.into_iter()),
            ),
            verdict: &verdict,
            window: capture.interval,
            turn: ReadingTurn::First,
        };
        if let Some(failure) = self.capture_held_here(capture, request, held_here, progress).await? {
            return Ok(Some(failure));
        }
        self.capture_held_elsewhere(capture, request, progress).await
    }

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
    async fn capture_resumed_source_passes(
        &self,
        capture: &TemporalCapture<'_>,
        mut sources: SourceInstanceWalk,
        shortfall: &mut SourceShortfall,
        progress: &mut CaptureProgress,
    ) -> Result<Option<ExecutionResultDetails>, SnapshotError> {
        let mut resumed: Option<AdmittedTemporalRequest> = None;
        loop {
            let interval = match sources.next_pass() {
                Ok(Some(interval)) => interval,
                Ok(None) => return Ok(None),
                Err(refusal) => return Ok(Some(capture_refused(capture, &ExecutionFailure::SourceWalkRefused(refusal)))),
            };
            // clone: each pass asks the sources the query as asked, over a resumed window
            let params = resumed.get_or_insert_with(|| capture.params.clone());
            params.set_interval(interval);
            let params: &AdmittedTemporalRequest = params;
            let mut pass = match self.gather_source_pass(capture, params, sources.repeating()).await {
                Ok(pass) => pass,
                Err(failure) => return Ok(Some(failure)),
            };
            shortfall.record(pass.warnings());
            let verdict = match self.judge_pass(capture, params, &pass, shortfall).await? {
                PassJudgement::Judged(verdict) => verdict,
                PassJudgement::Ended(failure) => return Ok(Some(failure)),
            };
            if pass.holds_entities()
                && let Err(exceeded) = pass.admit_collection(progress.met_with(&pass).len())
            {
                return Ok(Some(failure_detail(classify_result_budget_refusal(&exceeded).into_problem())));
            }
            let joining = progress.joining(&pass, &verdict);
            pass.settle(&verdict, &mut sources);
            progress.parts.gather(pass.into_answers());
            let cut = progress.last_n.as_ref().and_then(|_| sources.pass_cut());
            let request = CapturePass {
                params,
                interval,
                settled: SettledStretch::new(cut, capture.params.timeproperty_or_default()),
            };
            if let Some(failure) = self.capture_read_on(capture, request, progress).await? {
                return Ok(Some(failure));
            }
            if !joining.is_empty() {
                let held_here = HeldHere {
                    entities: LocalEntities::Admitted(joining.clone().into_iter()), // clone: the later passes may read them on
                    verdict: &verdict,
                    window: interval,
                    turn: ReadingTurn::First,
                };
                if let Some(failure) = self.capture_held_here(capture, request, held_here, progress).await? {
                    return Ok(Some(failure));
                }
                if cut.is_some() {
                    progress.read_on.extend(joining, &verdict);
                }
            }
            if let Some(failure) = self.capture_held_elsewhere(capture, request, progress).await? {
                return Ok(Some(failure));
            }
        }
    }
}

/// The query's failure when the capture cannot read the rest of its answer:
/// a partial answer it cannot read on, or pages past the offsets a source can
/// be asked for.
pub(super) fn capture_refused(capture: &TemporalCapture<'_>, failure: &ExecutionFailure<'_>) -> ExecutionResultDetails {
    warn!(snapshot_id = %capture.snapshot_id, query_index = capture.index, %failure, "Snapshot temporal capture cannot read the rest of its answer");
    failure_detail(failure.problem())
}
