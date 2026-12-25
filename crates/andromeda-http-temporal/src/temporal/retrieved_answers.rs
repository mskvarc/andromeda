//! What the sources of a distributed retrieval answer, and the parts of the entity gathered from it (clause 5.7.3.4).
//!
//! A source is asked for the representation the client asks for. Its instances are gathered where its own aggregates do not say what the aggregates of the entity are: it gave none, they leave a requested Attribute unjudged, or another holder has a part of the entity too. A retrieval names no type, so registrations of other entities match it as well. A source is asked for more only once it is known to hold a part, or gave no answer that says it holds none.

use crate::temporal::{
    ProblemResponse,
    ResultInstanceExt,
    aggregate_gap::AggregateGap,
    answer_period::is_of_the_whole_range,
    collect_temporal_warnings,
    complete_history::HistoryCompleteness,
    judging_methods::JudgingMethods,
    query::forwarding::forwarding_outcome,
    retrieve_aggregation::{RetrievalAggregation, RetrievalRound},
    whole_range_cut::WholeRangeCut,
};
use andromeda_federation::{
    aggregation_gathering::AggregationGathering,
    forwarded_query::client_query::{ClientQuery, TemporalTraversal},
    matched_sources::MatchedSources,
    outcome::{ForwardReadOutcome, ForwardedTemporalEntities},
    query_forwarding_error::QueryForwardingError,
    refused_aggregate::{RefusedAggregate, declined_altogether},
    request::ForwardRetrieveRequest,
    source_reach::SourceReach,
    split_entities::SplitEntities,
};
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory};
use andromeda_temporal::{merged_parts::LocalPart, service::TemporalRange};

impl RetrievalRound<'_> {
    /// Ask every matching source for its part of the history: the instances of the window when `aggregation` gathers every instance in this round, the representation the client asked for otherwise, with the methods [`JudgingMethods`] adds.
    ///
    /// A source judges its own part, so it refuses the aggregates over an Attribute the client leaves out, one it never recorded, or one whose units it cannot combine, and one that supports no aggregated representation refuses them all (clause 6.3.7), whatever entity is retrieved. A source that refuses is asked for its instances, which say whether it holds a part at all, and answers with them.
    ///
    /// # Errors
    ///
    /// The clause 4.12 `TooManyResults` refusal when the sources answer with more instances than one request gathers, and the classified failure of a forwarding this broker's own store failed.
    pub(crate) async fn first(self, aggregation: RetrievalAggregation) -> Result<ForwardReadOutcome<ForwardedTemporalEntities>, ProblemResponse> {
        match aggregation {
            RetrievalAggregation::AtHub(AggregationGathering::EveryInstance) => self.instances(self.request.reach).await,
            RetrievalAggregation::AsAnswered | RetrievalAggregation::AtHub(AggregationGathering::OverlapsAgain) => {
                let refused = match self.gap() {
                    AggregateGap::Closed => RefusedAggregate::Reported,
                    AggregateGap::Refusal | AggregateGap::Omission => RefusedAggregate::AskedAgain,
                };
                let judging = self.judging_methods();
                let asked = judging.asked(self.params);
                let request = ForwardRetrieveRequest {
                    client_query: ClientQuery::TemporalRetrieve {
                        id: self.request.entity_id,
                        params: &asked,
                        traversal: TemporalTraversal::WalkedHere,
                    },
                    ..self.request
                };
                let forwarded = self
                    .forwarding
                    .forward_temporal_retrieve(self.target, request, refused)
                    .await
                    .map_err(QueryForwardingError::Federation);
                let outcome = forwarding_outcome(forwarded, self.instance)?;
                match refused {
                    RefusedAggregate::AskedAgain if !outcome.sources.refusing.is_empty() => {
                        let instances = self.instances(SourceReach::Among(&outcome.sources.refusing)).await?;
                        Ok(in_place_of_refusals(outcome, instances))
                    }
                    RefusedAggregate::AskedAgain | RefusedAggregate::Reported => Ok(outcome),
                }
            }
        }
    }

    /// The methods the sources asked for their aggregates are asked for on this broker's account.
    fn judging_methods(self) -> JudgingMethods {
        JudgingMethods::of(self.params, SplitEntities::Complete)
    }

    /// What the aggregates of the sources leave open. Clause 5.7.3.4 knows no split entities, so `attrs` always travels.
    fn gap(self) -> AggregateGap {
        AggregateGap::of(self.params, SplitEntities::Complete)
    }

    /// Ask the matching sources of `reach` for the instances of the window, each answer read to the end of it.
    ///
    /// # Errors
    ///
    /// As for [`RetrievalRound::first`].
    async fn instances(self, reach: SourceReach<'_>) -> Result<ForwardReadOutcome<ForwardedTemporalEntities>, ProblemResponse> {
        let request = ForwardRetrieveRequest { reach, ..self.request };
        let forwarded = self.forwarding.forward_temporal_retrieve_history(self.target, request, self.gathered).await;
        forwarding_outcome(forwarded, self.instance)
    }

    /// How the parts of the retrieved entity are put together, given what the sources answered the first round with. `range` is the one of the page the local part was read on, when that stops short of the window. Under [`AggregationGathering::OverlapsAgain`] the sources that answered a part are asked for its instances, unless they answered with all of them, once more than one part holds the entity, or the one that does was not aggregated by its holder or left a requested Attribute unjudged.
    ///
    /// # Errors
    ///
    /// The failures of the second round, and the classified failure of expanding a name the retrieval or an answer carries.
    pub(super) async fn gather_parts(
        self,
        aggregation: RetrievalAggregation,
        local: LocalPart,
        mut answered: Vec<ForwardedTemporalEntities>,
        range: Option<TemporalRange>,
    ) -> Result<GatheredParts, ProblemResponse> {
        let answering = answered.iter().filter(|source| !source.entities.is_empty()).count();
        let held_parts = answering + usize::from(local == LocalPart::Included);
        let unjudged = match self.gap() {
            AggregateGap::Closed | AggregateGap::Refusal => Vec::new(),
            AggregateGap::Omission => self
                .service
                .unjudged_aggregates(answered.iter().flat_map(|source| source.entities.iter()), self.params, self.request.context)
                .await
                .with_instance(self.instance)?,
        };
        self.judging_methods().leave_out_of(&mut answered);
        // Clause 6.3.10: a source that cut its history short bounds the merged
        // page as the local cut does, so the response's range is the merge's.
        let completeness = |answered: &[ForwardedTemporalEntities]| HistoryCompleteness::of(self.params, range, answered).with_instance(self.instance);
        let as_answered = |answered: Vec<ForwardedTemporalEntities>, warnings| -> Result<GatheredParts, ProblemResponse> {
            Ok(GatheredParts {
                completeness: completeness(&answered)?,
                cut: WholeRangeCut::of(self.params, &answered),
                parts: RetrievedParts::Merged(answered),
                warnings,
            })
        };
        let unaggregated = answered.iter().flat_map(|source| &source.entities).any(|entity| entity.instances().is_some());
        match aggregation {
            RetrievalAggregation::AtHub(AggregationGathering::EveryInstance) if answering > 0 => Ok(GatheredParts {
                completeness: completeness(&answered)?,
                cut: None,
                parts: RetrievedParts::AggregatedHere(instance_documents(answered, self.request.entity_id)),
                warnings: Vec::new(),
            }),
            RetrievalAggregation::AtHub(AggregationGathering::OverlapsAgain) if held_parts > 1 || unaggregated || !unjudged.is_empty() => {
                let asked = without_all_their_instances(&answered);
                let regathered = if asked.is_empty() {
                    Vec::new()
                } else {
                    self.instances(SourceReach::Among(&asked)).await?.results
                };
                let warnings = collect_temporal_warnings(&regathered);
                // The one period of a whole range is complete once its instances are,
                // wherever a source stopped its aggregates.
                let completeness = completeness(if is_of_the_whole_range(self.params) { &regathered } else { &answered })?;
                let mut parts = instance_documents(regathered, self.request.entity_id);
                for answer in &mut answered {
                    if !answer.registration_id.as_ref().is_some_and(|registration| asked.contains(registration)) {
                        parts.extend(
                            answer
                                .entities
                                .extract_if(.., |entity| entity.instances().is_some())
                                .filter_map(TemporalHistory::into_instances),
                        );
                    }
                }
                if parts.is_empty() {
                    return as_answered(answered, warnings);
                }
                Ok(GatheredParts {
                    completeness,
                    cut: None,
                    parts: RetrievedParts::AggregatedHere(parts),
                    warnings,
                })
            }
            RetrievalAggregation::AsAnswered | RetrievalAggregation::AtHub(AggregationGathering::EveryInstance | AggregationGathering::OverlapsAgain) => {
                as_answered(answered, Vec::new())
            }
        }
    }
}

/// The parts gathered of a retrieved entity.
pub(super) struct GatheredParts {
    /// The parts.
    pub(super) parts: RetrievedParts,
    /// How far into the window they are complete.
    pub(super) completeness: HistoryCompleteness,
    /// The part of the window the aggregates of a source are of that stopped short of it.
    pub(super) cut: Option<WholeRangeCut>,
    /// The clause 6.3.17 warnings of gathering them.
    pub(super) warnings: Vec<NgsiLdWarning>,
}

/// What the parts of a retrieved entity are put together as.
pub(super) enum RetrievedParts {
    /// The answers, merged with the local history as they are.
    Merged(Vec<ForwardedTemporalEntities>),
    /// The instances every source answered, aggregated here with the local ones.
    AggregatedHere(Vec<TemporalDocument>),
}

/// `first`, with what the sources that refused their aggregates answered in `instances` in the place of the refusals.
///
/// What the sources make of the requested Attributes is what they said of the aggregates. The 501 of the one source holding all of the data stays the outcome's when that source gives no instances either.
fn in_place_of_refusals(
    first: ForwardReadOutcome<ForwardedTemporalEntities>,
    instances: ForwardReadOutcome<ForwardedTemporalEntities>,
) -> ForwardReadOutcome<ForwardedTemporalEntities> {
    let ForwardReadOutcome { mut results, sources } = first;
    let MatchedSources { refusing, failing, .. } = instances.sources;
    let refused = |answer: &ForwardedTemporalEntities| {
        answer
            .registration_id
            .as_ref()
            .is_some_and(|registration| sources.refusing.contains(registration))
    };
    results.retain(|answer| !refused(answer));
    results.extend(instances.results.into_iter().filter(refused));
    ForwardReadOutcome {
        results,
        sources: MatchedSources {
            single_source_status: declined_altogether(sources.single_source_status, &refusing, &failing),
            refusing,
            failing: [sources.failing, failing].concat(),
            ..sources
        },
    }
}

/// The registrations of `answered` whose source holds a part of the entity and did not answer with every instance of it.
fn without_all_their_instances(answered: &[ForwardedTemporalEntities]) -> Vec<Identifier> {
    let holding = answered.iter().filter(|answer| !answer.entities.is_empty());
    holding
        .filter(|answer| answer.stops_short() || answer.entities.iter().any(|entity| entity.instances().is_none()))
        .filter_map(|answer| answer.registration_id.clone()) // clone: the request names the registrations while their answers are held
        .collect()
}

/// Every document of `entity_id` that `sources` answered with instances, taken from them; an aggregate holds no
/// instance, and a document of another entity is no part of the one retrieved, so both are left out.
pub(super) fn instance_documents(sources: Vec<ForwardedTemporalEntities>, entity_id: &Identifier) -> Vec<TemporalDocument> {
    sources
        .into_iter()
        .flat_map(|source| source.entities)
        .filter_map(TemporalHistory::into_instances)
        .filter(|document| document.id() == Some(entity_id))
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::{
        temporal::retrieved_answers::{in_place_of_refusals, instance_documents, without_all_their_instances},
        test_history::{held_aggregates, held_history},
    };
    use andromeda_federation::{
        linked_pages::LinkedPages,
        matched_sources::MatchedSources,
        outcome::{ForwardReadOutcome, ForwardedTemporalEntities},
        partial_page::PartialPage,
    };
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::{registration::forwarding_mode::ForwardingMode, temporal::temporal_history::TemporalHistory};
    use sonic_rs::json;

    /// A source may answer an entity other than the one retrieved; only the retrieved entity's instances are
    /// aggregated.
    #[tokio::test]
    async fn only_the_retrieved_entitys_instances_are_aggregated() {
        let instances = |id: &str| json!({"id": id, "type": "Vehicle", "speed": [{"type": "Property", "value": 1, "observedAt": "2024-01-01T00:00:00Z"}]});
        let sources = vec![ForwardedTemporalEntities {
            registration_id: None,
            mode: ForwardingMode::Inclusive,
            entities: vec![
                held_history(instances("urn:ngsi-ld:Vehicle:1")).await,
                held_history(instances("urn:ngsi-ld:Vehicle:2")).await,
            ],
            warnings: Vec::new(),
            linked_map: None,
            partial_pages: Vec::new(),
        }];
        let retrieved: Identifier = "urn:ngsi-ld:Vehicle:1".parse().expect("a valid identifier");
        let taken: Vec<String> = instance_documents(sources, &retrieved)
            .iter()
            .filter_map(|document| document.id().map(ToString::to_string))
            .collect();
        pretty_assertions::assert_eq!(taken, vec![String::from("urn:ngsi-ld:Vehicle:1")]);
    }

    /// What the registration `name` answered of Vehicle 1: `entities`, cut short
    /// where `partial`.
    fn answered(name: &str, entities: Vec<TemporalHistory>, partial: bool) -> ForwardedTemporalEntities {
        ForwardedTemporalEntities {
            registration_id: Some(registration(name)),
            mode: ForwardingMode::Inclusive,
            entities,
            warnings: Vec::new(),
            linked_map: None,
            partial_pages: partial.then_some(PartialPage::Unranged).into_iter().collect(),
        }
    }

    fn registration(name: &str) -> Identifier {
        format!("urn:ngsi-ld:ContextSourceRegistration:{name}").parse().expect("a valid identifier")
    }

    fn aggregates() -> TemporalHistory {
        held_aggregates(&json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle"}))
    }

    async fn instances() -> TemporalHistory {
        held_history(json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle"})).await
    }

    /// The outcome of a read `answers` were given, `refusing` and `failing` naming
    /// the sources that gave none.
    fn outcome(answers: Vec<ForwardedTemporalEntities>, refusing: &[&str], failing: &[&str]) -> ForwardReadOutcome<ForwardedTemporalEntities> {
        let named = |names: &[&str]| names.iter().map(|name| registration(name)).collect();
        ForwardReadOutcome {
            results: answers,
            sources: MatchedSources {
                registrations: 3,
                single_source_status: Some(501),
                refusing: named(refusing),
                failing: named(failing),
                passed_over: Vec::new(),
                asked: Vec::new(),
                linked: LinkedPages::default(),
                unfiltered: Vec::new(),
            },
        }
    }

    /// A source that supports no aggregated representation refuses every retrieval,
    /// so its refusal says nothing of the entity and leaves the aggregates of the
    /// others standing.
    #[tokio::test]
    async fn the_answers_of_the_sources_that_aggregate_stand_beside_the_instances_of_one_that_refuses() {
        let first = outcome(vec![answered("a", vec![aggregates()], false), answered("b", Vec::new(), false)], &["b"], &["c"]);
        let held = outcome(vec![answered("b", vec![instances().await], false)], &[], &[]);
        let put = in_place_of_refusals(first, held);
        let names: Vec<_> = put
            .results
            .iter()
            .map(|answer| (answer.registration_id.clone(), answer.entities.len()))
            .collect();
        pretty_assertions::assert_eq!(names, vec![(Some(registration("a")), 1), (Some(registration("b")), 1)]);
        pretty_assertions::assert_eq!((put.sources.refusing.len(), put.sources.failing), (0, vec![registration("c")]));
        pretty_assertions::assert_eq!(put.sources.single_source_status, None);
        let failed = in_place_of_refusals(outcome(Vec::new(), &["b"], &[]), outcome(Vec::new(), &[], &["b"]));
        pretty_assertions::assert_eq!(failed.sources.single_source_status, Some(501));
        pretty_assertions::assert_eq!(failed.sources.failing, vec![registration("b")]);
    }

    #[tokio::test]
    async fn a_source_is_asked_for_the_instances_it_did_not_answer_with() {
        let answers = [
            answered("aggregated", vec![aggregates()], false),
            answered("instances", vec![instances().await], false),
            answered("cut", vec![instances().await], true),
            answered("nothing", Vec::new(), false),
        ];
        pretty_assertions::assert_eq!(without_all_their_instances(&answers), vec![registration("aggregated"), registration("cut")]);
    }
}
