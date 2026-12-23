//! The keys a grouped retrieval groups its aggregates by, and what the context sources hold of them (temporal aggregation grouping extension).

use crate::temporal::{
    ProblemResponse,
    ResultInstanceExt,
    TemporalQueryParameters,
    collect_temporal_warnings,
    query::forwarding::forwarding_outcome,
    retrieve_aggregation::RetrievalRound,
    retrieved_answers::instance_documents,
    scope_histories::gather_scope_histories,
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
use futures::FutureExt;
use std::collections::HashSet;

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

impl<'a> RetrievalRound<'a> {
    /// The instances the sources hold of the attributes the aggregates are keyed by the value of, and the Scope history where they are keyed by that, but those of `failing`, which gave no first answer; none without such a key. The sources are asked for them apart: a source that holds the key alone answers a retrieval naming other Attributes 404, and no source answers the value in effect when the window opens or the deletion that ended one.
    ///
    /// # Errors
    ///
    /// The clause 4.12 `TooManyResults` refusal when the sources answer with more instances than one request gathers, the classified failure of a forwarding this broker's own store failed, and that of expanding a key or a projection term.
    pub(crate) async fn key_instances(self, failing: &[Identifier]) -> Result<RetrievedKeys, ProblemResponse> {
        let keys = self.service.value_keys(self.params, self.request.context).await.with_instance(self.instance)?;
        let Some(keys) = keys else {
            return Ok(RetrievedKeys::default());
        };
        let mut answered = Vec::new();
        if !keys.attributes.is_empty() {
            let entity = || vec![self.request.entity_id.clone()]; // clone: each query owns the identifier it names
            // The first answers hold no key instance the query leaves out at its sources.
            if self.params.leaves_out_instances() {
                let inside = self.params.key_instances_in_window(&keys.attributes, entity());
                answered.extend(self.whole(&inside, failing).await?);
            }
            if let Some(before) = self.params.key_instances_before_window(&keys.attributes, entity()) {
                answered.extend(self.latest(&before, failing).await?);
            }
            if let Some(deletions) = self.params.key_deletions_before_the_end(&keys.attributes, entity()) {
                answered.extend(self.whole(&deletions, failing).await?);
            }
        }
        match keys.scope {
            ScopeKey::Keyed => {
                let entity = HashSet::from([self.request.entity_id.clone()]); // clone: the queries own the identifier they name
                let histories = gather_scope_histories(self.params, &entity, |scope| async move { self.scope(&scope, failing).await }.boxed()).await?;
                answered.extend(histories);
            }
            ScopeKey::Absent => {}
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

    /// The retrieval of the entity under `params`, of every source but those of `failing`.
    const fn asking<'p>(self, params: &'p TemporalQueryParameters, failing: &'p [Identifier]) -> ForwardRetrieveRequest<'p>
    where
        'a: 'p,
    {
        ForwardRetrieveRequest {
            client_query: ClientQuery::TemporalRetrieve {
                id: self.request.entity_id,
                params,
                traversal: TemporalTraversal::WalkedHere,
            },
            reach: SourceReach::Excluding(failing),
            entity_map: self.request.entity_map.unnamed(),
            ..self.request
        }
    }

    /// Every instance the sources hold that `params` asks for.
    ///
    /// # Errors
    ///
    /// The refusal of more instances than one request gathers, and the classified failure of a forwarding this broker's own store failed.
    async fn whole(self, params: &TemporalQueryParameters, failing: &[Identifier]) -> Result<Vec<ForwardedTemporalEntities>, ProblemResponse> {
        let budget = InstanceBudget::new(self.forwarding.max_query_instances());
        let request = self.asking(params, failing);
        let forwarded = self.forwarding.forward_temporal_retrieve_history(self.target, request, &budget).await;
        Ok(forwarding_outcome(forwarded, self.instance)?.results)
    }

    /// The Scope history the sources that offer it hold, as `params` asks for it.
    ///
    /// # Errors
    ///
    /// As for [`RetrievalRound::whole`], the events counted as instances.
    async fn scope(self, params: &TemporalQueryParameters, failing: &[Identifier]) -> Result<Vec<ForwardedTemporalEntities>, ProblemResponse> {
        let budget = InstanceBudget::new(self.forwarding.max_query_instances());
        let request = self.asking(params, failing);
        let forwarded = self.forwarding.forward_temporal_retrieve_scope(self.target, request, &budget).await;
        Ok(forwarding_outcome(forwarded, self.instance)?.results)
    }

    /// What each source answers `params` with, which asks for the latest instance of each Attribute alone, so no answer stops short of what is asked.
    ///
    /// # Errors
    ///
    /// The classified failure of a forwarding this broker's own store failed.
    async fn latest(self, params: &TemporalQueryParameters, failing: &[Identifier]) -> Result<Vec<ForwardedTemporalEntities>, ProblemResponse> {
        let forwarded = self
            .forwarding
            .forward_temporal_retrieve(self.target, self.asking(params, failing), RefusedAggregate::Reported)
            .await
            .map_err(QueryForwardingError::Federation);
        Ok(forwarding_outcome(forwarded, self.instance)?.results)
    }
}
