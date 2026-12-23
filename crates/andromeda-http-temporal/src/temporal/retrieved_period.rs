//! Closing the aggregates of a distributed temporal retrieval to one period (clauses 4.5.19.1 and 5.7.3.4).

use crate::temporal::{
    ProblemResponse,
    TemporalQueryParameters,
    answer_period::{AnswerPeriod, CountingSources, SourceAggregates, is_of_the_whole_range},
    query::forwarding::forwarding_outcome,
    retrieve_aggregation::RetrievalRound,
    whole_range_cut::WholeRangeCut,
};
use andromeda_federation::{
    forwarded_query::client_query::{ClientQuery, TemporalTraversal},
    outcome::ForwardedTemporalEntities,
    query_forwarding_error::QueryForwardingError,
    refused_aggregate::RefusedAggregate,
    request::ForwardRetrieveRequest,
    source_reach::SourceReach,
};
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::temporal::window::TimeInterval;
use std::collections::HashMap;

impl RetrievalRound<'_> {
    /// Close the aggregates of `answer`, the entity as the response to a read over `interval`, or the part of it `cut` says, holds it, to the one period they share, those of `sources` among them, and answer the clause 6.3.17 warnings of asking for it. A source is asked, once, to count what the answer shows of it where it aggregated Attributes that `pick` or `omit` left out, or names no period, but not one of `failing`, which gave the retrieval no answer.
    ///
    /// # Errors
    ///
    /// The classified failure of a forwarding this broker's own store failed.
    pub(crate) async fn close_to_one_period(
        self,
        sources: &SourceAggregates,
        (interval, cut): (TimeInterval, Option<&WholeRangeCut>),
        failing: &[Identifier],
        answer: &mut [TemporalHistory],
    ) -> Result<Vec<NgsiLdWarning>, ProblemResponse> {
        if !is_of_the_whole_range(self.params) {
            return Ok(Vec::new());
        }
        AnswerPeriod::of((interval, cut), answer, sources, &HashMap::new())
            .close_asking(self.params, failing, &self, answer)
            .await
    }
}

impl CountingSources for RetrievalRound<'_> {
    async fn count(&self, counting: TemporalQueryParameters, registrations: Vec<Identifier>) -> Result<Vec<ForwardedTemporalEntities>, ProblemResponse> {
        let request = ForwardRetrieveRequest {
            client_query: ClientQuery::TemporalRetrieve {
                id: self.request.entity_id,
                params: &counting,
                traversal: TemporalTraversal::WalkedHere,
            },
            reach: SourceReach::Among(&registrations),
            entity_map: self.request.entity_map.unnamed(),
            ..self.request
        };
        let counted = self
            .forwarding
            .forward_temporal_retrieve(self.target, request, RefusedAggregate::AskedAgain)
            .await
            .map_err(QueryForwardingError::Federation);
        Ok(forwarding_outcome(counted, self.instance)?.results)
    }
}
