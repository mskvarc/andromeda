//! Aggregating at this broker the entity of a temporal retrieval that is held in more than one part, when the aggregated representation is asked for (clauses 4.5.19 and 5.7.3.4).
//!
//! Clause 5.7.3.4 merges each source's answer into S1 "according to the algorithm defined in clause 4.5.5" and builds the representation last, from "the set of Attribute Instances that are in S1": the aggregates are of the merged instances. A holder's aggregate of its own part is the entity's only while no other part exists, so an entity held in more than one part is aggregated here over the instances of every part, this broker's own included. The deployment's [`AggregationGathering`] decides how the instances are asked for: in the one forwarded round, or in a second round once the first showed more than one part, a source did not aggregate its own, or its aggregates say too little of a requested Attribute to judge it.

use crate::temporal::{
    ProblemResponse,
    ResultInstanceExt,
    TemporalQueryParameters,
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
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::temporal::{
    temporal_document::{MergeMode, TemporalDocument},
    temporal_history::TemporalHistory,
};
use andromeda_ngsi_ld_query::temporal::window::TemporalWindow;
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use andromeda_temporal::{
    error::TemporalError,
    instance_narrowing::InstanceNarrowing,
    merged_parts::{EntityParts, LocalPart},
    query_reading::QueryReading,
    service::{TemporalRange, TemporalService},
};
use axum::http::Uri;
use chrono::DateTime;
use std::{collections::BTreeMap, num::NonZeroU32};

/// How a federated temporal retrieval reads its sources and puts their parts together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RetrievalAggregation {
    /// The representation asked for is not aggregated: the sources answer in it and their answers are merged with the local one.
    AsAnswered,
    /// The aggregated representation is asked for: an entity held in more than one part is aggregated here, its instances gathered as the gathering says.
    AtHub(AggregationGathering),
}

impl RetrievalAggregation {
    /// How the retrieval of `params` reads its sources, an aggregated one gathering the instances as `gathering` says. A grouped one always gathers them all: clause 4.5.19 has no grouping, so no source can be asked for it. So does a page that owes its Attributes different numbers of instances: a source knows one `lastN` for all it is asked for, and an aggregate can't be cut to fewer instances than it is of.
    pub(crate) fn of(params: &TemporalQueryParameters, gathering: AggregationGathering) -> RetrievalAggregation {
        match params.parse_format() {
            Ok(format) if format.is_grouped() || (format.is_aggregated() && owes_unlike_numbers(params)) => {
                RetrievalAggregation::AtHub(AggregationGathering::EveryInstance)
            }
            Ok(format) if format.is_aggregated() => RetrievalAggregation::AtHub(gathering),
            Ok(_) | Err(_) => RetrievalAggregation::AsAnswered,
        }
    }
}

/// Whether the pages before this one of `params` left some of what it is asked for owed more instances than the rest.
fn owes_unlike_numbers(params: &TemporalQueryParameters) -> bool {
    params
        .page_last_n
        .as_ref()
        .is_some_and(|owed| owed.entries().iter().any(|entry| entry.owed != owed.most()))
}

/// The retrieval of `params` over `parts`, which owes its Attributes unlike numbers of instances, taken apart: for each number, the Attributes owed it with their share of the parts.
fn owed_apart(params: &AdmittedTemporalRequest, parts: &EntityParts) -> Vec<(AdmittedTemporalRequest, EntityParts)> {
    let mut alike: BTreeMap<u32, Vec<AttributeName>> = BTreeMap::new();
    let owed = params.page_last_n.iter();
    for (number, name) in owed.flat_map(|owed| owed.attributes().into_iter().map(|name| (owed.of_every_dataset(name), name))) {
        alike.entry(number).or_default().push(name.clone()); // clone: each number is asked for by a request of its own
    }
    let apart = alike.into_iter().filter_map(|(owed, attributes)| {
        let share = |document: &TemporalDocument| {
            let mut document = document.clone(); // clone: each number is aggregated over documents of its own
            document.retain_attributes(|name| name.is_scope() || attributes.contains(name));
            document
        };
        let share = EntityParts {
            entity_id: parts.entity_id.clone(), // clone: each part names its entity
            local: parts.local,
            answered: parts.answered.iter().map(share).collect(),
            keys: parts.keys.clone(), // clone: the keys group the aggregates of every Attribute
        };
        Some((params.over_the_last(NonZeroU32::new(owed)?, attributes), share))
    });
    apart.collect()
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
                let parts = self.parts(local_part, answered, documents);
                let (aggregated, aggregation_warnings) = self.aggregated_here(anchored.as_ref().unwrap_or(self.params), parts).await?;
                warnings.extend(aggregation_warnings);
                match aggregated {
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

#[cfg(test)]
mod tests {
    use crate::{
        temporal::retrieve_aggregation::{RetrievalAggregation, owed_apart},
        test_history::held_history,
    };
    use andromeda_federation::aggregation_gathering::AggregationGathering;
    use andromeda_ngsi_ld_lexicon::temporal_format::TemporalFormat;
    use andromeda_ngsi_ld_model::temporal::temporal_document::TemporalDocument;
    use andromeda_ngsi_ld_request::{
        query::temporal::{TemporalQueryParameters, admitted::AdmittedTemporalRequest},
        representation_parameter::WrittenValue,
    };
    use andromeda_temporal::merged_parts::{EntityParts, LocalPart};
    use sonic_rs::json;
    use std::num::NonZeroU32;

    fn asking(format: TemporalFormat) -> TemporalQueryParameters {
        TemporalQueryParameters {
            format: Some(WrittenValue::Supported(format)),
            ..TemporalQueryParameters::default()
        }
    }

    /// A source knows one `lastN`, so only a page that owes every Attribute the same number can leave the aggregates to it.
    #[test]
    fn a_page_that_owes_unlike_numbers_is_aggregated_at_the_hub() {
        for (owed, gathering) in [
            ("1200 fuel|200 speed", AggregationGathering::EveryInstance),
            ("200 fuel|200 speed", AggregationGathering::OverlapsAgain),
            ("1200 fuel", AggregationGathering::OverlapsAgain),
        ] {
            let mut params = asking(TemporalFormat::AggregatedValues);
            params.page_last_n = Some(owed.parse().expect("a list of owed instances"));
            pretty_assertions::assert_eq!(
                RetrievalAggregation::of(&params, AggregationGathering::OverlapsAgain),
                RetrievalAggregation::AtHub(gathering),
                "{owed}"
            );
            params.format = Some(WrittenValue::Supported(TemporalFormat::TemporalValues));
            pretty_assertions::assert_eq!(
                RetrievalAggregation::of(&params, AggregationGathering::OverlapsAgain),
                RetrievalAggregation::AsAnswered,
                "{owed}"
            );
        }
    }

    #[tokio::test]
    async fn the_parts_are_shared_out_by_the_number_their_attributes_are_owed() {
        let read = |hour: u32| json!([{"type": "Property", "value": 1, "observedAt": format!("2026-11-06T{hour:02}:00:00Z")}]);
        let answered = held_history(json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "scope": [{"type": "Property", "value": "/a", "observedAt": "2026-11-06T08:00:00Z"}],
            "https://example.com/fuel": read(8),
            "https://example.com/speed": read(12),
            "https://example.com/brand": read(12),
        }))
        .await;
        let parts = EntityParts {
            entity_id: "urn:ngsi-ld:Vehicle:1".parse().expect("a valid identifier"),
            local: LocalPart::Included,
            answered: answered.into_instances().into_iter().collect(),
            keys: Vec::new(),
        };
        let mut params = AdmittedTemporalRequest::unfiltered(asking(TemporalFormat::AggregatedValues)).expect("a request without a filter");
        let owed = "12 https://example.com/fuel|2 https://example.com/speed|2 https://example.com/brand";
        params.set_owed(owed.parse().expect("a list of owed instances"));
        let shared: Vec<(Option<u32>, Vec<String>, Vec<String>)> = owed_apart(&params, &parts)
            .into_iter()
            .map(|(params, parts)| {
                assert!(params.page_last_n.is_none());
                let asked = params.attrs.iter().flatten().map(ToString::to_string).collect();
                let mut held: Vec<String> = parts
                    .answered
                    .iter()
                    .flat_map(TemporalDocument::named_attributes)
                    .map(ToString::to_string)
                    .collect();
                held.sort();
                (params.last_n.map(NonZeroU32::get), asked, held)
            })
            .collect();
        let [fuel, speed, brand] = ["fuel", "speed", "brand"].map(|name| format!("https://example.com/{name}"));
        pretty_assertions::assert_eq!(
            shared,
            [
                (Some(2), vec![speed.clone(), brand.clone()], vec![brand, speed]),
                (Some(12), vec![fuel.clone()], vec![fuel]),
            ]
        );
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
