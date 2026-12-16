//! Registration persistence port and commands.
//!
//! A registration is created or replaced through a
//! [`RegistrationWrite`](crate::store::registration_write::RegistrationWrite)
//! that [`RegistrationStore::begin_write`] or
//! [`RegistrationStore::begin_update`] begins before the conflict check the
//! write must pass, so the check reads the local Entities and the claims of
//! other proxied registrations inside the write it admits.
//!
//! `update` takes a fully resolved value set rather than a fragment: clause
//! 5.5.8 defines a registration update as a merge against the current content
//! of the registration, and that merge is policy. The write that replaces the
//! registration holds it from before it is read, so the merge is made against
//! what the replacement overwrites, and the store applies a decided row.
//!
//! # Information a backend can preselect against
//!
//! Registration `information` (clause 5.2.9) is a nested structure: each item
//! carries entity selectors, property names and relationship names. Held as a
//! single document it cannot be preselected against, so implementations store
//! it in a form the matching reads answer from directly, and every method that
//! creates, replaces or removes a registration writes, replaces or removes
//! that form with the rest of the registration. This is part of the port
//! contract, not an implementation detail.
//!
//! Two invariants define the contract.
//!
//! Atomicity: a registration's `information` is written, replaced or removed
//! in the same transaction as the rest of the registration. No intermediate
//! state in which the two disagree may ever be observable by a concurrent
//! reader, and a failed mutation leaves both untouched.
//!
//! Superset preselection: [`RegistrationStore::find_matching`] and
//! [`RegistrationWrite::find_overlapping`](crate::store::registration_write::RegistrationWrite::find_overlapping)
//! narrow candidates. The typed residual evaluation over the returned
//! registrations remains the oracle deciding final membership, so a preselect
//! may return registrations that do not ultimately match (that costs residual
//! CPU) but must never omit one that does. A false negative silently drops a
//! context source from distributed operations.
//!
//! # Where the stored form is derived
//!
//! The port supplies no separate selector-summary type, and deliberately so.
//! JSON-LD expansion of `information` happens in the service layer before any
//! store call, so entity types, property names and relationship names reach
//! this port already expanded to IRIs inside the typed
//! [`RegistrationInfo`](andromeda_ngsi_ld_model::registration::info::RegistrationInfo)
//! values carried by [`CreateCsrParams`](crate::store::create_params::CreateCsrParams) and
//! [`ResolvedCsrUpdate`](crate::resolved_update::ResolvedCsrUpdate). Those
//! values are the complete and authoritative input; deriving a second
//! domain-side summary type would duplicate them and would force the domain to
//! know how a particular backend interns names or encodes operations.
//! Implementations therefore derive their stored form store-side from the
//! typed `information` they are handed, and own its encoding.

pub mod create_params;
pub mod entity_presence;
pub mod expired_deletion;
pub mod forwarding_outcome;
pub mod held_registration;
pub mod mutation;
pub mod page;
pub mod preselect;
pub mod registration_claim;
pub mod registration_write;
pub mod removed_registration;
pub mod update_fragment;
pub mod written_registration;

use crate::{
    error::RegistrationError,
    store::{
        expired_deletion::ExpiredDeletion,
        forwarding_outcome::ForwardingOutcome,
        held_registration::HeldRegistration,
        mutation::RegistrationMutation,
        page::RegistrationPage,
        preselect::RegistrationPreselect,
        registration_claim::RegistrationClaim,
        registration_write::RegistrationWrite,
        removed_registration::DeletedRegistration,
    },
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{csource_change_revision::CsourceChangeRevision, registration::ContextSourceRegistration};
use andromeda_ngsi_ld_query::{csr::compiled::CompiledCsrQuery, page_window::PageWindow};
use chrono::{DateTime, Utc};
use futures::future::BoxFuture;

/// Storing context source registrations (clause 5.9).
///
/// Implementations own two representations of the same facts: the registration
/// payload, which is the authority for every response body, and the routing
/// projection derived from its `information`, which exists solely to preselect
/// candidates for [`RegistrationStore::find_matching`]. Every method, of the
/// store or of a [`RegistrationWrite`] it begins, that creates, replaces or
/// removes a registration carries the obligation to rewrite the projection for
/// that registration in the same transaction, and the module documentation
/// states the atomicity and superset invariants that obligation has to
/// preserve.
pub trait RegistrationStore: Send + Sync + 'static {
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

    /// The change revision the latest committed write of a registration or of
    /// a context source subscription drew.
    ///
    /// A distributed Entity write reads it before it chooses the registrations
    /// it is forwarded to, so its local part can tell, once nothing can commit
    /// a claim beside it, whether a registration changed since.
    fn committed_revision<'life0, 'async_trait>(&'life0 self) -> BoxFuture<'async_trait, Result<CsourceChangeRevision, RegistrationError>>
    where
        'life0: 'async_trait,
        Self: 'async_trait;

    /// Retrieve a registration by identifier.
    fn get<'life0, 'life1, 'async_trait>(
        &'life0 self,
        id: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<Option<ContextSourceRegistration>, RegistrationError>>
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

    /// Registrations whose `information` may match some member of
    /// `preselect.entities` by clause 5.12 and whose declared geometry may
    /// hold a location matching `preselect.geo` (clause 5.10.2.4), excluding
    /// expired ones (clause 5.9.2.4).
    ///
    /// This is the forwarding preselect. `preselect.entities` is the union of
    /// selectors a request asks for, and a registration is a candidate when
    /// some member may match it; within one member the type selector, each of
    /// the identifiers and the identifier pattern all narrow. An empty slice
    /// places no constraint. A registration declaring no geometry of the kind
    /// `preselect.geo` names is always a candidate, and one declaring it is a
    /// candidate at least while its box meets a box a matching location can
    /// lie in. The result is a superset: callers evaluate the full typed
    /// registration to decide actual membership, so returning a registration
    /// that turns out not to serve the request is permitted, while omitting
    /// one that does is a correctness defect.
    fn find_matching<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        preselect: &'life1 RegistrationPreselect<'life2>,
    ) -> BoxFuture<'async_trait, Result<Vec<ContextSourceRegistration>, RegistrationError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait;

    /// One page of non-expired registrations, keyset-paginated on the identifier.
    ///
    /// `after` is the last identifier of the previous page, exclusive.
    fn find_all_active<'life0, 'life1, 'async_trait>(
        &'life0 self,
        after: Option<&'life1 Identifier>,
        limit: u32,
    ) -> BoxFuture<'async_trait, Result<Vec<ContextSourceRegistration>, RegistrationError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Delete the unexpired registration `id`, returning what the deletion
    /// removed and the change revision it drew: `Missing` when no unexpired
    /// registration carries `id`.
    ///
    /// The deletion holds the registration as
    /// [`RegistrationStore::begin_update`] does, those of every broker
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

    /// Record one distributed operation on the registration's health members
    /// (Table 5.2.9-2): `timesSent` always grows, `timesFailed`, `lastFailure`
    /// and `status: failed` on a failure, `lastSuccess` and `status: ok` on a
    /// success. A missing registration is not an error: it may have been
    /// deleted while the operation was in flight.
    fn record_forwarding_outcome<'life0, 'life1, 'async_trait>(
        &'life0 self,
        id: &'life1 Identifier,
        outcome: ForwardingOutcome,
        at: DateTime<Utc>,
    ) -> BoxFuture<'async_trait, Result<(), RegistrationError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;
}

#[cfg(test)]
mod tests {
    use crate::{error::RegistrationError, store::RegistrationMutation};
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::csource_change_revision::CsourceChangeRevision;
    use pretty_assertions::assert_eq;

    /// Parse the fixed valid registration identifier used by mutation tests.
    fn registration_identifier() -> Option<Identifier> {
        let parsed = "urn:ngsi-ld:ContextSourceRegistration:test".parse();
        assert!(parsed.is_ok());
        parsed.ok()
    }

    /// An applied store mutation is accepted by registration policy, which
    /// keeps the revision the write drew.
    #[test]
    fn applied_mutation_satisfies_the_registration_precondition() {
        let Some(identifier) = registration_identifier() else {
            return;
        };
        let revision = CsourceChangeRevision::from(3);
        assert_eq!(RegistrationMutation::Applied(revision).require_applied(&identifier).ok(), Some(revision));
    }

    /// A missing store mutation becomes the policy-owned not-found error.
    #[test]
    fn missing_mutation_becomes_registration_not_found() {
        let Some(identifier) = registration_identifier() else {
            return;
        };
        let result = RegistrationMutation::<CsourceChangeRevision>::Missing.require_applied(&identifier);
        assert!(matches!(result, Err(RegistrationError::NotFound { identifier: missing }) if missing == identifier));
    }
}
