//! What the context sources first answer a temporal query with, and what
//! their aggregates leave open about it (clause 5.7.4.4).
//!
//! A source that answers its aggregates may say too little of a requested
//! Attribute to judge it, and may leave an entity out or refuse, and one that
//! answers part of the window may say too little of an entity to select it. The
//! entities whose aggregates say too little are noted here, and the others are
//! asked for, before the local read is decided over what the sources hold.

use crate::temporal::{
    ProblemResponse,
    ResultInstanceExt,
    aggregate_gap::AggregateGap,
    judging_methods::JudgingMethods,
    query::{
        forwarding::{ForwardedHistory, QueryScope, TemporalForwarding, forward_temporal_history},
        in_effect_gathering::GatheringRequest,
        split_contribution::ContributionShape,
        unaggregated_parts::with_unaggregated_parts,
        undecided_parts::{undecided_entities, with_undecided_parts_whole},
    },
};
use andromeda_federation::aggregation_gathering::AggregationGathering;
use andromeda_temporal::service::TemporalService;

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
    let answered = match shape {
        ContributionShape::HubAggregated(AggregationGathering::OverlapsAgain) => {
            let judging = JudgingMethods::of(query.params, sources.split);
            let asked = judging.asked(query.params);
            let answered = forward_temporal_history(sources, scope, target, &asked, query.context, query.instance).await?;
            match answered {
                Some(mut history) => {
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
                    let undecided = undecided_entities(service, sources.split, request, &history).await?;
                    history.unjudged.extend(undecided);
                    judging.leave_out_of(&mut history.sources);
                    Some(history)
                }
                None => None,
            }
        }
        ContributionShape::AsAnswered => {
            let answered = forward_temporal_history(sources, scope, target, query.params, query.context, query.instance).await?;
            match answered {
                Some(history) => Some(with_undecided_parts_whole(service, sources, request, history).await?),
                None => None,
            }
        }
        ContributionShape::GatheredWhole(_) | ContributionShape::HubAggregated(AggregationGathering::EveryInstance) => {
            forward_temporal_history(sources, scope, target, query.params, query.context, query.instance).await?
        }
    };
    with_unaggregated_parts(sources, shape, target, query.params, query.context, query.instance, answered).await
}
