//! What the context sources first answer a temporal query with, and what
//! their aggregates leave open about it (clause 5.7.4.4).
//!
//! A source that answers its aggregates may say too little of a requested
//! Attribute to judge it, and may leave an entity out or refuse. The entities
//! it says too little of are noted here, and the ones it left out are asked
//! for, before the local read is decided over what the sources hold.

use crate::temporal::{
    ProblemResponse,
    ResultInstanceExt,
    instance_count::InstanceCount,
    query::{
        forwarding::{ForwardedHistory, QueryScope, TemporalForwarding, forward_temporal_history},
        in_effect_gathering::GatheringRequest,
        split_contribution::ContributionShape,
        unaggregated_parts::with_unaggregated_parts,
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
            let count = InstanceCount::of(query.params, sources.split);
            let asked = count.asked(query.params);
            let answered = forward_temporal_history(sources, scope, target, &asked, query.context, query.instance).await?;
            match answered {
                Some(mut history) => {
                    let entities = history.sources.iter().flat_map(|source| source.entities.iter());
                    history.unjudged = service
                        .unjudged_aggregates(entities, query.params, query.context)
                        .await
                        .with_instance(query.instance)?;
                    count.leave_out_of(&mut history.sources);
                    Some(history)
                }
                None => None,
            }
        }
        ContributionShape::AsAnswered | ContributionShape::GatheredWhole(_) | ContributionShape::HubAggregated(AggregationGathering::EveryInstance) => {
            forward_temporal_history(sources, scope, target, query.params, query.context, query.instance).await?
        }
    };
    with_unaggregated_parts(sources, shape, target, query.params, query.context, query.instance, answered).await
}
