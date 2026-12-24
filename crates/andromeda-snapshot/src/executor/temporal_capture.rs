//! Capturing the whole answer of one snapshot temporal query (clause
//! 5.16.1.4).
//!
//! The context sources are asked first: every offset page of the window the
//! query asked for is read whole, charged to one budget as Query Temporal
//! Evolution of Entities charges the sources of one request (clause 4.12), and
//! what they answered is gathered by entity. The local entities are then paged,
//! each page stored with what the sources answered of its entities, and the
//! entities the sources alone hold follow. The instances of each page of local
//! entities are read page after page (clause 6.3.10). What the sources cut short
//! is read in further passes over every source page, each over the window
//! resumed past the previous pass.
//!
//! An instance one source answers in a later pass can be among the last n of an
//! Attribute another holder was read to the end of, and without `lastN` it can
//! be another version of one another holder has. Each pass therefore settles the
//! stretch every source was read for and no more: the parts held here are read
//! as far as that, and on from there in the next pass, and what a source
//! answered beyond it waits. No pass stores an instance that a later one would
//! leave out. Under `lastN` the stretches run backwards from the end of the
//! window, and without it forwards from its start. What waits is part of one
//! page of each source, whatever the length of the history. The Scopes have no
//! place in a stretch and are stored last, once a source that left an entity out
//! of its first pages answered the whole of its Scope.
//!
//! Once a source answered an entity, Query Temporal Evolution of Entities
//! refuses a merged collection past the entity limit (clause 4.12), counting
//! an entity once however many sources and pages answer it. The capture then
//! reads the identifier of every local entity before it stores anything, and
//! refuses the query when they and the sources' entities together pass the
//! limit; a later pass holding a source entity is held to it with every entity
//! met before. A capture no source answered an entity for pages its local
//! entities unbounded, as Query Temporal Evolution of Entities pages them,
//! unless a source stopped short and may answer one past the cut.
//!
//! A source that disregards the `datasetId`s of the query is read to the end of
//! the window before the first pass stores anything, and so is one that stops short
//! of the end of a filtered answer: a filter selects an entity over the window once.
//!
//! A split query with a values filter, a geoquery or a Scope query is not read
//! in passes: clause 5.7.4.4 applies those filters to the aggregated entities, so
//! everything the sources hold of the window is gathered before they are decided.
//!
//! A Context Source that fails does not fail the query, as it does not fail
//! Query Temporal Evolution of Entities: the capture holds what the broker and
//! the other sources answered, and its execution result names every source
//! that failed in any pass, one that answers the same page whatever it is asked
//! for among them.
//!
//! A failure met after a page was stored leaves that page in the staging
//! branch: the query's capture says it wrote, and the Snapshot is captured
//! again without the query.

use crate::{
    error::SnapshotError,
    executor::{
        SnapshotExecutor,
        branch_histories::BranchHistories,
        capture_progress::CaptureProgress,
        captured_pass::CapturePass,
        execution_failure::ExecutionFailure,
        materialized_entities::MaterializedEntities,
        query_capture::{QueryCapture, Staging},
        scopes_held_here::scopes_taken_here,
        source_instance_walk::SourceInstanceWalk,
        source_shortfall::SourceShortfall,
        split_verdict::{FilterGathering, SplitVerdict},
        status::{answered_detail, failure_detail},
        temporal_failure::{TemporalStep, temporal_failure},
        temporal_local_entities::{LocalAdmission, LocalEntities},
        translation::temporal_parameters,
    },
};
use andromeda_context_space::{context_target::ContextTarget, snapshot_target::SnapshotTarget};
use andromeda_failure_classification::{
    parameter_failure::classify_parameter_error,
    query_failure::classify_query_error,
    result_limit_failure::classify_result_budget_refusal,
};
use andromeda_federation::{
    expanded_registration_filters::ExpandedRegistrationFilters,
    linked_pages::LinkedPages,
    source_reach::SourceReach,
    split_entities::SplitEntities,
};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time_prop::TimeProp};
use andromeda_ngsi_ld_model::{query::body::Query, snapshot::ExecutionResultDetails};
use andromeda_ngsi_ld_query::{
    query_error::QueryError,
    temporal::{
        contributed_entities::ContributedEntities,
        window::{TemporalWindow, TimeInterval},
    },
};
use andromeda_ngsi_ld_request::query::temporal::{TemporalQueryParameters, admitted::AdmittedTemporalRequest, operation::TemporalQueryOperation};
use chrono::Utc;
use std::mem;
use tracing::warn;

/// One snapshot temporal query, as every page of its capture reads it.
pub(super) struct TemporalCapture<'q> {
    /// The Snapshot's staging branch.
    pub(super) branch: &'q SnapshotTarget,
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
    /// Where the Scopes held here of an entity the sources alone answered are read,
    /// `None` where the result takes none.
    pub(super) scopes_here: Option<&'q ContextTarget>,
}

impl TemporalCapture<'_> {
    /// The Temporal Property the query's window applies to.
    pub(super) fn timeproperty(&self) -> TimeProp {
        self.params.timeproperty_or_default()
    }

    /// The window of the query on its Temporal Property.
    pub(super) fn window(&self) -> TemporalWindow {
        TemporalWindow::builder().interval(self.interval).timeproperty(self.timeproperty()).build()
    }
}

impl SnapshotExecutor {
    /// Execute one snapshot temporal query and capture its whole result into a
    /// branch that holds `histories`, paging the local history and the forwarded
    /// sources side by side.
    ///
    /// # Errors
    ///
    /// Returns a transient failure a local page read or a history write met,
    /// on which the preparation restarts; the query's own failures are
    /// recorded in the returned capture.
    pub(super) async fn run_temporal_query(
        &self,
        branch: &SnapshotTarget,
        snapshot_id: &Identifier,
        query: Query,
        index: usize,
        context: &ContextSpec,
        histories: &mut BranchHistories,
    ) -> Result<QueryCapture, SnapshotError> {
        let mut progress = CaptureProgress::after(mem::replace(histories, BranchHistories::beside(MaterializedEntities::default(), Utc::now())));
        // Boxed: the round that captures every query would carry it inline.
        let detail = Box::pin(self.capture_temporal_result(branch, snapshot_id, query, index, context, &mut progress)).await?;
        // Every captured entity was handed to the staging branch with the page
        // it came in.
        let staging = if progress.captured.is_empty() { Staging::Untouched } else { Staging::Written };
        *histories = progress.into_histories();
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
        branch: &SnapshotTarget,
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
        // The body of a query has no `format` that asks for aggregates, so its
        // validation would refuse the parameters for the lack of one.
        if params.holds_an_aggregation() {
            return Ok(failure_detail(ExecutionFailure::AggregatedRepresentation.problem()));
        }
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
        let scopes_here = match scopes_taken_here(temporal, &self.sources.live_target, &params, context).await {
            Ok(scopes_here) => scopes_here,
            Err(error) => return temporal_failure(error, TemporalStep::Query),
        };
        let capture = TemporalCapture {
            branch,
            snapshot_id,
            index,
            params: &params,
            interval,
            context,
            filters: &filters,
            split,
            scopes_here,
        };
        let mut shortfall = SourceShortfall::default();
        let failure = match FilterGathering::of(&params, split) {
            FilterGathering::EachHolder => self.capture_in_passes(&capture, &mut shortfall, progress).await?,
            FilterGathering::GatheredParts => self.capture_over_gathered_parts(&capture, &mut shortfall, progress).await?,
        };
        Ok(failure.unwrap_or_else(|| answered_detail(progress.captured.len(), &shortfall)))
    }

    /// Capture a query whose filters, if any, each holder decides over its own
    /// part, in passes over the window. The failed sources met are recorded in
    /// `shortfall`.
    ///
    /// Returns the query's failure, or `None` once its result is stored.
    async fn capture_in_passes(
        &self,
        capture: &TemporalCapture<'_>,
        shortfall: &mut SourceShortfall,
        progress: &mut CaptureProgress,
    ) -> Result<Option<ExecutionResultDetails>, SnapshotError> {
        let mut sources = SourceInstanceWalk::new(capture.interval, capture.timeproperty(), capture.params.last_n);
        if let Some(failure) = self.capture_first_pass(capture, &mut sources, shortfall, progress).await? {
            return Ok(Some(failure));
        }
        if let Some(failure) = self.capture_resumed_source_passes(capture, sources, shortfall, progress).await? {
            return Ok(Some(failure));
        }
        if let Some(scopes) = progress.scopes.take_of_capture()
            && let Some(failure) = self.capture_scopes(capture, scopes, progress).await?
        {
            return Ok(Some(failure));
        }
        self.capture_selected_alone(capture, progress).await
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
        let mut pass = match self
            .gather_source_pass(capture, capture.params, SourceReach::Excluding(sources.stopped()), LinkedPages::default())
            .await
        {
            Ok(pass) => pass,
            Err(failure) => return Ok(Some(failure)),
        };
        shortfall.record(pass.warnings());
        if let Some(failure) = self.read_out_filtered(capture, &mut pass, sources, shortfall).await? {
            return Ok(Some(failure));
        }
        progress.left_out = match self.read_out_disregarding(capture, &mut pass, sources, shortfall).await {
            Ok(left_out) => left_out,
            Err(failure) => return Ok(Some(failure)),
        };
        progress.selecting = match self.selecting_answers(capture, &pass, shortfall).await {
            Ok(selecting) => selecting,
            Err(failure) => return Ok(Some(failure)),
        };
        let elsewhere = progress.met_with(&pass);
        // Query Temporal Evolution of Entities holds every entity of a collection
        // a source contributed to to `lastN` once merged, those held here alone
        // among them, and a source that cut its answer short may contribute one
        // past the cut.
        let contributed_to = !elsewhere.is_empty() || pass.is_partial();
        let admitted = if contributed_to {
            match self.admitted_local_entities(capture, &pass, elsewhere, &ContributedEntities::default()).await? {
                LocalAdmission::Admitted(identifiers) => Some(identifiers),
                LocalAdmission::Ended(failure) => return Ok(Some(failure)),
            }
        } else {
            None
        };
        pass.settle(sources);
        let settled = sources.settled();
        progress.begin(capture.window(), capture.params.last_n.filter(|_| contributed_to), settled);
        if sources.met_late().next().is_some() {
            progress.hold_scopes_apart(capture.window());
        }
        if !settled.is_whole() {
            progress.admitted.extend(admitted.iter().flatten().cloned()); // clone: the pages take the identifiers they read
        }
        progress.gather(pass);
        let request = CapturePass {
            params: capture.params,
            interval: capture.interval,
            settled,
            verdict: &SplitVerdict::default(),
        };
        let held_here = LocalEntities::admitted_or_every(admitted, self.capture_page_size);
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
            let Some(interval) = sources.next_pass() else {
                return self.complete_late_scopes(capture, &sources, shortfall, progress).await;
            };
            // clone: each pass asks the sources the query as asked, over a resumed window
            let params = resumed.get_or_insert_with(|| capture.params.clone());
            params.read_on_over(interval);
            let params: &AdmittedTemporalRequest = params;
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
            pass.settle(&mut sources);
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
