//! The port distributed operations choose, fence and account for the
//! registrations they are forwarded to through.

use crate::{
    error::RegistrationError,
    store::{forwarding_outcome::ForwardingOutcome, preselect::RegistrationPreselect},
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{csource_change_revision::CsourceChangeRevision, registration::ContextSourceRegistration};
use chrono::{DateTime, Utc};
use futures::future::BoxFuture;

/// Routing distributed operations over the stored context source
/// registrations (clause 4.3.6).
pub trait RegistrationRouting: Send + Sync + 'static {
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

    /// The identifiers of the registrations
    /// [`RegistrationRouting::find_matching`] answers, those last modified before
    /// `modified_since` left out when it is given, in the order of the identifiers, for a caller that reads the registrations themselves a page at
    /// a time ([`RegistrationDirectory::get_active`](crate::store::registration_directory::RegistrationDirectory::get_active)).
    fn find_matching_identifiers<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        preselect: &'life1 RegistrationPreselect<'life2>,
        modified_since: Option<DateTime<Utc>>,
    ) -> BoxFuture<'async_trait, Result<Vec<Identifier>, RegistrationError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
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
