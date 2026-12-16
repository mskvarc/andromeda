//! The lifetime a Snapshot is created or patched with.
//!
//! Clause 5.16.1.4 sets `expiresAt` "taking into account the snapshotLifetime
//! requested, but applying the configured limit of the NGSI-LD system", and
//! table 5.2.41-1 types it as a `DateTime`, whose year has four digits. A
//! lifetime ending after the configured maximum is therefore given the
//! maximum, and the maximum itself ends at [`NgsiLdDateTime::LATEST`] at the
//! latest, so no lifetime is refused for its length.

use crate::{error::SnapshotError, snapshot_invariant::SnapshotInvariant, snapshot_validation_reason::SnapshotValidationReason};
use andromeda_ngsi_ld_lexicon::{duration::Iso8601Duration, time::date_time::NgsiLdDateTime};
use andromeda_ngsi_ld_model::lifetime_expiry::{LifetimeEnd, expiry};
use chrono::{DateTime, TimeDelta, Utc};
use std::time::Duration;

/// The lifetime a Snapshot starting at `starts_at` is given, capped at
/// `maximum_lifetime` and at [`NgsiLdDateTime::LATEST`], and the instant it
/// expires.
pub(crate) fn effective_snapshot_lifetime(
    starts_at: DateTime<Utc>,
    lifetime: &Iso8601Duration,
    maximum_lifetime: Duration,
) -> Result<(Iso8601Duration, DateTime<Utc>), SnapshotError> {
    let maximum_expires_at = maximum_end(starts_at, maximum_lifetime);
    match expiry(starts_at, lifetime) {
        LifetimeEnd::At(expires_at) if expires_at <= starts_at => Err(SnapshotValidationReason::LifetimeNotPositive.into()),
        LifetimeEnd::At(expires_at) if expires_at <= maximum_expires_at => Ok((*lifetime, expires_at)),
        LifetimeEnd::At(_) | LifetimeEnd::PastLatest => {
            let capped = (maximum_expires_at - starts_at).to_std().map_err(SnapshotInvariant::MaximumLifetime)?;
            Ok((Iso8601Duration::from_std(capped), maximum_expires_at))
        }
    }
}

/// The end of the configured maximum lifetime of a Snapshot starting at
/// `starts_at`, or [`NgsiLdDateTime::LATEST`] when it would end after it.
fn maximum_end(starts_at: DateTime<Utc>, maximum_lifetime: Duration) -> DateTime<Utc> {
    TimeDelta::from_std(maximum_lifetime)
        .ok()
        .and_then(|span| starts_at.checked_add_signed(span))
        .map_or(NgsiLdDateTime::LATEST.get(), |end| end.min(NgsiLdDateTime::LATEST.get()))
}

#[cfg(test)]
mod tests {
    use crate::{error::SnapshotError, service::lifetime::effective_snapshot_lifetime, snapshot_validation_reason::SnapshotValidationReason};
    use andromeda_ngsi_ld_lexicon::{duration::Iso8601Duration, time::date_time::NgsiLdDateTime};
    use chrono::{DateTime, TimeDelta, TimeZone, Utc};
    use std::time::Duration;

    /// The default configured maximum, thirty days.
    const THIRTY_DAYS: Duration = Duration::from_hours(30 * 24);

    fn start() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 8, 10, 0, 0).single().expect("a valid instant")
    }

    fn lifetime(text: &str) -> Iso8601Duration {
        text.parse().expect("a valid duration")
    }

    #[test]
    fn a_lifetime_within_the_maximum_is_kept() {
        let kept = effective_snapshot_lifetime(start(), &lifetime("PT1H"), THIRTY_DAYS).expect("a positive lifetime");
        pretty_assertions::assert_eq!(kept, (lifetime("PT1H"), start() + TimeDelta::hours(1)));
    }

    /// Clause 5.16.1.4 refuses only what table 5.2.41-1 restricts, and the
    /// table restricts `snapshotLifetime` to an ISO 8601 duration alone.
    #[test]
    fn a_lifetime_past_the_maximum_is_given_the_maximum_however_long() {
        for requested in ["P31D", "P10000Y", "P300000Y", "P1000000000Y"] {
            let capped = effective_snapshot_lifetime(start(), &lifetime(requested), THIRTY_DAYS).expect("a positive lifetime");
            pretty_assertions::assert_eq!(capped, (Iso8601Duration::from_std(THIRTY_DAYS), start() + TimeDelta::days(30)), "{requested}");
        }
    }

    #[test]
    fn a_maximum_ending_after_year_9999_ends_at_the_latest_instant() {
        let latest = NgsiLdDateTime::LATEST.get();
        let to_latest = (latest - start()).to_std().expect("the latest instant is after the start");
        for maximum in [to_latest + Duration::from_secs(1), Duration::from_hours(400_000 * 365 * 24), Duration::MAX] {
            let capped = effective_snapshot_lifetime(start(), &lifetime("P300000Y"), maximum).expect("a positive lifetime");
            pretty_assertions::assert_eq!(capped, (Iso8601Duration::from_std(to_latest), latest));
        }
    }

    #[test]
    fn a_lifetime_of_nothing_is_refused() {
        let refused = effective_snapshot_lifetime(start(), &lifetime("PT0S"), THIRTY_DAYS);
        assert!(
            matches!(refused, Err(SnapshotError::Validation(SnapshotValidationReason::LifetimeNotPositive))),
            "{refused:?}"
        );
    }
}
