//! Aggregating at this broker the entities a distributed query meets in more
//! than one part, when the query asks for an aggregated representation and
//! carries no filter decided after the merge (clauses 4.5.19 and 5.7.4.4).
//!
//! Clause 5.7.4.4 merges every holder's part of an entity into the result set
//! and renders "aggregated values of Attribute instances" of the merged
//! entity, so a holder's aggregate of its own part is the entity's aggregate
//! only while no other part exists. An entity held in more than one part is
//! aggregated here over the instances of every part, this broker's own
//! included, and replaces the merge of its holders' aggregates. The
//! deployment's [`AggregationGathering`] decides how those entities are found:
//! every entity a source answered, its instances asked in the one forwarded
//! round, or only the entities more than one part holds something of that the
//! query reads, their instances asked in a second round. The second round also
//! asks for the entities a source holds and did not aggregate, and for those whose
//! aggregates say too little of a requested Attribute to judge it. An entity whose
//! aggregates stop short of every Attribute the query asks for is aggregated over
//! the latest instance that showed each, which lies past the page: the response
//! names the Attribute as the store names one of an entity held here, and the next
//! page holds its values. The second round asks for the entities of the page the
//! client asked for alone, so what it gathers grows with that page and not with
//! the entities a source holds. Where a projection may leave an entity out once it
//! is aggregated, it asks for all of them, up to the instances one request
//! gathers. One the list selects by an instance of a dataset the query
//! does not name has nothing to aggregate.

use crate::temporal::{
    ProblemResponse,
    ResultInstanceExt,
    TemporalQueryParameters,
    query::{
        forwarding::{ForwardedHistory, TemporalForwarding},
        hub_aggregates::HubAggregates,
        in_effect_gathering::{GatheringRequest, instance_documents},
        key_instances::GatheredKeys,
        local_parts::LocalParts,
        second_round::{SecondRound, entities_cut_short, of_named_datasets, parts_by_entity},
        split_contribution::ContributionShape,
        unaggregated_parts::unaggregated_entities,
    },
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_federation::{
    aggregation_gathering::AggregationGathering,
    temporal_result::{SourceNarrowing, joining_entities},
};
use andromeda_http_headers::ngsild_warning::{NgsiLdWarning, WarnCode};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{
    entity_type::EntityTypeValue,
    temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory},
};
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use andromeda_temporal::{
    error::TemporalError,
    instance_narrowing::InstanceNarrowing,
    merged_parts::EntityParts,
    query_reading::QueryReading,
    service::TemporalService,
};
use axum::http::Uri;
use std::collections::{HashMap, HashSet};

/// Aggregate here the entities the gathering of `shape` selects (every entity
/// a source answered, or only those held in more than one part), taking them
/// out of `local`. Of the entities asked for again only those `page` names are,
/// where the page is known; the others stand for themselves in the merge the page
/// is cut from.
///
/// Nothing is aggregated here when the shape renders as answered or over the
/// split filters, or when no source answered. A local part `local` refuses is
/// aggregated here once a source holds another part of its entity, and refuses
/// the query otherwise.
///
/// # Errors
///
/// The failures of the second round's forwarding, the classified failure of an
/// aggregation that exceeds its bound, and the refusal of one over instances
/// that disagree in unit, family or value shape or that hold a requested
/// Attribute a method is not defined for.
pub(crate) async fn aggregate_at_hub(
    service: &TemporalService,
    sources: TemporalForwarding<'_>,
    request: GatheringRequest<'_>,
    (shape, page): (ContributionShape, Option<&HashSet<Identifier>>),
    local: &mut LocalParts,
    forwarded: Option<&ForwardedHistory>,
    keys: &mut GatheredKeys,
) -> Result<HubAggregates, ProblemResponse> {
    let (ContributionShape::HubAggregated(gathering), Some(history)) = (shape, forwarded) else {
        local.settle_refused(|_| false).with_instance(request.query.instance)?;
        return Ok(HubAggregates::default());
    };
    // clone: the set outlives the refused parts it is read from
    let held: HashSet<Identifier> = local.held().cloned().collect();
    let off_the_page = |entity_id: &Identifier| page.is_some_and(|page| !page.contains(entity_id));
    let (mut parts, mut warnings) = match gathering {
        AggregationGathering::EveryInstance => (
            // clone: the sources' answers stay with the history their warnings and contributions are read from
            parts_by_entity(instance_documents(&history.sources).cloned()),
            Vec::new(),
        ),
        AggregationGathering::OverlapsAgain => {
            // clone: the round outlives the refused parts it is read from
            let refused = local.refused.iter().map(|part| part.entity_id.clone()).collect();
            let mut round = SecondRound::of(&held, refused, history, request.query.params);
            local.leave_refused_to_their_page(round.leave_out(off_the_page));
            round.gather(sources, request).await?
        }
    };
    // clone: the set outlives the parts, which the ones past the cut join
    let mut merged: HashSet<Identifier> = parts.iter().map(|(entity_id, _)| entity_id.clone()).collect();
    let past_the_cut = parts_past_the_cut(history, request.query.params, |entity_id| {
        held.contains(entity_id) || merged.contains(entity_id)
    });
    merged.extend(past_the_cut.iter().map(|(entity_id, _)| entity_id.clone()));
    parts.extend(past_the_cut);
    let (parts, merged) = (parts, merged);
    // clone: the set outlives the answers it is read from
    let unaggregated: HashSet<Identifier> = match gathering {
        AggregationGathering::EveryInstance => HashSet::new(),
        AggregationGathering::OverlapsAgain => unaggregated_entities(&history.sources)
            .filter(|entity_id| !off_the_page(entity_id))
            .cloned()
            .collect(),
    };
    local
        .settle_refused(|entity_id| merged.contains(entity_id))
        .with_instance(request.query.instance)?;
    if parts.is_empty() {
        return Ok(HubAggregates {
            unaggregated,
            warnings,
            ..HubAggregates::default()
        });
    }
    let parts = with_local_parts(&held, parts, keys);
    let GatheringRequest { target, query } = request;
    let reading = QueryReading {
        context: query.context,
        language_targeting: query.language_targeting,
    };
    let (mut entities, rendering_warnings) =
        render_merged_instances(service, target, query.params, reading, parts, InstanceNarrowing::ByEachHolder, query.instance).await?;
    warnings.extend(rendering_warnings);
    match gathering {
        AggregationGathering::EveryInstance => {}
        AggregationGathering::OverlapsAgain => {
            let narrowing = SourceNarrowing::of(query.params, sources.split)
                .map_err(TemporalError::from)
                .with_instance(query.instance)?;
            name_by_every_part(&mut entities, history, narrowing);
        }
    }
    let entities = entities;
    local.entities.retain(|entity| entity.id().is_none_or(|id| !merged.contains(id)));
    Ok(HubAggregates {
        ids: merged,
        unaggregated,
        entities,
        warnings,
    })
}

/// Render each entity of `parts`, against `target` under `params`, with the aggregates of the instances the sources
/// answered for it, together with its local instances when its local part is included; `narrowing` says whether each
/// part was narrowed before they are put together.
///
/// # Errors
///
/// The classified failure of compiling the query, of an aggregation that
/// exceeds its bound, or of one over instances that disagree in unit, family
/// or value shape or that hold a requested Attribute a method is not defined
/// for.
pub(crate) async fn render_merged_instances(
    service: &TemporalService,
    target: &ContextTarget,
    params: &AdmittedTemporalRequest,
    reading: QueryReading<'_>,
    parts: Vec<EntityParts>,
    narrowing: InstanceNarrowing<'_>,
    instance: &Uri,
) -> Result<(Vec<TemporalHistory>, Vec<NgsiLdWarning>), ProblemResponse> {
    let rendering = service
        .render_merged_aggregations(target, params, reading, parts, narrowing)
        .await
        .with_instance(instance)?;
    let warnings = rendering
        .warnings
        .into_iter()
        .map(|warning| NgsiLdWarning::new(WarnCode::RevalidationFailed, warning))
        .collect();
    Ok((rendering.entities, warnings))
}

/// Each entity of `parts` with the documents the sources answered for it, its local part included only when the
/// local read held the entity, as `read` says.
///
/// The local read holds exactly the local parts that belong to the merged entities. Without split entities it applied
/// the value, geo and scope filters before the merge, the sets S2 to S4 of clause 5.7.4.4, so an entity it left out
/// failed them locally and its local instances are no part of the entity merged into S4. With split entities this
/// broker aggregates only a query carrying none of those filters, so the read left out no local part holding an
/// instance of the window. The read held to an element page by the client's `limit` is one no source answered an entity
/// to, which merges none; any other reads every entity, up to a result budget that refuses the query past it.
fn with_local_parts(read: &HashSet<Identifier>, parts: Vec<(Identifier, Vec<TemporalDocument>)>, keys: &mut GatheredKeys) -> Vec<EntityParts> {
    parts
        .into_iter()
        .map(|(entity_id, answered)| keys.parts_of(entity_id, answered, read))
        .collect()
}

/// The latest instances of each entity of `history` that holds an attribute
/// the query asks for, of a dataset `params` names, past the cut of its
/// aggregates alone, but of those `merged` says are aggregated over more, or
/// selected by what is held here. An entity whose source did not stop short has none.
fn parts_past_the_cut(
    history: &ForwardedHistory,
    params: &TemporalQueryParameters,
    merged: impl Fn(&Identifier) -> bool,
) -> Vec<(Identifier, Vec<TemporalDocument>)> {
    let cut = entities_cut_short(&history.sources);
    let latest = of_named_datasets(&history.past_the_cut, params)
        .filter(|document| document.id().is_some_and(|entity_id| cut.contains(entity_id) && !merged(entity_id)));
    // clone: the sources' answers stay with the history the entities are selected from
    parts_by_entity(latest.cloned())
}

/// Give each of `entities`, aggregated here, the types their holders' own aggregates
/// name in `history`: a part that holds no Attribute the query reads was not
/// asked for its instances, and names the entity all the same (clause 4.16).
/// `narrowing` says which parts join.
fn name_by_every_part(entities: &mut [TemporalHistory], history: &ForwardedHistory, narrowing: SourceNarrowing<'_>) {
    let mut types: HashMap<&Identifier, Vec<&EntityTypeValue>> = HashMap::new();
    for source in &history.sources {
        let joining: HashSet<&Identifier> = joining_entities(source, narrowing).collect();
        for entity in &source.entities {
            match entity {
                TemporalHistory::Aggregates(part) if joining.contains(&part.id) => types.entry(&part.id).or_default().push(&part.type_),
                TemporalHistory::Aggregates(_) | TemporalHistory::Instances(_) => {}
            }
        }
    }
    for entity in entities {
        match entity {
            TemporalHistory::Aggregates(aggregated) => {
                for named in types.get(&aggregated.id).into_iter().flatten() {
                    aggregated.type_.add(EntityTypeValue::clone(named)); // clone: the answers stay with the history the merge reads
                }
            }
            TemporalHistory::Instances(_) => {}
        }
    }
}

#[cfg(test)]
mod tests;
