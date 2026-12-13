//! A count of the requests several relays of one test hold at once, the most they held at one time, and a gate that
//! holds every request until a set number are held together: what a test reads to tell requests sent together from
//! requests sent one after another, however slowly the stack runs.

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{sync::watch, time::timeout};

/// The longest a request waits for the gate: a broker sending its requests one after another never opens it, and its
/// requests then go on at this limit, with a peak that tells the test they never met.
const OPENING_LIMIT: Duration = Duration::from_secs(10);

/// The requests the relays sharing it hold now, the most they held at one time, and the gate those requests wait at.
#[derive(Debug)]
pub struct InFlight {
    /// How many requests are held now.
    holding: AtomicUsize,
    /// The most requests held at one time.
    peak: AtomicUsize,
    /// How many requests held at once open the gate.
    meeting: usize,
    /// Whether the gate has opened; once open it stays open.
    opened: watch::Sender<bool>,
}

impl InFlight {
    /// A count to be shared by the relays of one test, whose gate opens once `meeting` requests are held at once.
    #[must_use]
    pub fn gated(meeting: usize) -> Arc<InFlight> {
        Arc::new(InFlight {
            holding: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            meeting,
            opened: watch::Sender::new(false),
        })
    }

    /// Counts one more request as held until the returned entry is dropped.
    #[must_use = "the request counts as held only while the entry lives"]
    pub fn enter(self: &Arc<InFlight>) -> InFlightEntry {
        let holding = self.holding.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(holding, Ordering::SeqCst);
        if holding >= self.meeting {
            self.opened.send_replace(true);
        }
        InFlightEntry(Arc::clone(self))
    }

    /// Waits until the gate is open, or for [`OPENING_LIMIT`] at most.
    pub async fn until_open(&self) {
        let mut opened = self.opened.subscribe();
        match timeout(OPENING_LIMIT, opened.wait_for(|open| *open)).await {
            Ok(Ok(_) | Err(_)) | Err(_) => {}
        }
    }

    /// The most requests held at one time so far.
    #[must_use]
    pub fn peak(&self) -> usize {
        self.peak.load(Ordering::SeqCst)
    }
}

/// One request counted as held.
#[derive(Debug)]
pub struct InFlightEntry(Arc<InFlight>);

// A request stops counting however its relay lets go of it: answered, or dropped with a connection its sender closed.
impl Drop for InFlightEntry {
    fn drop(&mut self) {
        self.0.holding.fetch_sub(1, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use crate::in_flight::InFlight;
    use googletest::prelude::*;
    use std::time::Duration;
    use tokio::time::{Instant, timeout};

    #[gtest]
    fn the_peak_is_the_most_entries_alive_at_one_time() {
        let in_flight = InFlight::gated(3);
        let first = in_flight.enter();
        let second = in_flight.enter();
        drop(first);
        let third = in_flight.enter();
        drop((second, third));
        let fourth = in_flight.enter();
        drop(fourth);
        expect_that!(in_flight.peak(), eq(2));
    }

    #[gtest]
    #[tokio::test]
    async fn the_gate_opens_once_its_meeting_is_held_and_stays_open() -> Result<()> {
        let in_flight = InFlight::gated(2);
        let first = in_flight.enter();
        let waited = timeout(Duration::from_millis(50), in_flight.until_open()).await;
        expect_that!(waited.is_err(), eq(true));
        let second = in_flight.enter();
        timeout(Duration::from_millis(50), in_flight.until_open()).await?;
        drop((first, second));
        timeout(Duration::from_millis(50), in_flight.until_open()).await?;
        Ok(())
    }

    #[gtest]
    #[tokio::test(start_paused = true)]
    async fn a_gate_that_never_opens_lets_a_request_go_at_the_limit() {
        let in_flight = InFlight::gated(2);
        let _alone = in_flight.enter();
        let started = Instant::now();
        in_flight.until_open().await;
        expect_that!(started.elapsed(), eq(Duration::from_secs(10)));
    }
}
