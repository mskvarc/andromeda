//! A fixed in-memory [`RegistrationStore`] for policy unit tests.

use crate::{
    error::RegistrationError,
    resolved_update::ResolvedCsrUpdate,
    store::{
        RegistrationStore,
        create_params::CreateCsrParams,
        entity_presence::EntityPresence,
        expired_deletion::ExpiredDeletion,
        forwarding_outcome::ForwardingOutcome,
        mutation::RegistrationMutation,
        page::RegistrationPage,
        preselect::RegistrationPreselect,
        registration_claim::RegistrationClaim,
        registration_write::RegistrationWrite,
        written_registration::WrittenRegistration,
    },
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::{
    csource_change_revision::CsourceChangeRevision,
    registration::{ContextSourceRegistration, info::RegistrationInfo},
};
use andromeda_ngsi_ld_query::{csr::compiled::CompiledCsrQuery, entity::compiled::CompiledEntityQuery, page_window::PageWindow};
use andromeda_persistence_failure::persistence_failure::PersistenceFailure;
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
/// `begin_write` records the claim the write makes, and the write it begins
/// records each question it asks of the local Entities, answered with the
/// presence the store was given, and each read of the claims, which return
/// every registration, as a superset preselect is allowed to; that write's
/// `create` answers the
/// registration it was handed as written, and its `update` records the
/// resolved `information` it received so a test can assert what the policy
/// layer would have written, and answers the held registration carrying it;
/// `delete` records
/// the identifier it was asked to remove, so a test can tell what happened
/// before the row went from what happened after; `delete_expired` answers the
/// registrations the store was given as expired.
pub(crate) struct FixedStore {
    /// The registrations the store holds.
    registrations: Vec<ContextSourceRegistration>,
    /// How the store answers a creation.
    creation: CreationAnswer,
    /// How a write answers every question it asks of the local Entities.
    presence: EntityPresence,
    /// The registrations the expiry sweep deletes.
    expired: Vec<ContextSourceRegistration>,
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
    /// The write asked the local Entities a question.
    EntitiesAsked,
    /// The write read the claims of the other proxied registrations.
    ClaimsRead,
}

/// A write a [`FixedStore`] began.
struct FixedWrite<'store> {
    /// The store the write writes to.
    store: &'store FixedStore,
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
            creation: CreationAnswer::Written,
            presence: EntityPresence::Absent,
            expired: Vec::new(),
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

    /// The same store, its expiry sweep deleting `expired`.
    pub(crate) fn expiring(mut self, expired: Vec<ContextSourceRegistration>) -> FixedStore {
        self.expired = expired;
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
}

impl RegistrationStore for FixedStore {
    fn delete_expired<'life0, 'async_trait>(&'life0 self, _cutoff: DateTime<Utc>) -> BoxFuture<'async_trait, Result<Option<ExpiredDeletion>, RegistrationError>>
    where
        'life0: 'async_trait,
    {
        let deletion = (!self.expired.is_empty()).then(|| ExpiredDeletion {
            revision: CsourceChangeRevision::from(1),
            registrations: self.expired.clone(),
        });
        Box::pin(async { Ok(deletion) })
    }

    fn find_expired<'life0, 'async_trait>(
        &'life0 self,
        _cutoff: DateTime<Utc>,
    ) -> BoxFuture<'async_trait, Result<Vec<ContextSourceRegistration>, RegistrationError>>
    where
        'life0: 'async_trait,
    {
        Box::pin(async { Ok(Vec::new()) })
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
    ) -> BoxFuture<'async_trait, Result<RegistrationMutation<CsourceChangeRevision>, RegistrationError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
    {
        let mutation = if self.registrations.iter().any(|registration| registration.id == *id) {
            self.deleted.lock().expect("deletion log").push(id.clone());
            RegistrationMutation::Applied(CsourceChangeRevision::from(1))
        } else {
            RegistrationMutation::Missing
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

impl RegistrationWrite for FixedWrite<'_> {
    fn local_presence<'life0, 'life1, 'async_trait>(
        &'life0 mut self,
        _question: &'life1 CompiledEntityQuery,
    ) -> BoxFuture<'async_trait, Result<EntityPresence, RegistrationError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
    {
        self.store.record(WriteStep::EntitiesAsked);
        let presence = self.store.presence;
        Box::pin(async move { Ok(presence) })
    }

    fn find_overlapping<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 mut self,
        _entity_id: Option<&'life1 Identifier>,
        _attributes: &'life2 [AttributeName],
    ) -> BoxFuture<'async_trait, Result<Vec<ContextSourceRegistration>, RegistrationError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
    {
        self.store.record(WriteStep::ClaimsRead);
        let held = self.store.registrations.clone();
        Box::pin(async { Ok(held) })
    }

    fn create<'life0, 'life1, 'async_trait>(
        self: Box<Self>,
        id: &'life0 Identifier,
        params: &'life1 CreateCsrParams,
    ) -> BoxFuture<'async_trait, Result<WrittenRegistration, RegistrationError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
    {
        let mut created = registration(id.as_str(), "inclusive", &json!(params.information));
        created.access.mode = Some(params.mode);
        let answer = match self.store.creation {
            CreationAnswer::Written => Ok(WrittenRegistration {
                revision: CsourceChangeRevision::from(1),
                registration: created,
            }),
            CreationAnswer::Duplicate => Err(RegistrationError::already_exists(id)),
            CreationAnswer::Unavailable => Err(RegistrationError::from(PersistenceFailure::Unavailable)),
        };
        Box::pin(async move { answer })
    }

    fn update<'life0, 'life1, 'async_trait>(
        self: Box<Self>,
        id: &'life0 Identifier,
        values: &'life1 ResolvedCsrUpdate,
    ) -> BoxFuture<'async_trait, Result<RegistrationMutation<WrittenRegistration>, RegistrationError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
    {
        self.store.updated_information.lock().expect("update log").push(values.information.clone());
        let mutation = match self.store.registrations.iter().find(|registration| registration.id == *id) {
            Some(held) => {
                let mut updated = held.clone();
                updated.coverage.information = values.information.clone();
                updated.access.mode = Some(values.mode);
                RegistrationMutation::Applied(WrittenRegistration {
                    revision: CsourceChangeRevision::from(1),
                    registration: updated,
                })
            }
            None => RegistrationMutation::Missing,
        };
        Box::pin(async move { Ok(mutation) })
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
