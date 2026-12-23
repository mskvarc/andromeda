//! A moment inside a double that a test can hold, so that something else happens
//! while the service waits there.

use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::Notify;

/// A moment that passes at once until a test holds it.
#[derive(Default)]
pub(crate) struct HeldMoment {
    /// Whether whoever comes to it waits for the release.
    held: AtomicBool,
    /// Signalled when someone waits there.
    reached: Notify,
    /// Signalled by the test to let who waits go on.
    released: Notify,
}

impl HeldMoment {
    /// Hold the moment from now on.
    pub(crate) fn hold(&self) {
        self.held.store(true, Ordering::SeqCst);
    }

    /// Wait until someone waits there.
    pub(crate) async fn reached(&self) {
        self.reached.notified().await;
    }

    /// Let who waits there, and everyone after, go on.
    pub(crate) fn release(&self) {
        self.held.store(false, Ordering::SeqCst);
        self.released.notify_one();
    }

    /// Come to the moment, waiting for the release while it is held.
    pub(crate) async fn pass(&self) {
        if self.held.load(Ordering::SeqCst) {
            self.reached.notify_one();
            self.released.notified().await;
        }
    }
}
