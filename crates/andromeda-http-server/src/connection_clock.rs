//! Where one accepted connection stands between its requests.
//!
//! Three parties move the connection from phase to phase, and each sees only
//! part of it: the connection's I/O sees octets arrive, each request sees
//! itself begin and its response end, and the task serving the connection
//! closes it once it has been idle too long. The clock is the record all three
//! share. Recording a change wakes no one: the task serving the connection
//! reads the phase when its idle timer fires, so a request beginning or ending
//! costs that task no poll.

use std::{
    num::NonZeroUsize,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::time::Instant;

/// Where a connection stands between its requests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    /// No request has begun since the connection opened at `since`.
    Opening {
        /// When the connection opened.
        since: Instant,
    },
    /// Requests are in flight, from the start of each until its response has
    /// been sent or abandoned.
    Busy {
        /// How many requests are in flight.
        requests: NonZeroUsize,
    },
    /// No request has been in flight, and no octet of an HTTP/1.1 request
    /// head has arrived, since `since`.
    Idle {
        /// When the last request in flight ended.
        since: Instant,
    },
    /// No request is in flight, and the first octet of an HTTP/1.1 request
    /// head arrived at `since`.
    Receiving {
        /// When the first octet of the head arrived.
        since: Instant,
    },
}

impl Phase {
    /// When the request head the connection waits for must have arrived by,
    /// `head` after the wait began; `None` while it waits for no head, and
    /// when that moment lies past what the clock can represent, since the
    /// head is then never late.
    pub(crate) fn head_deadline(self, head: Duration) -> Option<Instant> {
        match self {
            Phase::Opening { since } | Phase::Receiving { since } => since.checked_add(head),
            Phase::Busy { .. } | Phase::Idle { .. } => None,
        }
    }

    /// How much of its idle bound `idle` the connection has left at `now`,
    /// zero once the bound has run out; `None` while it is not idle.
    pub(crate) fn idle_remaining(self, idle: Duration, now: Instant) -> Option<Duration> {
        match self {
            Phase::Idle { since } => Some(idle.saturating_sub(now.saturating_duration_since(since))),
            Phase::Opening { .. } | Phase::Busy { .. } | Phase::Receiving { .. } => None,
        }
    }
}

/// The phase of one connection, shared by its I/O, its requests and the task
/// serving it. Every clone records into the same phase.
#[derive(Clone, Debug)]
pub(crate) struct ConnectionClock(Arc<Mutex<Phase>>);

impl ConnectionClock {
    /// The clock of a connection that opened just now.
    pub(crate) fn opened() -> ConnectionClock {
        ConnectionClock(Arc::new(Mutex::new(Phase::Opening { since: Instant::now() })))
    }

    /// The connection's phase now.
    pub(crate) fn phase(&self) -> Phase {
        *self.cell()
    }

    /// The phase, held for one read or one change. Every change is a single
    /// assignment of a whole phase, so a holder that panicked left a valid
    /// one behind.
    fn cell(&self) -> MutexGuard<'_, Phase> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Record that the first octet of an HTTP/1.1 request head arrived. Only an
    /// idle connection starts receiving a head: one still opening already
    /// waits for its first, and the octets a busy connection receives belong
    /// to the requests in flight or to a head pipelined behind them.
    pub(crate) fn head_began(&self) {
        let mut phase = self.cell();
        match *phase {
            Phase::Idle { .. } => *phase = Phase::Receiving { since: Instant::now() },
            Phase::Opening { .. } | Phase::Busy { .. } | Phase::Receiving { .. } => {}
        }
    }

    /// Record that a request began; the connection stays busy until the
    /// returned record is dropped.
    pub(crate) fn request_began(&self) -> ActiveRequest {
        let mut phase = self.cell();
        *phase = Phase::Busy {
            requests: match *phase {
                Phase::Busy { requests } => requests.saturating_add(1),
                Phase::Opening { .. } | Phase::Idle { .. } | Phase::Receiving { .. } => NonZeroUsize::MIN,
            },
        };
        drop(phase);
        ActiveRequest(self.clone())
    }
}

/// A request in flight on a connection, from its start until its response has
/// been sent or abandoned.
#[derive(Debug)]
pub(crate) struct ActiveRequest(ConnectionClock);

impl Drop for ActiveRequest {
    fn drop(&mut self) {
        let mut phase = self.0.cell();
        if let Phase::Busy { requests } = *phase {
            *phase = match NonZeroUsize::new(requests.get().saturating_sub(1)) {
                Some(requests) => Phase::Busy { requests },
                None => Phase::Idle { since: Instant::now() },
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::connection_clock::{ConnectionClock, Phase};
    use pretty_assertions::assert_eq;
    use std::{num::NonZeroUsize, time::Duration};
    use tokio::time::{Instant, advance};

    const HEAD: Duration = Duration::from_secs(30);
    const IDLE: Duration = Duration::from_secs(180);
    const STEP: Duration = Duration::from_secs(5);

    #[tokio::test(start_paused = true)]
    async fn a_new_connection_waits_for_its_first_head_from_its_opening() {
        let opened = Instant::now();
        let clock = ConnectionClock::opened();
        advance(STEP).await;
        clock.head_began();
        assert_eq!(clock.phase(), Phase::Opening { since: opened });
        assert_eq!(clock.phase().head_deadline(HEAD), Some(opened + HEAD));
        assert_eq!(clock.phase().idle_remaining(IDLE, Instant::now()), None);
    }

    #[tokio::test(start_paused = true)]
    async fn the_connection_goes_idle_when_its_last_request_ends() {
        let clock = ConnectionClock::opened();
        let first = clock.request_began();
        let second = clock.request_began();
        assert_eq!(
            clock.phase(),
            Phase::Busy {
                requests: NonZeroUsize::MIN.saturating_add(1)
            }
        );
        drop(first);
        assert_eq!(clock.phase(), Phase::Busy { requests: NonZeroUsize::MIN });
        assert_eq!(clock.phase().head_deadline(HEAD), None);
        assert_eq!(clock.phase().idle_remaining(IDLE, Instant::now()), None);
        advance(STEP).await;
        let ended = Instant::now();
        drop(second);
        assert_eq!(clock.phase(), Phase::Idle { since: ended });
        assert_eq!(clock.phase().idle_remaining(IDLE, ended), Some(IDLE));
        assert_eq!(clock.phase().head_deadline(HEAD), None);
    }

    #[tokio::test(start_paused = true)]
    async fn an_idle_connection_has_the_rest_of_its_bound_left_and_nothing_once_it_has_run_out() {
        let clock = ConnectionClock::opened();
        drop(clock.request_began());
        let ended = Instant::now();
        assert_eq!(clock.phase().idle_remaining(IDLE, ended + STEP), Some(IDLE.saturating_sub(STEP)));
        assert_eq!(clock.phase().idle_remaining(IDLE, ended + IDLE), Some(Duration::ZERO));
        assert_eq!(clock.phase().idle_remaining(IDLE, ended + IDLE + STEP), Some(Duration::ZERO));
        assert_eq!(
            clock.phase().idle_remaining(Duration::MAX, ended + STEP),
            Some(Duration::MAX.saturating_sub(STEP))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn an_idle_connection_receiving_a_head_waits_for_it_from_its_first_octet() {
        let clock = ConnectionClock::opened();
        drop(clock.request_began());
        advance(STEP).await;
        let began = Instant::now();
        clock.head_began();
        advance(STEP).await;
        clock.head_began();
        assert_eq!(clock.phase(), Phase::Receiving { since: began });
        assert_eq!(clock.phase().head_deadline(HEAD), Some(began + HEAD));
        assert_eq!(clock.phase().idle_remaining(IDLE, Instant::now()), None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_head_bound_past_what_the_clock_can_represent_sets_no_deadline() {
        let clock = ConnectionClock::opened();
        assert_eq!(clock.phase().head_deadline(Duration::MAX), None);
        drop(clock.request_began());
        clock.head_began();
        assert_eq!(clock.phase().head_deadline(Duration::MAX), None);
    }

    #[tokio::test(start_paused = true)]
    async fn octets_reaching_a_busy_connection_start_no_head() {
        let clock = ConnectionClock::opened();
        let request = clock.request_began();
        clock.head_began();
        assert_eq!(clock.phase(), Phase::Busy { requests: NonZeroUsize::MIN });
        drop(request);
    }
}
