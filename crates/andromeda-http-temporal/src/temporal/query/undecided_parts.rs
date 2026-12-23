//! Deciding by its whole history an entity a partial answer says too little of
//! (clauses 5.7.4.4 and 6.3.10).
//!
//! A split query is forwarded without its `attrs` list, so the list selects the
//! entities here, by the attributes their parts hold. A source that answers
//! part of the window with a 206 may hold an attribute past its cut and not say
//! so: clause 6.3.10 gives a partial answer no place for an attribute without
//! an instance. An entity no part of which names a listed attribute in such an
//! answer is therefore not judged by it, and its history is asked for to the
//! end of the window. It is then on this page as an entity held here is, which
//! the store selects over the whole window whatever its page holds.

use crate::temporal::{
    ProblemResponse,
    ResultInstanceExt,
    TemporalQueryParameters,
    query::{
        forwarding::{ForwardedHistory, ForwardingRound, HistoryReach, QueryScope, TemporalForwarding, forward_temporal_history},
        in_effect_gathering::GatheringRequest,
        unaggregated_parts::join_whole,
    },
};
use andromeda_federation::{source_reach::SourceReach, split_entities::SplitEntities};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_temporal::service::TemporalService;
use std::collections::HashSet;

/// The entities of `history` a partial answer names no attribute of the
/// request's `attrs` of, and no other answer does either; none unless the
/// query is split and has the list.
///
/// # Errors
///
/// The classified failure of expanding a name the query or an answer carries.
pub(super) async fn undecided_entities(
    service: &TemporalService,
    split: SplitEntities,
    request: GatheringRequest<'_>,
    history: &ForwardedHistory,
) -> Result<HashSet<Identifier>, ProblemResponse> {
    let query = request.query;
    let listed = query.params.attrs.as_deref().is_some_and(|names| !names.is_empty());
    let cut_short = history.sources.iter().any(|source| !source.partial_pages.is_empty());
    match split {
        SplitEntities::Split if listed && cut_short => {}
        SplitEntities::Split | SplitEntities::Complete => return Ok(HashSet::new()),
    }
    let every_part = history.sources.iter().flat_map(|source| &source.entities);
    let selected = service
        .selected_by_a_part(every_part, query.params, query.context)
        .await
        .with_instance(query.instance)?;
    Ok(history
        .sources
        .iter()
        .filter(|source| !source.partial_pages.is_empty())
        .flat_map(|source| &source.entities)
        .filter_map(TemporalHistory::id)
        .filter(|entity_id| !selected.contains(*entity_id))
        .cloned() // clone: the set outlives the answers it is read from
        .collect())
}

/// `history` with the parts of its undecided entities answered to the end of
/// the window. The bound its partial answers set on the page stays, so the
/// instances past it are left to the next page.
///
/// # Errors
///
/// As for [`undecided_entities`], and the failures of
/// [`forward_temporal_history`].
pub(super) async fn with_undecided_parts_whole(
    service: &TemporalService,
    sources: TemporalForwarding<'_>,
    request: GatheringRequest<'_>,
    mut history: ForwardedHistory,
) -> Result<ForwardedHistory, ProblemResponse> {
    let undecided = undecided_entities(service, sources.split, request, &history).await?;
    if undecided.is_empty() {
        return Ok(history);
    }
    let GatheringRequest { target, query } = request;
    // clone: the follow-up asks the client's query of the undecided entities alone
    let mut params = TemporalQueryParameters::clone(query.params);
    params.select_only(undecided.iter().cloned().collect());
    let params = params;
    let asked = TemporalForwarding {
        reach: HistoryReach::Complete,
        round: ForwardingRound::FollowUp {
            asked: SourceReach::Excluding(&history.failing),
        },
        ..sources
    };
    let whole = forward_temporal_history(asked, QueryScope::Distributed, target, &params, query.context, query.instance).await?;
    if let Some(whole) = whole {
        join_whole(&mut history, whole, &undecided);
    }
    Ok(history)
}
