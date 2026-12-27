//! Capturing the result of one snapshot entity query (clause 5.16.1.4).
//!
//! Clause 5.16.1.4 executes a Snapshot's entity query "following the behaviour
//! described in clause 5.7.2.4. If the size of the respective results require
//! pagination, all pages are to be retrieved completely". The local store is
//! read page by page; every matching Context Source is walked once, to the last
//! page of its answer, before the first local page is written, because a
//! source's own pages carry no relation to the local ones: a source entity is
//! merged onto the local page that holds the same entity, and every source
//! entity no local page held is captured after the last one.
//!
//! Under `splitEntities`, once a source answered an entity, the local pages
//! are read without `q`, the geoquery, `scopeQ` and the Attribute list, each
//! entity whole, as the sources are asked without them, and the query decides
//! on each entity once it is merged (clauses 4.3.6 and 5.7.2.4). A `q` that
//! follows a Relationship decides on all of them at once, as Query Entities
//! does: an entity several of them link to has one state in the query, and the
//! sources are asked for it once, whichever pages hold them. The entity limit
//! below bounds how many are held for it. Every captured entity is reduced to
//! the query's `attrs`, `pick` or `omit`, as Query Entities answers it (clause
//! 5.7.2.5).
//!
//! A local entity is captured as the stored state the query selected, written
//! into the Snapshot's branch as stored. An entity a source also answered for,
//! or one only a source holds, is written as the merge left it. Each keeps the
//! system times it was retrieved with (clause 4.8), and the capture instant
//! stands for one its holders left out. An entity an earlier query of the
//! Snapshot stored is settled with what the branch holds of it, so that the
//! branch holds what every query retrieved.
//!
//! The entity limit the sources were walked under holds for the whole capture
//! once a source answered an entity: Query Entities then refuses a merged
//! collection past it (clause 4.12), so each local page is checked against it
//! before it is written. A capture no source answered an entity for pages its
//! local entities unbounded, as Query Entities pages them.
//!
//! A query that fails as Query Entities would records the problem Query
//! Entities answers with, and a failure only the capture meets is recorded as
//! the capture's own. A Context Source that fails does not fail the query, as
//! it does not fail Query Entities: the capture holds what the broker and the
//! other sources answered, and its execution result names the source.
//!
//! A failure met after a page was written leaves that page in the staging
//! branch: the query's capture says it wrote, and the Snapshot is captured
//! again without the query.

use crate::{
    error::SnapshotError,
    executor::{
        SnapshotExecutor,
        captured_page::{CandidateEntity, CaptureSelection},
        entity_page_capture::{CaptureLedger, EntityCapture, PreparedQuery},
        entity_source_walk::WalkedSources,
        execution::entity_query_failure,
        forwarded_capture::ForwardedCapture,
        materialized_entities::MaterializedEntities,
        page_outcome::PageOutcome,
        pending_sources::PendingSources,
        query_capture::{QueryCapture, Staging},
        source_shortfall::SourceShortfall,
        status::{answered_detail, failure_detail},
        translation::entity_parameters,
    },
};
use andromeda_context_space::snapshot_target::SnapshotTarget;
use andromeda_entity::{
    error::EntityError,
    query::{
        EntityQueryService,
        local_read::{LocalRead, MemberDatasets},
        source_held_hops::SourceHeldHops,
    },
};
use andromeda_failure_classification::{
    forwarding_failure::classify_federation_error,
    parameter_failure::classify_parameter_error,
    query_failure::classify_query_error,
    result_limit_failure::{classify_instance_budget_refusal, classify_result_budget_refusal},
};
use andromeda_federation::{error::FederationError, operation_answers::holding_answers, result_budget::ResultBudget, split_entities::SplitEntities};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{query::body::Query, snapshot::ExecutionResultDetails};
use andromeda_ngsi_ld_query::{
    candidate_filters::CandidateFilters,
    entity::compiled::CompiledEntityQuery,
    page_window::{PageStart, PageWindow},
    projection::instance_system_times::InstanceSystemTimes,
};
use andromeda_ngsi_ld_request::query::entity::{admitted::AdmittedEntityQuery, operation::EntityQueryOperation};
use std::mem;
use tracing::warn;

/// What asking the Context Sources of one query came to.
struct AskedSources<'b> {
    /// What they answered.
    pending: PendingSources,
    /// Why none could be asked, `None` when they were.
    failure: Option<FederationError>,
    /// The budget they were walked under.
    budget: &'b ResultBudget,
}

/// The datasets a member of a local entity is looked for in: every one where
/// `pending` holds an entity of an auxiliary source, whose Attributes are added
/// only where this broker holds none in any dataset (clause 4.3.6.2).
fn member_datasets(pending: &PendingSources) -> MemberDatasets {
    if pending.adds_auxiliary_entities() {
        MemberDatasets::Every
    } else {
        MemberDatasets::Named
    }
}

impl SnapshotExecutor {
    /// Execute one snapshot entity query and capture its whole result.
    ///
    /// # Errors
    ///
    /// Returns a transient store failure a local query page or a staging write
    /// met; the query's own failures are recorded in the returned capture.
    pub(super) async fn run_entity_query(
        &self,
        branch: &SnapshotTarget,
        snapshot_id: &Identifier,
        query: Query,
        index: usize,
        context: &ContextSpec,
        materialized_entities: &mut MaterializedEntities,
    ) -> Result<QueryCapture, SnapshotError> {
        let mut ledger = CaptureLedger {
            captured: 0,
            materialized: materialized_entities,
            staging: Staging::Untouched,
            shortfall: SourceShortfall::default(),
        };
        let prepared = PreparedQuery {
            branch,
            snapshot_id,
            index,
            context,
        };
        // Every source is walked to its end before anything is stored.
        let detail = holding_answers(self.capture_entity_result(prepared, query, &mut ledger)).await?;
        Ok(QueryCapture::of(detail, ledger.staging))
    }

    /// The query `local` reads, compiled, and what the hops of its `q` reach at
    /// context sources, Entities split as `split` says (clauses 4.3.6.7 and
    /// 4.5.23.1).
    ///
    /// # Errors
    ///
    /// Returns the [`EntityError`] of compiling the query or of following its
    /// hops.
    async fn compiled_and_followed(&self, local: LocalRead<'_>, split: SplitEntities) -> Result<(CompiledEntityQuery, SourceHeldHops), EntityError> {
        let query = &self.sources.entity_query;
        let compiled = query.compile_query_public(local.query, local.context, local.language_targeting).await?;
        let reached = query.source_held_hops_of(&self.sources.live_target, local, split).await?;
        Ok((compiled, reached))
    }

    /// Capture the whole result of one snapshot entity query, recording what
    /// it wrote in `ledger`.
    ///
    /// # Errors
    ///
    /// As [`SnapshotExecutor::run_entity_query`].
    async fn capture_entity_result(
        &self,
        prepared: PreparedQuery<'_>,
        query: Query,
        ledger: &mut CaptureLedger<'_>,
    ) -> Result<ExecutionResultDetails, SnapshotError> {
        let PreparedQuery {
            snapshot_id, index, context, ..
        } = prepared;
        let params = match entity_parameters(query) {
            Ok(params) => params,
            Err(error) => return Ok(failure_detail(classify_parameter_error(&error).into_problem())),
        };
        let params = match params.admit(EntityQueryOperation::Query, self.sources.entity_query.filter_admission()) {
            Ok(params) => params,
            Err(error) => return Ok(failure_detail(classify_parameter_error(&error).into_problem())),
        };

        let filters = match self.entity_registration_filters(&params, context).await {
            Ok(filters) => filters,
            Err(error) => return Ok(failure_detail(classify_query_error(&error).into_problem())),
        };
        let budget = ResultBudget::new(self.sources.forwarding.result_limits());
        let (pending, failure) = match Box::pin(self.walk_sources(&params, context, &filters, &budget)).await {
            WalkedSources::Answered(pending) => (pending, None),
            WalkedSources::Unreachable(error) => {
                warn!(snapshot_id = %snapshot_id, query_index = index, error = %error, "Snapshot CSR forwarding failed");
                (PendingSources { answers: Vec::new() }, Some(error))
            }
            WalkedSources::TooManyResults(exceeded) => return Ok(failure_detail(classify_result_budget_refusal(&exceeded).into_problem())),
            WalkedSources::TooManyInstances(exceeded) => return Ok(failure_detail(classify_instance_budget_refusal(&exceeded).into_problem())),
        };
        ledger
            .shortfall
            .record(pending.answers.iter().flat_map(|answer| answer.warnings.iter()).inspect(|warning| {
                warn!(snapshot_id = %snapshot_id, query_index = index, warning = %warning, "Snapshot entity query retained a distributed warning");
            }));
        let sources = AskedSources {
            pending,
            failure,
            budget: &budget,
        };
        Box::pin(self.capture_answered(prepared, params, sources, ledger)).await
    }

    /// Capture what this broker and `sources` hold of the query `params` states,
    /// recording what it wrote in `ledger`.
    ///
    /// # Errors
    ///
    /// As [`SnapshotExecutor::run_entity_query`].
    async fn capture_answered(
        &self,
        prepared: PreparedQuery<'_>,
        mut params: AdmittedEntityQuery,
        sources: AskedSources<'_>,
        ledger: &mut CaptureLedger<'_>,
    ) -> Result<ExecutionResultDetails, SnapshotError> {
        let PreparedQuery {
            snapshot_id, index, context, ..
        } = prepared;
        let AskedSources { mut pending, failure, budget } = sources;
        let merge_budget = pending.holds_entities().then_some(budget);

        // The sources were asked the query as the Snapshot holds it, so the
        // split filters are held back only now, from the local read, and only
        // once a source answered an entity: until then the local entities are
        // the merged ones, as Query Entities reads them.
        let split = self.sources.forwarding.split_entities(params.split_entities);
        let gathered = !params.is_local() && split == SplitEntities::Split && pending.holds_entities();
        let deferred = gathered.then(|| params.defer_split_filters());
        let query = &self.sources.entity_query;
        let local = LocalRead {
            query: &params,
            context,
            language_targeting: query.language_targeting(),
            filters: if gathered { CandidateFilters::Deferred } else { CandidateFilters::Applied },
            instance_times: InstanceSystemTimes::Needed,
            member_datasets: member_datasets(&pending),
            reached: None,
        };
        let (compiled, reached) = match self.compiled_and_followed(local, split).await {
            Ok(read) => read,
            Err(error) => {
                warn!(snapshot_id = %snapshot_id, query_index = index, error = %error, "Snapshot entity query failed");
                return entity_query_failure(error);
            }
        };
        let local = LocalRead {
            reached: Some(&reached),
            ..local
        };
        ledger.shortfall.record_unresolved(reached.failures());
        let capture = EntityCapture {
            query: prepared,
            selection: CaptureSelection::of(&compiled, deferred, params.dataset_id.as_deref(), context),
            forwarded: ForwardedCapture::new(self.attribute_nesting),
        };
        // The local entities are walked by keyset over their identifier rather
        // than by offset: entities written or deleted while the capture runs
        // then neither shift a later page nor appear twice (clause 5.5.9.1).
        let mut window = PageWindow {
            limit: self.capture_page_size,
            start: PageStart::Cursor(None),
        };
        // Query Entities holds the merged collection to the entity limit
        // before the split filters decide on it, so every local entity read
        // counts, captured or not.
        let mut local_read = 0_usize;
        let mut candidates: Vec<CandidateEntity> = Vec::new();
        loop {
            let states = match self.local_page(local, &window, snapshot_id, index).await? {
                PageOutcome::Entities(states) => states,
                PageOutcome::Ended(detail) => return Ok(detail),
            };
            let local_page_len = states.len();
            local_read = local_read.saturating_add(local_page_len);
            // clone: the next page starts after the last identifier of this one,
            // while the states themselves move into the capture below.
            let last_read = states.last().map(|held| held.state.id().clone());
            if matches!(window.start, PageStart::Cursor(None))
                && local_page_len == 0
                && let Some(error) = &failure
            {
                return Ok(failure_detail(classify_federation_error(error).into_problem()));
            }
            let claimed = pending.claim(states.iter().map(|held| held.state.id()));
            if let Some(budget) = merge_budget
                && let Err(exceeded) = pending.admit_merged(local_read, budget)
            {
                return Ok(failure_detail(classify_result_budget_refusal(&exceeded).into_problem()));
            }
            candidates.extend(ForwardedCapture::local_candidates(states, claimed));
            if !capture.selection.follows_links()
                && let Some(failure) = self.capture_candidates(&capture, mem::take(&mut candidates), ledger).await?
            {
                return Ok(failure);
            }
            match last_read {
                Some(last) if local_page_len >= self.capture_page_size as usize => window = PageWindow::after(self.capture_page_size, last),
                Some(_) | None => break,
            }
        }

        if let Some(failure) = self.capture_rest(&capture, candidates, pending, ledger).await? {
            return Ok(failure);
        }
        Ok(answered_detail(ledger.captured, &ledger.shortfall))
    }

    /// Capture `local`, the local entities not captured yet, and the source
    /// entities no local page held, merged across sources, page by page or, for a
    /// query that follows a Relationship, at once, answering the failure recorded
    /// for the query when one could not be captured.
    ///
    /// # Errors
    ///
    /// Returns a transient store failure selecting or writing a page met.
    async fn capture_rest(
        &self,
        capture: &EntityCapture<'_>,
        local: Vec<CandidateEntity>,
        pending: PendingSources,
        ledger: &mut CaptureLedger<'_>,
    ) -> Result<Option<ExecutionResultDetails>, SnapshotError> {
        let page = if capture.selection.follows_links() {
            usize::MAX
        } else {
            self.capture_page_size as usize
        };
        let elsewhere = EntityQueryService::merge_with_forwarded(Vec::new(), pending.answers);
        let mut remaining = local.into_iter().chain(elsewhere.into_iter().map(CandidateEntity::received)).peekable();
        while remaining.peek().is_some() {
            let candidates = remaining.by_ref().take(page).collect();
            if let Some(failure) = self.capture_candidates(capture, candidates, ledger).await? {
                return Ok(Some(failure));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use crate::executor::{
        entity_capture::AskedSources,
        entity_capture_double::{CapturedBroker, answered, entity},
        entity_page_capture::{CaptureLedger, PreparedQuery},
        materialized_entities::MaterializedEntities,
        pending_sources::PendingSources,
        query_capture::{QueryCapture, Staging},
        source_shortfall::SourceShortfall,
        translation::entity_parameters,
    };
    use andromeda_context_space::{snapshot_key::SnapshotKey, snapshot_target::SnapshotTarget};
    use andromeda_entity::port::target_coverage::{RegisteredSource, TargetCoverage};
    use andromeda_federation::result_budget::{ResultBudget, ResultLimits};
    use andromeda_jsonld::context_spec::ContextSpec;
    use andromeda_ngsi_ld_entity::entity_state::EntityState;
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::{
        query::body::Query,
        snapshot::{ExecutionResultDetails, ExecutionResultStatus},
    };
    use andromeda_ngsi_ld_problem_details::problem_detail::ProblemClassification;
    use andromeda_ngsi_ld_representation::linked_resolution_failure::LinkedResolutionFailure;
    use andromeda_ngsi_ld_request::query::entity::operation::EntityQueryOperation;
    use sonic_rs::{Value, json};
    use std::{
        num::NonZeroU32,
        sync::{
            Arc,
            Mutex,
            atomic::{AtomicBool, Ordering},
        },
    };

    fn term(name: &str) -> String {
        format!("https://uri.etsi.org/ngsi-ld/default-context/{name}")
    }

    /// A Relationship to `id`, declared of `object_type`.
    fn link(id: &str, object_type: &str) -> Value {
        json!({
            "@type": ["https://uri.etsi.org/ngsi-ld/Relationship"],
            "https://uri.etsi.org/ngsi-ld/hasObject": [{"@id": id}],
            "https://uri.etsi.org/ngsi-ld/hasObjectType": [{"@id": term(object_type)}]
        })
    }

    fn humid(id: &str, entity_type: &str) -> EntityState {
        let humidity = json!({"@type": ["https://uri.etsi.org/ngsi-ld/Property"], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 60}]});
        entity(id, entity_type, &[("humidity", humidity)])
    }

    /// Five Sensors stored here, read two to a page: Sensors 1 and 5 in Room 1, 2
    /// to 4 in Room 2, each declared of the type `declared` gives it. Room 1 is
    /// stored here, and a source registered for `registered` holds a `humidity` of
    /// both.
    fn broker(declared: fn(u8) -> &'static str, registered: &str) -> CapturedBroker {
        let sensor = |n: u8| {
            let room = if matches!(n, 1 | 5) { "urn:r:1" } else { "urn:r:2" };
            entity(&format!("urn:s:{n}"), "Sensor", &[("room", link(room, declared(n)))])
        };
        CapturedBroker {
            stored: (1..=5).map(sensor).chain([entity("urn:r:1", "Room", &[])]).collect(),
            at_sources: vec![humid("urn:r:1", registered), humid("urn:r:2", registered)],
            coverage: TargetCoverage {
                holding: vec![RegisteredSource {
                    registration: "urn:ngsi-ld:ContextSourceRegistration:1".parse().expect("an identifier"),
                    information: vec![sonic_rs::from_value(&json!({"entities": [{"type": term(registered)}]})).expect("a registration block")],
                }],
                ..TargetCoverage::default()
            },
            limit: NonZeroU32::new(10).expect("a positive limit"),
            failures: Vec::new(),
            asked: Mutex::default(),
            asked_within_operation: AtomicBool::new(true),
            written: Mutex::default(),
        }
    }

    fn query() -> Query {
        sonic_rs::from_value(&json!({
            "type": "Query",
            "entities": [{"type": "Sensor"}],
            "q": "room{humidity}>50",
            "join": "inline",
            "splitEntities": true
        }))
        .expect("a query")
    }

    fn snapshot_id() -> Identifier {
        "urn:ngsi-ld:Snapshot:1".parse().expect("an identifier")
    }

    fn branch() -> SnapshotTarget {
        SnapshotTarget::staging(SnapshotKey::try_from(1).expect("a positive key"), snapshot_id())
    }

    /// The result of the query at `broker` where a source has answered Sensor 9,
    /// in Room 1.
    async fn captured_beside_a_source(broker: &Arc<CapturedBroker>) -> ExecutionResultDetails {
        let executor = CapturedBroker::executor(broker);
        let context = ContextSpec::core_only();
        let params = entity_parameters(query())
            .expect("an entity query")
            .admit(EntityQueryOperation::Query, executor.sources.entity_query.filter_admission())
            .expect("the query is admitted");
        let (branch, snapshot_id) = (branch(), snapshot_id());
        let mut materialized = MaterializedEntities::default();
        let mut ledger = CaptureLedger {
            captured: 0,
            materialized: &mut materialized,
            staging: Staging::Untouched,
            shortfall: SourceShortfall::default(),
        };
        let many = NonZeroU32::new(100).expect("a positive limit");
        let budget = ResultBudget::new(ResultLimits {
            distinct_entities: many,
            source_rows: many,
        });
        let sources = AskedSources {
            pending: PendingSources {
                answers: vec![answered(vec![entity("urn:s:9", "Sensor", &[("room", link("urn:r:1", "Room"))])])],
            },
            failure: None,
            budget: &budget,
        };
        let prepared = PreparedQuery {
            branch: &branch,
            snapshot_id: &snapshot_id,
            index: 0,
            context: &context,
        };
        Box::pin(executor.capture_answered(prepared, params, sources, &mut ledger))
            .await
            .expect("no transient failure")
    }

    fn unreachable() -> LinkedResolutionFailure {
        LinkedResolutionFailure::unreachable(&"urn:r:1".parse().expect("an identifier"), &"no response")
    }

    /// The detail of the problem beside a query that was answered.
    fn shortfall_of(detail: ExecutionResultDetails) -> String {
        let problem = detail.problem_details.expect("a problem names the source");
        pretty_assertions::assert_eq!(problem.classification(), ProblemClassification::BadGateway);
        problem.detail().to_owned()
    }

    /// The Sensors are read a page at a time and their Rooms asked for once in all,
    /// whichever pages name them, and what is captured is written a page at a time.
    #[tokio::test]
    async fn the_entities_a_hop_links_to_are_asked_for_once_in_a_capture() {
        let broker = Arc::new(broker(|_| "Room", "Room"));
        let detail = captured_beside_a_source(&broker).await;
        pretty_assertions::assert_eq!((detail.result_status, detail.problem_details), (ExecutionResultStatus::Success, None));
        pretty_assertions::assert_eq!(broker.asked(), [["urn:r:1", "urn:r:2"]]);
        pretty_assertions::assert_eq!(
            broker.written(),
            [vec!["urn:s:1", "urn:s:2"], vec!["urn:s:3", "urn:s:4"], vec!["urn:s:5", "urn:s:9"]]
        );
    }

    /// Clause 4.12: the Rooms count together towards what one query gathers, though
    /// no page of Sensors names more than one.
    #[tokio::test]
    async fn the_entities_a_hop_links_to_are_bounded_for_the_whole_capture() {
        let broker = Arc::new(CapturedBroker {
            limit: NonZeroU32::MIN,
            ..broker(|_| "Room", "Room")
        });
        let detail = captured_beside_a_source(&broker).await;
        pretty_assertions::assert_eq!(detail.result_status, ExecutionResultStatus::Failure);
        pretty_assertions::assert_eq!(broker.written(), Vec::<Vec<String>>::new());
    }

    /// Clause 5.7.2.4: an Entity has one state in a query. The Sensor of the last
    /// page declares Room 1 a Hall, the type the source is registered for, and the
    /// Sensor of the first is judged by it too.
    #[tokio::test]
    async fn an_entity_is_judged_by_what_every_page_declares_of_it() {
        let broker = Arc::new(broker(|n| if n == 5 { "Hall" } else { "Room" }, "Hall"));
        let detail = captured_beside_a_source(&broker).await;
        pretty_assertions::assert_eq!(detail.result_status, ExecutionResultStatus::Success);
        pretty_assertions::assert_eq!(broker.written().concat(), ["urn:s:1", "urn:s:5", "urn:s:9"]);
        pretty_assertions::assert_eq!(broker.asked(), [["urn:r:1"]]);
    }

    /// A source that did not answer for the entities a hop links to is named beside
    /// the result, as one that did not answer for the queried ones is, whether a
    /// source answered one of these or the store decided the query.
    #[tokio::test]
    async fn a_source_that_fails_on_a_hop_is_named_beside_the_result() {
        let failing = || {
            Arc::new(CapturedBroker {
                failures: vec![unreachable()],
                ..broker(|_| "Room", "Room")
            })
        };
        let named = concat!(
            "the query was answered without the context sources that failed: ",
            r#"199 - "linked entity urn:r:1 could not be resolved: no response""#,
        );
        pretty_assertions::assert_eq!(shortfall_of(captured_beside_a_source(&failing()).await), named);

        let broker = failing();
        let captured = CapturedBroker::executor(&broker)
            .run_entity_query(
                &branch(),
                &snapshot_id(),
                query(),
                0,
                &ContextSpec::core_only(),
                &mut MaterializedEntities::default(),
            )
            .await
            .expect("no transient failure");
        let QueryCapture::Settled(detail) = captured else {
            panic!("the query was answered");
        };
        pretty_assertions::assert_eq!(broker.asked(), [["urn:r:1"]]);
        pretty_assertions::assert_eq!(shortfall_of(detail), named);
    }

    /// What the sources answer a capture stays in memory until it is stored, so the
    /// capture of a query is one operation.
    #[tokio::test]
    async fn the_capture_of_a_query_is_an_operation_that_holds_the_answers_it_reads() {
        let broker = Arc::new(broker(|_| "Room", "Room"));
        let executor = CapturedBroker::executor(&broker);
        let mut materialized = MaterializedEntities::default();
        let captured = executor
            .run_entity_query(&branch(), &snapshot_id(), query(), 0, &ContextSpec::core_only(), &mut materialized)
            .await
            .expect("no store fails");
        assert!(matches!(captured, QueryCapture::Settled(_)), "{captured:?}");
        pretty_assertions::assert_eq!(broker.asked(), [["urn:r:1"]]);
        assert!(broker.asked_within_operation.load(Ordering::Relaxed));
    }
}
