//! Retrieving the history of one entity from the context sources under a bound
//! on the instances they answer with (clauses 4.12 and 5.7.3.4).

use crate::{
    FederationService,
    asked_source::AskedRegistrations,
    instance_budget::InstanceBudget,
    outcome::{ForwardReadOutcome, ForwardedTemporalEntities},
    query_forwarding_error::QueryForwardingError,
    refused_aggregate::RefusedAggregate,
    request::ForwardRetrieveRequest,
    result_budget::ResultBudget,
    retrieval_answer::settle_histories,
    source_paging::{HistoryBudget, TemporalAnswer},
    temporal::{RetrieveReads, retrieve_conditions},
};
use andromeda_context_space::context_target::ContextTarget;

impl FederationService {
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
        self.retrieve_under_budget(target, request, instances, TemporalAnswer::Instances).await
    }

    /// Forward a temporal entity retrieval to the matching context sources that
    /// declare whole entities, each asked for the Scope history as `request` states
    /// it, whose events are charged to `instances`.
    ///
    /// # Errors
    ///
    /// As for [`FederationService::forward_temporal_retrieve_history`].
    pub async fn forward_temporal_retrieve_scope(
        &self,
        target: &ContextTarget,
        request: ForwardRetrieveRequest<'_>,
        instances: &InstanceBudget,
    ) -> Result<ForwardReadOutcome<ForwardedTemporalEntities>, QueryForwardingError> {
        self.retrieve_under_budget(target, request, instances, TemporalAnswer::Scope).await
    }

    /// Forward a retrieval asking each matching source for `asked`, what they
    /// answer charged to `instances`.
    async fn retrieve_under_budget(
        &self,
        target: &ContextTarget,
        request: ForwardRetrieveRequest<'_>,
        instances: &InstanceBudget,
        asked: TemporalAnswer,
    ) -> Result<ForwardReadOutcome<ForwardedTemporalEntities>, QueryForwardingError> {
        let targets = match self.retrieve_reads(target, request, asked).await? {
            RetrieveReads::Settled(outcome) => return Ok(*outcome),
            RetrieveReads::Targets(targets) => targets,
        };
        let asked_of = AskedRegistrations::of(targets.iter().map(|(registration, _)| registration));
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
                asked,
            )
            .await?;
        let mut outcome = self.answered_temporal(asked_of.outcome(answers), request.context, request.client_query).await;
        settle_histories(request.client_query, &mut outcome);
        Ok(outcome)
    }
}

#[cfg(test)]
mod tests;
