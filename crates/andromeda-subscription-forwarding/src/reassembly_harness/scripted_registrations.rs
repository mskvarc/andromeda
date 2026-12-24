//! The registrations a re-assembly test finds the other holders of an entity
//! through.

use crate::reassembly_harness::{default_iri, held_moment::HeldMoment, sender_registration};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{csource_change_revision::CsourceChangeRevision, registration::ContextSourceRegistration};
use andromeda_registration::{
    error::RegistrationError,
    registration_census::RegistrationCensus,
    store::{
        forwarding_outcome::ForwardingOutcome,
        preselect::RegistrationPreselect,
        registration_directory::RegistrationDirectory,
        registration_routing::RegistrationRouting,
    },
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sonic_rs::{JsonValueTrait, Value, json};
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};

/// The registration of the source that sends the notifications, of
/// `information`, or of every `Vehicle` when it is absent.
pub(crate) fn sender_of(information: &Value) -> ContextSourceRegistration {
    let information = if information.is_null() {
        json!([{"entities": [{"type": default_iri("Vehicle")}]}])
    } else {
        information.clone()
    };
    sonic_rs::from_value(&json!({
        "id": sender_registration().as_str(),
        "type": "ContextSourceRegistration",
        "endpoint": "http://sender.example/",
        "mode": "inclusive",
        "operations": ["federationOps"],
        "information": information,
        "status": "ok",
        "createdAt": "2024-01-01T00:00:00Z",
        "modifiedAt": "2024-01-01T00:00:00Z"
    }))
    .expect("a valid registration")
}

/// A registration store that answers every matching query with its fixed list,
/// except for the first few, which it fails, a listing of the active
/// registrations from the same list, and a lookup by identifier from the same
/// list and the registration of the source that sends the notifications. The
/// committed change revision is the first one, and a forwarding outcome is
/// accepted and forgotten.
pub(crate) struct ScriptedRegistrations {
    /// The registrations every matching query answers.
    registrations: Mutex<Vec<ContextSourceRegistration>>,
    /// The registrations a lookup by identifier fails to read.
    unreadable: Mutex<Vec<Identifier>>,
    /// The registration of the source that sends the notifications, found by
    /// a lookup when the list does not hold it.
    sender: ContextSourceRegistration,
    /// How many of the following matching queries still fail.
    failures_left: AtomicUsize,
    /// How many pages of every active registration were read.
    pages_read: AtomicUsize,
    /// How often the registrations of a subscription's entities were asked for.
    searches: AtomicUsize,
    /// The moment between a matching query's read and its answer.
    matched: HeldMoment,
}

impl ScriptedRegistrations {
    /// A store answering matching queries with `registrations`, the first
    /// `failures` of them with a store failure instead, and a lookup of
    /// `sender`'s identifier with `sender` when `registrations` does not hold
    /// it.
    pub(crate) fn new(registrations: Vec<ContextSourceRegistration>, sender: ContextSourceRegistration, failures: usize) -> ScriptedRegistrations {
        ScriptedRegistrations {
            registrations: Mutex::new(registrations),
            unreadable: Mutex::new(Vec::new()),
            sender,
            failures_left: AtomicUsize::new(failures),
            pages_read: AtomicUsize::new(0),
            searches: AtomicUsize::new(0),
            matched: HeldMoment::default(),
        }
    }

    /// The registrations every matching query answers now.
    fn held(&self) -> Vec<ContextSourceRegistration> {
        self.registrations.lock().expect("the registrations are never poisoned").clone()
    }

    /// Hold `registration` in place of the one carrying its identifier, as an
    /// update of it leaves it.
    pub(crate) fn replace(&self, registration: ContextSourceRegistration) {
        let mut registrations = self.registrations.lock().expect("the registrations are never poisoned");
        registrations.retain(|held| held.id != registration.id);
        registrations.push(registration);
    }

    /// Forget the registration `id`, as its deletion does.
    pub(crate) fn remove(&self, id: &Identifier) {
        self.registrations
            .lock()
            .expect("the registrations are never poisoned")
            .retain(|held| held.id != *id);
    }

    /// Fail every lookup of `id` from now on, until
    /// [`ScriptedRegistrations::make_readable`].
    pub(crate) fn make_unreadable(&self, id: &Identifier) {
        self.unreadable
            .lock()
            .expect("the unreadable registrations are never poisoned")
            .push(id.clone());
    }

    /// Answer every lookup again.
    pub(crate) fn make_readable(&self) {
        self.unreadable.lock().expect("the unreadable registrations are never poisoned").clear();
    }

    /// The moment between a matching query's read and its answer, for a test to
    /// hold.
    pub(crate) const fn matched(&self) -> &HeldMoment {
        &self.matched
    }

    /// How often the registrations of a subscription's entities were asked for.
    pub(crate) fn searches(&self) -> usize {
        self.searches.load(Ordering::SeqCst)
    }

    /// How many pages of every active registration were read.
    pub(crate) fn pages_read(&self) -> usize {
        self.pages_read.load(Ordering::SeqCst)
    }

    /// A census counting every registration the store holds: the list, and
    /// the sender's registration when the list does not hold it.
    pub(crate) fn census(&self) -> RegistrationCensus {
        let registrations = self.held();
        let sender_apart = !registrations.iter().any(|registration| registration.id == self.sender.id);
        let held = registrations.len() + usize::from(sender_apart);
        RegistrationCensus::new(u64::try_from(held).expect("a registration count fits a u64"))
    }
}

#[async_trait]
impl RegistrationDirectory for ScriptedRegistrations {
    async fn get(&self, id: &Identifier) -> Result<Option<ContextSourceRegistration>, RegistrationError> {
        if self.unreadable.lock().expect("the unreadable registrations are never poisoned").contains(id) {
            return Err(RegistrationError::StoreUnavailable);
        }
        Ok(self.held().into_iter().chain([self.sender.clone()]).find(|registration| registration.id == *id))
    }

    async fn get_active(&self, ids: &[Identifier]) -> Result<Vec<ContextSourceRegistration>, RegistrationError> {
        Ok(self.held().into_iter().filter(|registration| ids.contains(&registration.id)).collect())
    }

    /// Pages through the fixed list, which a scene names in identifier order.
    async fn find_all_active(&self, after: Option<&Identifier>, limit: u32) -> Result<Vec<ContextSourceRegistration>, RegistrationError> {
        self.pages_read.fetch_add(1, Ordering::SeqCst);
        Ok(self
            .held()
            .into_iter()
            .filter(|registration| after.is_none_or(|after| registration.id.as_str() > after.as_str()))
            .take(usize::try_from(limit).unwrap_or(usize::MAX))
            .collect())
    }
}

#[async_trait]
impl RegistrationRouting for ScriptedRegistrations {
    async fn find_matching(&self, _preselect: &RegistrationPreselect<'_>) -> Result<Vec<ContextSourceRegistration>, RegistrationError> {
        let failing = self
            .failures_left
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| left.checked_sub(1))
            .is_ok();
        if failing {
            return Err(RegistrationError::StoreUnavailable);
        }
        let matching = self.held();
        self.matched.pass().await;
        Ok(matching)
    }

    async fn find_matching_identifiers(
        &self,
        preselect: &RegistrationPreselect<'_>,
        modified_since: Option<DateTime<Utc>>,
    ) -> Result<Vec<Identifier>, RegistrationError> {
        // A read that names no entity asks what was written at all, and neither
        // fails nor waits like one for a subscription.
        let registrations = if preselect.entities.is_empty() {
            self.held()
        } else {
            self.searches.fetch_add(1, Ordering::SeqCst);
            self.find_matching(preselect).await?
        };
        let mut identifiers: Vec<Identifier> = registrations
            .into_iter()
            .filter(|registration| modified_since.is_none_or(|since| registration.lifecycle.modified_at >= since))
            .map(|registration| registration.id)
            .collect();
        identifiers.sort_unstable_by(|one, other| one.as_str().cmp(other.as_str()));
        Ok(identifiers)
    }

    async fn committed_revision(&self) -> Result<CsourceChangeRevision, RegistrationError> {
        Ok(CsourceChangeRevision::from(1))
    }

    async fn record_forwarding_outcome(&self, _id: &Identifier, _outcome: ForwardingOutcome, _at: DateTime<Utc>) -> Result<(), RegistrationError> {
        Ok(())
    }
}
