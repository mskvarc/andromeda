//! Looking up the versions held here of what the Context Sources answered to a
//! listing (clauses 4.5.5.3 and 5.7.4.4).
//!
//! The part of an Entity held here lacks the instances the `datasetId`s or `lastN`
//! left out of it, and one of them can be the later version of an instance a source
//! answered, which is then none of the merged Entity.

use crate::temporal::{
    ProblemResponse,
    ResultInstanceExt,
    query::{
        forwarding::ForwardedHistory,
        in_effect_gathering::instance_documents,
        split_contribution::{ContributionMerge, ContributionShape},
    },
};
use andromeda_ngsi_ld_model::temporal::temporal_document::held_versions::HeldVersions;
use andromeda_temporal::service::TemporalService;
use axum::http::Uri;

/// The versions held here of the instances the sources answered of an entity the
/// local read selected a part of, where that part may lack one and joins the answers
/// as it is. An aggregation settles the instances it reads itself.
///
/// # Errors
///
/// The classified failure of reading them.
pub(super) async fn versions_beside_the_parts(
    service: &TemporalService,
    merge: ContributionMerge<'_>,
    forwarded: Option<&ForwardedHistory>,
    instance: &Uri,
) -> Result<HeldVersions, ProblemResponse> {
    match merge.shape {
        ContributionShape::AsAnswered => {}
        ContributionShape::GatheredWhole(_) | ContributionShape::HubAggregated(_) => return Ok(HeldVersions::default()),
    }
    let answers = forwarded.into_iter().flat_map(|history| instance_documents(&history.sources));
    let of_a_part_here = answers.filter(|part| part.id().is_some_and(|entity_id| merge.held_here.contains(entity_id)));
    service
        .versions_beside_the_part(merge.target, merge.params, merge.reading(), of_a_part_here)
        .await
        .with_instance(instance)
}
