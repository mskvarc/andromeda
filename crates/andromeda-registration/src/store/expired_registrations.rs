//! The port the expiry sweep deletes the registrations past their
//! `expiresAt` through.

use crate::{error::RegistrationError, store::expired_deletion::ExpiredDeletion};
use chrono::{DateTime, Utc};
use futures::future::BoxFuture;

/// Deleting the context source registrations past their `expiresAt`
/// (clause 5.9.2.4).
///
/// Every registration the sweep deletes takes the routing projection derived
/// from its `information` with it, in the same transaction, under the
/// atomicity invariant the [registration store](crate::store) documentation
/// states.
pub trait ExpiredRegistrations: Send + Sync + 'static {
    /// Delete registrations due at or before an explicit cutoff, returning
    /// what the sweep removed.
    ///
    /// The sweep holds every due registration, as a deletion holds its
    /// registration, before it reads them, and removes their stored
    /// `information` and the records of the copies held at their context
    /// sources in the same transaction, returning the records it removed. It
    /// draws one change revision for every deletion it commits. `None` when no
    /// registration is due: the sweep then writes nothing and draws no
    /// revision.
    fn delete_expired<'life0, 'async_trait>(&'life0 self, cutoff: DateTime<Utc>) -> BoxFuture<'async_trait, Result<Option<ExpiredDeletion>, RegistrationError>>
    where
        'life0: 'async_trait,
        Self: 'async_trait;
}
