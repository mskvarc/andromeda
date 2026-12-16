//! A fixed in-memory [`RegistrationStore`] for policy unit tests.

/// The write the store begins.
mod fixed_write;

use crate::{
    error::RegistrationError,
    fixed_store::fixed_write::FixedWrite,
    store::{
        RegistrationStore,
        entity_presence::EntityPresence,
        expired_deletion::ExpiredDeletion,
        forwarding_outcome::ForwardingOutcome,
        held_registration::HeldRegistration,
        mutation::RegistrationMutation,
        page::RegistrationPage,
        preselect::RegistrationPreselect,
        registration_claim::RegistrationClaim,
        registration_write::RegistrationWrite,
        removed_registration::{DeletedRegistration, ForwardedSubscriptionCopy, RemovedRegistration},
    },
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{
    csource_change_revision::CsourceChangeRevision,
    registration::{ContextSourceRegistration, info::RegistrationInfo},
};
use andromeda_ngsi_ld_query::{csr::compiled::CompiledCsrQuery, page_window::PageWindow};
use chrono::{DateTime, Utc};
use futures::future::BoxFuture;
use sonic_rs::json;
use std::sync::Mutex;

/// A store holding a fixed registration list and recording the updates it is
/// asked to apply.
///
/// `query_compiled` answers the page a window cuts from every registration in
/// identifier order, as a superset preselect is allowed to, leaving the
/// clause 5.10.2.5 trim to the policy layer;
/// `get` answers the registration carrying the requested identifier;
/// `begin_write` records the claim the write makes, `begin_update` that it
/// holds the registration, answering the one it holds, and the write either
/// begins records each claim it makes later, each question it asks of the
/// local Entities, answered with the presence the store was given, and each
/// read of the claims, which return every registration, as a superset
/// preselect is allowed to; that write's `create` answers the
/// registration it was handed as written, and its `update` records the
/// resolved `information` it received so a test can assert what the policy
/// layer would have written, and answers the held registration carrying it
/// with its new name, description, mode and `information`;
/// `delete` records
/// the identifier it was asked to remove, so a test can tell what happened
/// before the row went from what happened after, and answers the registration
/// as an update holds it with the copies the store was given; `delete_expired`
/// answers the registrations the store was given as expired, with no copy.
pub(crate) struct FixedStore {
    /// The registrations the store holds.
    registrations: Vec<ContextSourceRegistration>,
    /// The registrations an update holds, when they are no longer those a read
    /// outside a write answered.
    current: Option<Vec<ContextSourceRegistration>>,
    /// How the store answers a creation.
    creation: CreationAnswer,
    /// How a write answers every question it asks of the local Entities.
    presence: EntityPresence,
    /// The registrations the expiry sweep deletes.
    expired: Vec<ContextSourceRegistration>,
    /// The copies a deletion removes with its registration.
    forwarded: Vec<ForwardedSubscriptionCopy>,
    /// The `information` of every update applied, in order.
    updated_information: Mutex<Vec<Vec<RegistrationInfo>>>,
    /// Every identifier deleted, in order.
    deleted: Mutex<Vec<Identifier>>,
    /// Every step of every write, in order.
    steps: Mutex<Vec<WriteStep>>,
}

/// One step a write through a [`FixedStore`] took.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WriteStep {
    /// A write that may make the claim began.
    Begun(RegistrationClaim),
    /// An update began, holding the registration.
    Held,
    /// The write made the claim after it began.
    Claimed(RegistrationClaim),
    /// The write asked the local Entities a question.
    EntitiesAsked,
    /// The write read the claims of the other proxied registrations.
    ClaimsRead,
}

/// How a [`FixedStore`] answers a creation.
#[derive(Clone, Copy)]
pub(crate) enum CreationAnswer {
    /// The registration is written.
    Written,
    /// The identifier is already taken, as a lost uniqueness race reports it.
    Duplicate,
    /// The store cannot be reached, so whether the write committed is unknown.
    Unavailable,
}

impl FixedStore {
    /// A store holding `registrations`.
    pub(crate) fn new(registrations: Vec<ContextSourceRegistration>) -> FixedStore {
        FixedStore {
            registrations,
            current: None,
            creation: CreationAnswer::Written,
            presence: EntityPresence::Absent,
            expired: Vec::new(),
            forwarded: Vec::new(),
            updated_information: Mutex::new(Vec::new()),
            deleted: Mutex::new(Vec::new()),
            steps: Mutex::new(Vec::new()),
        }
    }

    /// The same store, answering every creation as `creation` says.
    pub(crate) fn answering_creations(mut self, creation: CreationAnswer) -> FixedStore {
        self.creation = creation;
        self
    }

    /// The same store, its writes answering every question of the local
    /// Entities with `presence`.
    pub(crate) fn answering_presence(mut self, presence: EntityPresence) -> FixedStore {
        self.presence = presence;
        self
    }

    /// The same store, its updates holding `current` in place of the
    /// registrations a read outside a write answers, as after another update
    /// committed since that read.
    pub(crate) fn changed_meanwhile(mut self, current: Vec<ContextSourceRegistration>) -> FixedStore {
        self.current = Some(current);
        self
    }

    /// The same store, its expiry sweep deleting `expired`.
    pub(crate) fn expiring(mut self, expired: Vec<ContextSourceRegistration>) -> FixedStore {
        self.expired = expired;
        self
    }

    /// The same store, a deletion removing `forwarded` with its registration.
    pub(crate) fn forwarding(mut self, forwarded: Vec<ForwardedSubscriptionCopy>) -> FixedStore {
        self.forwarded = forwarded;
        self
    }

    /// Every identifier deleted so far.
    pub(crate) fn deleted(&self) -> Vec<Identifier> {
        self.deleted.lock().expect("deletion log").clone()
    }

    /// The `information` of every update applied so far.
    pub(crate) fn updated_information(&self) -> Vec<Vec<RegistrationInfo>> {
        self.updated_information.lock().expect("update log").clone()
    }

    /// Every step of every write so far.
    pub(crate) fn steps(&self) -> Vec<WriteStep> {
        self.steps.lock().expect("write log").clone()
    }

    /// Record `step` of a write.
    fn record(&self, step: WriteStep) {
        self.steps.lock().expect("write log").push(step);
    }

    /// The registration carrying `id` as an update holds it.
    fn held(&self, id: &Identifier) -> Option<&ContextSourceRegistration> {
        self.current
            .as_deref()
            .unwrap_or(&self.registrations)
            .iter()
            .find(|registration| registration.id == *id)
    }
}

impl RegistrationStore for FixedStore {
    fn delete_expired<'life0, 'async_trait>(&'life0 self, _cutoff: DateTime<Utc>) -> BoxFuture<'async_trait, Result<Option<ExpiredDeletion>, RegistrationError>>
    where
        'life0: 'async_trait,
    {
        let deletion = (!self.expired.is_empty()).then(|| ExpiredDeletion {
            revision: CsourceChangeRevision::from(1),
            registrations: self
                .expired
                .iter()
                .map(|registration| RemovedRegistration {
                    registration: registration.clone(),
                    forwarded: Vec::new(),
                })
                .collect(),
        });
        Box::pin(async { Ok(deletion) })
    }

    fn exists<'life0, 'life1, 'async_trait>(&'life0 self, _id: &'life1 Identifier) -> BoxFuture<'async_trait, Result<bool, RegistrationError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
    {
        Box::pin(async { Ok(false) })
    }

    fn begin_write<'life0, 'async_trait>(
        &'life0 self,
        claim: RegistrationClaim,
    ) -> BoxFuture<'async_trait, Result<Box<dyn RegistrationWrite + 'life0>, RegistrationError>>
    where
        'life0: 'async_trait,
    {
        self.record(WriteStep::Begun(claim));
        let write: Box<dyn RegistrationWrite + 'life0> = Box::new(FixedWrite { store: self });
        Box::pin(async move { Ok(write) })
    }

    fn begin_update<'life0, 'life1, 'async_trait>(
        &'life0 self,
        id: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<Option<HeldRegistration<'life0>>, RegistrationError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
    {
        self.record(WriteStep::Held);
        let held = self.held(id).cloned().map(|registration| HeldRegistration {
            registration,
            write: Box::new(FixedWrite { store: self }),
        });
        Box::pin(async move { Ok(held) })
    }

    fn committed_revision<'life0, 'async_trait>(&'life0 self) -> BoxFuture<'async_trait, Result<CsourceChangeRevision, RegistrationError>>
    where
        'life0: 'async_trait,
    {
        Box::pin(async { Ok(CsourceChangeRevision::from(1)) })
    }

    fn get<'life0, 'life1, 'async_trait>(
        &'life0 self,
        id: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<Option<ContextSourceRegistration>, RegistrationError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
    {
        let found = self.registrations.iter().find(|registration| registration.id == *id).cloned();
        Box::pin(async { Ok(found) })
    }

    fn query_compiled<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        _compiled: &'life1 CompiledCsrQuery,
        window: &'life2 PageWindow,
    ) -> BoxFuture<'async_trait, Result<RegistrationPage, RegistrationError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
    {
        let mut sorted = self.registrations.clone();
        sorted.sort_by(|left, right| left.id.as_str().cmp(right.id.as_str()));
        let total = u64::try_from(sorted.len()).unwrap_or(u64::MAX);
        let registrations = window.cut(sorted, |registration| registration.id.as_str());
        Box::pin(async move { Ok(RegistrationPage { registrations, total }) })
    }

    fn find_matching<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        _preselect: &'life1 RegistrationPreselect<'life2>,
    ) -> BoxFuture<'async_trait, Result<Vec<ContextSourceRegistration>, RegistrationError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
    {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn find_all_active<'life0, 'life1, 'async_trait>(
        &'life0 self,
        _after: Option<&'life1 Identifier>,
        _limit: u32,
    ) -> BoxFuture<'async_trait, Result<Vec<ContextSourceRegistration>, RegistrationError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
    {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn delete<'life0, 'life1, 'async_trait>(
        &'life0 self,
        id: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<RegistrationMutation<DeletedRegistration>, RegistrationError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
    {
        let mutation = match self.held(id) {
            Some(registration) => {
                self.deleted.lock().expect("deletion log").push(id.clone());
                RegistrationMutation::Applied(DeletedRegistration {
                    revision: CsourceChangeRevision::from(1),
                    removed: RemovedRegistration {
                        registration: registration.clone(),
                        forwarded: self.forwarded.clone(),
                    },
                })
            }
            None => RegistrationMutation::Missing,
        };
        Box::pin(async move { Ok(mutation) })
    }

    fn record_forwarding_outcome<'life0, 'life1, 'async_trait>(
        &'life0 self,
        _id: &'life1 Identifier,
        _outcome: ForwardingOutcome,
        _at: DateTime<Utc>,
    ) -> BoxFuture<'async_trait, Result<(), RegistrationError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
    {
        Box::pin(async { Ok(()) })
    }
}

/// A registration with the given identifier, mode and `information`, as the
/// store would hand it back.
pub(crate) fn registration(id: &str, mode: &str, information: &sonic_rs::Value) -> ContextSourceRegistration {
    sonic_rs::from_value(&json!({
        "id": id,
        "type": "ContextSourceRegistration",
        "endpoint": "https://peer.example.org",
        "information": information,
        "mode": mode,
        "status": "ok",
        "createdAt": "2024-01-01T00:00:00Z",
        "modifiedAt": "2024-01-01T00:00:00Z"
    }))
    .expect("valid registration")
}
