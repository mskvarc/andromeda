//! The distributed side of removing a registration, kept behind a port.
//!
//! The store removes the records of the copies held at a registration's
//! context source together with the registration, and returns them as a
//! [`RemovedRegistration`]. Registration policy hands that to the hook once the
//! removal has committed, and stays ignorant of subscriptions, forwarding and
//! transport.

use crate::store::removed_registration::RemovedRegistration;
use futures::future::BoxFuture;
use std::sync::Arc;

/// Observes registrations being deleted or expired to tear down their
/// distributed counterparts.
pub trait RegistrationRemovalHook: Send + Sync + 'static {
    /// The registration `removed` names was removed together with the records
    /// of its copies; tear down what it left standing at its context source.
    /// Every step is attempted and a failure is the hook's to report: the
    /// registration is gone either way, and whoever removed it waits for the
    /// source only as long as the hook has it wait.
    fn removed(self: Arc<Self>, removed: RemovedRegistration) -> BoxFuture<'static, ()>;
}
