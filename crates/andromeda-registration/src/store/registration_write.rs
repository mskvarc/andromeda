//! One registration write, begun before the conflict check it must pass and
//! ended by the creation or the replacement it carries.
//!
//! The conflict check of a proxied registration reads the local Entities and
//! the claims of the other proxied registrations inside the write, so what it
//! reads is what the write commits against: once the write makes its claim,
//! in [`RegistrationRecords::begin_write`] or [`RegistrationWrite::claim`], every
//! other write that may claim, and the local part of every distributed Entity
//! write, waits until this one ends, and the check reads every claim and every
//! Entity committed before it.
//!
//! [`RegistrationRecords::begin_write`]: crate::store::registration_records::RegistrationRecords::begin_write

use crate::{
    error::RegistrationError,
    resolved_update::ResolvedCsrUpdate,
    store::{
        create_params::CreateCsrParams,
        entity_presence::EntityPresence,
        mutation::RegistrationMutation,
        registration_claim::RegistrationClaim,
        written_registration::WrittenRegistration,
    },
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_ngsi_ld_query::entity::compiled::CompiledEntityQuery;
use futures::future::BoxFuture;

/// A registration write in progress.
///
/// Dropped without [`RegistrationWrite::create`] or
/// [`RegistrationWrite::update`], it writes nothing and lets the next write
/// that may claim begin.
pub trait RegistrationWrite: Send {
    /// Make `claim` from now until the write ends, as a write
    /// [`RegistrationRecords::begin_write`] began to make it would: a
    /// [`RegistrationClaim::Proxied`] claim waits here until the claiming
    /// write before it and every local part of a distributed Entity write
    /// committing have ended. A claim the write already makes, and a
    /// [`RegistrationClaim::Additive`] one, wait on nothing.
    ///
    /// [`RegistrationRecords::begin_write`]: crate::store::registration_records::RegistrationRecords::begin_write
    fn claim<'life0, 'async_trait>(&'life0 mut self, claim: RegistrationClaim) -> BoxFuture<'async_trait, Result<(), RegistrationError>>
    where
        'life0: 'async_trait,
        Self: 'async_trait;

    /// Whether an Entity of the tenant's live branch answers `question`, an
    /// identifier query, as the write reads the Entities.
    ///
    /// A write that may make a proxied claim asks once no distributed Entity
    /// write can commit until it ends, so the answer holds every Entity
    /// committed before it and stays true until the write commits (clauses
    /// 5.9.2.4 and 5.9.3.4).
    fn local_presence<'life0, 'life1, 'async_trait>(
        &'life0 mut self,
        question: &'life1 CompiledEntityQuery,
    ) -> BoxFuture<'async_trait, Result<EntityPresence, RegistrationError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Non-expired proxied registrations (mode `exclusive` or `redirect`)
    /// that may cover `entity_id` and declare one of `attributes`, or declare
    /// no attribute at all (clauses 4.3.6.3, 5.9.2.4, 5.9.3.4), as the write
    /// reads them.
    ///
    /// Like [`RegistrationRouting::find_matching`] this is a preselect over the
    /// stored `information` and returns a superset: the typed overlap
    /// evaluation in registration policy decides whether a returned
    /// registration actually collides. A `None` identifier places no entity
    /// constraint.
    ///
    /// [`RegistrationRouting::find_matching`]: crate::store::registration_routing::RegistrationRouting::find_matching
    fn find_overlapping<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 mut self,
        entity_id: Option<&'life1 Identifier>,
        attributes: &'life2 [AttributeName],
    ) -> BoxFuture<'async_trait, Result<Vec<ContextSourceRegistration>, RegistrationError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait;

    /// Persist a new registration and end the write, returning the
    /// registration as written, read in the write, with the change revision
    /// the write drew.
    ///
    /// Writes `params.information` with the rest of the registration, so the
    /// registration never becomes visible without what makes it discoverable.
    fn create<'life0, 'life1, 'async_trait>(
        self: Box<Self>,
        id: &'life0 Identifier,
        params: &'life1 CreateCsrParams,
    ) -> BoxFuture<'async_trait, Result<WrittenRegistration, RegistrationError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Replace a registration with a fully resolved value set and end the
    /// write, returning the registration as written, read in the write, with
    /// the change revision the write drew.
    ///
    /// Replaces the stored `information` with `values.information` with the
    /// rest of the registration. Because `values` is a resolved value set
    /// rather than a fragment, the `information` is replaced wholesale rather
    /// than patched: capabilities the update dropped must not survive it.
    fn update<'life0, 'life1, 'async_trait>(
        self: Box<Self>,
        id: &'life0 Identifier,
        values: &'life1 ResolvedCsrUpdate,
    ) -> BoxFuture<'async_trait, Result<RegistrationMutation<WrittenRegistration>, RegistrationError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;
}
