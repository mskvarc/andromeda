//! Refusing a query for aggregates over an Attribute that was recorded nowhere
//! (clause 5.7.4.4).

use crate::temporal::{
    ProblemResponse,
    ResultInstanceExt,
    query::{
        forwarding::{ForwardedHistory, ForwardingRound, HistoryReach, QueryScope, TemporalForwarding, forward_temporal_history},
        in_effect_gathering::GatheringRequest,
        split_contribution::ContributionShape,
    },
    unrecorded_refusal::{AskableSources, Judged, NamesTold, asked_in_all, failures_of, refuse},
};
use andromeda_federation::{source_reach::SourceReach, split_entities::SplitEntities};
use andromeda_ngsi_ld_lexicon::{aggr_method::AggrMethod, attribute_name::AttributeName};
use andromeda_temporal::service::TemporalService;

/// Refuse the query of `request`, whose sources first answered with `history` as
/// `shape` says, over an Attribute it requests that was recorded nowhere. Where no
/// source was asked, what is held here decides it as it is read.
///
/// # Errors
///
/// The clause 5.7.4.4 `InvalidRequest`, the failures of
/// [`forward_temporal_history`], and the classified failure of expanding a name or
/// of reading what was recorded here.
pub(crate) async fn refuse_unrecorded(
    service: &TemporalService,
    sources: TemporalForwarding<'_>,
    request: GatheringRequest<'_>,
    shape: ContributionShape,
    history: Option<&mut ForwardedHistory>,
) -> Result<(), ProblemResponse> {
    let Some(history) = history.filter(|history| !history.asked.is_empty()) else {
        return Ok(());
    };
    let GatheringRequest { target, query } = request;
    let answered = history.sources.iter().flat_map(|source| &source.entities).chain(&history.past_the_cut);
    let unrecorded = service
        .unrecorded_attributes(target, query.params, query.context, answered)
        .await
        .with_instance(query.instance)?;
    let Some(unrecorded) = unrecorded else {
        return Ok(());
    };
    let queried = QueriedSources {
        sources,
        request,
        history,
        method: unrecorded.method,
    };
    let told = NamesTold::of(query.params, sources.split, shape.reach()).asked(&history.asked);
    let failures = refuse(unrecorded, told, &queried, query.instance).await?;
    history.sources.extend(failures);
    Ok(())
}

/// The sources of a query.
struct QueriedSources<'r> {
    /// How they are asked.
    sources: TemporalForwarding<'r>,
    /// The query.
    request: GatheringRequest<'r>,
    /// What they first answered it with.
    history: &'r ForwardedHistory,
    /// The method the Attributes are judged for.
    method: AggrMethod,
}

impl AskableSources for QueriedSources<'_> {
    async fn ask(&self, attributes: Vec<AttributeName>) -> Result<Judged, ProblemResponse> {
        let GatheringRequest { target, query } = self.request;
        let history = self.history;
        let judging = query.params.judging_attributes(attributes, self.method);
        let sources = TemporalForwarding {
            split: SplitEntities::Complete,
            reach: HistoryReach::AsAnswered,
            round: ForwardingRound::FollowUp {
                asked: SourceReach::Excluding(&history.failing),
            },
            ..self.sources
        };
        let judged = forward_temporal_history(sources, QueryScope::Distributed, target, &judging, query.context, query.instance).await?;
        let (asked, failures) = judged.map_or_default(|judged| (judged.asked, failures_of(judged.sources, &judged.failing).collect()));
        Ok(Judged {
            asked: asked_in_all(&history.asked, &history.failing, asked),
            failures,
        })
    }
}
