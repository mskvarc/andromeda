//! The registrations a re-assembly test finds the other holders of an entity
//! through.

use crate::reassembly_harness::{default_iri, sender_registration};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::{csource_change_revision::CsourceChangeRevision, registration::ContextSourceRegistration};
use andromeda_ngsi_ld_query::{
    csr::{compiled::CompiledCsrQuery, expanded_entity_specification::ExpandedEntitySpecification},
    page_window::PageWindow,
};
use andromeda_registration::{
    error::RegistrationError,
    registration_census::RegistrationCensus,
    resolved_update::ResolvedCsrUpdate,
    store::{
        RegistrationStore,
        create_params::CreateCsrParams,
        expired_deletion::ExpiredDeletion,
        forwarding_outcome::ForwardingOutcome,
        mutation::RegistrationMutation,
        page::RegistrationPage,
        written_registration::WrittenRegistration,
    },
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};

/// The registration of the source that sends the notifications, of
/// `information`, or of every `Vehicle` when it is absent.
pub(crate) fn sender_of(information: &Value) -> ContextSourceRegistration {
    let information = if information.is_null() {
        json!([{"entities": [{"type": default_iri("Vehicle")}]}])
    } else {
        information.clone()
    };
    serde_json::from_value(json!({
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
/// list and the registration of the source that sends the notifications. A
/// creation is refused as an unavailable store, and an update or deletion
/// finds no registration.
pub(crate) struct ScriptedRegistrations {
    /// The registrations every matching query answers.
    registrations: Vec<ContextSourceRegistration>,
    /// The registration of the source that sends the notifications, found by
    /// a lookup when the list does not hold it.
    sender: ContextSourceRegistration,
    /// How many of the following matching queries still fail.
    failures_left: AtomicUsize,
}

impl ScriptedRegistrations {
    /// A store answering matching queries with `registrations`, the first
    /// `failures` of them with a store failure instead, and a lookup of
    /// `sender`'s identifier with `sender` when `registrations` does not hold
    /// it.
    pub(crate) const fn new(registrations: Vec<ContextSourceRegistration>, sender: ContextSourceRegistration, failures: usize) -> ScriptedRegistrations {
        ScriptedRegistrations {
            registrations,
            sender,
            failures_left: AtomicUsize::new(failures),
        }
    }

    /// A census counting every registration the store holds: the list, and
    /// the sender's registration when the list does not hold it.
    pub(crate) fn census(&self) -> RegistrationCensus {
        let sender_apart = !self.registrations.iter().any(|registration| registration.id == self.sender.id);
        let held = self.registrations.len() + usize::from(sender_apart);
        RegistrationCensus::new(u64::try_from(held).expect("a registration count fits a u64"))
    }
}

#[async_trait]
impl RegistrationStore for ScriptedRegistrations {
    async fn delete_expired(&self, _cutoff: DateTime<Utc>) -> Result<ExpiredDeletion, RegistrationError> {
        Ok(ExpiredDeletion {
            revision: CsourceChangeRevision::from(1),
            registrations: Vec::new(),
        })
    }

    async fn find_expired(&self, _cutoff: DateTime<Utc>) -> Result<Vec<ContextSourceRegistration>, RegistrationError> {
        Ok(Vec::new())
    }

    async fn exists(&self, _id: &Identifier) -> Result<bool, RegistrationError> {
        Ok(false)
    }

    async fn create(&self, _id: &Identifier, _params: &CreateCsrParams) -> Result<WrittenRegistration, RegistrationError> {
        Err(RegistrationError::StoreUnavailable)
    }

    async fn get(&self, id: &Identifier) -> Result<Option<ContextSourceRegistration>, RegistrationError> {
        Ok(self
            .registrations
            .iter()
            .chain([&self.sender])
            .find(|registration| registration.id == *id)
            .cloned())
    }

    async fn query_compiled(&self, _compiled: &CompiledCsrQuery, _window: &PageWindow) -> Result<RegistrationPage, RegistrationError> {
        Ok(RegistrationPage {
            registrations: Vec::new(),
            total: 0,
        })
    }

    async fn update(&self, _id: &Identifier, _values: &ResolvedCsrUpdate) -> Result<RegistrationMutation<WrittenRegistration>, RegistrationError> {
        Ok(RegistrationMutation::Missing)
    }

    async fn find_matching(&self, _entities: &[ExpandedEntitySpecification<'_>]) -> Result<Vec<ContextSourceRegistration>, RegistrationError> {
        let failing = self
            .failures_left
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| left.checked_sub(1))
            .is_ok();
        if failing {
            return Err(RegistrationError::StoreUnavailable);
        }
        Ok(self.registrations.clone())
    }

    async fn find_overlapping(
        &self,
        _entity_id: Option<&Identifier>,
        _attributes: &[AttributeName],
    ) -> Result<Vec<ContextSourceRegistration>, RegistrationError> {
        Ok(Vec::new())
    }

    /// Pages through the fixed list, which a scene names in identifier order.
    async fn find_all_active(&self, after: Option<&Identifier>, limit: u32) -> Result<Vec<ContextSourceRegistration>, RegistrationError> {
        Ok(self
            .registrations
            .iter()
            .filter(|registration| after.is_none_or(|after| registration.id.as_str() > after.as_str()))
            .take(usize::try_from(limit).unwrap_or(usize::MAX))
            .cloned()
            .collect())
    }

    async fn delete(&self, _id: &Identifier) -> Result<RegistrationMutation<CsourceChangeRevision>, RegistrationError> {
        Ok(RegistrationMutation::Missing)
    }

    async fn record_forwarding_outcome(&self, _id: &Identifier, _outcome: ForwardingOutcome, _at: DateTime<Utc>) -> Result<(), RegistrationError> {
        Ok(())
    }
}
