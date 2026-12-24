//! The distributed half of a single-entity temporal retrieval (clause
//! 5.7.3.4): the Entity Map the retrieval runs under, the fan-out to every
//! matching registration, and the merge of what they returned onto the history
//! this broker holds itself, or, for an aggregated representation of an entity
//! held in more than one part, its aggregation here over every part.
//!
//! The response the assembled history is rendered into is decided by
//! `crate::temporal::retrieve`; this module decides only what there is to
//! render, which is the half that changes when a registration, a map or a
//! source's answer changes.

use crate::{
    error::{TemporalHttpClassify, temporal_problem},
    temporal::{
        ContextSpec,
        CsrModeFilter,
        Identifier,
        ProblemResponse,
        ResultInstanceExt,
        TemporalQueryParameters,
        collect_temporal_warnings,
        local_map_entities::LocalHistoryEntities,
        retrieve_aggregation::{RetrievalAggregation, RetrievalRound},
        retrieved_rest::PastThePage,
    },
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity_map::{
    contribution::SourceContribution,
    fingerprint::{FingerprintedRequest, fingerprint_of},
    recording::{PageMatches, RecordingFailure},
    reuse::{EntityMapFlag, EntityMapUse},
    service::EntityMapService,
};
use andromeda_federation::{
    FederationService,
    entity_result::temporal_contributions_of,
    forwarded_query::client_query::{ClientQuery, TemporalTraversal},
    instance_budget::InstanceBudget,
    request::{EntityMapInUse, ForwardRetrieveRequest, TriggeringRequest},
    source_reach::SourceReach,
};
use andromeda_http_extraction::follow_up_context::under_follow_up_context;
use andromeda_http_headers::{ngsild_entity_map::NgsiLdEntityMap, ngsild_warning::NgsiLdWarning};
use andromeda_http_response::declined_representation::single_source_declined;
use andromeda_ngsi_ld_lexicon::aggr_method::AggrMethod;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::{
    projection::{attrs_selection::AttrsAdmission, expanded_projection::ExpandedProjection},
    temporal::{owed_instances::OwedInstances, source_answers::SourceAnswers},
};
use andromeda_ngsi_ld_request::{follow_up_inputs::FollowUpInputs, query::temporal::admitted::AdmittedTemporalRequest};
use andromeda_temporal::{
    error::TemporalError,
    merged_parts::LocalPart,
    service::{TemporalRange, TemporalReadResult, TemporalService},
    temporal_not_found_reason::TemporalNotFoundReason,
};
use axum::http::Uri as RequestUri;

/// What a temporal retrieval assembled before its representation is rendered.
pub(crate) struct RetrievedHistory {
    /// The history of the entity the response carries, merged over every
    /// holder, before it is compacted under the request context.
    pub(crate) history: TemporalHistory,
    /// Range metadata of the merged history, present when the local read or
    /// a source cut it short.
    pub(crate) range: Option<TemporalRange>,
    /// What the pages after this one owe each Attribute of a `lastN`, by its
    /// expanded name, when that is known.
    pub(crate) owed: Option<OwedInstances>,
    /// The clause 6.3.17 warnings the forwarding produced.
    pub(crate) warnings: Vec<NgsiLdWarning>,
    /// The request's clause 4.21 projection, which narrows the members the
    /// response writes of the entity.
    pub(crate) projection: ExpandedProjection,
    /// The Entity Map the retrieval ran under, when one applies (clause 5.5.14).
    pub(crate) entity_map_uri: Option<Identifier>,
}

impl RetrievedHistory {
    /// What a local retrieval assembled: `result` as read, with no source
    /// contacted to warn about and no Entity Map in use (clause 5.7.3.4).
    pub(crate) fn local(result: TemporalReadResult) -> RetrievedHistory {
        RetrievedHistory {
            history: result.history,
            range: result.range,
            owed: result.owed,
            warnings: Vec::new(),
            projection: result.projection,
            entity_map_uri: None,
        }
    }
}

/// Resolve the Entity Map a distributed retrieval runs under.
///
/// Clause 5.7.3.4: a referenced live map fixes the registrations the retrieval
/// contacts; an expired or unknown one yields no inference, so a fresh map is
/// created instead.
///
/// # Errors
///
/// The classified failure of fingerprinting the request or of reading the map
/// store, including the clause 5.5.14 refusal of a map created by a request
/// with different parameters.
pub(crate) async fn resolve_retrieve_map(
    entity_maps: &EntityMapService,
    service: &TemporalService,
    params: &TemporalQueryParameters,
    context: &ContextSpec,
    referenced: Option<&NgsiLdEntityMap>,
    instance: &RequestUri,
) -> Result<EntityMapUse, ProblemResponse> {
    let referenced = referenced.map(NgsiLdEntityMap::as_inner);
    let flag = EntityMapFlag::from_parameter(params.entity_map);
    if !flag.involves_a_map(referenced) {
        return Ok(EntityMapUse::None);
    }
    let attrs = service
        .expand_attribute_names(params.attrs.as_deref().unwrap_or_default(), context, AttrsAdmission::ReifiedScopeAdmitted)
        .await
        .with_instance(instance)?;
    let fingerprint = under_follow_up_context(context, |context| {
        fingerprint_of(FingerprintedRequest::RetrieveTemporal {
            attrs: &attrs,
            inputs: &FollowUpInputs::of_temporal(params, context),
        })
    })
    .with_instance(instance)?;
    entity_maps
        .resolve_use(referenced, flag, &fingerprint, params.entity_map_lifetime.as_ref())
        .await
        .with_instance(instance)
}

/// The distributed half of a single-entity temporal retrieval: how it reaches
/// the registered sources, and the Entity Map that fixes which of them are
/// contacted and records what they returned.
pub(crate) struct RetrievalSources<'a> {
    /// The temporal service, which reads the local history and the request's
    /// projection.
    pub(crate) service: &'a TemporalService,
    /// The service that contacts every matching registration.
    pub(crate) forwarding: &'a FederationService,
    /// The store the used or minted Entity Map is written to (clause 5.5.14).
    pub(crate) entity_maps: &'a EntityMapService,
    /// The triggering request every forwarded copy replays, so a forwarding
    /// loop is detected rather than followed (clause 6.3.18).
    pub(crate) triggering: TriggeringRequest<'a>,
    /// The Entity Map the retrieval runs under: a referenced live map fixes
    /// the registrations contacted, a minted one is created for this request
    /// (clause 5.7.3.4).
    pub(crate) map_use: EntityMapUse,
}

/// Retrieve the entity's history from every matching source and this broker.
///
/// `sources` carries the distributed machinery; `target`, `id`, `params` and
/// `context` name the history being retrieved.
///
/// # Errors
///
/// The Table 6.4.3.2-3 `NotImplemented` answer when the one source holding all
/// the data declined the requested representation, the clause 4.12
/// `TooManyResults` refusal when the sources answer with more instances than
/// one request gathers, the classified failure of the local read, of an
/// aggregation here (merged instances that disagree in unit, family or value
/// shape among them) or of the map store, the 503 of a registration store that
/// is saturated or unreachable, and `ResourceNotFound` when the entity
/// is held neither locally nor by any matching registration, or the request's
/// projection leaves the merged entity no member (clause 5.7.3.4).
pub(crate) async fn distributed_retrieval(
    sources: RetrievalSources<'_>,
    target: &ContextTarget,
    id: &Identifier,
    params: &AdmittedTemporalRequest,
    context: &ContextSpec,
    instance: &RequestUri,
) -> Result<RetrievedHistory, ProblemResponse> {
    let RetrievalSources {
        service,
        forwarding,
        entity_maps,
        triggering,
        map_use,
    } = sources;
    // The part held here is paged by what each stream of it is owed. A source knows
    // one `lastN` for all it is asked for.
    let counting = params.counts_for_its_pages();
    let held_here = params.counted_for_pages();
    let params = &asked_of_sources(service, &held_here, context, instance).await?;
    let aggregation = RetrievalAggregation::of(params, forwarding.aggregation_gathering());
    let gathered = InstanceBudget::new(forwarding.max_query_instances());
    let round = RetrievalRound {
        service,
        forwarding,
        target,
        request: ForwardRetrieveRequest {
            entity_id: id,
            reach: SourceReach::Every,
            client_query: ClientQuery::TemporalRetrieve {
                id,
                params,
                traversal: TemporalTraversal::WalkedHere,
            },
            context,
            triggering,
            mode_filter: CsrModeFilter::All,
            entity_map: EntityMapInUse::from(&map_use),
        },
        params,
        gathered: &gathered,
        instance,
    };
    let mut forwarded = Box::pin(round.first(aggregation)).await?;
    if let Some(status) = forwarded.sources.single_source_status {
        return Err(single_source_declined(status, instance));
    }
    Box::pin(round.refuse_unrecorded(aggregation, &mut forwarded)).await?;
    let forwarded = forwarded;
    let mut warnings = collect_temporal_warnings(&forwarded.results);
    // Capture which registration returned which entity, and with which map,
    // before the merge (clauses 5.2.39 and 5.5.14).
    let mut contributions: Vec<SourceContribution> = temporal_contributions_of(&forwarded.results).collect();

    let had_remote_history = forwarded.results.iter().any(|result| !result.entities.is_empty());
    let source_answers = match (had_remote_history, forwarded.sources.asked.is_empty()) {
        (true, _) => SourceAnswers::Held,
        (false, true) => SourceAnswers::Absent,
        (false, false) => SourceAnswers::Silent,
    };
    let local = round.local_history(&held_here, source_answers).await?;
    let local_id = (local.part.membership() == LocalPart::Included).then(|| id.clone()); // clone: `id` is used again afterwards, so this Option takes its own copy
    let window = params.window().map_err(|error| temporal_problem(&TemporalError::from(error), instance))?;
    let sources = forwarded.sources;
    let failing = &sources.failing;
    let mut parts = Box::pin(round.anchored(aggregation, local, forwarded.results, &sources)).await?;
    let local_projection = parts.local.projection.take();
    let past = PastThePage::of(&parts.answered, parts.local.owed.take());
    let mut assembled = Box::pin(round.put_together(aggregation, parts, window, failing)).await?;
    warnings.append(&mut assembled.warnings);
    contributions.append(&mut assembled.contributions);

    // The local read compiled the request's projection already; a history only
    // a source holds still answers under it.
    let projection = match local_projection {
        Some(projection) => projection,
        None => service
            .request_projection(params, context)
            .await
            .map_err(|error| temporal_problem(&error, instance))?,
    };
    let merged = reduced_history(service, assembled.history.take(), id, &projection, context)
        .await
        .map_err(|error| temporal_problem(&error, instance))?;
    let answered = match merged {
        Ok(mut history) => {
            // Clause 5.7.3.4: `lastN` bounds the instances of the merged
            // history, so it is applied once more over the aggregation.
            if had_remote_history {
                round.keep_last_n(&mut history);
            }
            Ok(Box::pin(round.answered_page(history, assembled, past, &projection, failing)).await?)
        }
        Err(reason) => Err(reason),
    };
    let entity_map_uri = record_retrieve_map(entity_maps, map_use, contributions, local_id, instance).await?;
    let mut page = match answered {
        Ok(page) => page,
        Err(reason) => return Err(temporal_problem(&TemporalError::NotFound(reason), instance).with_warnings(warnings)),
    };
    warnings.append(&mut page.warnings);
    match &mut page.history {
        TemporalHistory::Aggregates(aggregates) if counting => aggregates.remove_method(AggrMethod::TotalCount),
        TemporalHistory::Aggregates(_) | TemporalHistory::Instances(_) => {}
    }
    Ok(RetrievedHistory {
        history: page.history,
        range: page.range,
        owed: page.owed,
        warnings,
        projection,
        entity_map_uri,
    })
}

/// The retrieval of `held_here` as the sources are asked for it: a page that follows
/// another one names the Attributes the ones before left owed alone, in the spelling of
/// `context`.
///
/// # Errors
///
/// The classified failure of naming them.
async fn asked_of_sources(
    service: &TemporalService,
    held_here: &AdmittedTemporalRequest,
    context: &ContextSpec,
    instance: &RequestUri,
) -> Result<AdmittedTemporalRequest, ProblemResponse> {
    // clone: the part held here is read by the expanded names, and with the lists of the client
    match held_here.page_last_n.clone() {
        Some(owed) => {
            let written = service.written_owed(owed, context).await.with_instance(instance)?;
            Ok(held_here.narrowed_to_owed(&written))
        }
        None => Ok(held_here.clone()),
    }
}

/// What `projection` leaves of `history`, the entity `id` put together from every
/// part, or why there is no evolution to answer with.
///
/// Clause 5.7.3.4: `ResourceNotFound` when the target Entity's history is held
/// neither locally nor by any source a matching registration forwarded to. A
/// registration that matched but whose sources returned no history leaves
/// nothing to answer with. The broker does not invent a temporal representation
/// from the registration's id and type, and clause 6.3.17 does not treat a
/// source's empty answer as abnormal. Clause 5.7.3.5: an entity reduced to no
/// member is no evolution either.
///
/// # Errors
///
/// Returns [`TemporalError::Query`] when the name of an aggregated Attribute
/// does not expand through `context`.
async fn reduced_history(
    service: &TemporalService,
    history: Option<TemporalHistory>,
    id: &Identifier,
    projection: &ExpandedProjection,
    context: &ContextSpec,
) -> Result<Result<TemporalHistory, TemporalNotFoundReason>, TemporalError> {
    let Some(history) = history else {
        return Ok(Err(TemporalNotFoundReason::Entity { id: id.clone() })); // clone: the refusal names the entity
    };
    let mut reduced = vec![history];
    service.project_histories(&mut reduced, projection, context).await?;
    // clone: the refusal names the entity
    Ok(reduced
        .pop()
        .ok_or_else(|| TemporalNotFoundReason::ProjectionLeftNothing { entity: id.clone() }))
}

/// Record the Entity Map the retrieval ran under and return its location.
///
/// Table 6.19.3.1-1 `entityMap`: the map the retrieval used is returned,
/// created now when none was in use (clause 5.7.3.4), naming this broker and
/// every registration that returned history; a reused map instead records the
/// maps its own sources answered with (clause 5.5.14). The recording is the one
/// every read under a map performs; a retrieval's half of it is the single
/// history it held itself, and the fact that it applied no filter and so sheds
/// nothing (clause 4.3.6.7).
///
/// # Errors
///
/// The classified failure of writing to the map store.
async fn record_retrieve_map(
    entity_maps: &EntityMapService,
    map_use: EntityMapUse,
    contributions: Vec<SourceContribution>,
    local_id: Option<Identifier>,
    instance: &RequestUri,
) -> Result<Option<Identifier>, ProblemResponse> {
    let local = LocalHistoryEntities::Retrieved(local_id.as_ref());
    entity_maps
        // A retrieval applies no filters, so it prunes nothing and the match set
        // is never consulted; the per-source reading is all it needs.
        .record_read(map_use, contributions, &local, local.page_filtering(), PageMatches::PerSource)
        .await
        .map_err(|failure| match failure {
            RecordingFailure::LocalEntities(problem) => problem,
            RecordingFailure::Store(error) => ProblemResponse::classified(error.classify_for_temporal_http(), instance.clone()), // clone: the problem response owns the request URI it names
        })
}
