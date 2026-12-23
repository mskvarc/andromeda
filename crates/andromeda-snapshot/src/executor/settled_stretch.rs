//! The stretch of the time axis one page of a temporal capture settles: the
//! instances every holder's part of its entities was read for.
//!
//! Without `lastN` a page stores what it reads, wherever a source or this
//! broker stopped short. Under `lastN` the instances one holder has not
//! answered yet can take the place of an older one another holder did (clause
//! 5.7.4.4), so a page stores nothing older than the least recent instant every
//! part was read down to.

use andromeda_ngsi_ld_entity::document::instance_document::InstanceDocument;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::temporal::window::TimeInterval;
use chrono::{DateTime, Utc};
use std::mem;

/// What a page settles of the window it is read over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SettledStretch {
    /// The least recent instant settled; `None` where the whole window is.
    since: Option<DateTime<Utc>>,
    /// The Temporal Property the instants are of.
    timeproperty: TimeProp,
}

impl SettledStretch {
    /// The stretch from `since` on, or the whole window without it, on
    /// `timeproperty`.
    pub(super) const fn new(since: Option<DateTime<Utc>>, timeproperty: TimeProp) -> SettledStretch {
        SettledStretch { since, timeproperty }
    }

    /// This stretch, no older than `cut`, the instant another part was read
    /// down to, `None` when that part was read to the end.
    pub(super) fn no_older_than(self, cut: Option<DateTime<Utc>>) -> SettledStretch {
        SettledStretch {
            since: self.since.into_iter().chain(cut).max(),
            ..self
        }
    }

    /// Whether the whole window is settled, so that no later pass reads the rest
    /// of it.
    pub(super) const fn is_whole(self) -> bool {
        self.since.is_none()
    }

    /// The part of `window` settled.
    pub(super) fn of(self, window: TimeInterval) -> TimeInterval {
        match self.since {
            Some(since) if window.opening().is_none_or(|opening| *opening < since) => window.resumed_at(since),
            Some(_) | None => window,
        }
    }

    /// Whether `instance`, of the attribute `name`, is settled. The Scope has no
    /// position on the axis (clause 4.18), nor has an instance without an
    /// instant there, so neither waits for one.
    fn holds(self, name: &AttributeName, instance: &InstanceDocument) -> bool {
        name.is_scope()
            || self
                .since
                .is_none_or(|since| instance.instant_on(self.timeproperty).is_none_or(|instant| instant >= since))
    }

    /// Take what is settled out of `history`: nothing when all of it is older,
    /// and all of one that holds no instance.
    pub(super) fn take_from(self, history: &mut TemporalHistory) -> Option<TemporalHistory> {
        match history {
            TemporalHistory::Instances(document) => {
                let settled = document.instance_count() == 0 || document.instances().any(|(name, instance)| self.holds(name, instance));
                settled.then(|| TemporalHistory::Instances(document.split_instances(|name, instance| self.holds(name, instance))))
            }
            TemporalHistory::Aggregates(_) => Some(mem::replace(history, TemporalHistory::Instances(TemporalDocument::default()))),
        }
    }

    /// Keep of `histories`, read here, what is settled of `window`, and leave
    /// out an entity that only holds instances elsewhere.
    pub(super) fn keep_in(self, window: TimeInterval, histories: &mut Vec<TemporalHistory>) {
        let stretch = self.of(window);
        histories.retain_mut(|history| match history {
            TemporalHistory::Instances(document) if document.instance_count() > 0 => {
                document
                    .retain_instances(|name, instance| name.is_scope() || instance.instant_on(self.timeproperty).is_some_and(|instant| stretch.holds(instant)));
                document.instance_count() > 0
            }
            TemporalHistory::Instances(_) | TemporalHistory::Aggregates(_) => true,
        });
    }
}

#[cfg(test)]
mod tests {
    use crate::executor::{
        history_fixture::{at, held, identifier, vehicle},
        settled_stretch::SettledStretch,
    };
    use andromeda_ngsi_ld_lexicon::time_prop::TimeProp;
    use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
    use andromeda_ngsi_ld_query::temporal::window::TimeInterval;
    use pretty_assertions::assert_eq;

    fn since(day: Option<u32>) -> SettledStretch {
        SettledStretch::new(day.map(at), TimeProp::Observed)
    }

    fn held_by(history: &TemporalHistory) -> (Vec<u32>, usize) {
        held(history.instances().expect("a history of instances"))
    }

    /// The Scope has no instant to wait for (clause 4.18), so it is taken with
    /// the first instances, and a history all of which is older stays whole.
    #[test]
    fn what_is_settled_is_taken_out_and_the_older_instances_stay() {
        for (day, taken, left) in [
            (None, Some((vec![1, 2, 3], 1)), (vec![], 0)),
            (Some(2), Some((vec![2, 3], 1)), (vec![1], 0)),
            (Some(4), Some((vec![], 1)), (vec![1, 2, 3], 0)),
        ] {
            let mut history = TemporalHistory::Instances(vehicle(1, "Vehicle", &[1, 2, 3], true));
            assert_eq!(since(day).take_from(&mut history).as_ref().map(held_by), taken, "since {day:?}");
            assert_eq!(held_by(&history), left, "since {day:?}");
        }
        let mut older = TemporalHistory::Instances(vehicle(1, "Vehicle", &[1], false));
        assert!(since(Some(2)).take_from(&mut older).is_none());
        assert_eq!(held_by(&older), (vec![1], 0));
        let mut dataless = TemporalHistory::Instances(vehicle(1, "Vehicle", &[], false));
        let taken = since(Some(2)).take_from(&mut dataless).expect("nothing to wait for");
        assert_eq!(taken.id(), Some(&identifier(1)));
    }

    /// What is read here is stored by the pass whose window and stretch hold it
    /// alone. An entity answered without an instance stays, as it stays in the
    /// result of a query naming datasets.
    #[test]
    fn a_page_keeps_what_the_pass_settles_of_its_window() {
        let window = TimeInterval::Between { from: at(2), to: at(6) };
        for (day, kept) in [(None, vec![2, 4]), (Some(4), vec![4]), (Some(5), vec![])] {
            let mut histories = vec![
                TemporalHistory::Instances(vehicle(1, "Vehicle", &[1, 2, 4, 6], false)),
                TemporalHistory::Instances(vehicle(2, "Vehicle", &[], false)),
            ];
            since(day).keep_in(window, &mut histories);
            let days: Vec<u32> = histories.iter().flat_map(|history| held_by(history).0).collect();
            assert_eq!(days, kept, "since {day:?}");
            assert_eq!(histories.len(), if kept.is_empty() { 1 } else { 2 }, "since {day:?}");
        }
    }

    /// A source may name a cut before the window opens, which settles all of it.
    #[test]
    fn the_stretch_never_reaches_past_the_window() {
        let window = TimeInterval::After(at(3));
        assert_eq!(since(Some(2)).of(window), window);
        assert_eq!(since(Some(4)).of(window), TimeInterval::After(at(4)));
        assert_eq!(since(None).of(window), window);
        assert_eq!(since(Some(4)).no_older_than(Some(at(5))), since(Some(5)));
        assert_eq!(since(Some(4)).no_older_than(Some(at(3))), since(Some(4)));
        assert_eq!(since(None).no_older_than(Some(at(3))), since(Some(3)));
        assert_eq!(since(Some(4)).no_older_than(None), since(Some(4)));
    }
}
