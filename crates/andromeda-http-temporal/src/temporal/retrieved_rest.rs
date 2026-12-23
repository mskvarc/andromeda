//! What a retrieval under `lastN` leaves to its next page (clauses 5.7.3.4 and 6.3.10).
//!
//! `lastN` counts the instances of each Attribute, and the next page asks for as many as the sparsest one is still owed. A source that stops short says how far its answer reaches and need not name an Attribute whose instances all lie past that, so it is asked for the latest instance of each there. An Attribute it answers that the page doesn't name is owed all of them.

use crate::temporal::{
    ProblemResponse,
    ResultInstanceExt,
    collect_temporal_warnings,
    complete_history::HistoryCompleteness,
    query::forwarding::forwarding_outcome,
    retrieve_aggregation::RetrievalRound,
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
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::{projection::expanded_projection::ExpandedProjection, temporal::window::TemporalWindow};
use std::collections::HashSet;

/// The registrations of `answers` whose source stopped short of the window at an instant it names.
pub(super) fn stopping_short(answers: &[ForwardedTemporalEntities]) -> Vec<Identifier> {
    let stopping = answers.iter().filter(|answer| answer.says_where_it_stops());
    stopping.filter_map(|answer| answer.registration_id.clone()).collect() // clone: the sources are asked again once the merge took their answers
}

impl RetrievalRound<'_> {
    /// Count in `completeness` what the sources of `stopping` hold past `page`, the instances the retrieval is answered with, reduced to `projection`, and answer the clause 6.3.17 warnings of asking. A source that gives no answer may hold any Attribute there.
    ///
    /// # Errors
    ///
    /// The classified failure of a forwarding this broker's own store failed, and of expanding a name.
    pub(super) async fn count_in_the_rest(
        self,
        completeness: &mut HistoryCompleteness,
        stopping: &[Identifier],
        projection: &ExpandedProjection,
        page: &[TemporalHistory],
    ) -> Result<Vec<NgsiLdWarning>, ProblemResponse> {
        let rest = completeness.rest_of_last_n(page, self.params.timeproperty_or_default());
        let Some(rest) = rest.filter(|_| !stopping.is_empty() && page.iter().all(|history| history.instances().is_some())) else {
            return Ok(Vec::new());
        };
        let mut latest = self.params.latest_in_window();
        latest.set_interval(rest);
        let latest = latest;
        let request = ForwardRetrieveRequest {
            client_query: ClientQuery::TemporalRetrieve {
                id: self.request.entity_id,
                params: &latest,
                traversal: TemporalTraversal::WalkedHere,
            },
            reach: SourceReach::Among(stopping),
            entity_map: self.request.entity_map.unnamed(),
            ..self.request
        };
        let answered = self
            .forwarding
            .forward_temporal_retrieve(self.target, request, RefusedAggregate::Reported)
            .await
            .map_err(QueryForwardingError::Federation);
        let answered = forwarding_outcome(answered, self.instance)?;
        let warnings = collect_temporal_warnings(&answered.results);
        if !answered.sources.failing.is_empty() || !answered.sources.refusing.is_empty() {
            completeness.count_in(None, page);
            return Ok(warnings);
        }
        let mut past: Vec<TemporalHistory> = answered.results.into_iter().flat_map(|answer| answer.entities).collect();
        self.service
            .project_histories(&mut past, projection, self.request.context)
            .await
            .with_instance(self.instance)?;
        let rest = TemporalWindow::builder()
            .interval(rest)
            .timeproperty(self.params.timeproperty_or_default())
            .build();
        completeness.count_in(Some(&attributes_within(rest, &past)), page);
        Ok(warnings)
    }
}

/// The Attributes `histories` hold an instance of in `window`.
fn attributes_within(window: TemporalWindow, histories: &[TemporalHistory]) -> HashSet<AttributeName> {
    let instances = histories
        .iter()
        .filter_map(TemporalHistory::instances)
        .flat_map(TemporalDocument::axis_instances);
    // clone: the names outlive the answers they are read from
    instances
        .filter(|(_, instance)| instance.lies_within(window))
        .map(|(name, _)| name.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::{
        temporal::retrieved_rest::{attributes_within, stopping_short},
        test_history::held_history,
    };
    use andromeda_federation::{outcome::ForwardedTemporalEntities, partial_page::PartialPage};
    use andromeda_ngsi_ld_lexicon::time_prop::TimeProp;
    use andromeda_ngsi_ld_model::registration::forwarding_mode::ForwardingMode;
    use andromeda_ngsi_ld_query::temporal::window::{TemporalWindow, TimeInterval};
    use sonic_rs::json;

    /// A source may answer more than the rest it was asked for.
    #[tokio::test]
    async fn an_attribute_is_past_the_page_by_an_instance_in_the_rest_of_the_window() {
        let observed = |hour: u32| json!([{"type": "Property", "value": 1, "observedAt": format!("2026-11-06T{hour:02}:00:00Z")}]);
        let answered = held_history(json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "scope": [{"type": "Property", "value": "/a", "observedAt": "2026-11-06T08:00:00Z"}],
            "https://example.com/fuel": observed(8),
            "https://example.com/speed": observed(12),
        }))
        .await;
        let window = TemporalWindow::builder()
            .interval(TimeInterval::Before("2026-11-06T12:00:00Z".parse().expect("a valid instant")))
            .timeproperty(TimeProp::Observed)
            .build();
        let names: Vec<String> = attributes_within(window, &[answered]).iter().map(ToString::to_string).collect();
        pretty_assertions::assert_eq!(names, ["https://example.com/fuel"]);
    }

    #[test]
    fn only_a_source_that_says_where_it_stops_is_asked_for_the_rest() {
        let range = "DateTime 2026-11-06T23:00:00Z-2026-11-06T12:00:00Z/15".parse().expect("a content range");
        let answered = |name: &str, partial_pages| ForwardedTemporalEntities {
            registration_id: Some(format!("urn:ngsi-ld:ContextSourceRegistration:{name}").parse().expect("a valid identifier")),
            mode: ForwardingMode::Inclusive,
            entities: Vec::new(),
            warnings: Vec::new(),
            linked_map: None,
            partial_pages,
        };
        let answers = [
            answered("whole", Vec::new()),
            answered("stops", vec![PartialPage::Ranged(range)]),
            answered("endless", vec![PartialPage::Unranged]),
        ];
        let stopping: Vec<String> = stopping_short(&answers).iter().map(ToString::to_string).collect();
        pretty_assertions::assert_eq!(stopping, ["urn:ngsi-ld:ContextSourceRegistration:stops"]);
    }
}
