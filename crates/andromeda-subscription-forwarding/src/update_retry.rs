//! When a companion or a copy is reached again after an attempt that did not
//! bring it up to date.

use andromeda_retry::{growth::Growth, schedule::BackoffSchedule};
use std::time::Duration;

/// How long after its last attempt a companion, a copy, a placement or a
/// withdrawal is tried again: one minute after the first, twice as long after
/// each one that follows, and an hour at most. A source that never answers is
/// so sent one request an hour for each copy, and an outage of a few minutes
/// delays a copy by about as long as it lasted.
pub const UPDATE_RETRY: BackoffSchedule = BackoffSchedule::new(Duration::from_secs(60), Duration::from_secs(3_600), Growth::Doubling);
