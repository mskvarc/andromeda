//! Reading everything the Context Sources of a captured split query hold of its
//! window, before its filters are decided over the gathered parts (clauses 4.12,
//! 5.7.4.4 and 6.3.10).
//!
//! The filters of a split query stay here, and `lastN` counts the instances they
//! leave of the merged entities. A source is therefore asked for every instance
//! of the window, without the `lastN` of the query, and its history is read to
//! the end before anything of it is judged. It is the request Query Temporal
//! Evolution of Entities makes of the same query, answered as that one is and
//! held to the same limits: the capture holds what the sources answer at once, no
//! more than `federation.query.max_instances` instances, and a query past a limit
//! is refused before any of it is stored.
//!
//! A source that stops short of the end of the window and cannot be read past
//! where it stopped fails the query: the capture would not be its result.

use crate::executor::{
    SnapshotExecutor,
    execution_failure::ExecutionFailure,
    source_instance_walk::refuse_unpositioned,
    source_pass::{SourcePass, forwarded_outcome, forwarded_request},
    temporal_capture::{TemporalCapture, capture_refused},
};
use andromeda_federation::{
    instance_budget::InstanceBudget,
    outcome::{ForwardReadOutcome, ForwardedTemporalEntities},
    result_budget::ResultBudget,
    source_paging::{HistoryBudget, SourcePaging},
    source_reach::SourceReach,
};
use andromeda_ngsi_ld_model::snapshot::ExecutionResultDetails;
use andromeda_ngsi_ld_query::temporal::{instance_page::PageDirection, scope_standing::ScopeStanding};
use chrono::{DateTime, Utc};

impl SnapshotExecutor {
    /// Every instance the sources hold of the window of the query, and the whole
    /// Scope of its entities where `scope` says that the query keeps it.
    ///
    /// # Errors
    ///
    /// Returns the query's failure: the sources answered more than a limit
    /// admits, the forwarding failed in this broker's own store, or the history
    /// of a source cannot be read to the end of the window.
    pub(super) async fn gather_histories(&self, capture: &TemporalCapture<'_>, scope: ScopeStanding) -> Result<SourcePass, ExecutionResultDetails> {
        let forwarding = &self.sources.forwarding;
        let budget = ResultBudget::new(forwarding.result_limits());
        let instances = InstanceBudget::new(forwarding.max_query_instances());
        let paging = SourcePaging::WalkHistory {
            budget: HistoryBudget {
                entities: &budget,
                instances: &instances,
            },
            scope,
        };
        let forwarded = forwarding
            .forward_temporal_query(
                &self.sources.live_target,
                forwarded_request(capture, (capture.params, capture.split), paging, SourceReach::Every),
            )
            .await;
        let ForwardReadOutcome { results, sources } = forwarded_outcome(capture, forwarded)?;
        refuse_unpositioned(&results).map_err(|refusal| capture_refused(capture, &ExecutionFailure::SourceWalkRefused(refusal)))?;
        if let Some(at) = cut_short_at(&results) {
            return Err(capture_refused(capture, &ExecutionFailure::SourceHistoryCutShort { at }));
        }
        Ok(SourcePass::of_histories(results, budget, sources.failing))
    }
}

/// The first instant one of `histories` stops at short of the end of the window, each
/// read as far as its source can be asked.
fn cut_short_at(histories: &[ForwardedTemporalEntities]) -> Option<DateTime<Utc>> {
    histories.iter().filter_map(|history| history.nearest_range_end(PageDirection::Forward)).min()
}

#[cfg(test)]
mod tests {
    use crate::executor::{
        gathered_history::cut_short_at,
        history_fixture::{answer, at, vehicle},
    };
    use andromeda_federation::{outcome::ForwardedTemporalEntities, partial_page::PartialPage};
    use pretty_assertions::assert_eq;

    /// The history of vehicle 1 a source answers, stopping as `partial_pages`
    /// say.
    fn history(partial_pages: Vec<PartialPage>) -> ForwardedTemporalEntities {
        ForwardedTemporalEntities {
            partial_pages,
            ..answer(vec![vehicle(1, "Vehicle", &[1], false)])
        }
    }

    fn cut_on(day: u32) -> PartialPage {
        PartialPage::Ranged(
            format!("DateTime 2024-01-01T00:00:00Z-2024-01-{day:02}T00:00:00Z/*")
                .parse()
                .expect("a content range"),
        )
    }

    /// Clause 5.16.1.4: "all pages are to be retrieved completely", so a history
    /// that ends before the window does is no result to store.
    #[test]
    fn a_history_that_stops_short_of_the_window_is_told_by_where_it_stops() {
        assert_eq!(cut_short_at(&[history(Vec::new()), history(Vec::new())]), None);
        assert_eq!(
            cut_short_at(&[history(vec![cut_on(5)]), history(Vec::new()), history(vec![cut_on(3)])]),
            Some(at(3))
        );
    }
}
