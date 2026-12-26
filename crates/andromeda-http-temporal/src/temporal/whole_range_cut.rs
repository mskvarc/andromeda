//! The page of a distributed query for aggregates over the whole time range
//! where a source stops short of it (clauses 4.5.19.1 and 6.3.10).
//!
//! An aggregate without `aggrPeriodDuration` has one period, so none of an answer
//! that holds instances past the end of the page has a period on it. The page is
//! answered over the part of the range up to its end instead, and the next one
//! over the rest, so every instance is counted on one of them.
//!
//! The end is the boundary of a period, which holds no instance at its closing
//! instant (clause 4.5.19). An aggregate whose range the query leaves open names
//! the instant of its last instance, so one that ends where the page does holds an
//! instance of the next page.

use crate::temporal::{answer_period::is_of_the_whole_range, query::page_stop::PageStop};
use andromeda_federation::outcome::ForwardedTemporalEntities;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::temporal::window::TimeInterval;
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use std::collections::HashSet;

/// The part of its window a page of whole-range aggregates is of.
#[derive(Debug, Clone)]
pub(crate) struct WholeRangeCut {
    /// Where the page ends.
    stop: PageStop,
    /// The part of the window up to there.
    interval: TimeInterval,
    /// The client's request over that part, its filters read over the whole window.
    params: AdmittedTemporalRequest,
}

impl WholeRangeCut {
    /// The part of the window of `params` the page `answers` are on is of; `None`
    /// where it is all of it, or where each period has a place of its own. An
    /// answer that stops where the window opens leaves no part to answer.
    pub(crate) fn of(params: &AdmittedTemporalRequest, answers: &[ForwardedTemporalEntities]) -> Option<WholeRangeCut> {
        let stop = PageStop::of(answers, params).filter(|_| is_of_the_whole_range(params))?;
        let interval = stop.part_of(params.window().ok()?.interval)?;
        // clone: the response is still ranged over the window the client asked for
        let mut params = params.clone();
        params.read_on_over(interval);
        Some(WholeRangeCut { stop, interval, params })
    }

    /// The client's request over the part of its window the page is of.
    pub(crate) const fn params(&self) -> &AdmittedTemporalRequest {
        &self.params
    }

    /// The part of the window the page is of.
    pub(crate) const fn interval(&self) -> TimeInterval {
        self.interval
    }

    /// Whether `answer` is one the page ends with, whose aggregates are of the page.
    pub(crate) fn ends_with(&self, answer: &ForwardedTemporalEntities) -> bool {
        self.stop.is_of(answer)
    }

    /// Whether the aggregates of `history` may hold an instance past the page.
    pub(crate) fn is_passed_by(&self, history: &TemporalHistory) -> bool {
        match history {
            TemporalHistory::Aggregates(entity) => entity.period_span().is_some_and(|span| self.stop.is_passed_by(span)),
            TemporalHistory::Instances(_) => false,
        }
    }

    /// Take the aggregates away from each of `histories` that may hold an instance
    /// past the page, and say which those were. Their Attributes stay named, as a
    /// page names one that has nothing on it.
    pub(crate) fn clear<'h>(&self, histories: impl IntoIterator<Item = &'h mut TemporalHistory>) -> HashSet<Identifier> {
        let passing = histories.into_iter().filter(|history| self.is_passed_by(history));
        passing
            .filter_map(|history| {
                without_periods(history);
                history.id().cloned() // clone: the set outlives the histories, which the merge takes
            })
            .collect()
    }
}

/// Leave of the aggregates of `history` the names of their Attributes.
pub(crate) fn without_periods(history: &mut TemporalHistory) {
    match history {
        TemporalHistory::Aggregates(entity) => entity.retain_periods(|_| false),
        TemporalHistory::Instances(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        temporal::{TemporalQueryParameters, whole_range_cut::WholeRangeCut},
        test_history::held_aggregates,
    };
    use andromeda_federation::{outcome::ForwardedTemporalEntities, partial_page::PartialPage};
    use andromeda_linked_retrieval::admission::TemporalJoin;
    use andromeda_ngsi_ld_model::{registration::forwarding_mode::ForwardingMode, temporal::temporal_history::TemporalHistory};
    use andromeda_ngsi_ld_query::{
        filter::{compilation::FilterAdmission, complexity::FilterComplexityLimits, language_targeting::LanguageTargeting},
        temporal::window::TimeInterval,
    };
    use andromeda_ngsi_ld_request::query::temporal::{admitted::AdmittedTemporalRequest, operation::TemporalQueryOperation};
    use chrono::{DateTime, Utc};
    use pct::form;
    use pretty_assertions::assert_eq;
    use sonic_rs::json;

    fn at(hour: u32) -> DateTime<Utc> {
        format!("2026-11-06T{hour:02}:00:00Z").parse().expect("a valid instant")
    }

    fn query(raw: &str) -> AdmittedTemporalRequest {
        let params: TemporalQueryParameters = form::from_str(raw).expect("a valid temporal query");
        let admission = FilterAdmission {
            complexity: FilterComplexityLimits::PARSED,
            language_targeting: LanguageTargeting::Specification,
        };
        params
            .admit(TemporalQueryOperation::Retrieve, TemporalJoin::Spec, admission)
            .expect("a retrieval validation admits")
    }

    /// Room 1 counted from one hour to another.
    fn counted(from: u32, to: u32) -> TemporalHistory {
        let triples = json!([[1, format!("2026-11-06T{from:02}:00:00Z"), format!("2026-11-06T{to:02}:00:00Z")]]);
        held_aggregates(&json!({"id": "urn:ngsi-ld:Room:1", "type": "Room", "level": {"type": "Property", "totalCount": triples}}))
    }

    /// An answer that stopped short at each hour of `ends`.
    fn stopping(ends: &[u32]) -> ForwardedTemporalEntities {
        let range = |end: &u32| {
            format!("DateTime 2026-11-06T00:00:00Z-2026-11-06T{end:02}:00:00Z/*")
                .parse()
                .expect("a content range")
        };
        ForwardedTemporalEntities {
            registration_id: None,
            mode: ForwardingMode::Inclusive,
            entities: Vec::new(),
            warnings: Vec::new(),
            linked_map: None,
            partial_pages: ends.iter().map(|end| PartialPage::Ranged(range(end))).collect(),
        }
    }

    const COUNTING: &str = "format=aggregatedValues&aggrMethods=totalCount";

    /// Clause 6.3.10: the page ends at the nearest stop, and one at a bound of the
    /// window cuts nothing off.
    #[test]
    fn a_page_of_whole_ranges_is_of_the_window_up_to_the_nearest_stop() {
        let answers = [stopping(&[12]), stopping(&[]), stopping(&[10])];
        for (window, part) in [
            (
                "&timerel=after&timeAt=2026-11-06T00:00:00Z",
                Some(TimeInterval::Between { from: at(0), to: at(10) }),
            ),
            ("&timerel=before&timeAt=2026-11-06T23:00:00Z", Some(TimeInterval::Before(at(10)))),
            ("", Some(TimeInterval::Before(at(10)))),
            ("&timerel=after&timeAt=2026-11-06T10:00:00Z", None),
            ("&timerel=between&timeAt=2026-11-06T00:00:00Z&endTimeAt=2026-11-06T10:00:00Z", None),
            ("&timerel=after&timeAt=2026-11-06T00:00:00Z&aggrPeriodDuration=PT1H", None),
        ] {
            let asked = query(&format!("{COUNTING}{window}"));
            let cut = WholeRangeCut::of(&asked, &answers);
            assert_eq!(cut.as_ref().map(WholeRangeCut::interval), part, "{window}");
            let filtered = cut.as_ref().and_then(|cut| cut.params().continued());
            let whole = part.map(|_| asked.window().expect("a readable window").interval);
            assert_eq!(filtered, whole, "the filters of {window} read all of it");
            let read = cut.map(|cut| cut.params().window().expect("a readable window").interval);
            assert_eq!(read, part, "{window}");
        }
        assert!(WholeRangeCut::of(&query(COUNTING), &[stopping(&[])]).is_none());
        let backwards = WholeRangeCut::of(&query(&format!("{COUNTING}&lastN=5&timerel=before&timeAt=2026-11-06T23:00:00Z")), &answers);
        assert_eq!(
            backwards.map(|cut| cut.interval()),
            Some(TimeInterval::Between { from: at(12), to: at(23) }),
            "a page read backwards is reached least far at the latest stop"
        );
    }

    /// The next page opens at the instant this one ends at, so an aggregate that
    /// ends there holds an instance of the next one.
    #[test]
    fn an_aggregate_that_may_hold_an_instance_of_the_next_page_is_taken_away() {
        let cut =
            WholeRangeCut::of(&query(&format!("{COUNTING}&timerel=after&timeAt=2026-11-06T00:00:00Z")), &[stopping(&[10])]).expect("a stop in the window");
        for (to, passing) in [(9, false), (10, true), (14, true)] {
            let mut histories = [counted(0, to)];
            assert_eq!(cut.clear(&mut histories).len(), usize::from(passing), "{to}");
            let TemporalHistory::Aggregates(room) = &histories[0] else {
                panic!("aggregates");
            };
            assert_eq!(room.period_span().is_none(), passing, "{to}");
            assert!(room.holds_instances(), "the Attribute stays named");
        }
    }
}
