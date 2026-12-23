//! Laying the periods of a distributed retrieval without a window from one
//! instant (clauses 4.5.19.1 and 5.7.3.4).
//!
//! The periods of a query are laid from its `timeAt`. A retrieval may name none,
//! and its periods are then laid from the earliest instant recorded of the entity,
//! on whatever Attribute, by whichever holder. Each holder knows its own part, and
//! what a retrieval gathers says where a part starts only while it leaves nothing
//! of it out. Where `attrs`, `datasetId` or `lastN` do, every holder is asked once
//! to count all it has, and the period of the count starts there. That is spared
//! where one source alone may hold the entity, for it lays its aggregates from the
//! earliest instant itself.
//!
//! Aggregates one holder computed over other periods are asked of it again, over the
//! window that opens at the earliest instant: the same instances, in the periods of
//! the entity. A source starts its periods from an Attribute its registration
//! doesn't list too, which it isn't asked to count, so its periods themselves say
//! whether they are the entity's.

use crate::temporal::{
    ProblemResponse,
    TemporalQueryParameters,
    collect_temporal_warnings,
    query::forwarding::forwarding_outcome,
    retrieve_aggregation::{RetrievalAggregation, RetrievalRound},
    retrieve_local_part::{LocalHistory, RetrievedLocalPart},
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
use andromeda_ngsi_ld_query::temporal::{source_answers::SourceAnswers, window::TimeInterval};
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use chrono::{DateTime, Utc};
use std::slice;

/// The parts of a retrieved entity, those aggregated by their holders over periods
/// laid from one instant.
pub(super) struct AnchoredParts {
    /// The local part.
    pub(super) local: LocalHistory,
    /// What the sources answered.
    pub(super) answered: Vec<ForwardedTemporalEntities>,
    /// The instant; `None` where what is gathered of the entity tells it.
    pub(super) anchor: Option<DateTime<Utc>>,
    /// The clause 6.3.17 warnings of asking for it.
    pub(super) warnings: Vec<NgsiLdWarning>,
}

/// Whether the periods `params` asks for are laid from an instant that what is
/// gathered for it may leave out.
fn lays_periods_from_an_unread_instant(params: &TemporalQueryParameters) -> bool {
    let periods = params.aggr_period_duration.is_some() && params.parse_format().is_ok_and(|format| format.is_aggregated());
    let unbounded = params.window().is_ok_and(|window| !window.interval.is_bounded());
    periods && unbounded && (params.leaves_out_instances() || params.last_n.is_some())
}

/// `params` over the window that opens at `anchor`, which its periods are laid from.
pub(super) fn laid_from(params: &AdmittedTemporalRequest, anchor: DateTime<Utc>) -> AdmittedTemporalRequest {
    // clone: the client's retrieval is still answered over the window it names
    let mut anchored = params.clone();
    anchored.set_interval(TimeInterval::After(anchor));
    anchored
}

/// The start of the earliest period aggregated in `history`.
fn earliest_period(history: &TemporalHistory) -> Option<DateTime<Utc>> {
    match history {
        TemporalHistory::Aggregates(entity) => entity.period_span().map(|span| span.start),
        TemporalHistory::Instances(_) => None,
    }
}

/// The start of the earliest period aggregated in `answer`.
fn earliest_answered(answer: &ForwardedTemporalEntities) -> Option<DateTime<Utc>> {
    answer.entities.iter().filter_map(earliest_period).min()
}

/// Who holds the parts of the entity that are gathered.
#[derive(Debug, PartialEq, Eq)]
enum Holders {
    /// None of them obtained a period.
    WithoutAPeriod,
    /// This broker alone, whose aggregates stand.
    Here,
    /// The source of the registration alone, whose aggregates stand.
    There(Identifier),
    /// Several, or one whose instances were gathered: the aggregates are computed
    /// here.
    Gathered,
}

impl Holders {
    /// The holders of `local` and `answered`.
    fn of(local: &RetrievedLocalPart, answered: &[ForwardedTemporalEntities]) -> Holders {
        let mut answering = answered.iter().filter(|answer| !answer.entities.is_empty());
        match (local, answering.next(), answering.next()) {
            (RetrievedLocalPart::Held(history), None, _) if earliest_period(history).is_some() => Holders::Here,
            (RetrievedLocalPart::Absent, Some(answer), None) if earliest_answered(answer).is_some() => {
                // clone: the source is asked again while its answer is held
                answer.registration_id.clone().map_or(Holders::WithoutAPeriod, Holders::There)
            }
            (RetrievedLocalPart::Absent, Some(answer), None) if answer.entities.iter().all(|entity| entity.instances().is_none()) => Holders::WithoutAPeriod,
            (_, None, _) => Holders::WithoutAPeriod,
            (_, Some(_), _) => Holders::Gathered,
        }
    }
}

impl RetrievalRound<'_> {
    /// The parts of the entity, the local one read as `local` and the sources'
    /// answered as `aggregation` asked for them, with the instant their periods are
    /// laid from. The registrations of `failing` are not asked for it.
    ///
    /// # Errors
    ///
    /// The classified failure of reading what is held here, and of a forwarding this
    /// broker's own store failed.
    pub(super) async fn anchored(
        self,
        aggregation: RetrievalAggregation,
        local: LocalHistory,
        answered: Vec<ForwardedTemporalEntities>,
        failing: &[Identifier],
    ) -> Result<AnchoredParts, ProblemResponse> {
        let mut parts = AnchoredParts {
            local,
            answered,
            anchor: None,
            warnings: Vec::new(),
        };
        let holders = Holders::of(&parts.local.part, &parts.answered);
        if holders == Holders::WithoutAPeriod || !lays_periods_from_an_unread_instant(self.params) {
            return Ok(parts);
        }
        let counting = self.params.counting_every_instance();
        let counted_here = match self.local_history(&counting, SourceAnswers::Absent).await?.part {
            RetrievedLocalPart::Held(counted) => earliest_period(&counted),
            RetrievedLocalPart::Absent | RetrievedLocalPart::Refused(_) => None,
        };
        let request = ForwardRetrieveRequest {
            client_query: ClientQuery::TemporalRetrieve {
                id: self.request.entity_id,
                params: &counting,
                traversal: TemporalTraversal::WalkedHere,
            },
            reach: SourceReach::Excluding(failing),
            entity_map: self.request.entity_map.unnamed(),
            ..self.request
        };
        if let (Holders::There(registration), None) = (&holders, counted_here) {
            let matching = self.forwarding.retrieval_holders(self.target, request).await;
            if matching.is_ok_and(|matching| matching.iter().all(|other| other == registration)) {
                return Ok(parts);
            }
        }
        let counted = self
            .forwarding
            .forward_temporal_retrieve(self.target, request, RefusedAggregate::AskedAgain)
            .await
            .map_err(QueryForwardingError::Federation);
        let counted = forwarding_outcome(counted, self.instance)?.results;
        parts.warnings = collect_temporal_warnings(&counted);
        parts.anchor = counted.iter().filter_map(earliest_answered).chain(counted_here).min();
        let (Some(anchor), Some(duration)) = (parts.anchor, self.params.aggr_period_duration) else {
            return Ok(parts);
        };
        let laid_elsewhere = |first_period: Option<DateTime<Utc>>| first_period.is_some_and(|start| !duration.lays(anchor, start));
        let here = match &parts.local.part {
            RetrievedLocalPart::Held(history) => earliest_period(history),
            RetrievedLocalPart::Absent | RetrievedLocalPart::Refused(_) => None,
        };
        let there = parts.answered.iter().filter_map(earliest_answered).min();
        match holders {
            Holders::Here if laid_elsewhere(here) => {
                let mut again = self.local_history(&laid_from(self.params, anchor), SourceAnswers::Silent).await?;
                if let (Some(range), Ok(window)) = (&mut again.range, self.params.window()) {
                    range.interval = window.interval;
                }
                parts.local = again;
            }
            Holders::There(registration) if laid_elsewhere(there) => {
                let answered = self.ask_again_from(anchor, aggregation, &registration).await?;
                if answered.iter().any(|answer| !answer.entities.is_empty()) {
                    parts.answered = answered;
                }
            }
            Holders::Here | Holders::There(_) | Holders::Gathered | Holders::WithoutAPeriod => {}
        }
        Ok(parts)
    }

    /// Ask the source of `registration` for the retrieval as `aggregation` did, over
    /// the window that opens at `anchor`.
    ///
    /// # Errors
    ///
    /// As for [`RetrievalRound::first`].
    async fn ask_again_from(
        self,
        anchor: DateTime<Utc>,
        aggregation: RetrievalAggregation,
        registration: &Identifier,
    ) -> Result<Vec<ForwardedTemporalEntities>, ProblemResponse> {
        let params = laid_from(self.params, anchor);
        let round = RetrievalRound {
            params: &params,
            request: ForwardRetrieveRequest {
                client_query: ClientQuery::TemporalRetrieve {
                    id: self.request.entity_id,
                    params: &params,
                    traversal: TemporalTraversal::WalkedHere,
                },
                reach: SourceReach::Among(slice::from_ref(registration)),
                // A map pins the window of the client's retrieval (clause 5.5.14).
                entity_map: self.request.entity_map.unnamed(),
                ..self.request
            },
            ..self
        };
        Ok(Box::pin(round.first(aggregation)).await?.results)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        temporal::{
            retrieve_local_part::RetrievedLocalPart,
            retrieved_anchor::{Holders, lays_periods_from_an_unread_instant},
        },
        test_history::{held_aggregates, held_history},
    };
    use andromeda_federation::outcome::ForwardedTemporalEntities;
    use andromeda_ngsi_ld_model::{registration::forwarding_mode::ForwardingMode, temporal::temporal_history::TemporalHistory};
    use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
    use pretty_assertions::assert_eq;
    use sonic_rs::json;

    /// The aggregates a holder computed of a Room, one period of them.
    fn aggregates() -> TemporalHistory {
        held_aggregates(&json!({
            "id": "urn:ngsi-ld:Room:1",
            "type": "Room",
            "level": {"type": "Property", "totalCount": [[1, "2026-11-06T08:00:00Z", "2026-11-06T09:00:00Z"]]}
        }))
    }

    /// The Room of a holder that aggregated nothing.
    fn bare() -> TemporalHistory {
        held_aggregates(&json!({"id": "urn:ngsi-ld:Room:1", "type": "Room"}))
    }

    fn answered(name: &str, entities: Vec<TemporalHistory>) -> ForwardedTemporalEntities {
        ForwardedTemporalEntities {
            registration_id: Some(format!("urn:ngsi-ld:ContextSourceRegistration:{name}").parse().expect("a valid identifier")),
            mode: ForwardingMode::Inclusive,
            entities,
            warnings: Vec::new(),
            linked_map: None,
            partial_pages: Vec::new(),
        }
    }

    /// The periods of a window are laid from its `timeAt`, a whole range has none
    /// to lay, and a retrieval that leaves nothing out gathers the earliest
    /// instance itself.
    #[test]
    fn only_a_retrieval_without_a_window_that_leaves_instances_out_has_to_ask_where_its_periods_start() {
        let periods = "format=aggregatedValues&aggrMethods=max&aggrPeriodDuration=PT1H";
        for (query, asks) in [
            (format!("{periods}&attrs=level"), true),
            (format!("{periods}&datasetId=@none"), true),
            (format!("{periods}&lastN=2"), true),
            (format!("{periods}&pick=id,type,level"), false),
            (periods.to_owned(), false),
            (format!("{periods}&attrs=level&timerel=after&timeAt=2026-11-06T00:00:00Z"), false),
            ("format=aggregatedValues&aggrMethods=max&attrs=level".to_owned(), false),
            ("attrs=level".to_owned(), false),
        ] {
            let params: TemporalQueryParameters = serde_urlencoded::from_str(&query).expect("a valid temporal query");
            assert_eq!(lays_periods_from_an_unread_instant(&params), asks, "{query}");
        }
    }

    #[tokio::test]
    async fn the_aggregates_stand_where_one_holder_computed_them() {
        let instances = held_history(json!({
            "id": "urn:ngsi-ld:Room:1",
            "type": "Room",
            "level": [{"type": "Property", "value": 1, "observedAt": "2026-11-06T08:00:00Z"}]
        }));
        let here = || RetrievedLocalPart::Held(Box::new(aggregates()));
        let there = "urn:ngsi-ld:ContextSourceRegistration:a".parse().expect("a valid identifier");
        for (local, sources, holders) in [
            (here(), vec![answered("a", Vec::new())], Holders::Here),
            (
                RetrievedLocalPart::Absent,
                vec![answered("a", vec![aggregates()]), answered("b", Vec::new())],
                Holders::There(there),
            ),
            (here(), vec![answered("a", vec![aggregates()])], Holders::Gathered),
            (
                RetrievedLocalPart::Absent,
                vec![answered("a", vec![aggregates()]), answered("b", vec![bare()])],
                Holders::Gathered,
            ),
            (RetrievedLocalPart::Absent, vec![answered("a", vec![instances.await])], Holders::Gathered),
            (RetrievedLocalPart::Absent, vec![answered("a", vec![bare()])], Holders::WithoutAPeriod),
            (RetrievedLocalPart::Held(Box::new(bare())), Vec::new(), Holders::WithoutAPeriod),
            (RetrievedLocalPart::Absent, Vec::new(), Holders::WithoutAPeriod),
        ] {
            assert_eq!(Holders::of(&local, &sources), holders);
        }
    }
}
