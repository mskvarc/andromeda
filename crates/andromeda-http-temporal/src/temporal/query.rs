//! HTTP handling for temporal query (clause 5.7.4).
//!
//! The operation has two HTTP bindings. Clause 6.18.3.2 carries the query in a
//! query string, clause 6.24.3.1 carries it in a clause 5.2.23 body, and clause
//! 6.24.1 says of the latter that "the behaviour of this clause mirrors the one
//! in clause 6.18.3.2". They therefore differ only in how the query reaches the
//! broker: once it has been decoded, [`run`] is the operation, and both
//! bindings hand it the same [`TemporalQueryRequest`].

use crate::{
    history_read::TemporalHistoryRead,
    temporal::{
        AcceptFormatNoGeo,
        ProblemResponse,
        Response,
        ResultInstanceExt,
        StatusCode,
        complete_history::HistoryCompleteness,
        query::{
            admission::{AdmittedQuery, admit_request},
            answered_page::{PageOutline, QueryAnswering},
            assembled_page::answer_assembled_page,
            first_answers::first_answers,
            forwarding::{ForwardedHistory, QueryScope, TemporalForwarding},
            hub_aggregation::aggregate_at_hub,
            in_effect_gathering::{GatheringRequest, InEffectGathering, gather_in_effect},
            local_parts::LocalParts,
            merged_history::MergedTemporalHistory,
            merged_page::{MergedPageCut, cut_merged_page},
            page::LocalRead,
            request::TemporalQueryRequest,
            split_contribution::{ContributionMerge, ContributionShape, contributed_entities, merge_with_contributions},
            streamed_page::{AnsweringSources, answer_streamed_page, answers_alone},
        },
    },
};
use andromeda_entity_map::reuse::EntityMapUse;
use andromeda_http_context_registry::response_rendering::ResponseContextSource;
use andromeda_http_extraction::prefer::PreferHeader;
use andromeda_http_response::unreadable_entity_warning::with_unreadable_entity_warnings;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::{
    projection::attrs_selection::AttrsAdmission,
    temporal::{contributed_entities::ContributedEntities, instance_page::InstancePage},
};
use andromeda_ngsi_ld_render::response::ResponseRenderer;
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use andromeda_temporal::{
    error::TemporalError,
    service::{TemporalQueryWarning, TemporalRange, TemporalService},
    streamed_page::TemporalQueryPage,
    temporal_invariant::TemporalInvariant,
};
use axum::http::Uri;
use std::collections::HashSet;

/// Admitting a decoded query before it runs.
mod admission;
/// Answering the query with its rendered page, whichever way the page was read.
mod answered_page;
/// A page answered whole, merged with what the context sources contributed.
mod assembled_page;
/// What the context sources first answer, and what it leaves open.
mod first_answers;
/// A followed pointer of a POST query, resolved to the held query.
pub(crate) mod followed_query;
/// Asking the registered context sources for their part of the history.
pub(crate) mod forwarding;
/// Aggregating here the entities a distributed aggregated query meets in more than one part.
pub(crate) mod hub_aggregation;
/// Gathering the Scope every part holds in force when a split query's window opens.
mod in_effect_gathering;
/// The parts this broker holds of the entities of an aggregated query.
mod local_parts;
/// Folding what those sources returned into the locally read history.
mod merged_history;
/// The page the query answers with, cut from the merged history.
mod merged_page;
/// The clause 6.3.10 element page the response points around.
pub(crate) mod page;
/// The query-string binding, and the request both bindings hand the operation.
pub(crate) mod request;
/// The `EntityMap` the query runs under.
mod request_entity_map;
/// Rendering the collection the query answers with.
mod response;
/// The entities a source contributed to a split query, and the filters decided over them.
mod split_contribution;
/// A page this broker answers alone, written one Entity at a time.
mod streamed_page;
/// Finding the entities a source holds without having aggregated them.
mod unaggregated_parts;
/// Closing the hub-computed aggregates of one response to the same whole-range period.
mod whole_range_join;
/// The query as the client wrote it, compiled once when a cursor or an Entity Map reads it.
mod written_query;

/// Run "Query Temporal Evolution of Entities" (clause 5.7.4) over a decoded
/// request, whichever binding decoded it.
///
/// # Errors
///
/// The classified failure of resolving the Entity Map the query runs under, of
/// reading the local history, of merging what the context sources contributed,
/// of walking the clause 4.5.23 join, or of rendering the negotiated
/// representation; and the Table 6.4.3.2-3 `NotImplemented` answer when the one
/// source holding all of the data declined that representation.
pub(crate) async fn run(request: TemporalQueryRequest) -> Result<Response, ProblemResponse> {
    let TemporalQueryRequest {
        services: state,
        target,
        accept,
        protocol,
        uri,
        api_root,
        headers,
        context,
        params,
        page,
        posted,
        ceiling,
    } = request;
    let service = &state.temporal;
    let (params, admitted) = Box::pin(admit_request(&state, &target, &context, protocol, params, page, &uri)).await?;
    let page = &admitted.page;
    let scope = QueryScope::of(&target, &params);

    let split = state.forwarding.split_entities(params.split_entities);
    let filtering = scope.splitting(split);
    let shape = ContributionShape::of(filtering, &params, state.forwarding.aggregation_gathering());

    // Forwarding runs before the local read, because under `splitEntities`
    // what the sources answered decides which entities the local read exempts
    // from the value, geo and scope filters (clause 5.7.4.4).
    let sources = TemporalForwarding::new(&state.forwarding, &admitted, &headers, split, shape.reach());
    let gathering = GatheringRequest::new(&target, &params, &context, admitted.language.targeting, &uri);
    let forwarded = first_answers(service, sources, shape, scope, gathering).await?;
    let in_effect = gather_in_effect(sources, service, gathering, filtering, forwarded.as_ref()).await?;

    let contributed = contributed_entities(filtering, &params, forwarded.as_ref(), in_effect.as_ref(), shape.rendering());
    let local = page.local_read(forwarded.as_ref(), &contributed);
    let read = TemporalHistoryRead {
        service: &state.temporal,
        target: &target,
        params: &params,
        context: &context,
        language_targeting: admitted.language.targeting,
        attrs_admission: AttrsAdmission::ReifiedScopeAdmitted,
    };
    let answering = QueryAnswering {
        state: &state,
        read: &read,
        queried: page,
        prefer: admitted.prefer,
        accept,
        api_root: &api_root,
        posted: posted.as_deref(),
        ceiling,
        uri: &uri,
    };
    // The renderer is started before the local read opens, so the read never
    // holds its connection while the response's context is resolved.
    let renderer = answering.renderer().await?;
    let local_result = match open_local_page(&read, &admitted, &local, &contributed, &uri).await? {
        TemporalQueryPage::Streamed(streamed) if answers_alone(forwarded.as_ref(), in_effect.as_ref(), &contributed, &params) => {
            let sources = AnsweringSources {
                forwarded,
                language_warning: admitted.language.warning,
            };
            return answer_streamed_page(answering, renderer, streamed, admitted.map_use, sources).await;
        }
        opened @ (TemporalQueryPage::Streamed(_) | TemporalQueryPage::Assembled(_)) => opened.collected().await.with_instance(&uri)?,
    };
    let unread = unread_entities(&local_result.warnings);
    let local_total = local_match_count(local_result.total_count).with_instance(&uri)?;
    let answers = forwarded.as_ref().map_or(&[][..], |history| history.sources.as_slice());
    let completeness = HistoryCompleteness::of(&params, local_result.range, answers).with_instance(&uri)?;
    let contribution = ContributionMerge {
        target: &target,
        params: &params,
        context: &context,
        language_targeting: admitted.language.targeting,
        filtering,
        shape,
        contributed: &contributed,
        projection: &local_result.projection,
    };
    let local_parts = LocalParts::new(local_result.entities, local_result.refused);
    let mut merged = reduced_merge(service, sources, gathering, contribution, local_parts, (forwarded, in_effect)).await?;
    let completeness = bound_merged_history(&mut merged, completeness, &contributed, local_result.page, &params).with_instance(&uri)?;
    let timeproperty = params.timeproperty_or_default();
    // Clause 6.3.17: a query evaluated by tag equality because a reached
    // source lacks extended filtering says so.
    merged.warnings.extend(admitted.language.warning);
    let warnings = with_unreadable_entity_warnings(merged.warnings, &unread);

    let (entities, total_count, reach) = cut_merged_page(
        merged.entities,
        MergedPageCut {
            window: local.merged,
            count: page.count(),
            local_total,
            local_reach: local_result.reach,
        },
        &params,
    );
    // Clause 6.3.10: the `Content-Range` describes the history the page's own
    // entities carry, read before a flat join appends the linked ones.
    let range = completeness.range(&entities, timeproperty);
    let outline = PageOutline {
        warnings,
        total_count,
        range,
        reach,
        // Clause 5.5.9.1: the boundary a cursor pointer walks from is the
        // first and last identifiers of the matching page, captured here
        // before the flat join appends the linked entities the page must not
        // point past.
        boundary: element_boundary(&entities),
        contributions: merged.contributions,
    };
    answer_assembled_page(answering, renderer, entities, &local_result.projection, outline, admitted.map_use).await
}

/// The history the page is cut from: `local` beside what the context
/// sources answered for the window and for the Scope in force when it opens,
/// every part of an entity merged as `merge` says, the filters decided over
/// them, and what they kept selected by the request's `attrs` and reduced to
/// its projection.
///
/// Clause 5.7.4.4 applies the Attribute list with the other filters, and
/// clause 5.7.4.5 reduces the entities they kept, so `lastN`, the page and the
/// count read them reduced.
///
/// # Errors
///
/// The failures of aggregating an entity here, of merging what the sources
/// answered, and of expanding a name of `attrs` or of an aggregated Attribute.
async fn reduced_merge(
    service: &TemporalService,
    sources: TemporalForwarding<'_>,
    gathering: GatheringRequest<'_>,
    merge: ContributionMerge<'_>,
    mut local: LocalParts,
    (forwarded, in_effect): (Option<ForwardedHistory>, Option<InEffectGathering>),
) -> Result<MergedTemporalHistory, ProblemResponse> {
    let instance = gathering.query.instance;
    let selected_here = selected_here(&local, &merge);
    let hub_aggregates = aggregate_at_hub(service, sources, gathering, merge.shape, &mut local, forwarded.as_ref()).await?;
    let mut merged = merge_with_contributions(service, merge, local.entities, forwarded, in_effect, instance).await?;
    hub_aggregates.replace_in(&mut merged);
    service
        .select_by_attributes(&mut merged.entities, merge.params, merge.context, &selected_here)
        .await
        .with_instance(instance)?;
    service
        .project_histories(&mut merged.entities, merge.projection, merge.context)
        .await
        .with_instance(instance)?;
    Ok(merged)
}

/// The entities the store selected by the request's `attrs` with nothing left to
/// decide of them once the parts are merged; none when the request has no list.
fn selected_here(local: &LocalParts, merge: &ContributionMerge<'_>) -> HashSet<Identifier> {
    if merge.params.attrs.is_none() {
        return HashSet::new();
    }
    // clone: the local parts move into the merge the list is applied after
    local.held().filter(|entity_id| !merge.contributed.contains(entity_id)).cloned().collect()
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

/// Open the local read of the query under `read`.
async fn open_local_page(
    read: &TemporalHistoryRead<'_>,
    admitted: &AdmittedQuery,
    local: &LocalRead<'_>,
    contributed: &ContributedEntities,
    instance: &Uri,
) -> Result<TemporalQueryPage, ProblemResponse> {
    read.service
        // clone: the query takes ownership, but the settlement still reads the contributed entities
        .query_page(
            read.target,
            read.params,
            &local.window,
            local.count,
            admitted.reading(read.context),
            contributed.clone(),
        )
        .await
        .with_instance(instance)
}

/// Start the normalized rendering that `accept` and `prefer` negotiate against
/// the context `source` presents.
///
/// Table 6.18.3.2-2 carries the 203 row and clause 6.3.6 the
/// `Preference-Applied` echo, so the preference the request expressed is what
/// renders; clause 6.3.12's representation is what decides how clause 4.3.6.8
/// reads an Attribute of the answer. Table 6.24.3.1-1 prints no 203 row for the
/// POST form, but clause 6.24.3.1 gives it the clause 5.7.4 behaviour of the
/// GET and clause 6.3.6 ties the echo to any response carrying a payload body,
/// so both bindings answer the same way.
async fn start_rendering<'a>(
    source: ResponseContextSource<'a>,
    accept: &AcceptFormatNoGeo,
    prefer: PreferHeader,
    instance: &Uri,
) -> Result<ResponseRenderer<'a>, ProblemResponse> {
    source
        .start_rendering_normalized(accept.media_type(), prefer.rendering_preferences())
        .await
        .with_instance(instance)
}

/// The status a temporal query answers with (Table 6.18.3.2-2 and Table
/// 6.24.3.1-1): 206 when the history (the local read's or a context
/// source's) was cut short at `range`, else 201 when `map_use` (re)creates an
/// `EntityMap`, else 200.
const fn response_status(range: Option<&TemporalRange>, map_use: &EntityMapUse) -> StatusCode {
    if range.is_some() {
        StatusCode::PARTIAL_CONTENT
    } else if map_use.mints() {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    }
}

/// The first and last entity identifiers of the matching element page, from
/// which a clause 5.5.9.1 cursor pointer is computed.
///
/// Absent when the page is empty or when an entity carries no readable `id`, in
/// which case the cursor pointers are not offered and the offset path stands.
fn element_boundary(entities: &[TemporalHistory]) -> Option<(Identifier, Identifier)> {
    let first = entities.first().and_then(TemporalHistory::id)?;
    let last = entities.last().and_then(TemporalHistory::id)?;
    Some((first.clone(), last.clone()))
}

/// The matching entities whose stored history the local read left out, each of
/// which the response names in a warning.
fn unread_entities(warnings: &[TemporalQueryWarning]) -> Vec<Identifier> {
    warnings.iter().map(|warning| warning.entity_id.clone()).collect() // clone: the list outlives the read it is taken from
}

/// The number of matches the local read reported, in the width the
/// `NGSILD-Results-Count` header carries.
///
/// # Errors
///
/// [`TemporalError::Internal`] when the store reported a negative count, which
/// counting rows cannot produce.
fn local_match_count(total: Option<i64>) -> Result<Option<usize>, TemporalError> {
    total
        .map(|count| usize::try_from(count).map_err(|_negative| TemporalError::from(TemporalInvariant::NegativeMatchCount)))
        .transpose()
}
