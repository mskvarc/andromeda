//! Aggregating at this broker the entity of a temporal retrieval that is held in more than one part, when the aggregated representation is asked for (clauses 4.5.19 and 5.7.3.4).
//!
//! Clause 5.7.3.4 merges each source's answer into S1 "according to the algorithm defined in clause 4.5.5" and builds the representation last, from "the set of Attribute Instances that are in S1": the aggregates are of the merged instances. A holder's aggregate of its own part is the entity's only while no other part exists, so an entity held in more than one part is aggregated here over the instances of every part, this broker's own included. The deployment's [`AggregationGathering`] decides how the instances are asked for: in the one forwarded round, or in a second round once the first showed more than one part, a source did not aggregate its own, or its aggregates say too little of a requested Attribute to judge it.

use crate::temporal::{
    ProblemResponse,
    ResultInstanceExt,
    TemporalQueryParameters,
    aggregate_gap::AggregateGap,
    answer_period::SourceAggregates,
    complete_history::HistoryCompleteness,
    query::{
        hub_aggregation::render_merged_instances,
        keyed_local_parts::{KeyedRendering, with_streams_past_the_page},
    },
    retrieve_local_part::{LocalHistory, RetrievedLocalPart},
    retrieved_anchor::{AnchoredParts, laid_from},
    retrieved_answers::{GatheredParts, RetrievedParts},
    retrieved_keys::RetrievedKeys,
    whole_range_cut::WholeRangeCut,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity_map::contribution::SourceContribution;
use andromeda_federation::{
    FederationService,
    aggregation_gathering::AggregationGathering,
    instance_budget::InstanceBudget,
    request::ForwardRetrieveRequest,
    split_entities::SplitEntities,
    temporal_result::{SourceNarrowing, join_scope_in_force, merge_temporal_retrieve_results},
};
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::temporal::window::TemporalWindow;
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use andromeda_temporal::{
    error::TemporalError,
    merged_parts::{EntityParts, LocalPart},
    query_reading::QueryReading,
    service::{TemporalRange, TemporalService},
};
use axum::http::Uri;
use chrono::DateTime;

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
    /// The instances the sources may answer with, over every request for them.
    pub(crate) gathered: &'a InstanceBudget,
    /// The request URI a failure names.
    pub(crate) instance: &'a Uri,
}

impl RetrievalRound<'_> {
    /// Ask every matching source for its part of the history: the instances of the window when `aggregation` gathers every instance in this round, the representation the client asked for otherwise, with the methods [`JudgingMethods`] adds. Beside the answers comes how their parts are put together.
    ///
    /// A source judges its own part, so it refuses the aggregates over an Attribute the client leaves out, one it never recorded, or one whose units it cannot combine, and one that supports no aggregated representation refuses them all (clause 6.3.7). A refusal has every source asked for its instances instead, whose answers and warnings replace the first ones, and the merged instances are judged here. The 501 of the one source holding all of the data stays the outcome's when that source gives no instances either.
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
                    let mut instances = self.instances().await?;
                    let sources = &mut instances.sources;
                    // What the sources make of the requested Attributes is what they said of the aggregates.
                    sources.asked = outcome.sources.asked;
                    let declined = declined_altogether(outcome.sources.single_source_status, &sources.refusing, &sources.failing);
                    sources.single_source_status = declined.or(sources.single_source_status);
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

    /// The entity's history put together from `parts`, its local part and what the sources answered the first round with, each narrowed to `window`. The parts are aggregated here once more than one holds the entity and the aggregated representation is asked for, and merged as answered otherwise. A local part no source holds a part beside is aggregated again over the periods of its page once a source holds the keys of its groups.
    ///
    /// # Errors
    ///
    /// The failures of a second round, the classified failure of compiling the retrieval or of an aggregation that exceeds its bound, and the refusal of an aggregate over merged instances that disagree in unit, family or value shape or that hold a requested Attribute a method is not defined for.
    pub(crate) async fn put_together(
        self,
        aggregation: RetrievalAggregation,
        AnchoredParts {
            local: LocalHistory {
                part: local,
                scope_in_force,
                range,
                ..
            },
            answered,
            anchor,
            mut warnings,
        }: AnchoredParts,
        window: TemporalWindow,
        failing: &[Identifier],
    ) -> Result<AssembledHistory, ProblemResponse> {
        let local_part = local.membership();
        let GatheredParts {
            parts,
            completeness,
            cut,
            warnings: gathering,
        } = self.gather_parts(aggregation, local_part, answered, range).await?;
        warnings.extend(gathering);
        let RetrievedKeys {
            keys,
            documents,
            warnings: asking,
            contributions,
        } = match (&parts, local_part) {
            (RetrievedParts::Merged(_), LocalPart::Excluded | LocalPart::KeysAlone(_)) => RetrievedKeys::default(),
            (RetrievedParts::Merged(_), LocalPart::Included) | (RetrievedParts::AggregatedHere(_), _) => Box::pin(self.key_instances(failing)).await?,
        };
        warnings.extend(asking);
        let mut computed_there = SourceAggregates::default();
        let history = match parts {
            RetrievedParts::Merged(_) if !documents.is_empty() => {
                let anchored = anchor.map(|anchor| laid_from(self.params, anchor));
                let params = anchored.as_ref().unwrap_or(self.params);
                let (regrouped, regrouping_warnings) = self.regroup(params, local, range, documents).await?;
                warnings.extend(regrouping_warnings);
                regrouped
            }
            RetrievedParts::Merged(answered) => {
                let local = self.over_the_page(local, cut.as_ref()).await?;
                let local = local.decided_alone().with_instance(self.instance)?;
                computed_there = SourceAggregates::of(self.params, &answered, |_| local_part == LocalPart::Included);
                // Clause 5.7.3.4 knows no split entities, so a source is told all of the retrieval but its `pick` and `omit`.
                let versions = self.versions_beside(local_part, &answered).await?;
                let narrowing = SourceNarrowing {
                    held: Some(&versions),
                    ..SourceNarrowing::of(self.params, SplitEntities::Complete)
                        .map_err(TemporalError::from)
                        .with_instance(self.instance)?
                };
                let mut merged = merge_temporal_retrieve_results(local, answered, narrowing);
                if let (Some(entity), Some(scope)) = (&mut merged, &scope_in_force) {
                    join_scope_in_force(entity, scope, window);
                }
                merged
            }
            RetrievedParts::AggregatedHere(answered) => {
                let local_part = match (local_part, keys) {
                    (LocalPart::Excluded, Some(keys)) => LocalPart::KeysAlone(keys.of_an_unselected_part),
                    (local_part, _) => local_part,
                };
                // A holder that didn't say where its part starts may have answered an instance before the others'.
                let answered_from = answered
                    .iter()
                    .filter_map(|document| document.instant_span(window.timeproperty))
                    .map(|(earliest, _)| earliest);
                let anchored = anchor.map(|anchor| laid_from(self.params, answered_from.fold(anchor, DateTime::min)));
                let parts = vec![self.parts(local_part, answered, documents)];
                let (aggregated, aggregation_warnings) = render_merged_instances(
                    self.service,
                    self.target,
                    anchored.as_ref().unwrap_or(self.params),
                    self.reading(),
                    parts,
                    InstanceNarrowing::ByEachHolder,
                    self.instance,
                )
                .await?;
                warnings.extend(aggregation_warnings);
                match aggregated.into_iter().next() {
                    Some(history) => Some(history),
                    // A local part holding nothing in the window still answers, as the merge would have it.
                    None => local.decided_alone().with_instance(self.instance)?,
                }
            }
        };
        Ok(AssembledHistory {
            history,
            completeness,
            cut,
            computed_there,
            warnings,
            contributions,
        })
    }

    /// The entity of `parts` with the aggregates `params` asks for of the instances of all of them. Where the pages before left its Attributes owed unlike numbers of instances, those owed one number are aggregated apart from the others: an aggregation knows one `lastN`.
    ///
    /// # Errors
    ///
    /// As for [`render_merged_instances`].
    async fn aggregated_here(
        self,
        params: &AdmittedTemporalRequest,
        parts: EntityParts,
    ) -> Result<(Option<TemporalHistory>, Vec<NgsiLdWarning>), ProblemResponse> {
        let apart = if owes_unlike_numbers(params) {
            owed_apart(params, &parts)
        } else {
            vec![(params.clone(), parts)] // clone: the others are requests of their own
        };
        let mut whole: Option<TemporalHistory> = None;
        let mut warnings = Vec::new();
        for (params, parts) in apart {
            let parts = vec![parts];
            let narrowing = InstanceNarrowing::ByEachHolder;
            let rendering = render_merged_instances(self.service, self.target, &params, self.reading(), parts, narrowing, self.instance);
            let (aggregated, aggregation_warnings) = Box::pin(rendering).await?;
            warnings.extend(aggregation_warnings);
            for history in aggregated {
                match &mut whole {
                    Some(whole) => whole.merge(history, MergeMode::Inclusive, params.timeproperty_or_default()),
                    None => whole = Some(history),
                }
            }
        }
        Ok((whole, warnings))
    }

    /// The local part of the entity, read under `params` on the page of `range`, grouped again by the key instances `keys` as well as by the ones held here.
    ///
    /// # Errors
    ///
    /// The failures of [`KeyedRendering::render`], and the refusal of a part that no key lets aggregate.
    async fn regroup(
        self,
        params: &AdmittedTemporalRequest,
        local: RetrievedLocalPart,
        range: Option<TemporalRange>,
        keys: Vec<TemporalDocument>,
    ) -> Result<(Option<TemporalHistory>, Vec<NgsiLdWarning>), ProblemResponse> {
        let rendering = KeyedRendering {
            service: self.service,
            target: self.target,
            params,
            reading: self.reading(),
            range,
            instance: self.instance,
        };
        let parts = vec![self.parts(LocalPart::Included, Vec::new(), keys)];
        let (on_the_page, unread) = match &local {
            RetrievedLocalPart::Refused(_) => (Vec::new(), parts),
            RetrievedLocalPart::Held(_) | RetrievedLocalPart::Absent => (parts, Vec::new()),
        };
        let (regrouped, warnings) = rendering.render(on_the_page, unread).await?;
        let history = match (local, regrouped.into_iter().next()) {
            (RetrievedLocalPart::Held(mut held), Some(regrouped)) => {
                with_streams_past_the_page(&mut held, regrouped);
                Some(*held)
            }
            (RetrievedLocalPart::Absent | RetrievedLocalPart::Refused(_), Some(regrouped)) => Some(regrouped),
            (local, None) => local.decided_alone().with_instance(self.instance)?,
        };
        Ok((history, warnings))
    }

    /// The parts the retrieved entity is aggregated over: `answered` and, as `local` says, its local instances, grouped by `keys` as well as by the keys held here.
    fn parts(self, local: LocalPart, answered: Vec<TemporalDocument>, keys: Vec<TemporalDocument>) -> EntityParts {
        EntityParts {
            entity_id: self.request.entity_id.clone(),
            local,
            answered,
            keys,
        }
    }

    /// How the retrieval's text is read.
    pub(super) const fn reading(&self) -> QueryReading<'_> {
        QueryReading {
            context: self.request.context,
            language_targeting: self.service.language_targeting(),
        }
    }

    /// How the parts of the retrieved entity are put together, given what the sources answered the first round with. Under [`AggregationGathering::OverlapsAgain`] the instances are asked in a second round, whose clause 6.3.17 warnings come back beside the parts, once more than one part holds the entity, or the one that does answered instances in place of aggregates, having disregarded the representation it was asked for, or left a requested Attribute unjudged.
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
        let unaggregated = answered.iter().flat_map(|source| &source.entities).any(|entity| entity.instances().is_some());
        match aggregation {
            RetrievalAggregation::AtHub(AggregationGathering::EveryInstance) if answering > 0 => {
                Ok((RetrievedParts::AggregatedHere(instance_documents(answered, self.request.entity_id)), Vec::new()))
            }
            RetrievalAggregation::AtHub(AggregationGathering::OverlapsAgain) if held_parts > 1 || unaggregated || !unjudged.is_empty() => {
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
}

/// A retrieved entity put together from its parts.
pub(crate) struct AssembledHistory {
    /// The history; `None` when no part holds the entity.
    pub(crate) history: Option<TemporalHistory>,
    /// How far into the window it is complete.
    pub(super) completeness: HistoryCompleteness,
    /// The part of the window its aggregates are of, where that is not all of it.
    pub(super) cut: Option<WholeRangeCut>,
    /// The aggregates in it that a source computed.
    pub(super) computed_there: SourceAggregates,
    /// The clause 6.3.17 warnings of a second round, and of the parts that could not be aggregated.
    pub(crate) warnings: Vec<NgsiLdWarning>,
    /// What the sources asked for the keys of its aggregates contributed.
    pub(crate) contributions: Vec<SourceContribution>,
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
pub(super) fn instance_documents(sources: Vec<ForwardedTemporalEntities>, entity_id: &Identifier) -> Vec<TemporalDocument> {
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
    use crate::temporal::retrieve_aggregation::RetrievalAggregation;
    use andromeda_federation::aggregation_gathering::AggregationGathering;
    use andromeda_ngsi_ld_lexicon::temporal_format::TemporalFormat;
    use andromeda_ngsi_ld_request::{query::temporal::TemporalQueryParameters, representation_parameter::WrittenValue};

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
}
