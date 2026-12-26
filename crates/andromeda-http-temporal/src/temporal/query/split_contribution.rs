//! The entities a Context Source contributed a part of to a split temporal
//! query, and the filters decided over their gathered parts (clause 5.7.4.4).
//!
//! Under `splitEntities` the value, geo and scope filters are applied "after
//! the Entity information from different Context Sources and local
//! information, if there is any, has been aggregated". An entity no source
//! answered with has no part outside this broker, so the local query keeps
//! deciding it in the store; only the entities a source answered the window
//! or a Scope probe with are exempt locally and judged here, over every
//! part, once the sources have answered. An entity holding nothing inside the
//! window in any part is never answered, since the judgement only drops
//! entities.
//!
//! The last step of clause 5.7.4.4 includes "only the Attribute instances (up
//! to lastN) ... which meet the temporal, query and geoquery restrictions", and
//! step S8 before it keeps those of the datasets the query names. `lastN` and
//! the page therefore count the instances that remain once the kept entity's
//! merged instances are narrowed. No part may therefore stop at its
//! own last n instances or its own page, and every part of a contributed
//! entity is gathered whole before anything is bounded.

use crate::temporal::{
    ProblemResponse,
    ResultInstanceExt,
    TemporalQueryParameters,
    collect_temporal_warnings,
    query::{
        filter_decision::FilterDecision,
        forwarding::{ForwardedHistory, HistoryReach},
        hub_aggregation::render_merged_instances,
        in_effect_gathering::{InEffectGathering, instance_documents},
        key_instances::GatheredKeys,
        merged_history::{MergedTemporalHistory, RemoteParts, merge_forwarded_history},
        versions_beside::versions_beside_the_parts,
    },
    whole_range_cut::WholeRangeCut,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_failure_classification::linked_resolution_warning::with_linked_resolution_warnings;
use andromeda_federation::{aggregation_gathering::AggregationGathering, split_entities::SplitEntities, temporal_result::emptied_at_a_source};
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, temporal_format::TemporalFormat};
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::{
    filter::language_targeting::LanguageTargeting,
    temporal::{
        contributed_entities::{ContributedEntities, ContributedRendering},
        emptied_entity::EmptiedEntity,
        scope_standing::ScopeStanding,
    },
};
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use andromeda_temporal::{
    instance_narrowing::InstanceNarrowing,
    local_in_effect::LocalInEffect,
    merged_parts::EntityParts,
    query_reading::QueryReading,
    service::TemporalService,
    split_settlement::{AnsweredParts, SplitSettlement},
};
use axum::http::Uri;
use std::collections::HashSet;

/// How a split query gathers and renders the entities a source contributed to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ContributionShape {
    /// The sources answer in the representation the client asked for, and
    /// their answers are merged with the local one.
    AsAnswered,
    /// The query is split and carries a filter, which clause 5.7.4.4 applies
    /// after the merge: every part of a contributed entity is gathered
    /// whole, the sources answering every instance of the window and the local
    /// read reading all of it, and the filters, the narrowing of the instances,
    /// `lastN` and the page are decided here over the merged instances, which
    /// the entity is rendered from as the representation says.
    GatheredWhole(GatheredRepresentation),
    /// The query asks for an aggregated representation and narrows no instance
    /// after the merge: an entity held in more than one part is aggregated
    /// here over the instances of every part (clause 5.7.4.4), found as the
    /// deployment's gathering says. A grouped one is always aggregated here:
    /// clause 4.5.19 has no grouping, so no source can be asked for it.
    HubAggregated(AggregationGathering),
}

/// What an entity gathered whole is rendered as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GatheredRepresentation {
    /// Its merged instances, narrowed and bounded here.
    Instances,
    /// The aggregates of its merged instances, computed here (clause 5.7.4.4,
    /// "aggregated values of Attribute instances").
    Aggregates,
}

impl ContributionShape {
    /// The shape `params` takes under `filtering`, an aggregated one gathering
    /// the instances of entities held in several parts as `gathering` says.
    pub(crate) fn of(filtering: SplitEntities, params: &TemporalQueryParameters, gathering: AggregationGathering) -> ContributionShape {
        let format = params.parse_format().ok();
        let aggregated = format.as_ref().is_some_and(TemporalFormat::is_aggregated);
        let gathering = if format.as_ref().is_some_and(TemporalFormat::is_grouped) {
            AggregationGathering::EveryInstance
        } else {
            gathering
        };
        match filtering {
            SplitEntities::Split if params.filters_merged_entities() && aggregated => ContributionShape::GatheredWhole(GatheredRepresentation::Aggregates),
            SplitEntities::Split if params.filters_merged_entities() => ContributionShape::GatheredWhole(GatheredRepresentation::Instances),
            SplitEntities::Split | SplitEntities::Complete if aggregated => ContributionShape::HubAggregated(gathering),
            SplitEntities::Split | SplitEntities::Complete => ContributionShape::AsAnswered,
        }
    }

    /// How much of each source's history is read, `scope` saying whether a query
    /// whose entities are gathered whole has a use for their Scope.
    pub(crate) const fn reach(self, scope: ScopeStanding) -> HistoryReach {
        match self {
            ContributionShape::AsAnswered | ContributionShape::HubAggregated(AggregationGathering::OverlapsAgain) => HistoryReach::AsAnswered,
            ContributionShape::GatheredWhole(_) => HistoryReach::Complete(scope),
            ContributionShape::HubAggregated(AggregationGathering::EveryInstance) => HistoryReach::Complete(ScopeStanding::LeftOut),
        }
    }

    /// How the local read renders a contributed entity.
    pub(crate) const fn rendering(self) -> ContributedRendering {
        match self {
            ContributionShape::AsAnswered | ContributionShape::HubAggregated(AggregationGathering::EveryInstance | AggregationGathering::OverlapsAgain) => {
                ContributedRendering::Local
            }
            ContributionShape::GatheredWhole(GatheredRepresentation::Instances) => ContributedRendering::WholeWindow,
            ContributionShape::GatheredWhole(GatheredRepresentation::Aggregates) => ContributedRendering::Merged,
        }
    }

    /// Whether the sources' entities join the local ones.
    pub(crate) const fn remote_parts(self) -> RemoteParts {
        match self {
            ContributionShape::AsAnswered
            | ContributionShape::HubAggregated(AggregationGathering::OverlapsAgain)
            | ContributionShape::GatheredWhole(GatheredRepresentation::Instances) => RemoteParts::Merged,
            ContributionShape::GatheredWhole(GatheredRepresentation::Aggregates) | ContributionShape::HubAggregated(AggregationGathering::EveryInstance) => {
                RemoteParts::RenderedApart
            }
        }
    }
}

/// Render every contributed entity the filters kept with the aggregates of
/// its merged instances, grouped by what `keys` holds of it too, when the shape
/// asks for it; `None` otherwise. The local part of one is among them when the
/// local read selected it, and an answer without an instance is none of its
/// parts, for its source left out nothing it holds in the interval.
///
/// # Errors
///
/// The classified failure of compiling the query, of an aggregation that
/// exceeds its bound, or of one over merged instances that disagree in unit,
/// family or value shape.
async fn render_contributions(
    service: &TemporalService,
    request: SettledRequest<'_>,
    merge: ContributionMerge<'_>,
    settlement: Option<&SplitSettlement>,
    keys: &mut GatheredKeys,
    instance: &Uri,
) -> Result<Option<(Vec<TemporalHistory>, Vec<NgsiLdWarning>)>, ProblemResponse> {
    let (ContributionShape::GatheredWhole(GatheredRepresentation::Aggregates), Some(history)) = (merge.shape, request.forwarded) else {
        return Ok(None);
    };
    let retained = settlement.into_iter().flat_map(|settlement| &settlement.retained);
    // clone: the settlement still says which entities it retained once they are rendered
    let mut parts: Vec<EntityParts> = retained
        .cloned()
        .map(|entity_id| keys.parts_of(entity_id, Vec::new(), merge.held_here))
        .collect();
    if parts.is_empty() {
        return Ok(None);
    }
    let narrowing = settlement
        .and_then(|settlement| settlement.narrowing.as_ref())
        .map_or(InstanceNarrowing::ByEachHolder, InstanceNarrowing::AfterTheMerge);
    let emptied = emptied_at_a_source(request.params, merge.filtering);
    for answer in instance_documents(&history.sources).filter(|answer| answer.instance_count() > 0 || emptied == EmptiedEntity::Answered) {
        let Some(entity_id) = answer.id() else {
            continue;
        };
        if let Some(part) = parts.iter_mut().find(|part| part.entity_id == *entity_id) {
            // clone: the sources' answers stay with the history their warnings and contributions are read from
            part.answered.push(answer.clone());
        }
    }
    render_merged_instances(service, request.target, merge.over_the_page(), request.reading(), parts, narrowing, instance)
        .await
        .map(Some)
}

/// What settling and rendering the contributed entities reads of the request.
#[derive(Clone, Copy)]
struct SettledRequest<'r> {
    /// The branch the query reads.
    target: &'r ContextTarget,
    /// The query.
    params: &'r AdmittedTemporalRequest,
    /// The request context.
    context: &'r ContextSpec,
    /// What the query's target languages may be and how they select
    /// languageMap keys.
    language_targeting: LanguageTargeting,
    /// What the sources answered.
    forwarded: Option<&'r ForwardedHistory>,
    /// The Scopes every part holds in effect in the window.
    in_effect: Option<&'r InEffectGathering>,
}

impl SettledRequest<'_> {
    /// How the query's text is read.
    const fn reading(&self) -> QueryReading<'_> {
        QueryReading {
            context: self.context,
            language_targeting: self.language_targeting,
        }
    }
}

/// The entities a source answered a split query with, for the window or for
/// the Scopes in effect in it, which the local read exempts from the
/// value, geo and scope filters.
///
/// Empty unless the query is split, carries one of those filters, and a
/// source answered: every other query selects exactly as one that was never
/// split, and is told only which entities a source answered it with.
pub(crate) fn contributed_entities(
    filtering: SplitEntities,
    params: &TemporalQueryParameters,
    forwarded: Option<&ForwardedHistory>,
    in_effect: Option<&InEffectGathering>,
    rendering: ContributedRendering,
) -> ContributedEntities {
    let Some(history) = forwarded else {
        return ContributedEntities::default();
    };
    let contributed = match filtering {
        SplitEntities::Split if params.filters_merged_entities() => {
            let probed = in_effect
                .into_iter()
                .flat_map(|gathering| gathering.sources.iter())
                .flat_map(|source| source.entities.iter());
            ContributedEntities::new(answered_parts(history).chain(probed).filter_map(|answer| answer.id().cloned()), rendering)
        }
        SplitEntities::Split | SplitEntities::Complete => ContributedEntities::none_beside(answered_parts(history).filter_map(|answer| answer.id().cloned())),
    };
    if history.asked.is_empty() {
        contributed
    } else {
        contributed.of_asked_sources()
    }
}

/// Every entity part any source answered with.
fn answered_parts(history: &ForwardedHistory) -> impl Iterator<Item = &TemporalHistory> {
    history.sources.iter().flat_map(|source| source.entities.iter())
}

/// What folding the contributed entities into the merge reads of the request.
#[derive(Clone, Copy)]
pub(crate) struct ContributionMerge<'r> {
    /// The branch the query reads.
    pub(crate) target: &'r ContextTarget,
    /// The query.
    pub(crate) params: &'r AdmittedTemporalRequest,
    /// The request context.
    pub(crate) context: &'r ContextSpec,
    /// What the query's target languages may be and how they select
    /// languageMap keys.
    pub(crate) language_targeting: LanguageTargeting,
    /// Whether an entity's attributes may be spread over several sources.
    pub(crate) filtering: SplitEntities,
    /// How the contributed entities are gathered and rendered.
    pub(crate) shape: ContributionShape,
    /// The entities a source contributed to.
    pub(crate) contributed: &'r ContributedEntities,
    /// The entities the local read selected a part of.
    pub(crate) held_here: &'r HashSet<Identifier>,
    /// The part of the window the page is of, where it is not all of it.
    pub(crate) cut: Option<&'r WholeRangeCut>,
}

impl<'r> ContributionMerge<'r> {
    /// How the query's text is read.
    pub(crate) const fn reading(&self) -> QueryReading<'r> {
        QueryReading {
            context: self.context,
            language_targeting: self.language_targeting,
        }
    }

    /// The query the entities put together from their parts are aggregated under.
    pub(crate) fn over_the_page(&self) -> &'r AdmittedTemporalRequest {
        self.cut.map_or(self.params, WholeRangeCut::params)
    }
}

/// Fold what the sources answered into the local entities, the filters
/// decided over every contributed entity's gathered parts, the ones they did
/// not keep dropped, the merged instances of the kept ones narrowed to those
/// meeting the restrictions, and, for an aggregated representation, the kept
/// ones rendered over their merged instances (clause 5.7.4.4).
///
/// # Errors
///
/// The classified failure of settling the filters, of looking up the versions held
/// here of what the sources answered, of rendering a merged aggregation, or the
/// clause 4.12 refusal of a merge exceeding the budget.
pub(crate) async fn merge_with_contributions(
    service: &TemporalService,
    merge: ContributionMerge<'_>,
    local_entities: Vec<TemporalHistory>,
    (forwarded, in_effect): (Option<ForwardedHistory>, Option<InEffectGathering>),
    keys: &mut GatheredKeys,
    instance: &Uri,
) -> Result<MergedTemporalHistory, ProblemResponse> {
    let settled = SettledRequest {
        target: merge.target,
        params: merge.params,
        context: merge.context,
        language_targeting: merge.language_targeting,
        forwarded: forwarded.as_ref(),
        in_effect: in_effect.as_ref(),
    };
    let settlement = settle_contributions(service, settled, merge.contributed, instance).await?;
    let beside = versions_beside_the_parts(service, merge, forwarded.as_ref(), instance).await?;
    let versions = settlement.as_ref().map_or(&beside, |settlement| &settlement.versions);
    let rendered = render_contributions(service, settled, merge, settlement.as_ref(), keys, instance).await?;
    let mut merged = merge_forwarded_history(
        local_entities,
        forwarded,
        merge.filtering,
        merge.shape.remote_parts(),
        versions,
        merge.params,
        instance,
    )?;
    merged.decision = FilterDecision::of(settlement.as_ref(), rendered.as_ref().map(|(entities, _)| entities.as_slice()));
    if let Some(settlement) = settlement {
        retain_settled(&mut merged.entities, merge.contributed, &settlement);
        if let Some(narrowing) = &settlement.narrowing {
            narrowing.narrow(&mut merged.entities, merge.contributed);
        }
        merged.warnings.extend(with_linked_resolution_warnings(Vec::new(), &settlement.incomplete));
    }
    if let Some((entities, warnings)) = rendered {
        merged.entities.retain(|local| !entities.iter().any(|entity| entity.id() == local.id()));
        merged.entities.extend(entities);
        merged.warnings.extend(warnings);
    }
    if let Some(gathering) = &in_effect {
        merged.warnings.extend(collect_temporal_warnings(&gathering.sources));
        merged.contributions.extend(gathering.unread_contributions());
    }
    Ok(merged)
}

/// Decide the filters over the gathered parts of the contributed entities;
/// `None` when no source contributed one.
///
/// # Errors
///
/// The classified failure of compiling the query or reading the local parts.
async fn settle_contributions(
    service: &TemporalService,
    request: SettledRequest<'_>,
    contributed: &ContributedEntities,
    instance: &Uri,
) -> Result<Option<SplitSettlement>, ProblemResponse> {
    let (Some(history), false) = (request.forwarded, contributed.is_empty()) else {
        return Ok(None);
    };
    let answered = AnsweredParts {
        in_window: instance_documents(&history.sources).collect(),
        in_effect: request.in_effect.into_iter().flat_map(InEffectGathering::answered_documents).collect(),
    };
    let nothing_local = LocalInEffect::default();
    let local = request.in_effect.map_or(&nothing_local, |gathering| &gathering.local);
    let settlement = service
        .settle_split_filters(request.target, request.params, request.reading(), &answered, local)
        .await
        .with_instance(instance)?;
    Ok(Some(settlement))
}

/// Drop every merged entity a source contributed to whose gathered parts the
/// filters did not keep.
fn retain_settled(entities: &mut Vec<TemporalHistory>, contributed: &ContributedEntities, settlement: &SplitSettlement) {
    entities.retain(|entity| entity.id().is_none_or(|entity_id| settlement.keeps(contributed, entity_id)));
}

#[cfg(test)]
mod tests {
    use crate::{
        temporal::query::{
            forwarding::{ForwardedHistory, HistoryReach},
            in_effect_gathering::InEffectGathering,
            merged_history::RemoteParts,
            split_contribution::{ContributionShape, GatheredRepresentation, contributed_entities, retain_settled},
        },
        test_history::held_history,
    };
    use andromeda_federation::{aggregation_gathering::AggregationGathering, outcome::ForwardedTemporalEntities, split_entities::SplitEntities};
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::{registration::forwarding_mode::ForwardingMode, temporal::temporal_history::TemporalHistory};
    use andromeda_ngsi_ld_query::temporal::{
        contributed_entities::{ContributedEntities, ContributedRendering},
        scope_standing::ScopeStanding,
    };
    use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
    use andromeda_temporal::{local_in_effect::LocalInEffect, split_settlement::SplitSettlement};
    use pct::form;
    use sonic_rs::json;

    fn id(raw: &str) -> Identifier {
        raw.parse().expect("a valid identifier")
    }

    /// The history of the entity `identifier` names, holding no attribute.
    async fn history(identifier: &str) -> TemporalHistory {
        held_history(json!({"id": identifier, "type": "Vehicle"})).await
    }

    /// A contributed entity the filters did not keep leaves the merge; an
    /// entity no source contributed to was decided by the store and stays.
    #[tokio::test]
    async fn only_contributed_entities_the_filters_rejected_are_dropped() {
        let mut entities = vec![
            history("urn:ngsi-ld:Vehicle:1").await,
            history("urn:ngsi-ld:Vehicle:2").await,
            history("urn:ngsi-ld:Vehicle:3").await,
        ];
        let contributed = ContributedEntities::new([id("urn:ngsi-ld:Vehicle:1"), id("urn:ngsi-ld:Vehicle:2")], ContributedRendering::Local);
        let settlement = SplitSettlement {
            retained: [id("urn:ngsi-ld:Vehicle:2")].into_iter().collect(),
            ..SplitSettlement::default()
        };
        retain_settled(&mut entities, &contributed, &settlement);
        pretty_assertions::assert_eq!(
            entities.iter().filter_map(|entity| entity.id().map(ToString::to_string)).collect::<Vec<_>>(),
            vec!["urn:ngsi-ld:Vehicle:2", "urn:ngsi-ld:Vehicle:3"]
        );
    }

    /// One source's answer holding `entities`.
    fn answered_by_source(entities: Vec<TemporalHistory>) -> ForwardedTemporalEntities {
        ForwardedTemporalEntities {
            registration_id: None,
            mode: ForwardingMode::Inclusive,
            entities,
            warnings: Vec::new(),
            linked_map: None,
            partial_pages: Vec::new(),
        }
    }

    /// Clause 5.7.4.4 judges an entity over every part, so one a source
    /// answered only the Scope probe for is exempt locally too.
    #[tokio::test]
    async fn probe_answers_join_the_contributed_set() {
        let forwarded = ForwardedHistory::answered_by(vec![answered_by_source(vec![history("urn:ngsi-ld:Vehicle:1").await])]);
        let gathering = InEffectGathering {
            sources: vec![answered_by_source(vec![history("urn:ngsi-ld:Vehicle:2").await])],
            local: LocalInEffect::default(),
        };
        let params = TemporalQueryParameters {
            q: Some("speed>50".parse().expect("a valid q")),
            ..TemporalQueryParameters::default()
        };
        let contributed = contributed_entities(SplitEntities::Split, &params, Some(&forwarded), Some(&gathering), ContributedRendering::Local);
        assert!(contributed.contains(&id("urn:ngsi-ld:Vehicle:1")) && contributed.contains(&id("urn:ngsi-ld:Vehicle:2")));
        assert!(
            !contributed_entities(
                SplitEntities::Complete,
                &params,
                Some(&forwarded),
                Some(&gathering),
                ContributedRendering::Local
            )
            .contains(&id("urn:ngsi-ld:Vehicle:2"))
        );
    }

    /// Clause 5.7.4.4 judges the entities with data in the window (set S4):
    /// one the filters keep that no part answers for the window is never
    /// added, because the judgement only drops.
    #[tokio::test]
    async fn a_probe_only_entity_is_never_rendered() {
        let mut entities = vec![history("urn:ngsi-ld:Vehicle:1").await];
        let contributed = ContributedEntities::new([id("urn:ngsi-ld:Vehicle:1"), id("urn:ngsi-ld:Vehicle:2")], ContributedRendering::Local);
        let settlement = SplitSettlement {
            retained: [id("urn:ngsi-ld:Vehicle:1"), id("urn:ngsi-ld:Vehicle:2")].into_iter().collect(),
            ..SplitSettlement::default()
        };
        retain_settled(&mut entities, &contributed, &settlement);
        pretty_assertions::assert_eq!(
            entities.iter().filter_map(|entity| entity.id().map(ToString::to_string)).collect::<Vec<_>>(),
            vec!["urn:ngsi-ld:Vehicle:1"]
        );
    }

    /// The query `raw` writes.
    fn query(raw: &str) -> TemporalQueryParameters {
        form::from_str(raw).expect("a valid temporal query")
    }

    /// Clause 5.7.4.4: a representation that is no aggregate, of a query
    /// deciding no filter after the merge, merges the holders' instances as
    /// they answered them, whatever the gathering.
    #[test]
    fn an_instance_representation_is_merged_as_answered() {
        for gathering in [AggregationGathering::EveryInstance, AggregationGathering::OverlapsAgain] {
            pretty_assertions::assert_eq!(
                ContributionShape::of(SplitEntities::Split, &query("timerel=after&timeAt=2024-01-01T00:00:00Z"), gathering),
                ContributionShape::AsAnswered
            );
        }
    }

    /// Clause 5.7.4.4 counts `lastN` and the page over the instances that
    /// meet the query and geoquery restrictions, so a split query carrying
    /// `q` or a geo-query gathers every part whole, in any representation. One
    /// carrying neither merges the parts as answered, whatever `attrs` and the
    /// `datasetId`s leave of them.
    #[test]
    fn a_split_query_carrying_a_filter_gathers_every_part_whole() {
        let window = "timerel=between&timeAt=2020-08-01T12:00:00Z&endTimeAt=2020-08-01T13:00:00Z&lastN=2";
        let shapes = [
            (
                format!("{window}&q=speed%3E90"),
                ContributionShape::GatheredWhole(GatheredRepresentation::Instances),
            ),
            (
                format!("{window}&georel=near%3BmaxDistance%3D%3D2000&geometry=Point&coordinates=%5B4.5%2C52.5%5D"),
                ContributionShape::GatheredWhole(GatheredRepresentation::Instances),
            ),
            (window.to_owned(), ContributionShape::AsAnswered),
            (format!("{window}&attrs=speed&datasetId=urn:ngsi-ld:Dataset:a"), ContributionShape::AsAnswered),
            (
                format!("{window}&format=aggregatedValues&aggrMethods=totalCount&q=speed%3E1"),
                ContributionShape::GatheredWhole(GatheredRepresentation::Aggregates),
            ),
        ];
        for (raw, expected) in &shapes {
            for gathering in [AggregationGathering::EveryInstance, AggregationGathering::OverlapsAgain] {
                pretty_assertions::assert_eq!(ContributionShape::of(SplitEntities::Split, &query(raw), gathering), *expected, "{raw}");
            }
        }
    }

    /// An entity gathered whole is read from every source to the end of the
    /// window, and its local part over the whole window: as instances merged
    /// with the local ones, or as the aggregate of its merged instances,
    /// rendered apart.
    #[test]
    fn a_gathered_whole_entity_is_read_whole_from_every_part() {
        let instances = ContributionShape::GatheredWhole(GatheredRepresentation::Instances);
        pretty_assertions::assert_eq!(instances.reach(ScopeStanding::Kept), HistoryReach::Complete(ScopeStanding::Kept));
        pretty_assertions::assert_eq!(instances.rendering(), ContributedRendering::WholeWindow);
        pretty_assertions::assert_eq!(instances.remote_parts(), RemoteParts::Merged);
        let aggregates = ContributionShape::GatheredWhole(GatheredRepresentation::Aggregates);
        pretty_assertions::assert_eq!(aggregates.reach(ScopeStanding::LeftOut), HistoryReach::Complete(ScopeStanding::LeftOut));
        pretty_assertions::assert_eq!(aggregates.rendering(), ContributedRendering::Merged);
        pretty_assertions::assert_eq!(aggregates.remote_parts(), RemoteParts::RenderedApart);
    }

    /// An aggregated query deciding no filter after the merge aggregates its
    /// overlapping entities here, gathered as the deployment chose, split or
    /// not and filtered by each holder or not.
    #[test]
    fn an_aggregate_deciding_no_filter_after_the_merge_is_aggregated_here() {
        let queries = [
            (SplitEntities::Split, query("format=aggregatedValues&aggrMethods=totalCount")),
            (SplitEntities::Complete, query("format=aggregatedValues&aggrMethods=totalCount")),
            (SplitEntities::Complete, query("format=aggregatedValues&aggrMethods=totalCount&q=speed%3E1")),
        ];
        for (filtering, params) in &queries {
            for gathering in [AggregationGathering::EveryInstance, AggregationGathering::OverlapsAgain] {
                pretty_assertions::assert_eq!(
                    ContributionShape::of(*filtering, params, gathering),
                    ContributionShape::HubAggregated(gathering)
                );
            }
        }
    }

    /// Clause 4.5.19 has no grouping, so a source answers none and a grouped
    /// aggregate is always made here of the instances.
    #[test]
    fn a_grouped_aggregate_is_made_here_of_every_instance() {
        let params = query("format=groupedValues&aggrMethods=totalCount&aggrGroupBy=zone");
        for filtering in [SplitEntities::Split, SplitEntities::Complete] {
            pretty_assertions::assert_eq!(
                ContributionShape::of(filtering, &params, AggregationGathering::OverlapsAgain),
                ContributionShape::HubAggregated(AggregationGathering::EveryInstance)
            );
        }
    }

    /// Gathering every instance asks the sources for their instances and keeps
    /// their answers apart from the merge; gathering only the overlaps asks for
    /// their aggregates and merges them, as an unaggregated query does.
    #[test]
    fn each_gathering_reads_and_merges_the_sources_as_it_needs() {
        let every = ContributionShape::HubAggregated(AggregationGathering::EveryInstance);
        pretty_assertions::assert_eq!(every.reach(ScopeStanding::Kept), HistoryReach::Complete(ScopeStanding::LeftOut));
        pretty_assertions::assert_eq!(every.remote_parts(), RemoteParts::RenderedApart);
        pretty_assertions::assert_eq!(every.rendering(), ContributedRendering::Local);
        let overlaps = ContributionShape::HubAggregated(AggregationGathering::OverlapsAgain);
        pretty_assertions::assert_eq!(overlaps.reach(ScopeStanding::Kept), HistoryReach::AsAnswered);
        pretty_assertions::assert_eq!(overlaps.remote_parts(), RemoteParts::Merged);
        pretty_assertions::assert_eq!(overlaps.rendering(), ContributedRendering::Local);
    }
}
