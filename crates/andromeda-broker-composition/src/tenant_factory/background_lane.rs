//! One transaction at a time for the background work of a tenant no request
//! is using.
//!
//! Through a transaction pooler every transaction in flight on a tenant's
//! database takes a server connection of its own, and without one every
//! transaction takes a connection of the tenant's pool. A tenant loaded only
//! to run its due work starts every background task at once, and each would
//! open its own. The background work of a tenant no request is using therefore
//! takes turns on the lane: each piece holds it for its database work, and the
//! next waits. A tenant a request used within the pacer's cadence holds
//! connections already, so its background work runs beside its requests
//! without taking turns. Requests never take the lane.
//!
//! Work on the lane never waits for other work on the lane: none of it calls
//! back into the pacer, and none awaits work it handed off.

use std::sync::Arc;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// The one turn the background work of an unused tenant takes in order.
#[derive(Debug)]
pub(crate) struct BackgroundLane {
    /// One permit: the turn.
    turn: Arc<Semaphore>,
}

/// The turn a piece of background work holds while it reaches the database.
#[derive(Debug)]
pub(crate) struct LaneTurn {
    /// The lane's permit while this work holds it, so the next waits until the
    /// turn is dropped; `None` for work running beside the rest.
    _held: Option<OwnedSemaphorePermit>,
}

impl LaneTurn {
    /// The turn of work that runs beside the rest, holding nothing.
    pub(crate) const fn open() -> LaneTurn {
        LaneTurn { _held: None }
    }
}

impl BackgroundLane {
    /// A lane with its turn free.
    pub(crate) fn new() -> BackgroundLane {
        BackgroundLane {
            turn: Arc::new(Semaphore::new(1)),
        }
    }

    /// Wait for the turn.
    ///
    /// The semaphore is never closed, so a turn that cannot be acquired
    /// degrades to running beside the rest rather than to a failure.
    pub(crate) async fn serial(&self) -> LaneTurn {
        LaneTurn {
            _held: Arc::clone(&self.turn).acquire_owned().await.ok(),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::tenant_factory::background_lane::BackgroundLane;
    use std::time::Duration;
    use tokio::time::timeout;

    #[tokio::test]
    async fn a_second_piece_of_work_waits_until_the_first_lets_its_turn_go() {
        let lane = BackgroundLane::new();
        let first = lane.serial().await;

        assert!(timeout(Duration::from_millis(50), lane.serial()).await.is_err(), "the turn is held");
        drop(first);

        assert!(timeout(Duration::from_millis(50), lane.serial()).await.is_ok(), "the turn is free again");
    }
}
