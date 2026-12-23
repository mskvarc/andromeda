//! The keys a grouped retrieval groups its aggregates by, and what the context sources hold of them (temporal aggregation grouping extension).

use crate::temporal::{
    ProblemResponse,
    ResultInstanceExt,
    collect_temporal_warnings,
    query::forwarding::forwarding_outcome,
    retrieve_aggregation::{RetrievalRound, instance_documents},
    scope_histories::scope_histories,
};
use andromeda_entity_map::contribution::SourceContribution;
use andromeda_federation::{
    entity_result::temporal_contributions_of,
    forwarded_query::client_query::{ClientQuery, TemporalTraversal},
    instance_budget::InstanceBudget,
    outcome::ForwardedTemporalEntities,
    query_forwarding_error::QueryForwardingError,
    refused_aggregate::RefusedAggregate,
    request::ForwardRetrieveRequest,
    source_reach::SourceReach,
};
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::temporal_document::TemporalDocument;
use andromeda_temporal::value_keys::{ScopeKey, ValueKeys};

/// The value keys of a retrieval, and what the sources hold of them.
#[derive(Default)]
pub(crate) struct RetrievedKeys {
    /// The keys; `None` when nothing in effect keys the aggregates.
    pub(super) keys: Option<ValueKeys>,
    /// The instances the sources answered of them.
    pub(super) documents: Vec<TemporalDocument>,
    /// The clause 6.3.17 warnings of asking for them.
    pub(super) warnings: Vec<NgsiLdWarning>,
    /// Which registration answered which of them, for the Entity Map of the retrieval (clause 5.2.39): a retrieval under that map reaches the sources it lists alone, and groups by what those hold.
    pub(super) contributions: Vec<SourceContribution>,
}

impl RetrievalRound<'_> {
    /// The instances the sources hold of the attributes the aggregates are keyed by the value of, and the Scope history where they are keyed by that, but those of `failing`, which gave no first answer; none without such a key. The sources are asked for them apart: a source that holds the key alone answers a retrieval naming other Attributes 404, and no source answers the value in effect when the window opens.
    ///
    /// # Errors
    ///
    /// The clause 4.12 `TooManyResults` refusal when the sources answer with more instances than one request gathers, the classified failure of a forwarding this broker's own store failed, and that of expanding a key or a projection term.
    pub(crate) async fn key_instances(self, failing: &[Identifier]) -> Result<RetrievedKeys, ProblemResponse> {
        let keys = self.service.value_keys(self.params, self.request.context).await.with_instance(self.instance)?;
        let Some(keys) = keys else {
            return Ok(RetrievedKeys::default());
        };
        let entities = || vec![self.request.entity_id.clone()]; // clone: each query owns the identifier it names
        // The first answers hold no key instance the query leaves out at its sources.
        let inside =
            (self.params.leaves_out_instances() && !keys.attributes.is_empty()).then(|| self.params.key_instances_in_window(&keys.attributes, entities()));
        let before = (!keys.attributes.is_empty())
            .then(|| self.params.key_instances_before_window(&keys.attributes, entities()))
            .flatten();
        let scope = match keys.scope {
            ScopeKey::Keyed => self.params.scope_events_before_the_end(entities()),
            ScopeKey::Absent => None,
        };
        let asked = |params| ForwardRetrieveRequest {
            client_query: ClientQuery::TemporalRetrieve {
                id: self.request.entity_id,
                params,
                traversal: TemporalTraversal::WalkedHere,
            },
            reach: SourceReach::Excluding(failing),
            entity_map: self.request.entity_map.unnamed(),
            ..self.request
        };
        let mut answered = Vec::new();
        if let Some(inside) = &inside {
            let budget = InstanceBudget::new(self.forwarding.max_query_instances());
            let forwarded = self.forwarding.forward_temporal_retrieve_history(self.target, asked(inside), &budget).await;
            answered.extend(forwarding_outcome(forwarded, self.instance)?.results);
        }
        if let Some(before) = &before {
            answered.extend(self.latest(asked(before)).await?);
        }
        if let Some(scope) = &scope {
            answered.extend(scope_histories(self.latest(asked(scope)).await?));
        }
        Ok(RetrievedKeys {
            keys: Some(keys),
            warnings: collect_temporal_warnings(&answered),
            contributions: temporal_contributions_of(&answered)
                .filter(|contribution| contribution.entity_ids.contains(self.request.entity_id))
                .collect(),
            documents: instance_documents(answered, self.request.entity_id),
        })
    }

    /// What each source answers `request` with, which asks for one instance of
    /// each Attribute, so no answer stops short of what is asked.
    ///
    /// # Errors
    ///
    /// The classified failure of a forwarding this broker's own store failed.
    async fn latest(self, request: ForwardRetrieveRequest<'_>) -> Result<Vec<ForwardedTemporalEntities>, ProblemResponse> {
        let forwarded = self
            .forwarding
            .forward_temporal_retrieve(self.target, request, RefusedAggregate::Reported)
            .await
            .map_err(QueryForwardingError::Federation);
        Ok(forwarding_outcome(forwarded, self.instance)?.results)
    }
}
