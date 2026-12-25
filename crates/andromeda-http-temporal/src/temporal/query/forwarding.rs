//! Asking the registered context sources for their part of a queried history
//! (clauses 5.7.4.4 and 6.3.18).

use crate::temporal::{
    ContextSpec,
    CsrModeFilter,
    ForwardTemporalQueryRequest,
    ForwardingOperation,
    ProblemResponse,
    ResultInstanceExt,
    TemporalQueryParameters,
    aggregate_gap::AggregateGap,
    query::{admission::AdmittedQuery, holder_narrowing::HolderNarrowing, part_evidence::PartEvidence, source_periods::LatestAnswers},
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity_map::{
    contribution::{AnswerExtent, SourceContribution},
    reuse::EntityMapUse,
};
use andromeda_failure_classification::{
    forwarding_failure::local_federation_failure,
    result_limit_failure::{classify_instance_budget_refusal, classify_result_budget_refusal},
};
use andromeda_federation::{
    FederationService,
    asked_source::AskedSource,
    entity_result::temporal_contributions_of,
    expanded_registration_filters::ExpandedRegistrationFilters,
    instance_budget::InstanceBudget,
    outcome::{ForwardReadOutcome, ForwardedTemporalEntities},
    query_forwarding_error::QueryForwardingError,
    refused_aggregate::RefusedAggregate,
    request::{EntityMapInUse, TriggeringRequest},
    result_budget::{ResultBudget, ResultBudgetExceeded},
    source_paging::{HistoryBudget, SourcePaging},
    source_reach::SourceReach,
    split_entities::SplitEntities,
};
use andromeda_http_response::declined_representation::single_source_declined;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::{entity_selection::ConsideredEntities, temporal::scope_standing::ScopeStanding};
use axum::http::{HeaderMap, Uri};
use std::collections::HashSet;
use tracing::warn;

/// How far a temporal query reaches (clause 5.5.13 `local`).
///
/// Clause 5.5.13 lets a request be "limited to the local scope", a Snapshot
/// branch has no distributed reading at all, and a query an Entity Map left no
/// entity to consider has none for a source to hold (clause 5.5.14), so all
/// three answers are decided here once and the forwarding reads that answer
/// rather than a flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QueryScope {
    /// The query stays inside this broker; no context source is contacted.
    Local,
    /// The query is spread over every matching registration.
    Distributed,
}

impl QueryScope {
    /// How far `params` reaches against `target`.
    pub(crate) fn of(target: &ContextTarget, params: &TemporalQueryParameters) -> QueryScope {
        if !target.permits_federation() || params.is_local() {
            return QueryScope::Local;
        }
        match ConsideredEntities::of_request(params.id.as_deref()) {
            ConsideredEntities::NoEntity => QueryScope::Local,
            ConsideredEntities::Selected => QueryScope::Distributed,
        }
    }

    /// Whether an entity's attributes may be met spread over several sources.
    ///
    /// Clause 5.7.4.4: only a distributed read can meet a split entity, so a
    /// local one always sees complete entities and defers no filter.
    pub(crate) const fn splitting(self, requested: SplitEntities) -> SplitEntities {
        match self {
            QueryScope::Local => SplitEntities::Complete,
            QueryScope::Distributed => requested,
        }
    }
}

/// How much of each source's history a temporal query reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HistoryReach {
    /// Each source's answer as it is, in the representation the client asked
    /// for.
    AsAnswered,
    /// Each source's instances of the whole window, whatever representation
    /// the client asked for: an aggregate of an entity held in several parts
    /// is one of its merged instances (clause 5.7.4.4). The Scope of an entity is
    /// answered whole where the read keeps it.
    Complete(ScopeStanding),
    /// The Scope history each source holds of the entities the query names, from
    /// the sources that offer it.
    Scope,
}

/// How a temporal query reaches the context sources that hold the rest of the
/// history: the federation service that contacts them, the triggering request
/// every forwarded copy replays (clause 6.3.18), the `splitEntities` mode they
/// are asked under (clause 5.7.4.4), and the Entity Map and the registration
/// filters that fix which of them are contacted (clauses 4.9, 5.5.14 and
/// 5.10.2.4).
#[derive(Clone, Copy)]
pub(crate) struct TemporalForwarding<'a> {
    /// The service that contacts every matching registration.
    pub(crate) forwarding: &'a FederationService,
    /// The triggering request every forwarded copy replays, so a forwarding
    /// loop is detected rather than followed.
    pub(crate) triggering: TriggeringRequest<'a>,
    /// Whether an entity's attributes may be spread over several sources.
    pub(crate) split: SplitEntities,
    /// The Entity Map the query runs under.
    pub(crate) map_use: &'a EntityMapUse,
    /// The query's context source filter and geoquery, expanded, which a
    /// registration has to pass to be contacted.
    pub(crate) filters: &'a ExpandedRegistrationFilters,
    /// How much of each source's history is read.
    pub(crate) reach: HistoryReach,
    /// Which request of the read is forwarded.
    pub(crate) round: ForwardingRound<'a>,
    /// The client's query, whose filters leave out instances of a source's part here
    /// where the source was read past its first answer without them.
    pub(crate) narrowing: &'a HolderNarrowing<'a>,
}

/// Which of the requests one temporal query sends its sources is forwarded.
#[derive(Debug, Clone, Copy)]
pub(crate) enum ForwardingRound<'a> {
    /// The client's own query, which every matching source is asked and the
    /// Entity Map of the read pins.
    First,
    /// A query of this broker's following up the first answers. It names no
    /// Entity Map, which pins the client's query alone (clause 5.5.14).
    FollowUp {
        /// The registrations asked: never one whose source gave no first
        /// answer.
        asked: SourceReach<'a>,
    },
}

impl<'a> TemporalForwarding<'a> {
    /// The forwarding of the `admitted` query, arrived with `headers` and
    /// asked under `split`, reading `reach` of each source's history.
    pub(super) const fn new(
        forwarding: &'a FederationService,
        admitted: &'a AdmittedQuery,
        headers: &'a HeaderMap,
        split: SplitEntities,
        reach: HistoryReach,
        narrowing: &'a HolderNarrowing<'a>,
    ) -> TemporalForwarding<'a> {
        TemporalForwarding {
            forwarding,
            triggering: TriggeringRequest {
                via: admitted.incoming_via.as_ref(),
                headers: Some(headers),
            },
            split,
            map_use: &admitted.map_use,
            filters: &admitted.registration_filters,
            reach,
            round: ForwardingRound::First,
            narrowing,
        }
    }
}

/// What the context sources answered for their part of a queried history, and
/// the budget their answers were gathered under.
pub(crate) struct ForwardedHistory {
    /// One entry per contacted source, each holding every page of its answer.
    pub(crate) sources: Vec<ForwardedTemporalEntities>,
    /// The budget the sources were walked under, which bounds the merged
    /// collection and the local rows read for it too (clause 4.12).
    pub(crate) budget: ResultBudget,
    /// The registrations whose source refused what it was asked for.
    pub(crate) refusing: Vec<Identifier>,
    /// The registrations whose source gave no answer that can be read.
    pub(crate) failing: Vec<Identifier>,
    /// The registrations the client's query was sent to, with what their sources
    /// made of it.
    pub(crate) asked: Vec<AskedSource>,
    /// The 501 with which the one source holding all of the data declined its
    /// aggregates (clause 6.3.7), which stands for the query when it gives no
    /// instances either.
    pub(crate) declined: Option<u16>,
    /// The entities whose aggregates say too little of a requested Attribute
    /// to judge it; empty where none was looked for.
    pub(crate) unjudged: Vec<Identifier>,
    /// The entities whose aggregates name none of the Attributes that would
    /// select them, or none at all, and leave something out, the rest of the
    /// window or the other datasets, until their latest instances say whether it
    /// holds one.
    pub(crate) undecided: HashSet<Identifier>,
    /// The latest instances that select an entity by an Attribute its answer
    /// doesn't show: one past the cut of its aggregates, or one of a dataset its
    /// source left out.
    pub(crate) past_the_cut: Vec<TemporalHistory>,
    /// What asking for the latest instances said of the aggregates; `None`
    /// where they weren't asked for.
    pub(crate) latest_instants: Option<LatestAnswers>,
    /// What the answers say of the parts that need no asking for.
    pub(crate) evidence: PartEvidence,
    /// The registrations whose source cut a request of this broker's own short,
    /// whose range the answers here no longer name (clause 6.3.10).
    pub(crate) cut_follow_ups: Vec<Identifier>,
}

impl ForwardedHistory {
    /// Whether any source returned an entity, which is what makes the local
    /// page an incomplete view of the result (clause 5.5.9).
    pub(crate) fn holds_remote_entities(&self) -> bool {
        self.sources.iter().any(|source| !source.entities.is_empty())
    }

    /// What each source contributed to the Entity Map of the read.
    pub(crate) fn contributions(&self) -> Vec<SourceContribution> {
        let mut contributions: Vec<SourceContribution> = temporal_contributions_of(&self.sources).collect();
        for contribution in &mut contributions {
            if self.cut_follow_ups.contains(&contribution.registration) {
                contribution.extent = AnswerExtent::InPart;
            }
        }
        contributions
    }

    /// How many local rows the merge needs at most: one past the entity limit,
    /// which is all it takes to tell that the merged collection exceeds it.
    pub(crate) const fn local_row_limit(&self) -> u32 {
        self.budget.limits().distinct_entities.get().saturating_add(1)
    }
}

/// The clause 4.12 `TooManyResults` refusal of a query whose sources, or whose
/// merged collection, exceed what one request gathers.
pub(crate) fn too_many_results(exceeded: ResultBudgetExceeded, instance: &Uri) -> ProblemResponse {
    ProblemResponse::classified(classify_result_budget_refusal(&exceeded), instance.clone())
}

/// Ask every matching context source for its part of the history, unless the
/// query stays inside this broker.
///
/// Each source's answer is read to its last page (clauses 4.3.6.7 and
/// 5.5.9.1), because the client's page is cut from the whole merge; one budget
/// bounds what all of them gather together (clause 4.12). The context source
/// filter selects registrations in its expanded form; the written filter
/// travels on as the client wrote it, since clause 5.7.4.4 propagates it into
/// discovery. A source that cannot be reached contributes a clause 6.3.17
/// warning rather than failing the operation. A clause 5.5.13 local query
/// contacts nothing and answers with no contribution at all, which is what the
/// absent result means.
///
/// # Errors
///
/// The clause 4.12 `TooManyResults` refusal when the sources' answers exceed
/// the budget, the classified failure of narrowing an answer as its source would have,
/// and the Table 6.4.3.2-3 `NotImplemented` answer when the one source holding
/// all the data declined the requested representation and is not asked for its
/// instances instead.
pub(crate) async fn forward_temporal_history(
    sources: TemporalForwarding<'_>,
    scope: QueryScope,
    target: &ContextTarget,
    params: &TemporalQueryParameters,
    context: &ContextSpec,
    instance: &Uri,
) -> Result<Option<ForwardedHistory>, ProblemResponse> {
    let TemporalForwarding {
        forwarding,
        triggering,
        split,
        map_use,
        filters,
        reach,
        round,
        narrowing,
    } = sources;
    if scope == QueryScope::Local {
        return Ok(None);
    }
    // Only a refused aggregate is asked for again; a source refusing its instances fails.
    let refused = match (reach, AggregateGap::of(params, split)) {
        (HistoryReach::AsAnswered, AggregateGap::Refusal | AggregateGap::Omission) => RefusedAggregate::AskedAgain,
        (HistoryReach::AsAnswered, AggregateGap::Closed)
        | (HistoryReach::Complete(_) | HistoryReach::Scope, AggregateGap::Closed | AggregateGap::Refusal | AggregateGap::Omission) => {
            RefusedAggregate::Reported
        }
    };
    let entity_map = EntityMapInUse::from(map_use);
    let (asked, entity_map) = match round {
        ForwardingRound::First => (SourceReach::Every, entity_map),
        ForwardingRound::FollowUp { asked } => (asked, entity_map.unnamed()),
    };
    let budget = ResultBudget::new(forwarding.result_limits());
    let instances = InstanceBudget::new(forwarding.max_query_instances());
    let both = HistoryBudget {
        entities: &budget,
        instances: &instances,
    };
    let paging = match reach {
        HistoryReach::AsAnswered => SourcePaging::Walk(&budget),
        HistoryReach::Complete(scope) => SourcePaging::WalkHistory { budget: both, scope },
        HistoryReach::Scope => SourcePaging::WalkScope(both),
    };
    let forwarded = forwarding
        .forward_temporal_query(
            target,
            ForwardTemporalQueryRequest {
                client_query: params,
                split,
                context,
                operation: ForwardingOperation::QueryTemporalEntity,
                triggering,
                csf: filters.csf(),
                geo: filters.geo(),
                mode_filter: CsrModeFilter::All,
                reach: asked,
                entity_map,
                paging,
                refused,
            },
        )
        .await;
    let mut outcome = forwarding_outcome(forwarded, instance)?;
    // Boxed: every read of the query that asks the sources would carry it inline.
    Box::pin(narrowing.narrow(params, &outcome.sources.unfiltered, &mut outcome.results))
        .await
        .with_instance(instance)?;
    let outcome = outcome;
    match (outcome.sources.single_source_status, refused) {
        (Some(status), RefusedAggregate::Reported) => Err(single_source_declined(status, instance)),
        (declined, RefusedAggregate::Reported | RefusedAggregate::AskedAgain) => Ok(Some(ForwardedHistory {
            sources: outcome.results,
            budget,
            refusing: outcome.sources.refusing,
            failing: outcome.sources.failing,
            asked: outcome.sources.asked,
            declined,
            unjudged: Vec::new(),
            undecided: HashSet::new(),
            past_the_cut: Vec::new(),
            latest_instants: None,
            evidence: PartEvidence::default(),
            cut_follow_ups: Vec::new(),
        })),
    }
}

/// The outcome of one forwarded temporal read, or the failure that ends the
/// read.
///
/// A truncated collection would make the page window and
/// `NGSILD-Results-Count` silently wrong, so exceeding the budget refuses the
/// read (clauses 4.12 and 6.3.13); a forwarding that failed at its sources
/// leaves the read with the local answer, but one that could not read the
/// registrations because this broker's store is saturated or unreachable
/// fails it rather than hide every source.
///
/// # Errors
///
/// The clause 4.12 `TooManyResults` refusal, and the classified failure of a
/// forwarding this broker's own store failed.
pub(crate) fn forwarding_outcome(
    forwarded: Result<ForwardReadOutcome<ForwardedTemporalEntities>, QueryForwardingError>,
    instance: &Uri,
) -> Result<ForwardReadOutcome<ForwardedTemporalEntities>, ProblemResponse> {
    match forwarded {
        Ok(outcome) => Ok(outcome),
        Err(QueryForwardingError::TooManyResults(exceeded)) => Err(too_many_results(exceeded, instance)),
        // clone: the problem response owns the request URI it names
        Err(QueryForwardingError::TooManyInstances(exceeded)) => {
            Err(ProblemResponse::classified(classify_instance_budget_refusal(&exceeded), instance.clone()))
        }
        Err(QueryForwardingError::Federation(error)) => {
            if let Some(report) = local_federation_failure(&error) {
                // clone: the problem response owns the request URI it names
                return Err(ProblemResponse::classified(report, instance.clone()));
            }
            warn!(%error, "context source forwarding failed during the temporal read");
            Ok(ForwardReadOutcome::empty())
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::temporal::query::{
        forwarding::{ForwardedHistory, QueryScope, forwarding_outcome},
        part_evidence::PartEvidence,
    };
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_federation::{
        outcome::{ForwardReadOutcome, ForwardedTemporalEntities},
        query_forwarding_error::QueryForwardingError,
        result_budget::{ResultBudget, ResultBudgetExceeded, ResultLimits},
        split_entities::SplitEntities,
    };
    use andromeda_ngsi_ld_problem_details::error_type::NgsiLdErrorType;
    use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
    use axum::{
        http::{StatusCode, Uri},
        response::IntoResponse,
    };
    use std::{collections::HashSet, num::NonZeroU32};

    impl ForwardedHistory {
        /// The history `sources` answered, of which nothing further is known.
        pub(crate) fn answered_by(sources: Vec<ForwardedTemporalEntities>) -> ForwardedHistory {
            ForwardedHistory {
                sources,
                budget: ResultBudget::new(ResultLimits {
                    distinct_entities: NonZeroU32::MIN,
                    source_rows: NonZeroU32::MIN,
                }),
                refusing: Vec::new(),
                failing: Vec::new(),
                asked: Vec::new(),
                declined: None,
                unjudged: Vec::new(),
                undecided: HashSet::new(),
                past_the_cut: Vec::new(),
                latest_instants: None,
                evidence: PartEvidence::default(),
                cut_follow_ups: Vec::new(),
            }
        }
    }

    /// The tenant's ordinary live branch, which a distributed read may leave.
    fn live_target() -> ContextTarget {
        ContextTarget::Live
    }

    /// A temporal query confined to this broker (clause 5.5.13 `local=true`).
    fn local_query() -> TemporalQueryParameters {
        TemporalQueryParameters {
            local: Some(true),
            ..TemporalQueryParameters::default()
        }
    }

    /// Clause 5.5.13: a request limited to the local scope contacts no context
    /// source, whatever registrations would otherwise match.
    #[test]
    fn a_local_query_never_leaves_this_broker() {
        pretty_assertions::assert_eq!(QueryScope::of(&live_target(), &local_query()), QueryScope::Local);
    }

    /// A query that did not ask for the local scope reaches every matching
    /// registration (clause 5.7.4.4).
    #[test]
    fn a_query_that_did_not_ask_for_the_local_scope_is_distributed() {
        pretty_assertions::assert_eq!(QueryScope::of(&live_target(), &TemporalQueryParameters::default()), QueryScope::Distributed);
    }

    /// Clause 5.7.4.4: only a distributed read can meet an entity whose
    /// attributes are spread over several sources, so a local one always sees
    /// complete entities however the request asked.
    #[test]
    fn a_local_query_always_sees_complete_entities() {
        pretty_assertions::assert_eq!(QueryScope::Local.splitting(SplitEntities::Split), SplitEntities::Complete);
        pretty_assertions::assert_eq!(QueryScope::Distributed.splitting(SplitEntities::Split), SplitEntities::Split);
        pretty_assertions::assert_eq!(QueryScope::Distributed.splitting(SplitEntities::Complete), SplitEntities::Complete);
    }

    /// Clause 4.12: sources answering more than one request gathers refuse the
    /// query with `TooManyResults` (403), whichever bound they passed, and the
    /// detail names the setting that bound it.
    #[test]
    fn each_exceeded_bound_is_too_many_results_naming_its_setting() {
        let instance: Uri = "/ngsi-ld/v1/temporal/entities".parse().expect("a valid URI");
        let bounds = [
            (
                ResultBudgetExceeded::DistinctEntities { maximum: NonZeroU32::MIN },
                "federation.query.max_entities",
            ),
            (
                ResultBudgetExceeded::SourceRows { maximum: NonZeroU32::MIN },
                "federation.query.max_source_rows",
            ),
        ];
        for (exceeded, setting) in bounds {
            let Err(refusal) = forwarding_outcome(Err(QueryForwardingError::TooManyResults(exceeded)), &instance) else {
                panic!("an answer over its budget is refused");
            };
            pretty_assertions::assert_eq!(refusal.problem().error_type(), NgsiLdErrorType::TooManyResults);
            assert!(refusal.problem().detail().contains(setting), "{}", refusal.problem().detail());
            pretty_assertions::assert_eq!(refusal.into_response().status(), StatusCode::FORBIDDEN);
        }
    }

    /// A forwarding that succeeded hands its outcome on unchanged.
    #[test]
    fn a_forwarded_outcome_is_handed_on() {
        let instance: Uri = "/ngsi-ld/v1/temporal/entities".parse().expect("a valid URI");
        let Ok(outcome) = forwarding_outcome(Ok(ForwardReadOutcome::empty()), &instance) else {
            panic!("the outcome is handed on");
        };
        assert!(outcome.results.is_empty());
    }
}
