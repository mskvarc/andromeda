//! The whole Scope of the entities a source first answers over the rest of a
//! window (clauses 4.18, 5.7.4.4 and 6.3.10).
//!
//! A partial answer may leave out an entity without an instance before the instant
//! it stops at. The request for the rest of the window that brings the entity is
//! answered with the Scopes in force there: the ones set and removed or replaced
//! before, which were in force inside the window all the same, are not among them.
//! Under `lastN` the rest lies before that instant, and the Scopes set after it are
//! missing.
//!
//! The source is therefore asked once more, over the whole window, for those
//! entities and the latest instance of each Attribute alone, so that the answer
//! isn't cut short again. `lastN` counts Attribute instances (clause 5.7.4.4) and a
//! Scope is none (clause 4.18), so the Scope comes whole beside them. A source that
//! counts it all the same answers the latest one, so what it answered before stays
//! beside it.

use crate::{
    FederationService,
    instance_budget::InstanceBudget,
    outcome::{ForwardReadOutcome, ForwardedTemporalEntities},
    query_forwarding_error::QueryForwardingError,
    read_fan_out::SourceAnswer,
    received_temporal_answer::ReceivedTemporalAnswer,
    refused_aggregate::RefusedAggregate,
    request::ForwardTemporalQueryRequest,
    result_budget::ResultBudget,
    source_paging::{HistoryBudget, SourcePaging},
    source_reach::SourceReach,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::{temporal_document::MergeMode, temporal_history::TemporalHistory};
use indexmap::{IndexMap, IndexSet};

/// The entities whose Scope the sources answered a part of, by registration.
#[derive(Debug, Default)]
pub(crate) struct LateEntities(IndexMap<Identifier, IndexSet<Identifier>>);

impl LateEntities {
    /// Those of `answers`, each source's history read to the end of the window.
    pub(crate) fn of<E>(answers: &[SourceAnswer<ReceivedTemporalAnswer<E>>]) -> LateEntities {
        let mut late: IndexMap<Identifier, IndexSet<Identifier>> = IndexMap::new();
        for answer in answers {
            let entities = answer.entry.as_ref().map_or(&[][..], |entry| &entry.late);
            if !entities.is_empty() {
                // clone: the entities are named in a request of their own
                late.entry(answer.registration.clone()).or_default().extend(entities.iter().cloned());
            }
        }
        LateEntities(late)
    }
}

impl FederationService {
    /// The Scope history the source of `registration` holds of `entity_ids` over the
    /// window of `request`, which it first answered them over the rest of. Every
    /// event is charged to `instances`.
    ///
    /// # Errors
    ///
    /// As [`FederationService::forward_temporal_query`], and
    /// [`QueryForwardingError::TooManyInstances`] once `instances` is spent.
    pub async fn late_scopes(
        &self,
        target: &ContextTarget,
        request: ForwardTemporalQueryRequest<'_>,
        registration: &Identifier,
        entity_ids: Vec<Identifier>,
        instances: &InstanceBudget,
    ) -> Result<ForwardReadOutcome<ForwardedTemporalEntities>, QueryForwardingError> {
        let mut whole = request.client_query.latest_listed_in_window();
        whole.select_only(entity_ids);
        let whole = whole;
        let asked_for = whole.id.as_deref().unwrap_or_default();
        let entities = ResultBudget::new(self.result_limits);
        let request = ForwardTemporalQueryRequest {
            client_query: &whole,
            reach: SourceReach::Only(registration),
            entity_map: request.entity_map.unnamed(),
            paging: SourcePaging::WalkScope(HistoryBudget {
                entities: &entities,
                instances,
            }),
            refused: RefusedAggregate::Reported,
            ..request
        };
        let (mut outcome, _) = self.forwarded_temporal(target, request).await?;
        for answer in &mut outcome.results {
            answer
                .entities
                .retain(|history| history.id().is_some_and(|entity_id| asked_for.contains(entity_id)));
        }
        Ok(outcome)
    }

    /// Complete the Scopes `outcome`, answered to `request`, has of the entities
    /// `late`. A source that fails adds its warning, and leaves what it answered
    /// before.
    ///
    /// # Errors
    ///
    /// As [`FederationService::late_scopes`].
    pub(crate) async fn complete_late_scopes(
        &self,
        target: &ContextTarget,
        request: ForwardTemporalQueryRequest<'_>,
        LateEntities(late): LateEntities,
        instances: &InstanceBudget,
        outcome: &mut ForwardReadOutcome<ForwardedTemporalEntities>,
    ) -> Result<(), QueryForwardingError> {
        let timeproperty = request.client_query.timeproperty_or_default();
        for (registration, entity_ids) in late {
            let completing = self
                .late_scopes(target, request, &registration, entity_ids.into_iter().collect(), instances)
                .await?;
            for answer in completing.results {
                take_scopes(&mut outcome.results, &registration, answer, timeproperty);
            }
        }
        Ok(())
    }
}

/// Merge the Scopes of `completing` with those the source of `registration` answered
/// in `results`, whose events stay in the order of `timeproperty`.
fn take_scopes(results: &mut [ForwardedTemporalEntities], registration: &Identifier, completing: ForwardedTemporalEntities, timeproperty: TimeProp) {
    let mut answered: Vec<&mut ForwardedTemporalEntities> = results
        .iter_mut()
        .filter(|answer| answer.registration_id.as_ref() == Some(registration))
        .collect();
    if let Some(first) = answered.first_mut() {
        first.warnings.extend(completing.warnings);
    }
    for mut whole in completing.entities {
        match &mut whole {
            TemporalHistory::Instances(document) => document.retain_attributes(AttributeName::is_scope),
            TemporalHistory::Aggregates(_) => continue,
        }
        let held = answered.iter_mut().flat_map(|answer| &mut answer.entities).find(|held| held.id() == whole.id());
        if let Some(held) = held {
            held.merge(whole, MergeMode::SameHolder, timeproperty);
        }
    }
}
