//! Federated temporal entity query and retrieve operations (clauses 5.7.3, 5.7.4, 6.3.17).

use crate::{
    FederationService,
    asked_source::AskedRegistrations,
    cache::Cacheability,
    entity_read::own_loop_warning,
    error::FederationError,
    explicit_page::{ExplicitPage, charged_pages},
    forwarded_query::client_query::ClientQuery,
    forwarding_context::BodyPresence,
    forwarding_url::{build_temporal_query_url, build_temporal_retrieve_url},
    late_scopes::LateEntities,
    linked_pages::LinkedPages,
    operation::ForwardingOperation,
    outcome::{ForwardReadOutcome, ForwardedTemporalEntities, MatchedSources},
    query_forwarding_error::QueryForwardingError,
    read_fan_out::{ForwardedGetConditions, ForwardedRead, expand_registration_targets},
    received_temporal_answer::{InstanceFiltering, ReceivedTemporalAnswer},
    refused_aggregate::RefusedAggregate,
    registration_narrowing::{Narrowing, get_reads},
    registration_selection::{RegistrationSelection, RegistrationServing},
    request::{ForwardRetrieveRequest, ForwardTemporalQueryRequest},
    retrieval_answer::settle_histories,
    source_paging::{SourcePaging, TemporalAnswer},
    split_entities::SplitEntities,
    term_resolver::TermResolver,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_model::{
    received::ContextualEntity,
    registration::{ContextSourceRegistration, forwarding_mode::ForwardingMode},
};
use andromeda_ngsi_ld_query::{entity_constraint::EntityConstraint, temporal::scope_standing::ScopeStanding};

/// The outcome of a temporal read whose request already looped back onto this
/// broker: no registration is selected, only the warning is reported.
fn own_loop_outcome() -> ForwardReadOutcome<ForwardedTemporalEntities> {
    ForwardReadOutcome {
        results: vec![ForwardedTemporalEntities {
            registration_id: None,
            mode: ForwardingMode::Inclusive,
            entities: Vec::new(),
            warnings: vec![own_loop_warning()],
            linked_map: None,
            partial_pages: Vec::new(),
        }],
        sources: MatchedSources::default(),
    }
}

impl FederationService {
    /// Forward a temporal entity query to the matching registrations (clause
    /// 5.7.4.4), each sent the part of the client's query it is registered for,
    /// and read as much of each source's answer as `paging` asks for: every
    /// page it links with `next` (clauses 4.3.6.7 and 5.5.9.1), or one
    /// explicit page, beside which the outcome says what page each names next.
    /// Either is charged to the request's budget.
    ///
    /// # Errors
    ///
    /// Returns [`FederationError::JsonLd`] when the query's entity type
    /// cannot be expanded against the request's context,
    /// [`FederationError::Registration`] when the matching registrations
    /// cannot be read, and [`FederationError::Conflict`] when the selected
    /// registrations are mutually exclusive, each as
    /// [`QueryForwardingError::Federation`], and
    /// [`QueryForwardingError::TooManyResults`] when the answers, walked or
    /// paged, exceed the request's budget (clause 4.12). A source that fails
    /// to answer does not fail the call: its failure travels as a warning.
    pub async fn forward_temporal_query(
        &self,
        target: &ContextTarget,
        request: ForwardTemporalQueryRequest<'_>,
    ) -> Result<ForwardReadOutcome<ForwardedTemporalEntities>, QueryForwardingError> {
        let (mut outcome, late) = self.forwarded_temporal(target, request).await?;
        match request.paging {
            SourcePaging::WalkHistory {
                budget,
                scope: ScopeStanding::Kept,
            } => {
                // Boxed: every other read would carry the requests for the Scopes inline.
                Box::pin(self.complete_late_scopes(target, request, late, budget.instances, &mut outcome)).await?;
            }
            SourcePaging::WalkHistory {
                scope: ScopeStanding::LeftOut, ..
            }
            | SourcePaging::Walk(_)
            | SourcePaging::Page { .. }
            | SourcePaging::WalkScope(_) => {}
        }
        Ok(outcome)
    }

    /// Forward `request` as [`FederationService::forward_temporal_query`] does, and
    /// say of which entities the sources answered a part of the Scope alone.
    ///
    /// # Errors
    ///
    /// As [`FederationService::forward_temporal_query`].
    pub(crate) async fn forwarded_temporal(
        &self,
        target: &ContextTarget,
        request: ForwardTemporalQueryRequest<'_>,
    ) -> Result<(ForwardReadOutcome<ForwardedTemporalEntities>, LateEntities), QueryForwardingError> {
        if !target.permits_federation() {
            return Ok((ForwardReadOutcome::empty(), LateEntities::default()));
        }
        let ForwardTemporalQueryRequest {
            client_query,
            split,
            context,
            operation,
            triggering,
            csf,
            geo,
            mode_filter,
            reach,
            entity_map,
            paging,
            refused,
        } = request;
        if self.is_loop_detected(triggering.via) {
            return Ok((own_loop_outcome(), LateEntities::default()));
        }
        let client = ClientQuery::TemporalQuery(client_query);
        let registrations = self
            .select_registrations(
                context,
                RegistrationSelection {
                    selectors: &client.selectors(),
                    reach,
                    csf,
                    scope_q: split.registration_scope_query(client_query.scope_q.as_ref()),
                    geo,
                    dataset: client.forwarded_dataset_ids(split),
                    serving: RegistrationServing::Operation(operation),
                    mode_filter,
                    entity_map,
                },
            )
            .await?;
        // Clause 4.3.6.3: each information block that covers part of the query
        // is a forwarded request of its own.
        let mut targets = Vec::with_capacity(registrations.len());
        let resolver = TermResolver::new(&self.engine, context);
        let narrowing = Narrowing::builder()
            .client(client)
            .inbound(context)
            .resolver(&resolver)
            .split(split)
            .source_page(paging.explicit_page())
            .temporal_answer(paging.temporal_answer())
            .presence(BodyPresence::Absent)
            .build();
        for registration in registrations {
            let reads = match paging.linked_reads(&registration.id) {
                Some(linked) => linked,
                None => self
                    .registration_queries(&registration, &narrowing)
                    .await?
                    .into_reads(|query| get_reads(&registration, query, build_temporal_query_url)),
            };
            expand_registration_targets(registration, reads, &mut targets);
        }
        if targets.is_empty() {
            return Ok((ForwardReadOutcome::empty(), LateEntities::default()));
        }
        let asked_of = AskedRegistrations::of(&targets);
        // Clause 6.3.17 allows caching for `/entities` only.
        let conditions = ForwardedGetConditions {
            context,
            triggering,
            cacheability: Cacheability::Uncacheable,
            entity_map,
            acted_on: refused.acted_on(),
            answers: None,
        };
        let asked = paging.temporal_answer().shape(client);
        let mut linked = LinkedPages::default();
        let answers = match paging {
            SourcePaging::Walk(budget) => {
                let walked = self
                    .fan_out_walk::<ReceivedTemporalAnswer<ContextualEntity>>(targets, conditions, budget)
                    .await?;
                self.read_temporal_answers(walked, asked).await
            }
            SourcePaging::WalkHistory { budget, .. } | SourcePaging::WalkScope(budget) => {
                self.fan_out_history_walk(targets, conditions, budget, paging.temporal_answer()).await?
            }
            SourcePaging::Page { linked: named, budget, .. } => {
                let received = self
                    .fan_out_read(targets, |registration, outcome| ExplicitPage::read(registration, outcome, named), conditions)
                    .await;
                let answers = charged_pages(received, budget, &mut linked)?;
                self.read_temporal_answers(answers, asked).await
            }
        };
        let late = LateEntities::of(&answers);
        let mut outcome = asked_of.outcome(answers);
        outcome.sources.linked = linked;
        let left_to_the_reader =
            |(place, answer): (usize, &ReceivedTemporalAnswer<_>)| (answer.filtering == InstanceFiltering::LeftToTheReader).then_some(place);
        outcome.sources.unfiltered = outcome.results.iter().enumerate().filter_map(left_to_the_reader).collect();
        Ok((self.answered_temporal(outcome, context, client_query.timeproperty_or_default()).await, late))
    }

    /// Forward a temporal entity retrieval to the matching context sources
    /// (clause 5.7.3.4), each sent the part of the client's parameters it is
    /// registered for. A source refusing the representation it is asked for is
    /// dealt with as `refused` says.
    ///
    /// # Errors
    ///
    /// Returns [`FederationError::Registration`] when the matching
    /// registrations cannot be read, and [`FederationError::Conflict`] when
    /// the selected registrations are mutually exclusive. A source that fails
    /// to answer does not fail the call: its failure travels as a warning.
    pub async fn forward_temporal_retrieve(
        &self,
        target: &ContextTarget,
        request: ForwardRetrieveRequest<'_>,
        refused: RefusedAggregate,
    ) -> Result<ForwardReadOutcome<ForwardedTemporalEntities>, FederationError> {
        let targets = match self.retrieve_reads(target, request, TemporalAnswer::AsRequested).await? {
            RetrieveReads::Settled(outcome) => return Ok(outcome),
            RetrieveReads::Targets(targets) => targets,
        };
        let asked_of = AskedRegistrations::of(&targets);
        let received = self
            .fan_out_read(
                targets,
                |registration, outcome| FederationService::received_temporal_answer(registration, outcome).answer,
                retrieve_conditions(request, refused),
            )
            .await;
        let asked = TemporalAnswer::AsRequested.shape(request.client_query);
        let answers = self.read_temporal_answers(received, asked).await;
        let mut outcome = self
            .answered_temporal(asked_of.outcome(answers), request.context, request.client_query.timeproperty())
            .await;
        settle_histories(request.client_query, &mut outcome);
        Ok(outcome)
    }

    /// Forward a temporal entity retrieval to the matching context sources
    /// (clause 5.7.3.4), each asked for the normalized instances of the window
    /// whatever representation the client asked for, and read to the end of
    /// the window past every clause 6.3.10 partial answer under `instances`.
    ///
    /// Clause 5.7.3.4 builds the aggregated representation from the instances
    /// merged into S1, which no source's own aggregate is once another holder
    /// holds part of the entity, so the instances are what is gathered.
    ///
    /// # Errors
    ///
    /// The failures of [`FederationService::forward_temporal_retrieve`], each
    /// as [`QueryForwardingError::Federation`], and
    /// [`QueryForwardingError::TooManyInstances`] once the sources together
    /// answer with more instances than `instances` allows (clause 4.12).
    pub async fn forward_temporal_retrieve_history(
        &self,
        target: &ContextTarget,
        request: ForwardRetrieveRequest<'_>,
        instances: &InstanceBudget,
    ) -> Result<ForwardReadOutcome<ForwardedTemporalEntities>, QueryForwardingError> {
        let targets = match self.retrieve_reads(target, request, TemporalAnswer::Instances).await? {
            RetrieveReads::Settled(outcome) => return Ok(outcome),
            RetrieveReads::Targets(targets) => targets,
        };
        let asked_of = AskedRegistrations::of(&targets);
        // One entity is retrieved, so the entity budget bounds nothing a source
        // answering it could exceed; the instances are what is bounded.
        let entities = ResultBudget::new(self.result_limits);
        let answers = self
            .fan_out_history_walk(
                targets,
                retrieve_conditions(request, RefusedAggregate::Reported),
                HistoryBudget {
                    entities: &entities,
                    instances,
                },
            )
            .await?;
        Ok(self
            .answered_temporal(asked_of.outcome(answers), request.context, request.client_query.timeproperty())
            .await)
    }

    /// The reads a temporal retrieval sends each matching registration, each
    /// asking for `answer`; or the outcome settled without contacting any.
    ///
    /// # Errors
    ///
    /// Returns [`FederationError::Registration`] when the matching
    /// registrations cannot be read, and [`FederationError::Conflict`] when
    /// the selected registrations are mutually exclusive.
    pub(crate) async fn retrieve_reads(
        &self,
        target: &ContextTarget,
        request: ForwardRetrieveRequest<'_>,
        answer: TemporalAnswer,
    ) -> Result<RetrieveReads, FederationError> {
        if !target.permits_federation() {
            return Ok(RetrieveReads::Settled(ForwardReadOutcome::empty()));
        }
        let ForwardRetrieveRequest {
            entity_id,
            reach,
            client_query,
            context,
            triggering,
            mode_filter,
            entity_map,
        } = request;
        if self.is_loop_detected(triggering.via) {
            return Ok(RetrieveReads::Settled(own_loop_outcome()));
        }
        let registrations = self
            .select_registrations(
                context,
                RegistrationSelection {
                    selectors: &[EntityConstraint {
                        ids: vec![entity_id.clone()],
                        ..EntityConstraint::default()
                    }],
                    reach,
                    csf: None,
                    scope_q: None,
                    geo: None,
                    dataset: client_query.dataset_ids(),
                    serving: RegistrationServing::Operation(ForwardingOperation::RetrieveTemporalEntity),
                    mode_filter,
                    entity_map,
                },
            )
            .await?;
        // A retrieval knows no split entities (clause 5.7.3.4); clause 4.3.6.3:
        // each block covering the entity contributes its own attribute
        // constraint.
        let mut targets = Vec::with_capacity(registrations.len());
        let resolver = TermResolver::new(&self.engine, context);
        let narrowing = Narrowing::builder()
            .client(client_query)
            .inbound(context)
            .resolver(&resolver)
            .split(SplitEntities::Complete)
            .temporal_answer(answer)
            .presence(BodyPresence::Absent)
            .build();
        for registration in registrations {
            let reads = self.registration_queries(&registration, &narrowing).await?.into_reads(|query| {
                vec![ForwardedRead::Get(build_temporal_retrieve_url(
                    registration.access.endpoint.url(),
                    entity_id,
                    &query.to_query_string(),
                ))]
            });
            expand_registration_targets(registration, reads, &mut targets);
        }
        if targets.is_empty() {
            return Ok(RetrieveReads::Settled(ForwardReadOutcome::empty()));
        }
        Ok(RetrieveReads::Targets(targets))
    }
}

/// What a temporal retrieval's forwarding has to do once its registrations are
/// matched.
pub(crate) enum RetrieveReads {
    /// Nothing is contacted: the branch reaches no source, the request already
    /// looped back here, or no registration matched.
    Settled(ForwardReadOutcome<ForwardedTemporalEntities>),
    /// The read each matching registration is sent.
    Targets(Vec<(ContextSourceRegistration, ForwardedRead)>),
}

/// The conditions every forwarded copy of a temporal retrieval is sent under.
/// Clause 6.3.17 allows caching for `/entities` only.
pub(crate) const fn retrieve_conditions(request: ForwardRetrieveRequest<'_>, refused: RefusedAggregate) -> ForwardedGetConditions<'_> {
    ForwardedGetConditions {
        context: request.context,
        triggering: request.triggering,
        cacheability: Cacheability::Uncacheable,
        entity_map: request.entity_map,
        acted_on: refused.acted_on(),
        answers: None,
    }
}
