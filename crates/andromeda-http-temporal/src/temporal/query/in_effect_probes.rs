//! Asking the registered context sources for the Scopes in effect in a query's
//! window (clauses 4.18 and 5.7.4.4).

use crate::temporal::{
    ContextSpec,
    CsrModeFilter,
    ForwardTemporalQueryRequest,
    ForwardingOperation,
    ProblemResponse,
    query::forwarding::{TemporalForwarding, forwarding_outcome},
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_federation::{
    in_effect_probe::InEffectReading,
    outcome::ForwardedTemporalEntities,
    refused_aggregate::RefusedAggregate,
    request::EntityMapInUse,
    result_budget::ResultBudget,
    source_paging::SourcePaging,
    source_reach::SourceReach,
};
use andromeda_ngsi_ld_query::filter::language_targeting::LanguageTargeting;
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use axum::http::Uri;

/// Ask every matching context source, once per reading of `readings`, for the
/// Scopes the query's scope filter reads in effect in its window (clauses 4.18 and
/// 5.7.4.4).
///
/// Each probe walks every page of every source's answer under a budget of
/// its own, the size of the window query's (clause 4.12), and a source that
/// cannot be reached contributes a clause 6.3.17 warning, as for the window.
///
/// # Errors
///
/// The clause 4.12 `TooManyResults` refusal when a probe's answers exceed its
/// budget, and
/// the classified failure of a forwarding this broker's own store failed.
pub(crate) async fn forward_in_effect_probes(
    sources: TemporalForwarding<'_>,
    target: &ContextTarget,
    request: InEffectRequest<'_>,
    readings: &[InEffectReading],
) -> Result<Vec<ForwardedTemporalEntities>, ProblemResponse> {
    let TemporalForwarding {
        forwarding,
        triggering,
        split,
        map_use,
        filters,
        reach: _,
        round: _,
        narrowing: _,
    } = sources;
    // The probes forward the client's `q` as written, which each source reads
    // as its own configuration does; the negotiated level decides this
    // broker's reading alone.
    let InEffectRequest {
        params,
        context,
        language_targeting: _,
        instance,
    } = request;
    let mut answers = Vec::new();
    for reading in readings {
        let budget = ResultBudget::new(forwarding.result_limits());
        let forwarded = forwarding
            .forward_in_effect_probe(
                target,
                ForwardTemporalQueryRequest {
                    client_query: params,
                    split,
                    context,
                    operation: ForwardingOperation::QueryTemporalEntity,
                    triggering,
                    csf: filters.csf(),
                    geo: filters.geo(),
                    mode_filter: CsrModeFilter::All,
                    reach: SourceReach::Every,
                    entity_map: EntityMapInUse::from(map_use),
                    paging: SourcePaging::Walk(&budget),
                    refused: RefusedAggregate::Reported,
                },
                *reading,
            )
            .await;
        answers.extend(forwarding_outcome(forwarded, instance)?.results);
    }
    Ok(answers)
}

/// The query the in-effect probes are derived from.
#[derive(Clone, Copy)]
pub(crate) struct InEffectRequest<'r> {
    /// The client's query.
    pub(crate) params: &'r AdmittedTemporalRequest,
    /// The request context.
    pub(crate) context: &'r ContextSpec,
    /// What the query's target languages may be and how they select
    /// languageMap keys.
    pub(crate) language_targeting: LanguageTargeting,
    /// The request URI a failure names.
    pub(crate) instance: &'r Uri,
}
