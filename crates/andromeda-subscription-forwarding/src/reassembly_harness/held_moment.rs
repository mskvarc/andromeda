//! A moment inside a double that a test can hold, so that something else happens
//! while the service waits there.

use andromeda_retry::retry_delay::RetryDelay;
use async_trait::async_trait;
use std::time::Duration;
use tokio::sync::{Notify, watch};

/// A moment that passes at once until a test holds it.
#[derive(Default)]
pub(crate) struct HeldMoment {
    /// Whether whoever comes to it waits for the release.
    held: watch::Sender<bool>,
    /// Signalled when someone waits there.
    reached: Notify,
}

impl HeldMoment {
    /// Hold the moment from now on.
    pub(crate) fn hold(&self) {
        self.held.send_replace(true);
    }

    /// Wait until someone waits there.
    pub(crate) async fn reached(&self) {
        self.reached.notified().await;
    }

    /// Let everyone who waits there, and everyone after, go on.
    pub(crate) fn release(&self) {
        self.held.send_replace(false);
    }

    /// Come to the moment, waiting for the release while it is held.
    pub(crate) async fn pass(&self) {
        let mut held = self.held.subscribe();
        if *held.borrow_and_update() {
            self.reached.notify_one();
            held.wait_for(|held| !held).await.expect("the moment outlives who waits there");
        }
    }
}

/// As the wait between two attempts, which takes no time until a test holds it.
#[async_trait]
impl RetryDelay for HeldMoment {
    async fn wait(&self, _delay: Duration) {
        self.pass().await;
    }
}
