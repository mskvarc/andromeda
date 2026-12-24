//! When a companion or a copy is reached again after an attempt that did not
//! bring it up to date.

use andromeda_retry::{growth::Growth, retry_policy::RetryPolicy, schedule::BackoffSchedule};
use std::{num::NonZeroU32, time::Duration};

/// How long after its last attempt a companion, a copy, a placement or a
/// withdrawal is tried again: one minute after the first, twice as long after
/// each one that follows, and an hour at most. A source that never answers is
/// so sent one request an hour for each copy, and an outage of a few minutes
/// delays a copy by about as long as it lasted.
pub const UPDATE_RETRY: BackoffSchedule = BackoffSchedule::new(Duration::from_secs(60), Duration::from_secs(3_600), Growth::Doubling);

/// How often, and how far apart, the source a registration stopped naming is
/// asked to delete a copy: four times within about a minute. Nothing can ask it
/// later, since its address is not kept, and the source the registration names
/// now is asked in its place.
pub const LEFT_COPY_RETRY: RetryPolicy = RetryPolicy {
    attempts: NonZeroU32::MIN.saturating_add(3),
    schedule: BackoffSchedule::new(Duration::from_secs(5), Duration::from_secs(30), Growth::Doubling),
};

/// How long a source may refuse its first copy for a reason that can pass (its
/// credentials, or the route to it) before the refusal is taken as final. It is
/// sent about thirty times until then.
pub const REFUSAL_PATIENCE: Duration = Duration::from_hours(24);
