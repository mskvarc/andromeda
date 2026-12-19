//! The port registration policy creates, queries, updates and deletes
//! registrations through.

use crate::{
    error::RegistrationError,
    store::{
        held_registration::HeldRegistration,
        mutation::RegistrationMutation,
        page::RegistrationPage,
        registration_claim::RegistrationClaim,
        registration_write::RegistrationWrite,
        removed_registration::DeletedRegistration,
    },
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::{csr::compiled::CompiledCsrQuery, page_window::PageWindow};
use futures::future::BoxFuture;

/// Creating, querying, updating and deleting context source registrations
/// (clause 5.9).
///
/// Implementations own two representations of the same facts: the
/// registration payload, which is the authority for every response body, and
/// the routing projection derived from its `information`, which exists solely
/// to preselect candidates for
/// [`RegistrationRouting::find_matching`](crate::store::registration_routing::RegistrationRouting::find_matching).
/// Every method, of the port or of a [`RegistrationWrite`] it begins, that
/// creates, replaces or removes a registration carries the obligation to
/// rewrite the projection for that registration in the same transaction, and
/// the [registration store](crate::store) documentation states the atomicity
/// and superset invariants that obligation has to preserve.
pub trait RegistrationRecords: Send + Sync + 'static {
    /// Whether a registration with this identifier exists.
    fn exists<'life0, 'life1, 'async_trait>(&'life0 self, id: &'life1 Identifier) -> BoxFuture<'async_trait, Result<bool, RegistrationError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Begin the write of a new registration that may make `claim`, which
    /// [`RegistrationWrite::create`] ends.
    ///
    /// A write that may make a [`RegistrationClaim::Proxied`] claim runs alone
    /// among the tenant's other such writes and beside no local part of a
    /// distributed Entity write, those of every broker sharing the store
    /// included, from the moment it is answered until it ends: it waits here
    /// until the claiming write before it and every local part committing have
    /// ended, so its [`RegistrationWrite::local_presence`] and
    /// [`RegistrationWrite::find_overlapping`] read every Entity and every
    /// claim committed before it, and neither another claim nor a local part
    /// commits until it ends (clauses 4.3.6.3, 5.9.2.4 and 5.9.3.4). A
    /// [`RegistrationClaim::Additive`] write waits on none.
    fn begin_write<'life0, 'async_trait>(
        &'life0 self,
        claim: RegistrationClaim,
    ) -> BoxFuture<'async_trait, Result<Box<dyn RegistrationWrite + 'life0>, RegistrationError>>
    where
        'life0: 'async_trait,
        Self: 'async_trait;

    /// Begin the write of an update of the registration `id`, which
    /// [`RegistrationWrite::update`] ends, holding the registration: `None`
    /// when no unexpired registration carries `id`.
    ///
    /// Once it is answered, the write runs beside no other update or deletion
    /// of the registration, those of every broker sharing the store included,
    /// until it ends: it waits here until the one before it has ended, and
    /// reads the registration as that one left it. The write begins claiming
    /// nothing, since the claim of the registration as updated is known only
    /// once it is read, and [`RegistrationWrite::claim`] makes it then
    /// (clauses 5.5.8 and 5.9.3.4).
    fn begin_update<'life0, 'life1, 'async_trait>(
        &'life0 self,
        id: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<Option<HeldRegistration<'life0>>, RegistrationError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Run a compiled registration query over the page `window` selects of the
    /// matches in identifier order, returning the page ascending by identifier
    /// and the total count of matches (clause 5.10.2).
    fn query_compiled<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        compiled: &'life1 CompiledCsrQuery,
        window: &'life2 PageWindow,
    ) -> BoxFuture<'async_trait, Result<RegistrationPage, RegistrationError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait;

    /// Delete the unexpired registration `id`, returning what the deletion
    /// removed and the change revision it drew: `Missing` when no unexpired
    /// registration carries `id`.
    ///
    /// The deletion holds the registration as
    /// [`RegistrationRecords::begin_update`] does, those of every broker
    /// sharing the store included: it waits until the update or deletion of
    /// it before has ended, and reads the registration as that one left it.
    /// It removes the registration's stored `information` and the records of
    /// the copies held at its context source in the same transaction,
    /// returning the records it removed, so a copy recorded before it is
    /// returned and none is recorded under the registration after it (clauses
    /// 5.8.1.4 and 5.9.4).
    fn delete<'life0, 'life1, 'async_trait>(
        &'life0 self,
        id: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<RegistrationMutation<DeletedRegistration>, RegistrationError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;
}
