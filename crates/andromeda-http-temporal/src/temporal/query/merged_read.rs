//! The page of a temporal query the context sources may have contributed to: the
//! parts merged, the filters decided over them, what they kept reduced to what
//! the query asks for, and the page cut from it, in the order clause 5.7.4.4
//! states.
//!
//! The `attrs` list selects with the filters (S5 to S7), over the instances of
//! every dataset; the `datasetId`s keep theirs afterwards (S8), and clause
//! 5.7.4.5 reduces the members last. `lastN`, the page and the count read what
//! is left. The Scope this broker holds of an entity only a source has data of joins
//! the entities of the page.
//!
//! What a merged entity holds is not always what selected it. A page may be cut
//! before the first instance of a listed attribute, `q` and the geo-query keep
//! the instances that meet them, and the `datasetId`s leave out the instances of
//! the others, so the parts say which entities the list selects, as the store
//! says it of an entity held here whole: by the instances they hold in the
//! interval, before any is left out.

use crate::temporal::{
    ProblemResponse,
    ResultInstanceExt,
    complete_history::HistoryCompleteness,
    query::{
        answered_page::PageOutline,
        element_boundary,
        filter_decision::LocalExtent,
        forwarding::{ForwardedHistory, TemporalForwarding},
        hub_aggregation::aggregate_at_hub,
        in_effect_gathering::{GatheringRequest, InEffectGathering},
        key_instances::gather_key_instances,
        keyed_local_parts::regroup_local_parts,
        local_match_count,
        local_parts::LocalParts,
        merged_history::MergedTemporalHistory,
        merged_page::{CutPage, MergedPageCut, cut_merged_page},
        page::LocalRead,
        page_entities::{PageSelection, stand_in_for_missing},
        scopes_held_here::{ScopeJoining, join_scopes_held_here},
        source_periods::SourcePeriods,
        split_contribution::{ContributionMerge, ContributionShape, merge_with_contributions},
        undecided_parts::join_listed_past_the_cut,
        unread_entities,
    },
    whole_range_cut::WholeRangeCut,
};
use andromeda_federation::{aggregation_gathering::AggregationGathering, split_entities::SplitEntities, temporal_result::listed_by_an_answer};
use andromeda_http_response::unreadable_entity_warning::with_unreadable_entity_warnings;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    page_window::PageWindow,
    projection::expanded_projection::ExpandedProjection,
    temporal::{contributed_entities::ContributedEntities, instance_page::InstancePage},
};
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use andromeda_temporal::{
    dataset_narrowing::narrow_to_datasets,
    error::TemporalError,
    service::{TemporalQueryResult, TemporalService},
};
use axum::http::Uri;
use std::collections::HashSet;

/// How the parts of a query's entities are read, and how the page is cut from
/// them.
#[derive(Clone, Copy)]
pub(super) struct MergedRead<'r> {
    /// The service the parts held here are read and aggregated in.
    pub(super) service: &'r TemporalService,
    /// How the context sources are asked.
    pub(super) sources: TemporalForwarding<'r>,
    /// The query, its context and the URI a failure names.
    pub(super) gathering: GatheringRequest<'r>,
    /// Whether an entity's attributes may be spread over several sources.
    pub(super) filtering: SplitEntities,
    /// How the contributed entities are gathered and rendered.
    pub(super) shape: ContributionShape,
    /// The entities a source contributed to.
    pub(super) contributed: &'r ContributedEntities,
    /// What the store read, and the window withheld until the merge.
    pub(super) local: &'r LocalRead<'r>,
    /// Whether the client asked for the total of the merged collection (clause
    /// 6.3.13).
    pub(super) count: CountPolicy,
}

impl MergedRead<'_> {
    /// The page the client asked for, cut from `local_result`, what this broker
    /// holds of the query's entities, merged with what the context sources
    /// answered, and what the response says of it.
    ///
    /// # Errors
    ///
    /// The failures of [`reduced_merge`], and the classified failure of a
    /// temporal window or a match count that does not read back.
    pub(super) async fn page(
        self,
        local_result: TemporalQueryResult,
        mut answers: (Option<ForwardedHistory>, Option<InEffectGathering>),
    ) -> Result<(Vec<TemporalHistory>, ExpandedProjection, PageOutline), ProblemResponse> {
        let query = self.gathering.query;
        let (params, instance) = (query.params, query.instance);
        let unread: Vec<Identifier> = unread_entities(&local_result.warnings).collect();
        let local_total = local_match_count(local_result.total_count).with_instance(instance)?;
        let answered = answers.0.as_ref().map_or(&[][..], |history| history.sources.as_slice());
        let completeness = HistoryCompleteness::of(params, local_result.range, answered).with_instance(instance)?;
        let cut = WholeRangeCut::of(params, answered);
        let cut = cut.as_ref();
        let mut local_parts = LocalParts::new(local_result.entities, local_result.refused, local_result.rendered_merged, local_result.range);
        // clone: the local parts move into the merge that reads which entities they are
        let held_here: HashSet<Identifier> = local_parts.held().cloned().collect();
        let passing = cut.map_or_default(|cut| cut.clear(&mut local_parts.entities));
        if let (Some(cut), Some(history)) = (cut, &mut answers.0) {
            Box::pin(self.ask_over_the_page(cut, &held_here, history)).await?;
        }
        let merge = ContributionMerge {
            target: self.gathering.target,
            params,
            context: query.context,
            language_targeting: query.language_targeting,
            filtering: self.filtering,
            shape: self.shape,
            contributed: self.contributed,
            held_here: &held_here,
            cut,
        };
        let joining = if answered_parts(answers.0.as_ref()).next().is_some() {
            ScopeJoining::of(self.service, self.gathering, &local_result.projection).await?
        } else {
            ScopeJoining::Nothing
        };
        let local = (local_parts, (&local_result.projection, joining), self.local.merged);
        let (mut merged, source_periods, missing) = Box::pin(reduced_merge(self.service, self.sources, self.gathering, merge, local, answers)).await?;
        let completeness = bound_merged_history(&mut merged, completeness, self.contributed, local_result.page, params).with_instance(instance)?;
        let extent = LocalExtent::of(local_result.range.as_ref(), local_result.reach, cut);
        let matches = merged.decision.page_matches(&merged.entities, &unread, extent);
        let CutPage {
            mut entities,
            total,
            reach,
            unread,
        } = cut_merged_page(
            merged.entities,
            MergedPageCut {
                window: self.local.merged,
                count: self.count,
                local_total,
                local_reach: local_result.reach,
            },
            params,
            unread,
        );
        entities.retain(|entity| entity.id().is_none_or(|entity_id| !missing.contains(entity_id)));
        if joining == ScopeJoining::ThePage {
            join_scopes_held_here(self.service, self.gathering, &held_here, &mut entities).await?;
        }
        if let Some(cut) = cut {
            let unreadable = Box::pin(self.aggregate_over_the_page(cut, &passing, &local_result.projection, &mut entities)).await?;
            merged.warnings.extend(unreadable);
        }
        let window = params.window().map_err(TemporalError::from).with_instance(instance)?;
        let asking = Box::pin(source_periods.close(self.service, self.sources, self.gathering, (window.interval, cut), &mut entities)).await?;
        merged.warnings.extend(asking);
        let entities = entities;
        let outline = PageOutline {
            warnings: with_unreadable_entity_warnings(merged.warnings, unread),
            total_count: total,
            // Clause 6.3.10: the `Content-Range` describes the history the
            // page's own entities carry, read before a flat join appends the
            // linked ones.
            range: completeness.range(&entities, params.timeproperty_or_default()),
            reach,
            // Clause 5.5.9.1: the boundary a cursor pointer walks from is the
            // first and last identifiers of the matching page, captured here
            // before the flat join appends the linked entities the page must
            // not point past.
            boundary: element_boundary(&entities),
            contributions: merged.contributions,
            matches,
        };
        Ok((entities, local_result.projection, outline))
    }
}

/// Merge `local` with what the context sources answered for the window and for
/// the Scopes in effect in it, every part of an entity merged as `merge`
/// says, the filters decided over them, and what they kept selected by the
/// request's `attrs`, narrowed to its `datasetId`s, given the Scopes held here where
/// `joining` has every entity take them, and reduced to `projection`,
/// beside the aggregates the sources computed and the entities of the page that
/// have nothing to answer, a stand-in for each of which is merged.
///
/// # Errors
///
/// The failures of asking for the instances the aggregates are keyed by and for
/// those that show a listed attribute past a cut, of aggregating an entity here, of merging what the sources
/// answered, of reading the Scopes held here, and of expanding a name of `attrs` or of an aggregated Attribute.
async fn reduced_merge(
    service: &TemporalService,
    sources: TemporalForwarding<'_>,
    gathering: GatheringRequest<'_>,
    merge: ContributionMerge<'_>,
    (mut local, (projection, joining), window): (LocalParts, (&ExpandedProjection, ScopeJoining), Option<&PageWindow>),
    (mut forwarded, in_effect): (Option<ForwardedHistory>, Option<InEffectGathering>),
) -> Result<(MergedTemporalHistory, SourcePeriods, HashSet<Identifier>), ProblemResponse> {
    let instance = gathering.query.instance;
    if let Some(history) = &mut forwarded {
        join_listed_past_the_cut(service, sources, gathering, merge.shape, merge.held_here, history).await?;
    }
    let selected = selected_entities(service, merge, forwarded.as_ref(), instance).await?;
    let on_the_page = gathering.asking(merge.over_the_page());
    let mut keys = gather_key_instances(service, sources, on_the_page, merge.held_here, forwarded.as_ref()).await?;
    let regrouping = if keys.keys.is_some() {
        let answered: HashSet<&Identifier> = answered_parts(forwarded.as_ref()).filter_map(TemporalHistory::id).collect();
        let elsewhere = |entity_id: &Identifier| answered.contains(entity_id) || merge.contributed.contains(entity_id);
        regroup_local_parts(service, on_the_page, &mut local, &mut keys, elsewhere).await?
    } else {
        Vec::new()
    };
    // The page is known this early where nothing but the aggregation is left to do.
    let page = match (&forwarded, merge.shape) {
        (Some(history), ContributionShape::HubAggregated(AggregationGathering::OverlapsAgain)) => PageSelection {
            window,
            params: merge.params,
            filtering: merge.filtering,
            projection,
            selected: &selected,
        }
        .entities(&local, history, instance)?,
        (
            Some(_) | None,
            ContributionShape::HubAggregated(AggregationGathering::EveryInstance | AggregationGathering::OverlapsAgain)
            | ContributionShape::GatheredWhole(_)
            | ContributionShape::AsAnswered,
        ) => None,
    };
    let mut hub_aggregates = aggregate_at_hub(
        service,
        sources,
        on_the_page,
        (merge.shape, page.as_ref()),
        &mut local,
        forwarded.as_ref(),
        &mut keys,
    )
    .await?;
    let source_periods = forwarded.as_mut().map_or_default(|history| {
        SourcePeriods::of(merge.params, history, |entity_id| {
            hub_aggregates.holds(entity_id) || merge.held_here.contains(entity_id)
        })
    });
    let mut merged = merge_with_contributions(service, merge, local.entities, (forwarded, in_effect), &mut keys, instance).await?;
    if merge.cut.is_some() {
        hub_aggregates.name_what_is_past_the_page(&merged);
    }
    hub_aggregates.replace_in(&mut merged);
    merged.warnings.extend(keys.warnings);
    merged.warnings.extend(regrouping);
    merged.contributions.extend(keys.contributions);
    service
        .select_by_attributes(&mut merged.entities, merge.params, merge.context, &selected)
        .await
        .with_instance(instance)?;
    narrow_to_datasets(&mut merged.entities, merge.params);
    if joining == ScopeJoining::EveryEntity {
        join_scopes_held_here(service, gathering, merge.held_here, &mut merged.entities).await?;
    }
    service
        .project_histories(&mut merged.entities, projection, merge.context)
        .await
        .with_instance(instance)?;
    let missing = page.map_or_default(|page| stand_in_for_missing(&page, &mut merged.entities));
    Ok((merged, source_periods, missing))
}

/// The entities the request's `attrs` selects whatever the merge leaves of
/// them: the ones the store selected, the ones a part of which names a listed
/// attribute, and the ones a source told the list answers without an instance,
/// having left theirs out or stopped short of them.
///
/// # Errors
///
/// The classified failure of expanding a name of `attrs` or of an aggregated
/// Attribute.
async fn selected_entities(
    service: &TemporalService,
    merge: ContributionMerge<'_>,
    forwarded: Option<&ForwardedHistory>,
    instance: &Uri,
) -> Result<HashSet<Identifier>, ProblemResponse> {
    let past_the_cut = forwarded.into_iter().flat_map(|history| &history.past_the_cut);
    let mut selected = service
        .selected_by_a_part(answered_parts(forwarded).chain(past_the_cut), merge.params, merge.context)
        .await
        .with_instance(instance)?;
    // clone: the identifiers outlive the merge, which takes the answers and the entities held here
    let answers = forwarded.into_iter().flat_map(|history| &history.sources);
    selected.extend(
        answers
            .flat_map(|answer| listed_by_an_answer(answer, merge.params, merge.filtering))
            .chain(merge.held_here)
            .cloned(),
    );
    Ok(selected)
}

/// Every part of an entity a source answered the query with.
fn answered_parts(forwarded: Option<&ForwardedHistory>) -> impl Iterator<Item = &TemporalHistory> {
    forwarded.into_iter().flat_map(|history| &history.sources).flat_map(|source| &source.entities)
}

/// Leave out of the merged history the instances past the bound it is
/// complete up to (clause 6.3.10), with the warnings of the sources whose stop
/// had to be taken inclusively, and return that completeness.
///
/// The page counts a contributed entity's instances only once they are
/// narrowed (clause 5.7.4.4), so the cut of an entity gathered whole is made
/// here, beside the others.
///
/// # Errors
///
/// Returns [`TemporalError::Query`] when the request's temporal window cannot
/// be read back, which validation has already ruled out.
fn bound_merged_history(
    merged: &mut MergedTemporalHistory,
    completeness: HistoryCompleteness,
    contributed: &ContributedEntities,
    page: InstancePage,
    params: &AdmittedTemporalRequest,
) -> Result<HistoryCompleteness, TemporalError> {
    let window = params.window()?;
    let mut completeness = completeness.hold_gathered(&merged.entities, contributed, page, window);
    let cut_short = completeness.trim(&mut merged.entities, window.timeproperty);
    merged.warnings.extend(cut_short);
    Ok(completeness)
}
