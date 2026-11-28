//! The one acquire deadline a holder of a share waits within, however many
//! connections it waits for.
//!
//! A planned statement whose connection turns out lost waits for a second
//! one. Counted from the statement's admission, both waits together stay
//! within the share's acquire deadline, so no statement waits longer for
//! connections than one that finds the pool saturated.

use std::time::Duration;
use tokio::time::Instant;

/// How long a holder may still wait for its permit and its connections,
/// counted from when it began waiting for its permit.
#[derive(Clone, Copy, Debug)]
pub(crate) struct AcquireDeadline {
    /// When the holder began waiting for its permit.
    started: Instant,
    /// The share's acquire deadline.
    timeout: Duration,
}

impl AcquireDeadline {
    /// The deadline of a holder that begins waiting now, `timeout` long.
    pub(crate) fn starting_now(timeout: Duration) -> AcquireDeadline {
        AcquireDeadline {
            started: Instant::now(),
            timeout,
        }
    }

    /// What is left of the deadline; zero once it has passed.
    pub(crate) fn left(self) -> Duration {
        self.timeout.saturating_sub(self.started.elapsed())
    }
}

#[cfg(test)]
mod tests {
    use crate::acquire_deadline::AcquireDeadline;
    use pretty_assertions::assert_eq;
    use std::time::Duration;
    use tokio::time::Instant;

    fn started_ago(elapsed: Duration, timeout: Duration) -> AcquireDeadline {
        AcquireDeadline {
            started: Instant::now().checked_sub(elapsed).expect("an instant in the past"),
            timeout,
        }
    }

    #[test]
    fn a_deadline_counts_from_when_the_holder_began_waiting() {
        let left = started_ago(Duration::from_secs(3), Duration::from_secs(5)).left();
        assert!(left <= Duration::from_secs(2), "{left:?}");
        assert!(left > Duration::from_secs(1), "{left:?}");
    }

    #[test]
    fn a_deadline_that_has_passed_leaves_nothing() {
        assert_eq!(started_ago(Duration::from_secs(6), Duration::from_secs(5)).left(), Duration::ZERO);
    }

    #[test]
    fn a_fresh_deadline_leaves_at_most_its_whole_length() {
        assert!(AcquireDeadline::starting_now(Duration::from_secs(5)).left() <= Duration::from_secs(5));
    }
}
