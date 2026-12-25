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
        query::{
            admission::{AdmittedQuery, admit_request},
            answered_page::QueryAnswering,
            assembled_page::answer_assembled_page,
            first_answers::first_answers,
            forwarding::{QueryScope, TemporalForwarding},
            holder_narrowing::HolderNarrowing,
            in_effect_gathering::{GatheringRequest, gather_in_effect},
            merged_read::MergedRead,
            page::LocalRead,
            request::TemporalQueryRequest,
            split_contribution::{ContributionShape, contributed_entities},
            streamed_page::{AnsweringSources, answer_streamed_page, answers_alone},
            unrecorded_query::refuse_unrecorded,
        },
    },
};
use andromeda_entity_map::reuse::EntityMapUse;
use andromeda_http_context_registry::response_rendering::ResponseContextSource;
use andromeda_http_extraction::prefer::PreferHeader;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::{
    projection::attrs_selection::AttrsAdmission,
    temporal::{contributed_entities::ContributedEntities, scope_standing::ScopeStanding},
};
use andromeda_ngsi_ld_render::response::ResponseRenderer;
use andromeda_temporal::{
    error::TemporalError,
    query_reading::QueryReading,
    service::{TemporalQueryWarning, TemporalRange},
    streamed_page::TemporalQueryPage,
    temporal_invariant::TemporalInvariant,
};
use axum::http::Uri;

/// Admitting a decoded query before it runs.
mod admission;
/// Answering the query with its rendered page, whichever way the page was read.
mod answered_page;
/// A page answered whole, merged with what the context sources contributed.
mod assembled_page;
/// Computing again the whole-range aggregates that reach past the end of a page.
mod cut_aggregates;
/// Who decided which entities the filters keep.
mod filter_decision;
/// What the context sources first answer, and what it leaves open.
mod first_answers;
/// A followed pointer of a POST query, resolved to the held query.
pub(crate) mod followed_query;
/// Asking the registered context sources for their part of the history.
pub(crate) mod forwarding;
/// Narrowing what a source answered without the filters of the query.
mod holder_narrowing;
/// The entities of a distributed query aggregated at this broker, taking their place in the merge.
mod hub_aggregates;
/// Aggregating here the entities a distributed aggregated query meets in more than one part.
pub(crate) mod hub_aggregation;
/// Gathering the Scope every part holds in force when a split query's window opens.
mod in_effect_gathering;
/// Asking the sources for the Scope in force when the window opens.
mod in_effect_probes;
/// The instances the sources hold of the attributes a grouped query keys its aggregates by.
mod key_instances;
/// Grouping again the entities held here alone whose value keys a source holds.
pub(crate) mod keyed_local_parts;
/// The parts this broker holds of the entities of an aggregated query.
mod local_parts;
/// Folding what those sources returned into the locally read history.
mod merged_history;
/// The page the query answers with, cut from the merged history.
mod merged_page;
/// The page of a query the context sources may have contributed to.
mod merged_read;
/// The clause 6.3.10 element page the response points around.
pub(crate) mod page;
/// Which entities the page of an aggregated query holds, before the ones this broker aggregates are aggregated.
mod page_entities;
/// Where the page several answers make together ends.
pub(crate) mod page_stop;
/// What the first answers say of the parts of an entity that need no asking for.
mod part_evidence;
/// The query-string binding, and the request both bindings hand the operation.
pub(crate) mod request;
/// The `EntityMap` the query runs under.
mod request_entity_map;
/// Rendering the collection the query answers with.
mod response;
/// The Scopes held here of the entities only a source has data of.
mod scopes_held_here;
/// What the sources are asked for in a second round, and which entities are aggregated here for it.
mod second_round;
/// The latest listed instances the sources are asked for to select the entities by alone.
mod selecting_instances;
/// Closing the aggregates a query answers with to one period, those its sources computed among them.
mod source_periods;
/// The entities a source contributed to a split query, and the filters decided over them.
mod split_contribution;
/// A page this broker answers alone, written one Entity at a time.
mod streamed_page;
/// Finding the entities a source holds without having aggregated them.
mod unaggregated_parts;
/// Deciding whether an entity a partial answer says too little of holds a listed attribute.
mod undecided_parts;
/// What a page says of the entities whose history stored here does not read back.
mod unread_here;
/// Refusing a query for aggregates over an Attribute that was recorded nowhere.
mod unrecorded_query;
/// Looking up the versions held here of what the context sources answered.
mod versions_beside;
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
    let read_scope = match shape {
        ContributionShape::GatheredWhole(_) => service.gathered_scope(&params, &context).await.with_instance(&uri)?,
        ContributionShape::AsAnswered | ContributionShape::HubAggregated(_) => ScopeStanding::LeftOut,
    };
    let narrowing = HolderNarrowing {
        service,
        target: &target,
        query: &params,
        reading: QueryReading {
            context: &context,
            language_targeting: admitted.language.targeting,
        },
    };
    let sources = TemporalForwarding::new(&state.forwarding, &admitted, &headers, split, shape.reach(read_scope), &narrowing);
    let gathering = GatheringRequest::new(&target, &params, &context, admitted.language.targeting, &uri);
    let mut forwarded = Box::pin(first_answers(service, sources, shape, scope, gathering)).await?;
    refuse_unrecorded(service, sources, gathering, forwarded.as_mut()).await?;
    let forwarded = forwarded;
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
    let merged = MergedRead {
        service,
        sources,
        gathering,
        filtering,
        shape,
        contributed: &contributed,
        local: &local,
        count: page.count(),
    };
    let (entities, projection, mut outline) = merged.page(local_result, (forwarded, in_effect)).await?;
    // Clause 6.3.17: a query evaluated by tag equality because a reached
    // source lacks extended filtering says so.
    outline.warnings.extend(admitted.language.warning);
    answer_assembled_page(answering, renderer, entities, &projection, outline, admitted.map_use).await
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

/// The matching entities whose stored history the local read left out.
fn unread_entities(warnings: &[TemporalQueryWarning]) -> impl Iterator<Item = Identifier> {
    warnings.iter().map(|warning| warning.entity_id.clone()) // clone: the list outlives the read it is taken from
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
