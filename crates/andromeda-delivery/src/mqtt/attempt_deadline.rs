//! The one deadline an MQTT delivery attempt runs under, from checking its
//! broker's address to the publish completing.
//!
//! `notifications.delivery.request_timeout` is the longest an outgoing
//! notification may take, so every step of an attempt, opening or replacing
//! its connection included, counts against the same instant instead of each
//! step getting a window of its own.

use crate::error::TransportError;
use std::{future::Future, time::Duration};
use tokio::time::{Instant, timeout_at};
use url::Url;

/// When one delivery attempt must have ended, and how long it was given.
#[derive(Debug, Clone, Copy)]
pub struct AttemptDeadline {
    /// How long the attempt was given, which its timeout reports.
    allowed: Duration,
    /// The instant the attempt must have ended by.
    expires: Instant,
}

impl AttemptDeadline {
    /// The deadline of an attempt that starts now and is given `allowed`.
    #[must_use]
    pub fn starting_now(allowed: Duration) -> AttemptDeadline {
        AttemptDeadline {
            allowed,
            expires: Instant::now() + allowed,
        }
    }

    /// The instant the attempt must have ended by.
    #[must_use]
    pub const fn expires(self) -> Instant {
        self.expires
    }

    /// Whether the attempt has run out of time.
    #[must_use]
    pub fn has_passed(self) -> bool {
        Instant::now() >= self.expires
    }

    /// The failure of an attempt at `endpoint` that ran out of time.
    #[must_use]
    pub fn timed_out(self, endpoint: &Url) -> TransportError {
        TransportError::Timeout {
            endpoint: endpoint.clone(), // clone: the error owns the endpoint it names
            duration: self.allowed,
        }
    }

    /// Run `step` of the attempt at `endpoint` until it ends or the attempt
    /// runs out of time, whichever comes first.
    ///
    /// # Errors
    ///
    /// Returns what `step` fails with, and [`TransportError::Timeout`] when
    /// the attempt runs out of time first.
    pub async fn bound<T>(self, endpoint: &Url, step: impl Future<Output = Result<T, TransportError>>) -> Result<T, TransportError> {
        timeout_at(self.expires, step).await.unwrap_or_else(|_elapsed| Err(self.timed_out(endpoint)))
    }
}

#[cfg(test)]
mod tests {
    use crate::{connection_failure::ConnectionFailure, error::TransportError, mqtt::attempt_deadline::AttemptDeadline};
    use pretty_assertions::assert_eq;
    use std::{future::pending, time::Duration};
    use tokio::time::{Instant, sleep};
    use url::Url;

    const ALLOWED: Duration = Duration::from_millis(50);

    fn endpoint() -> Url {
        Url::parse("mqtt://127.0.0.1:1883/notifications").expect("a valid endpoint URI")
    }

    #[tokio::test]
    async fn a_step_that_ends_in_time_keeps_its_own_outcome() {
        let deadline = AttemptDeadline::starting_now(ALLOWED);

        assert_eq!(deadline.bound(&endpoint(), async { Ok(7) }).await.expect("the step succeeds"), 7);
        let refused = deadline
            .bound(&endpoint(), async {
                Err::<(), _>(TransportError::ConnectionFailed {
                    endpoint: endpoint(),
                    cause: ConnectionFailure::BackoffActive,
                })
            })
            .await
            .expect_err("the step fails");
        assert!(
            matches!(
                refused,
                TransportError::ConnectionFailed {
                    cause: ConnectionFailure::BackoffActive,
                    ..
                }
            ),
            "{refused:?}"
        );
    }

    #[tokio::test]
    async fn a_step_still_running_when_the_attempt_runs_out_of_time_fails_as_a_timeout_naming_the_time_allowed() {
        let started = Instant::now();
        let deadline = AttemptDeadline::starting_now(ALLOWED);

        let failure = deadline
            .bound(&endpoint(), pending::<Result<(), TransportError>>())
            .await
            .expect_err("the step never ends");

        assert!(started.elapsed() >= ALLOWED, "{:?}", started.elapsed());
        assert!(matches!(failure, TransportError::Timeout { duration: ALLOWED, .. }), "{failure:?}");
    }

    #[tokio::test]
    async fn a_deadline_has_passed_once_the_time_allowed_has() {
        let deadline = AttemptDeadline::starting_now(ALLOWED);
        assert!(!deadline.has_passed());

        sleep(ALLOWED).await;

        assert!(deadline.has_passed());
        assert!(deadline.expires() <= Instant::now());
    }
}
