//! Folding what the context sources returned into the locally read history
//! (clause 5.7.4.4).

use crate::temporal::{
    ForwardingMode,
    ProblemResponse,
    ResultInstanceExt,
    TemporalQueryParameters,
    collect_temporal_warnings,
    query::{
        filter_decision::FilterDecision,
        forwarding::{ForwardedHistory, too_many_results},
    },
};
use andromeda_entity_map::contribution::SourceContribution;
use andromeda_federation::{
    outcome::ForwardedTemporalEntities,
    split_entities::SplitEntities,
    temporal_result::{SourceNarrowing, merge_temporal_query_results},
};
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_ngsi_ld_model::temporal::{temporal_document::held_versions::HeldVersions, temporal_history::TemporalHistory};
use andromeda_temporal::error::TemporalError;
use axum::http::Uri;

/// Whether the entities the sources answered with join the local ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RemoteParts {
    /// They are folded into the local rows by identifier.
    Merged,
    /// They were rendered apart, over the merged instances, and only their
    /// warnings and contributions are taken: a source answered with instances
    /// the client did not ask for (clause 5.7.4.4).
    RenderedApart,
}

/// The merged history of a temporal query, and what the sources contributed to it.
pub(crate) struct MergedTemporalHistory {
    /// The local rows folded together with what every contacted source returned.
    pub(crate) entities: Vec<TemporalHistory>,
    /// The clause 6.3.17 warnings the forwarding produced.
    pub(crate) warnings: Vec<NgsiLdWarning>,
    /// Which registration returned which entity, and under which map, captured
    /// before the merge erased the boundary (clauses 5.2.39 and 5.5.14).
    pub(crate) contributions: Vec<SourceContribution>,
    /// Who decided which of the entities the filters keep.
    pub(crate) decision: FilterDecision,
}

/// Fold what the context sources returned into the local rows.
///
/// Clause 5.7.4.4: under `splitEntities` an auxiliary source holds part of an
/// entity the broker also holds, so its contribution joins the aggregation
/// instead of only filling gaps.
///
/// What each source answered is narrowed to the window of `params` as it
/// joins, without the instances `versions`, held here, stand in place of, and the
/// instances of each merged entity are ordered by its time property.
///
/// # Errors
///
/// The classified failure of a window that cannot be read back, which
/// validation has already ruled out, and the clause 4.12 `TooManyResults` refusal when the sources contributed and
/// the merged collection exceeds the budget they were walked under: the local
/// rows were read one past it, so a larger collection is refused rather than
/// paged from a truncation.
pub(crate) fn merge_forwarded_history(
    local_entities: Vec<TemporalHistory>,
    forwarded: Option<ForwardedHistory>,
    filtering: SplitEntities,
    remote: RemoteParts,
    versions: &HeldVersions,
    params: &TemporalQueryParameters,
    instance: &Uri,
) -> Result<MergedTemporalHistory, ProblemResponse> {
    let Some(history) = forwarded else {
        return Ok(MergedTemporalHistory {
            entities: local_entities,
            warnings: Vec::new(),
            contributions: Vec::new(),
            decision: FilterDecision::ByEachHolder,
        });
    };
    let contributed = history.holds_remote_entities();
    let contributions = history.contributions();
    let ForwardedHistory {
        sources,
        budget,
        refusing: _,
        asked: _,
        failing: _,
        declined: _,
        unjudged: _,
        undecided: _,
        past_the_cut: _,
        latest_instants: _,
        evidence: _,
        cut_follow_ups: _,
    } = history;
    let warnings = collect_temporal_warnings(&sources);
    let sources: Vec<ForwardedTemporalEntities> = match filtering {
        SplitEntities::Split => sources
            .into_iter()
            .map(|mut result| {
                if result.mode == ForwardingMode::Auxiliary {
                    result.mode = ForwardingMode::Inclusive;
                }
                result
            })
            .collect(),
        SplitEntities::Complete => sources,
    };
    let entities = match remote {
        RemoteParts::Merged => {
            let narrowing = SourceNarrowing {
                held: Some(versions),
                ..SourceNarrowing::of(params, filtering).map_err(TemporalError::from).with_instance(instance)?
            };
            merge_temporal_query_results(local_entities, sources, narrowing)
        }
        RemoteParts::RenderedApart => local_entities,
    };
    if contributed {
        budget
            .admit_collection(u64::try_from(entities.len()).unwrap_or(u64::MAX))
            .map_err(|exceeded| too_many_results(exceeded, instance))?;
    }
    Ok(MergedTemporalHistory {
        entities,
        warnings,
        contributions,
        decision: FilterDecision::ByEachHolder,
    })
}
