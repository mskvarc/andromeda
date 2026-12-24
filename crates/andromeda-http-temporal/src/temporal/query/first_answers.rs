//! What the context sources first answer a temporal query with, and what
//! their aggregates leave open about it (clause 5.7.4.4).
//!
//! A source that answers its aggregates may say too little of a requested
//! Attribute to judge it, and may leave an entity out or refuse, and one that
//! answers part of the window, or the named datasets alone, may say too little of
//! an entity to select it. The entities whose aggregates say too little are noted
//! here, and the latest instances of the others are asked for, before the local
//! read is decided over what the sources hold.

use crate::temporal::{
    ProblemResponse,
    ResultInstanceExt,
    aggregate_gap::AggregateGap,
    judging_methods::JudgingMethods,
    query::{
        forwarding::{ForwardedHistory, QueryScope, TemporalForwarding, forward_temporal_history},
        in_effect_gathering::GatheringRequest,
        part_evidence::PartEvidence,
        selecting_instances::{join_selecting_instances, set_selecting_instances_apart},
        split_contribution::ContributionShape,
        unaggregated_parts::with_unaggregated_parts,
        undecided_parts::{entities_without_an_aggregate_before_the_cut, settle_past_the_cut, undecided_entities},
    },
};
use andromeda_federation::{aggregation_gathering::AggregationGathering, dataset_keeping::DatasetKeeping};
use andromeda_temporal::service::TemporalService;
use std::borrow::Cow;

/// Ask the sources for the query of `request` as `shape` says, unless it stays
/// in this broker as `scope` says.
///
/// # Errors
///
/// The failures of [`forward_temporal_history`], and the classified failure of
/// expanding a name the query or an answer carries.
pub(crate) async fn first_answers(
    service: &TemporalService,
    sources: TemporalForwarding<'_>,
    shape: ContributionShape,
    scope: QueryScope,
    request: GatheringRequest<'_>,
) -> Result<Option<ForwardedHistory>, ProblemResponse> {
    let GatheringRequest { target, query } = request;
    let keeping = DatasetKeeping::of(query.params, sources.split);
    let answered = match shape {
        ContributionShape::HubAggregated(AggregationGathering::OverlapsAgain) => {
            let judging = JudgingMethods::of(query.params, sources.split);
            let asked = keeping.asked(judging.asked(query.params));
            let answered = forward_temporal_history(sources, scope, target, &asked, query.context, query.instance).await?;
            match answered {
                Some(mut history) => {
                    history.evidence = PartEvidence::of(&history.sources, &asked);
                    history.unjudged = match AggregateGap::of(query.params, sources.split) {
                        AggregateGap::Closed | AggregateGap::Refusal => Vec::new(),
                        AggregateGap::Omission => {
                            let entities = history.sources.iter().flat_map(|source| source.entities.iter());
                            service
                                .unjudged_aggregates(entities, query.params, query.context)
                                .await
                                .with_instance(query.instance)?
                        }
                    };
                    let mut undecided = undecided_entities(service, (sources.split, keeping), request, &history).await?;
                    // clone: the set outlives the answers it is read from
                    undecided.extend(entities_without_an_aggregate_before_the_cut(&history).cloned());
                    history.undecided = undecided;
                    judging.leave_out_of(&mut history.sources);
                    Some(history)
                }
                None => None,
            }
        }
        ContributionShape::AsAnswered | ContributionShape::GatheredWhole(_) | ContributionShape::HubAggregated(AggregationGathering::EveryInstance) => {
            let asked = keeping.asked(Cow::Borrowed(query.params));
            let mut answered = forward_temporal_history(sources, scope, target, &asked, query.context, query.instance).await?;
            if let (Some(history), DatasetKeeping::SourcesBesideSelection) = (&mut answered, keeping) {
                Box::pin(join_selecting_instances(service, sources, request, shape, history)).await?;
            }
            answered
        }
    };
    let mut answered = Box::pin(with_unaggregated_parts(service, sources, request, (shape, keeping), answered)).await?;
    if let Some(history) = &mut answered {
        if let (ContributionShape::HubAggregated(AggregationGathering::OverlapsAgain), DatasetKeeping::SourcesBesideSelection) = (shape, keeping) {
            set_selecting_instances_apart(service, request, history).await?;
        }
        settle_past_the_cut(service, sources, request, history).await?;
    }
    Ok(answered)
}
