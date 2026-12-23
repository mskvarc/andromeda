//! Aggregating at this broker the entity of a temporal retrieval that is held in more than one part, when the aggregated representation is asked for (clauses 4.5.19 and 5.7.3.4).
//!
//! Clause 5.7.3.4 merges each source's answer into S1 "according to the algorithm defined in clause 4.5.5" and builds the representation last, from "the set of Attribute Instances that are in S1": the aggregates are of the merged instances. A holder's aggregate of its own part is the entity's only while no other part exists, so an entity held in more than one part is aggregated here over the instances of every part, this broker's own included. The deployment's [`AggregationGathering`] decides how the instances are asked for: in the one forwarded round, or in a second round once the first showed more than one part, a source refused to aggregate its own, or its aggregates say too little of a requested Attribute to judge it.

use crate::temporal::{
    ProblemResponse,
    ResultInstanceExt,
    TemporalQueryParameters,
    aggregate_gap::AggregateGap,
    collect_temporal_warnings,
    judging_methods::JudgingMethods,
    merge_temporal_retrieve_results,
    query::{forwarding::forwarding_outcome, hub_aggregation::render_merged_instances},
    retrieve_local_part::RetrievedLocalPart,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_federation::{
    FederationService,
    aggregation_gathering::AggregationGathering,
    forwarded_query::client_query::{ClientQuery, TemporalTraversal},
    instance_budget::InstanceBudget,
    outcome::{ForwardReadOutcome, ForwardedTemporalEntities},
    query_forwarding_error::QueryForwardingError,
    refused_aggregate::RefusedAggregate,
    request::ForwardRetrieveRequest,
    source_reach::SourceReach,
    split_entities::SplitEntities,
};
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::temporal::window::TemporalWindow;
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use andromeda_temporal::{
    merged_parts::{EntityParts, LocalPart},
    query_reading::QueryReading,
    service::TemporalService,
    value_keys::ValueKeys,
};
use axum::http::Uri;

/// How a federated temporal retrieval reads its sources and puts their parts together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RetrievalAggregation {
    /// The representation asked for is not aggregated: the sources answer in it and their answers are merged with the local one.
    AsAnswered,
    /// The aggregated representation is asked for: an entity held in more than one part is aggregated here, its instances gathered as the gathering says.
    AtHub(AggregationGathering),
}

impl RetrievalAggregation {
    /// How the retrieval of `params` reads its sources, an aggregated one gathering the instances as `gathering` says. A grouped one always gathers them all: clause 4.5.19 has no grouping, so no source can be asked for it.
    pub(crate) fn of(params: &TemporalQueryParameters, gathering: AggregationGathering) -> RetrievalAggregation {
        match params.parse_format() {
            Ok(format) if format.is_grouped() => RetrievalAggregation::AtHub(AggregationGathering::EveryInstance),
            Ok(format) if format.is_aggregated() => RetrievalAggregation::AtHub(gathering),
            Ok(_) | Err(_) => RetrievalAggregation::AsAnswered,
        }
    }
}

/// How a temporal retrieval reaches its sources, and what aggregating its entity here reads of it.
#[derive(Clone, Copy)]
pub(crate) struct RetrievalRound<'a> {
    /// The service the local part is read and aggregated in.
    pub(crate) service: &'a TemporalService,
    /// The service that contacts every matching registration.
    pub(crate) forwarding: &'a FederationService,
    /// The branch the retrieval reads.
    pub(crate) target: &'a ContextTarget,
    /// The forwarded retrieval, naming the entity and the request context.
    pub(crate) request: ForwardRetrieveRequest<'a>,
    /// The retrieval's parameters.
    pub(crate) params: &'a AdmittedTemporalRequest,
    /// The request URI a failure names.
    pub(crate) instance: &'a Uri,
}

impl RetrievalRound<'_> {
    /// Ask every matching source for its part of the history: the instances of the window when `aggregation` gathers every instance in this round, the representation the client asked for otherwise, with the methods [`JudgingMethods`] adds. Beside the answers comes how their parts are put together.
    ///
    /// A source judges its own part, so it refuses the aggregates over an Attribute the client leaves out, one it never recorded, or one whose units it cannot combine. A refusal has every source asked for its instances instead, whose answers and warnings replace the first ones, and the merged instances are judged here.
    ///
    /// # Errors
    ///
    /// The clause 4.12 `TooManyResults` refusal when the sources answer with more instances than one request gathers, and the classified failure of a forwarding this broker's own store failed.
    pub(crate) async fn first(
        self,
        aggregation: RetrievalAggregation,
    ) -> Result<(ForwardReadOutcome<ForwardedTemporalEntities>, RetrievalAggregation), ProblemResponse> {
        let refused = match self.gap() {
            AggregateGap::Closed => RefusedAggregate::Reported,
            AggregateGap::Refusal | AggregateGap::Omission => RefusedAggregate::AskedAgain,
        };
        let outcome = match aggregation {
            RetrievalAggregation::AtHub(AggregationGathering::EveryInstance) => self.instances().await?,
            RetrievalAggregation::AsAnswered | RetrievalAggregation::AtHub(AggregationGathering::OverlapsAgain) => {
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
                if refused == RefusedAggregate::AskedAgain && !outcome.sources.refusing.is_empty() {
                    let instances = self.instances().await?;
                    return Ok((instances, RetrievalAggregation::AtHub(AggregationGathering::EveryInstance)));
                }
                outcome
            }
        };
        Ok((outcome, aggregation))
    }

    /// The methods the sources asked for their aggregates are asked for on this broker's account.
    fn judging_methods(self) -> JudgingMethods {
        JudgingMethods::of(self.params, SplitEntities::Complete)
    }

    /// What the aggregates of the sources leave open. Clause 5.7.3.4 knows no split entities, so `attrs` always travels.
    fn gap(self) -> AggregateGap {
        AggregateGap::of(self.params, SplitEntities::Complete)
    }

    /// Ask every matching source for the instances of the window, each answer read to the end of it.
    ///
    /// # Errors
    ///
    /// As for [`RetrievalRound::first`].
    async fn instances(self) -> Result<ForwardReadOutcome<ForwardedTemporalEntities>, ProblemResponse> {
        let budget = InstanceBudget::new(self.forwarding.max_query_instances());
        let forwarded = self.forwarding.forward_temporal_retrieve_history(self.target, self.request, &budget).await;
        forwarding_outcome(forwarded, self.instance)
    }

    /// The instances the sources hold of the attributes the aggregates are keyed by the value of, but those of `failing`, which gave no first answer; none without such a key. The sources are asked for them apart: a source that holds the key alone answers a retrieval naming other Attributes 404, and no source answers the value in effect when the window opens.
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
        let inside = asked_apart(self.params).then(|| self.params.key_instances_in_window(&keys.attributes, entities()));
        let before = self.params.key_instances_before_window(&keys.attributes, entities());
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
            let forwarded = self
                .forwarding
                .forward_temporal_retrieve(self.target, asked(before), RefusedAggregate::Reported)
                .await
                .map_err(QueryForwardingError::Federation);
            answered.extend(forwarding_outcome(forwarded, self.instance)?.results);
        }
        Ok(RetrievedKeys {
            keys: Some(keys),
            warnings: collect_temporal_warnings(&answered),
            documents: instance_documents(answered, self.request.entity_id),
        })
    }

    /// The entity's history put together from `local`, its local part, and `answered`, what the sources answered the first round with, each part narrowed to `window`; `None` when no part holds it. The parts are aggregated here once more than one holds the entity and the aggregated representation is asked for, and merged as answered otherwise. Beside the history come the clause 6.3.17 warnings of a second round and of the parts that could not be aggregated.
    ///
    /// # Errors
    ///
    /// The failures of a second round, the classified failure of compiling the retrieval or of an aggregation that exceeds its bound, and the refusal of an aggregate over merged instances that disagree in unit, family or value shape or that hold a requested Attribute a method is not defined for.
    pub(crate) async fn put_together(
        self,
        aggregation: RetrievalAggregation,
        local: RetrievedLocalPart,
        answered: Vec<ForwardedTemporalEntities>,
        window: TemporalWindow,
        failing: &[Identifier],
    ) -> Result<(Option<TemporalHistory>, Vec<NgsiLdWarning>), ProblemResponse> {
        let local_part = local.membership();
        let (mut parts, mut warnings) = self.gather_parts(aggregation, local_part, answered).await?;
        let keys = match (&parts, local_part) {
            (RetrievedParts::Merged(_), LocalPart::Excluded | LocalPart::KeysAlone(_)) => RetrievedKeys::default(),
            (RetrievedParts::Merged(_), LocalPart::Included) | (RetrievedParts::AggregatedHere(_), _) => self.key_instances(failing).await?,
        };
        let RetrievedKeys {
            keys,
            documents,
            warnings: asking,
        } = keys;
        warnings.extend(asking);
        if !documents.is_empty() && matches!(parts, RetrievedParts::Merged(_)) {
            parts = RetrievedParts::AggregatedHere(Vec::new());
        }
        let parts = parts;
        let local_part = match (local_part, keys) {
            (LocalPart::Excluded, Some(keys)) => LocalPart::KeysAlone(keys.of_an_unselected_part),
            (local_part, _) => local_part,
        };
        let history = match parts {
            RetrievedParts::Merged(answered) => {
                let local = local.decided_alone().with_instance(self.instance)?;
                merge_temporal_retrieve_results(local, answered, window)
            }
            RetrievedParts::AggregatedHere(answered) => {
                let (aggregated, aggregation_warnings) = self.aggregate_here(local_part, answered, documents).await?;
                warnings.extend(aggregation_warnings);
                match aggregated {
                    Some(history) => Some(history),
                    // A local part holding nothing in the window still answers, as the merge would have it.
                    None => local.decided_alone().with_instance(self.instance)?,
                }
            }
        };
        Ok((history, warnings))
    }

    /// How the parts of the retrieved entity are put together, given what the sources answered the first round with. Under [`AggregationGathering::OverlapsAgain`] the instances are asked in a second round, whose clause 6.3.17 warnings come back beside the parts, once more than one part holds the entity or the aggregates of the one that does leave a requested Attribute unjudged.
    ///
    /// # Errors
    ///
    /// The failures of the second round, and the classified failure of expanding a name the retrieval or an answer carries.
    async fn gather_parts(
        self,
        aggregation: RetrievalAggregation,
        local: LocalPart,
        mut answered: Vec<ForwardedTemporalEntities>,
    ) -> Result<(RetrievedParts, Vec<NgsiLdWarning>), ProblemResponse> {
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
        match aggregation {
            RetrievalAggregation::AtHub(AggregationGathering::EveryInstance) if answering > 0 => {
                Ok((RetrievedParts::AggregatedHere(instance_documents(answered, self.request.entity_id)), Vec::new()))
            }
            RetrievalAggregation::AtHub(AggregationGathering::OverlapsAgain) if held_parts > 1 || !unjudged.is_empty() => {
                let regathered = self.instances().await?;
                let warnings = collect_temporal_warnings(&regathered.results);
                let parts = instance_documents(regathered.results, self.request.entity_id);
                if parts.is_empty() {
                    return Ok((RetrievedParts::Merged(answered), warnings));
                }
                Ok((RetrievedParts::AggregatedHere(parts), warnings))
            }
            RetrievalAggregation::AsAnswered | RetrievalAggregation::AtHub(AggregationGathering::EveryInstance | AggregationGathering::OverlapsAgain) => {
                Ok((RetrievedParts::Merged(answered), Vec::new()))
            }
        }
    }

    /// The entity aggregated over `answered` and, when `local` includes it, its local instances, grouped by `keys` as well as by the keys held here; `None` when no part holds an instance of the window.
    ///
    /// # Errors
    ///
    /// The classified failure of compiling the retrieval, of an aggregation that exceeds its bound, or of one over instances that disagree in unit, family or value shape or that hold a requested Attribute a method is not defined for.
    async fn aggregate_here(
        self,
        local: LocalPart,
        answered: Vec<TemporalDocument>,
        keys: Vec<TemporalDocument>,
    ) -> Result<(Option<TemporalHistory>, Vec<NgsiLdWarning>), ProblemResponse> {
        let reading = QueryReading {
            context: self.request.context,
            language_targeting: self.service.language_targeting(),
        };
        let parts = vec![EntityParts {
            entity_id: self.request.entity_id.clone(),
            local,
            answered,
            keys,
        }];
        let (entities, warnings) = render_merged_instances(self.service, self.target, self.params, reading, parts, self.instance).await?;
        Ok((entities.into_iter().next(), warnings))
    }
}

/// Whether the key instances of the window are asked for beside the first answers: the sources answer a retrieval `params` narrows without the ones `attrs`, the filters and the `datasetId`s leave out.
fn asked_apart(params: &TemporalQueryParameters) -> bool {
    params.attrs.is_some() || params.narrows_merged_instances()
}

/// The value keys of a retrieval, and what the sources hold of them.
#[derive(Default)]
pub(crate) struct RetrievedKeys {
    /// The keys; `None` when no attribute keys the aggregates.
    keys: Option<ValueKeys>,
    /// The instances the sources answered of them.
    documents: Vec<TemporalDocument>,
    /// The clause 6.3.17 warnings of asking for them.
    warnings: Vec<NgsiLdWarning>,
}

/// What the parts of a retrieved entity are put together as.
enum RetrievedParts {
    /// The answers, merged with the local history as they are.
    Merged(Vec<ForwardedTemporalEntities>),
    /// The instances every source answered, aggregated here with the local ones.
    AggregatedHere(Vec<TemporalDocument>),
}

/// Every document of `entity_id` that `sources` answered with instances, taken from them; an aggregate holds no
/// instance, and a document of another entity is no part of the one retrieved, so both are left out.
fn instance_documents(sources: Vec<ForwardedTemporalEntities>, entity_id: &Identifier) -> Vec<TemporalDocument> {
    sources
        .into_iter()
        .flat_map(|source| source.entities)
        .filter_map(|entity| match entity {
            TemporalHistory::Instances(document) => Some(document),
            TemporalHistory::Aggregates(_) => None,
        })
        .filter(|document| document.id() == Some(entity_id))
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::{
        temporal::retrieve_aggregation::{RetrievalAggregation, instance_documents},
        test_history::held_history,
    };
    use andromeda_federation::{aggregation_gathering::AggregationGathering, outcome::ForwardedTemporalEntities};
    use andromeda_ngsi_ld_lexicon::{identifier::Identifier, temporal_format::TemporalFormat};
    use andromeda_ngsi_ld_model::registration::forwarding_mode::ForwardingMode;
    use andromeda_ngsi_ld_request::{query::temporal::TemporalQueryParameters, representation_parameter::WrittenValue};
    use sonic_rs::json;

    fn asking(format: TemporalFormat) -> TemporalQueryParameters {
        TemporalQueryParameters {
            format: Some(WrittenValue::Supported(format)),
            ..TemporalQueryParameters::default()
        }
    }

    /// Clause 5.7.3.4: only an aggregated representation is built from the merged instances, so only it is aggregated here, gathered as the deployment says.
    #[test]
    fn only_an_aggregated_retrieval_is_aggregated_at_the_hub() {
        for gathering in [AggregationGathering::EveryInstance, AggregationGathering::OverlapsAgain] {
            pretty_assertions::assert_eq!(
                RetrievalAggregation::of(&asking(TemporalFormat::AggregatedValues), gathering),
                RetrievalAggregation::AtHub(gathering)
            );
            pretty_assertions::assert_eq!(
                RetrievalAggregation::of(&asking(TemporalFormat::GroupedValues), gathering),
                RetrievalAggregation::AtHub(AggregationGathering::EveryInstance)
            );
            for format in [TemporalFormat::Normalized, TemporalFormat::TemporalValues] {
                pretty_assertions::assert_eq!(RetrievalAggregation::of(&asking(format), gathering), RetrievalAggregation::AsAnswered);
            }
            pretty_assertions::assert_eq!(
                RetrievalAggregation::of(&TemporalQueryParameters::default(), gathering),
                RetrievalAggregation::AsAnswered
            );
        }
    }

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
}
