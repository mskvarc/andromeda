//! The distributed side of removing a registration, kept behind a port.
//!
//! The store removes the records of the copies held at a registration's
//! context source together with the registration, and returns them as a
//! [`RemovedRegistration`]. Registration policy hands that to the hook once the
//! removal has committed, and stays ignorant of subscriptions, forwarding and
//! transport.
//!
//! An update that names another endpoint or tenant leaves the copies at the
//! context source the registration named before, as a removal does. The store
//! records others for the source it names now, and policy hands the hook the
//! registration as it was with the ones it left.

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

    /// An update has the registration name another context source; tear down the
    /// copies it left at the one `left` names, and place those the update recorded
    /// for the source it names now. That one is asked for a deletion the source
    /// before does not confirm, since it can be the same broker under another name,
    /// but for none under an identifier the source before assigned. Whoever updated
    /// the registration waits only as long as the hook has it wait, and not for the
    /// later attempts at the source before.
    fn moved(self: Arc<Self>, left: RemovedRegistration) -> BoxFuture<'static, ()>;
}
