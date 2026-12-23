//! The stretch of the time axis one page of a temporal capture settles: the
//! instances every holder's part of its entities was read for.
//!
//! A capture whose sources stopped short stores nothing past the instant every
//! one of them was read to, so the parts of one stretch are all there when it is
//! merged. Under `lastN` the window is read from its end, and an instance one
//! holder has not answered yet can take the place of an older one another holder
//! did (clause 5.7.4.4). Without it the window is read from its start, and an
//! instance not answered yet can be an older version of one another holder did
//! (clause 4.5.5.3). The stretches of a capture are then stored in the order of
//! their instants, so of two versions apart on `observedAt` the one observed
//! later is stored later, in place of the other.
//!
//! A page of the instances held here ends at an instant too, and settles the
//! stretch up to it. One observation two holders have stands at the same
//! `observedAt` of both, so what a source answered without an `instanceId` meets
//! the page that holds the same instance here, whichever page that is.

use andromeda_ngsi_ld_entity::document::instance_document::InstanceDocument;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::temporal::{instance_page::PageDirection, window::TimeInterval};
use chrono::{DateTime, Utc};
use std::mem;

/// How much of the window a stretch covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Extent {
    /// All of it.
    Whole,
    /// From its end down to this instant, the instances at it included.
    DownTo(DateTime<Utc>),
    /// From its start up to this instant. The instances at it are left to the
    /// next pass, whose window opens there.
    UpTo(DateTime<Utc>),
    /// From its start up to this instant, the instances at it included: a page
    /// of instances holds every one at the instant it ends at.
    Through(DateTime<Utc>),
}

/// What a page settles of the window it is read over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SettledStretch {
    /// How much of the window is settled.
    extent: Extent,
    /// The Temporal Property the instants are of.
    timeproperty: TimeProp,
}

impl SettledStretch {
    /// The whole window, on `timeproperty`.
    pub(super) const fn whole(timeproperty: TimeProp) -> SettledStretch {
        SettledStretch {
            extent: Extent::Whole,
            timeproperty,
        }
    }

    /// The stretch of a pass read in `direction` whose answers all reach `cut`,
    /// the whole window where none was cut.
    pub(super) const fn read_to(direction: PageDirection, cut: Option<DateTime<Utc>>, timeproperty: TimeProp) -> SettledStretch {
        let extent = match (direction, cut) {
            (PageDirection::Forward | PageDirection::Backward { .. }, None) => Extent::Whole,
            (PageDirection::Forward, Some(cut)) => Extent::UpTo(cut),
            (PageDirection::Backward { .. }, Some(cut)) => Extent::DownTo(cut),
        };
        SettledStretch { extent, timeproperty }
    }

    /// What of this stretch a page of instances read in `direction` as far as
    /// `cut` settles, all of it where the page was read to the end.
    pub(super) fn as_far_as(self, direction: PageDirection, cut: Option<DateTime<Utc>>) -> SettledStretch {
        let extent = match (cut.filter(|_| !self.is_covered_to(cut)), direction) {
            (None, PageDirection::Forward | PageDirection::Backward { .. }) => self.extent,
            (Some(cut), PageDirection::Forward) => Extent::Through(cut),
            (Some(cut), PageDirection::Backward { .. }) => Extent::DownTo(cut),
        };
        SettledStretch { extent, ..self }
    }

    /// The Temporal Property the stretch lies on.
    pub(super) const fn timeproperty(self) -> TimeProp {
        self.timeproperty
    }

    /// Whether the whole window is settled, so that no later pass reads the rest
    /// of it.
    pub(super) const fn is_whole(self) -> bool {
        matches!(self.extent, Extent::Whole)
    }

    /// Whether a part read as far as `cut`, to the end of the window without
    /// one, holds everything of the stretch.
    pub(super) fn is_covered_to(self, cut: Option<DateTime<Utc>>) -> bool {
        match (self.extent, cut) {
            (_, None) => true,
            (Extent::Whole, Some(_)) => false,
            (Extent::DownTo(since), Some(cut)) => cut <= since,
            (Extent::UpTo(until) | Extent::Through(until), Some(cut)) => cut >= until,
        }
    }

    /// Whether an instance at `instant` is settled.
    fn holds_instant(self, instant: DateTime<Utc>) -> bool {
        match self.extent {
            Extent::Whole => true,
            Extent::DownTo(since) => instant >= since,
            Extent::UpTo(until) => instant < until,
            Extent::Through(until) => instant <= until,
        }
    }

    /// Whether `instance`, of the attribute `name`, is settled. The Scope has no
    /// position on the axis (clause 4.18), nor has an instance without an
    /// instant there, so neither waits for one.
    fn holds(self, name: &AttributeName, instance: &InstanceDocument) -> bool {
        name.is_scope() || instance.instant_on(self.timeproperty).is_none_or(|instant| self.holds_instant(instant))
    }

    /// Whether any of `histories` holds an instance that is not settled.
    pub(super) fn leaves_some_of(self, histories: &[TemporalHistory]) -> bool {
        let mut documents = histories.iter().filter_map(TemporalHistory::instances);
        documents.any(|document| document.instances().any(|(name, instance)| !self.holds(name, instance)))
    }

    /// Take what is settled out of `history`: nothing when none of it is, and
    /// all of one that holds no instance.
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
        let kept = |instant| window.holds(instant) && self.holds_instant(instant);
        histories.retain_mut(|history| match history {
            TemporalHistory::Instances(document) if document.instance_count() > 0 => {
                document.retain_instances(|name, instance| name.is_scope() || instance.instant_on(self.timeproperty).is_some_and(kept));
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
    use andromeda_ngsi_ld_query::temporal::{instance_page::PageDirection, window::TimeInterval};
    use pretty_assertions::assert_eq;
    use std::num::NonZeroU32;

    /// The direction a query with `lastN` is read in.
    const BACKWARD: PageDirection = PageDirection::Backward { requested: NonZeroU32::MIN };

    fn since(day: Option<u32>) -> SettledStretch {
        SettledStretch::read_to(BACKWARD, day.map(at), TimeProp::Observed)
    }

    fn until(day: u32) -> SettledStretch {
        SettledStretch::read_to(PageDirection::Forward, Some(at(day)), TimeProp::Observed)
    }

    fn held_by(history: &TemporalHistory) -> (Vec<u32>, usize) {
        held(history.instances().expect("a history of instances"))
    }

    /// The Scope has no instant to wait for (clause 4.18), so it is taken with
    /// the first instances, and a history none of which is settled stays whole.
    /// An instance at the instant a stretch reaches up to is of the next one,
    /// whose window opens there.
    #[test]
    fn what_is_settled_is_taken_out_and_the_other_instances_stay() {
        for (stretch, taken, left) in [
            (since(None), (vec![1, 2, 3], 1), (vec![], 0)),
            (since(Some(2)), (vec![2, 3], 1), (vec![1], 0)),
            (since(Some(4)), (vec![], 1), (vec![1, 2, 3], 0)),
            (until(4), (vec![1, 2, 3], 1), (vec![], 0)),
            (until(2), (vec![1], 1), (vec![2, 3], 0)),
            (until(1), (vec![], 1), (vec![1, 2, 3], 0)),
        ] {
            let mut history = TemporalHistory::Instances(vehicle(1, "Vehicle", &[1, 2, 3], true));
            assert_eq!(stretch.take_from(&mut history).as_ref().map(held_by), Some(taken), "{stretch:?}");
            assert_eq!(held_by(&history), left, "{stretch:?}");
        }
        for stretch in [since(Some(3)), until(2)] {
            let mut unsettled = TemporalHistory::Instances(vehicle(1, "Vehicle", &[2], false));
            assert!(stretch.take_from(&mut unsettled).is_none());
            assert_eq!(held_by(&unsettled), (vec![2], 0));
            let mut dataless = TemporalHistory::Instances(vehicle(1, "Vehicle", &[], false));
            let taken = stretch.take_from(&mut dataless).expect("nothing to wait for");
            assert_eq!(taken.id(), Some(&identifier(1)));
        }
    }

    /// What is read here is stored by the pass whose window and stretch hold it
    /// alone. An entity answered without an instance stays, as it stays in the
    /// result of a query naming datasets.
    #[test]
    fn a_page_keeps_what_the_pass_settles_of_its_window() {
        let window = TimeInterval::Between { from: at(2), to: at(6) };
        for (stretch, kept) in [
            (since(None), vec![2, 4]),
            (since(Some(4)), vec![4]),
            (since(Some(5)), vec![]),
            (until(4), vec![2]),
            (until(2), vec![]),
        ] {
            let mut histories = vec![
                TemporalHistory::Instances(vehicle(1, "Vehicle", &[1, 2, 4, 6], false)),
                TemporalHistory::Instances(vehicle(2, "Vehicle", &[], false)),
            ];
            stretch.keep_in(window, &mut histories);
            let days: Vec<u32> = histories.iter().flat_map(|history| held_by(history).0).collect();
            assert_eq!(days, kept, "{stretch:?}");
            assert_eq!(histories.len(), if kept.is_empty() { 1 } else { 2 }, "{stretch:?}");
        }
    }

    /// A page covers a stretch it was read past the end of, and so does one read
    /// to the end of the window, whether or not it holds more than the stretch.
    #[test]
    fn a_part_covers_the_stretch_it_was_read_past() {
        for (stretch, covering, short, leaving) in [
            (since(Some(4)), vec![Some(4), Some(3), None], vec![Some(5)], [(3, true), (4, false)]),
            (until(4), vec![Some(4), Some(5), None], vec![Some(3)], [(4, true), (3, false)]),
            (since(None), vec![None], vec![Some(1), Some(9)], [(1, false), (9, false)]),
        ] {
            for cut in covering {
                assert!(stretch.is_covered_to(cut.map(at)), "{stretch:?} read to {cut:?}");
            }
            for cut in short {
                assert!(!stretch.is_covered_to(cut.map(at)), "{stretch:?} read to {cut:?}");
            }
            for (day, leaves) in leaving {
                let held = [TemporalHistory::Instances(vehicle(1, "Vehicle", &[day], true))];
                assert_eq!(stretch.leaves_some_of(&held), leaves, "{stretch:?} of day {day}");
            }
        }
    }

    /// A page of instances holds every one at the instant it ends at, so it
    /// settles them, and one that reaches past the stretch settles all of it.
    #[test]
    fn a_page_settles_the_stretch_as_far_as_it_was_read() {
        for (stretch, direction, page, settled) in [
            (since(Some(4)), BACKWARD, Some(5), since(Some(5))),
            (since(Some(4)), BACKWARD, Some(3), since(Some(4))),
            (since(None), BACKWARD, Some(3), since(Some(3))),
            (since(Some(4)), BACKWARD, None, since(Some(4))),
            (until(4), PageDirection::Forward, Some(4), until(4)),
            (until(4), PageDirection::Forward, None, until(4)),
        ] {
            assert_eq!(stretch.as_far_as(direction, page.map(at)), settled, "{stretch:?} as far as {page:?}");
        }
        for (stretch, kept) in [(until(4), vec![1, 2, 3]), (since(None), vec![1, 2, 3]), (until(3), vec![1, 2])] {
            let mut history = TemporalHistory::Instances(vehicle(1, "Vehicle", &[1, 2, 3, 4], false));
            let taken = stretch.as_far_as(PageDirection::Forward, Some(at(3))).take_from(&mut history);
            assert_eq!(taken.as_ref().map(held_by), Some((kept, 0)), "{stretch:?} as far as day 3");
        }
        assert!(since(None).is_whole() && !since(Some(1)).is_whole() && !until(9).is_whole());
    }
}
