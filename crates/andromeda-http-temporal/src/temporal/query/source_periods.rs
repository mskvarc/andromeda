//! Closing the aggregates a query answers with to one period, those its sources
//! computed among them (clauses 4.5.19.1 and 5.7.4.4).
//!
//! Where a query leaves its end open and the sources are asked for the latest
//! instance of each Attribute beside their aggregates, those instances say where
//! the aggregates end. Whatever else is missing of the period is asked for
//! apart.

use crate::temporal::{
    ProblemResponse,
    ResultInstanceExt,
    TemporalQueryParameters,
    answer_period::{AnswerPeriod, CountingSources, SourceAggregates, is_of_the_whole_range},
    query::{
        forwarding::{ForwardedHistory, ForwardingRound, HistoryReach, QueryScope, TemporalForwarding, forward_temporal_history},
        in_effect_gathering::GatheringRequest,
    },
    whole_range_cut::WholeRangeCut,
};
use andromeda_federation::{outcome::ForwardedTemporalEntities, source_reach::SourceReach, split_entities::SplitEntities};
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::temporal::window::TimeInterval;
use andromeda_temporal::{latest_instants::LatestInstants, service::TemporalService};
use std::collections::HashMap;

/// What asking the sources for their latest instances said of the aggregates
/// they computed.
#[derive(Debug, Default)]
pub(crate) struct LatestAnswers {
    /// The instants the aggregates end at, where the query leaves that open.
    pub(super) ends: Option<LatestInstants>,
    /// The registrations whose source gave no answer.
    failing: Vec<Identifier>,
}

impl LatestAnswers {
    /// What `latest`, the answers to a request for the latest instances, says
    /// of the aggregates of `history`, both of the query of `params`.
    pub(super) fn of(params: &TemporalQueryParameters, history: &ForwardedHistory, latest: &ForwardedHistory) -> LatestAnswers {
        LatestAnswers {
            ends: ends_of_sources(params, history, latest),
            failing: latest.failing.clone(), // clone: the registrations outlive the answers, which join the history
        }
    }
}

/// What `latest`, the latest instances the sources of `history` hold, says of
/// the end of its aggregates under `params`; `None` for a query that names its
/// end or a period, and where an answer stops short of the window, whose
/// aggregates end where it stops.
fn ends_of_sources(params: &TemporalQueryParameters, history: &ForwardedHistory, latest: &ForwardedHistory) -> Option<LatestInstants> {
    let ends_open = match params.window().ok()?.interval {
        TimeInterval::After(_) => true,
        TimeInterval::Unbounded | TimeInterval::Before(_) | TimeInterval::Between { .. } => false,
    };
    let whole = !history.sources.iter().chain(&latest.sources).any(ForwardedTemporalEntities::stops_short);
    (ends_open && whole && params.aggr_period_duration.is_none()).then(|| LatestInstants::of(latest.sources.iter().flat_map(|source| &source.entities), params))
}

/// The aggregates the sources of a query computed, and what tells where they
/// lie.
#[derive(Debug, Default)]
pub(super) struct SourcePeriods {
    /// The aggregates.
    aggregates: SourceAggregates,
    /// What asking for the latest instances said of them, nothing where they
    /// weren't asked for.
    latest: LatestAnswers,
    /// The registrations whose source gave the query itself no answer.
    failing: Vec<Identifier>,
}

impl SourcePeriods {
    /// Those of `history`, the answers to the query of `params`, `computed_here`
    /// saying which entities this broker aggregated a part of itself.
    pub(super) fn of(params: &TemporalQueryParameters, history: &mut ForwardedHistory, computed_here: impl Fn(&Identifier) -> bool) -> SourcePeriods {
        SourcePeriods {
            aggregates: SourceAggregates::of(params, &history.sources, computed_here),
            latest: history.latest_instants.take().unwrap_or_default(),
            failing: history.failing.clone(), // clone: the registrations outlive the answers, which the merge takes
        }
    }

    /// Close the aggregates of `answer`, the page `request` is answered with
    /// from a read over `interval` or, as `cut` says, over a part of it, to the one
    /// period they share, and answer the
    /// clause 6.3.17 warnings of asking for it. Only the sources of aggregates
    /// that nothing tells the place of are asked to count what the page shows of
    /// them, in one request each unless the identifiers of the page fill several.
    ///
    /// # Errors
    ///
    /// The failures of [`forward_temporal_history`], and the classified failure
    /// of expanding the name of an aggregated Attribute.
    pub(super) async fn close(
        self,
        service: &TemporalService,
        sources: TemporalForwarding<'_>,
        request: GatheringRequest<'_>,
        (interval, cut): (TimeInterval, Option<&WholeRangeCut>),
        answer: &mut [TemporalHistory],
    ) -> Result<Vec<NgsiLdWarning>, ProblemResponse> {
        let query = request.query;
        if !is_of_the_whole_range(query.params) {
            return Ok(Vec::new());
        }
        let ends = match &self.latest.ends {
            Some(latest) => service
                .ends_of_aggregates(&self.aggregates.computed_there(answer), latest, query.context)
                .await
                .with_instance(query.instance)?,
            None => HashMap::new(),
        };
        let period = AnswerPeriod::of((interval, cut), answer, &self.aggregates, &ends);
        let failing = [self.failing, self.latest.failing].concat();
        period.close_asking(query.params, &failing, &QueriedSources { sources, request }, answer).await
    }
}

/// The sources of a query.
struct QueriedSources<'r> {
    /// How they are asked.
    sources: TemporalForwarding<'r>,
    /// The query.
    request: GatheringRequest<'r>,
}

impl CountingSources for QueriedSources<'_> {
    async fn count(&self, counting: TemporalQueryParameters, registrations: Vec<Identifier>) -> Result<Vec<ForwardedTemporalEntities>, ProblemResponse> {
        let GatheringRequest { target, query } = self.request;
        let sources = TemporalForwarding {
            split: SplitEntities::Complete,
            reach: HistoryReach::AsAnswered,
            round: ForwardingRound::FollowUp {
                asked: SourceReach::Among(&registrations),
            },
            ..self.sources
        };
        let counted = forward_temporal_history(sources, QueryScope::Distributed, target, &counting, query.context, query.instance).await?;
        Ok(counted.map_or_default(|counted| counted.sources))
    }
}

#[cfg(test)]
mod tests;
