//! The temporal query for the instance each stream held just before an
//! instant (clauses 4.11 and 5.7.4).
//!
//! What a holder has of an instant is asked for with standard parameters alone:
//! `timerel=before` at it, which clause 4.11 makes an exclusive bound,
//! and `lastN=1`, which Table 6.18.3.2-1 applies "per Attribute, per Entity".
//! `lastN` counts Attribute instances (clause 5.7.4.4) and a Scope is none (clause
//! 4.18), so the Scope history up to the instant comes whole beside them.

use crate::query::temporal::{TemporalQueryParameters, group_keys::EVERY_INSTANT};
use andromeda_ngsi_ld_lexicon::{time_prop::TimeProp, time_rel::TimeRel};
use chrono::{DateTime, Utc};
use std::num::NonZeroU32;

impl TemporalQueryParameters {
    /// The query for the latest instance of every attribute and the Scope
    /// placed on `timeproperty` before `start`. It selects no entity: the
    /// caller names the entities it asks about.
    #[must_use]
    pub fn latest_before(start: DateTime<Utc>, timeproperty: TimeProp) -> TemporalQueryParameters {
        TemporalQueryParameters::builder()
            .timerel(Some(TimeRel::Before))
            .time_at(Some(start))
            .timeproperty(Some(timeproperty))
            .last_n(Some(NonZeroU32::MIN))
            .build()
    }

    /// [`TemporalQueryParameters::latest_before`] the instant a window closes at, or
    /// the query for the latest instance of all where it closes at none.
    #[must_use]
    pub fn latest_until(closing: Option<DateTime<Utc>>, timeproperty: TimeProp) -> TemporalQueryParameters {
        let Some(closing) = closing else {
            let (timerel, time_at, _) = EVERY_INSTANT.parts();
            return TemporalQueryParameters::builder()
                .timerel(timerel)
                .time_at(time_at)
                .timeproperty(Some(timeproperty))
                .last_n(Some(NonZeroU32::MIN))
                .build();
        };
        TemporalQueryParameters::latest_before(closing, timeproperty)
    }
}

#[cfg(test)]
mod tests {
    use crate::query::temporal::TemporalQueryParameters;
    use andromeda_ngsi_ld_lexicon::{time_prop::TimeProp, time_rel::TimeRel};
    use chrono::{DateTime, Utc};
    use std::num::NonZeroU32;

    fn noon() -> DateTime<Utc> {
        "2020-08-01T12:00:00Z".parse().expect("a valid instant")
    }

    /// Clause 4.11 with Table 6.18.3.2-1: the last instance before the start,
    /// on the Temporal Property asked for, and nothing else of a query.
    #[test]
    fn the_query_asks_for_the_last_instance_before_the_start() {
        let params = TemporalQueryParameters::latest_before(noon(), TimeProp::Deleted);
        pretty_assertions::assert_eq!(params.timerel, Some(TimeRel::Before));
        pretty_assertions::assert_eq!(params.time_at, Some(noon()));
        pretty_assertions::assert_eq!(params.timeproperty, Some(TimeProp::Deleted));
        pretty_assertions::assert_eq!(params.last_n, Some(NonZeroU32::MIN));
        pretty_assertions::assert_eq!(params.attrs, None);
        pretty_assertions::assert_eq!(params.dataset_id, None);
        pretty_assertions::assert_eq!(params.end_time_at, None);
        pretty_assertions::assert_eq!(params.id, None);
        pretty_assertions::assert_eq!(params.q, None);
    }

    /// Clause 5.7.4.4 refuses a query without a temporal query, so one for a window
    /// that never closes still states an interval, from before every instant on.
    #[test]
    fn a_window_that_never_closes_is_asked_for_the_last_instance_of_all() {
        let bounded = TemporalQueryParameters::latest_until(Some(noon()), TimeProp::Observed);
        pretty_assertions::assert_eq!((bounded.timerel, bounded.time_at), (Some(TimeRel::Before), Some(noon())));
        let open = TemporalQueryParameters::latest_until(None, TimeProp::Observed);
        pretty_assertions::assert_eq!(open.timerel, Some(TimeRel::After));
        assert!(open.time_at.is_some_and(|instant| instant < DateTime::UNIX_EPOCH));
        pretty_assertions::assert_eq!(open.last_n, Some(NonZeroU32::MIN));
    }
}
