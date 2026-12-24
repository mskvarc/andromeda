//! Which of two instances of one attribute is the most current (clause
//! 4.5.5.3).
//!
//! Clause 4.5.5.3 settles a conflict between two instances of one attribute
//! with the same `datasetId`: instances past their `expiresAt` are discarded,
//! "thereafter the one with the most recent observedAt `DateTime`, if present,
//! and otherwise the one with the most recent modifiedAt `DateTime`", and two
//! instances neither tells apart leave the result indeterminate. "If present"
//! is read per instance: an instance carrying `observedAt` is the one with the
//! most recent observation over one carrying none, so `modifiedAt` decides
//! only between two instances that carry no `observedAt` or the same one.
//! Every place that decides which instance stands (merging the answers of
//! several Context Sources, merging their Temporal Evolutions, folding a
//! Temporal Evolution into current state) reads the same order, and each
//! decides for itself what an undecided tie keeps.

use crate::{
    document::{instance_document::InstanceDocument, slot::Slot},
    instance::Instance,
};
use andromeda_ngsi_ld_lexicon::time::{date_time::NgsiLdDateTime, system_instant::SystemInstant};
use chrono::{DateTime, Utc};
use std::cmp::Ordering;

/// The two instants clause 4.5.5.3 orders an instance by.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InstanceRecency {
    /// The instance's `observedAt`, when it carries one.
    pub observed_at: Option<DateTime<Utc>>,
    /// The instance's `modifiedAt`, when it carries one.
    pub modified_at: Option<DateTime<Utc>>,
}

impl InstanceRecency {
    /// The instants a held instance carries.
    #[must_use]
    pub fn of(instance: &Instance) -> InstanceRecency {
        InstanceRecency {
            observed_at: instance.observed_at().map(NgsiLdDateTime::get),
            modified_at: instance.modified_at().map(SystemInstant::get),
        }
    }

    /// The instants an instance of a Temporal Evolution carries; one that
    /// removes its `observedAt` carries none.
    #[must_use]
    pub fn of_document(instance: &InstanceDocument) -> InstanceRecency {
        InstanceRecency {
            observed_at: instance.observed_at().and_then(Slot::as_set).map(|observed_at| observed_at.get()),
            modified_at: instance.modified_at().map(SystemInstant::get),
        }
    }

    /// How `self` orders against `other` under clause 4.5.5.3: the greater is
    /// the more current.
    ///
    /// Two distinct `observedAt` instants decide, and so does an `observedAt`
    /// on one side alone, which makes that side the more current; otherwise
    /// two `modifiedAt` instants do; an instance pair neither pair of instants
    /// tells apart is [`Ordering::Equal`], and the caller's own policy keeps
    /// one of them.
    #[must_use]
    pub fn order(&self, other: &InstanceRecency) -> Ordering {
        match (self.observed_at, other.observed_at) {
            (Some(own), Some(theirs)) if own != theirs => return own.cmp(&theirs),
            (Some(_), None) => return Ordering::Greater,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), Some(_)) | (None, None) => {}
        }
        match (self.modified_at, other.modified_at) {
            (Some(own), Some(theirs)) => own.cmp(&theirs),
            (None, Some(_) | None) | (Some(_), None) => Ordering::Equal,
        }
    }

    /// Whether the instance these are the instants of gives way to another of the
    /// same `instanceId`, whose instants are `other`: to a more current one, and where
    /// the instants leave that open, to one that says when it was modified if this one
    /// doesn't. Of two they don't tell apart the one held already stays.
    #[must_use]
    pub fn gives_way_to(&self, other: &InstanceRecency) -> bool {
        match self.order(other) {
            Ordering::Less => true,
            Ordering::Equal => self.modified_at.is_none() && other.modified_at.is_some(),
            Ordering::Greater => false,
        }
    }
}

/// How the records `left` and `right` of one instance order: by clause 4.5.5.3, and
/// where it leaves the result indeterminate, by the times their holders recorded,
/// one that carries a time after one that lacks it.
#[must_use]
pub fn recorded_order(left: &InstanceDocument, right: &InstanceDocument) -> Ordering {
    let recorded = |instance: &InstanceDocument| (instance.modified_at(), instance.created_at());
    InstanceRecency::of_document(left)
        .order(&InstanceRecency::of_document(right))
        .then_with(|| recorded(left).cmp(&recorded(right)))
}

/// How two answered records of one instance order where neither holder comes before
/// the other: as [`recorded_order`] has them, and two it doesn't tell apart by what
/// they hold, the one whose expanded form comes first being the greater. The order
/// is total, so the greatest of several is the same whoever answered first.
#[must_use]
pub fn standing_order(left: &InstanceDocument, right: &InstanceDocument) -> Ordering {
    recorded_order(left, right).then_with(|| right.to_vec().ok().cmp(&left.to_vec().ok()))
}

#[cfg(test)]
mod tests {
    use crate::history::instance_recency::InstanceRecency;
    use andromeda_ngsi_ld_lexicon::time::date_time::NgsiLdDateTime;
    use chrono::{DateTime, Utc};
    use pretty_assertions::assert_eq;
    use std::cmp::Ordering;

    fn at(raw: &str) -> DateTime<Utc> {
        raw.parse::<NgsiLdDateTime>().expect("a valid instant").get()
    }

    fn recency(observed_at: Option<DateTime<Utc>>, modified_at: Option<DateTime<Utc>>) -> InstanceRecency {
        InstanceRecency { observed_at, modified_at }
    }

    /// Clause 4.5.5.3: the most recent `observedAt` is the most current.
    #[test]
    fn distinct_observed_instants_decide() {
        let older = recency(Some(at("2020-01-01T00:00:00Z")), Some(at("2030-01-01T00:00:00Z")));
        let newer = recency(Some(at("2021-01-01T00:00:00Z")), Some(at("2000-01-01T00:00:00Z")));
        assert_eq!(older.order(&newer), Ordering::Less);
        assert_eq!(newer.order(&older), Ordering::Greater);
    }

    /// "and otherwise the one with the most recent modifiedAt".
    #[test]
    fn modified_instants_decide_when_the_observed_ones_do_not() {
        let same = Some(at("2020-01-01T00:00:00Z"));
        assert_eq!(
            recency(same, Some(at("2020-01-01T00:00:00Z"))).order(&recency(same, Some(at("2020-01-02T00:00:00Z")))),
            Ordering::Less
        );
        assert_eq!(
            recency(None, Some(at("2020-01-02T00:00:00Z"))).order(&recency(None, Some(at("2020-01-01T00:00:00Z")))),
            Ordering::Greater
        );
    }

    /// "the one with the most recent observedAt `DateTime`, if present": only
    /// the observed instance carries one, so it is the most current whatever
    /// either `modifiedAt` says.
    #[test]
    fn an_observed_instance_is_more_current_than_an_unobserved_one() {
        let observed = recency(Some(at("2020-01-05T00:00:00Z")), Some(at("2020-01-01T00:00:00Z")));
        let unobserved = recency(None, Some(at("2020-01-02T00:00:00Z")));
        assert_eq!(observed.order(&unobserved), Ordering::Greater);
        assert_eq!(unobserved.order(&observed), Ordering::Less);
        assert_eq!(recency(None, None).order(&recency(Some(at("2020-01-01T00:00:00Z")), None)), Ordering::Less);
    }

    /// The instance that says when it was modified stands over one that doesn't,
    /// whichever is held, and of two that say it alike the held one stays.
    #[test]
    fn a_held_instance_gives_way_to_a_dated_one_where_it_is_undated() {
        let day = |day: u32| Some(at(&format!("2020-01-{day:02}T00:00:00Z")));
        for (held, other, gives_way) in [
            ((day(1), None), (day(1), day(2)), true),
            ((day(1), day(2)), (day(1), None), false),
            ((None, None), (None, day(2)), true),
            ((day(3), None), (day(1), day(2)), false),
            ((day(1), None), (day(1), None), false),
            ((day(1), day(2)), (day(1), day(2)), false),
            ((day(1), day(2)), (day(1), day(3)), true),
        ] {
            let of = |(observed_at, modified_at)| recency(observed_at, modified_at);
            assert_eq!(of(held).gives_way_to(&of(other)), gives_way, "{held:?} beside {other:?}");
        }
    }

    /// Two instances neither pair of instants tells apart is indeterminate.
    #[test]
    fn an_undecided_pair_is_equal() {
        assert_eq!(recency(None, None).order(&recency(None, Some(at("2020-01-01T00:00:00Z")))), Ordering::Equal);
        assert_eq!(recency(None, None).order(&recency(None, None)), Ordering::Equal);
    }
}
