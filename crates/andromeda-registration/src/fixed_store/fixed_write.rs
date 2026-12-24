//! The write a [`FixedStore`] begins, recording each step it takes in the
//! store.

use crate::{
    error::RegistrationError,
    fixed_store::{CreationAnswer, FixedStore, WriteStep, registration},
    resolved_update::ResolvedCsrUpdate,
    store::{
        create_params::CreateCsrParams,
        entity_presence::EntityPresence,
        mutation::RegistrationMutation,
        registration_claim::RegistrationClaim,
        registration_write::RegistrationWrite,
        written_registration::WrittenRegistration,
    },
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::{csource_change_revision::CsourceChangeRevision, registration::ContextSourceRegistration};
use andromeda_ngsi_ld_query::entity::compiled::CompiledEntityQuery;
use andromeda_persistence_failure::persistence_failure::PersistenceFailure;
use futures::future::BoxFuture;
use sonic_rs::json;

/// A write a [`FixedStore`] began.
pub(super) struct FixedWrite<'store> {
    /// The store the write writes to.
    pub(super) store: &'store FixedStore,
}

impl RegistrationWrite for FixedWrite<'_> {
    fn claim<'life0, 'async_trait>(&'life0 mut self, claim: RegistrationClaim) -> BoxFuture<'async_trait, Result<(), RegistrationError>>
    where
        'life0: 'async_trait,
    {
        self.store.record(WriteStep::Claimed(claim));
        Box::pin(async { Ok(()) })
    }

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
                left_behind: Vec::new(),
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
        let mutation = match self.store.held(id) {
            Some(held) => {
                let mut updated = held.clone();
                updated.registration_name.clone_from(&values.registration_name);
                updated.description.clone_from(&values.description);
                updated.coverage.information = values.information.clone();
                updated.access.mode = Some(values.mode);
                RegistrationMutation::Applied(WrittenRegistration {
                    revision: CsourceChangeRevision::from(1),
                    left_behind: if held.access.endpoint == values.endpoint {
                        Vec::new()
                    } else {
                        self.store.forwarded.clone()
                    },
                    registration: updated,
                })
            }
            None => RegistrationMutation::Missing,
        };
        Box::pin(async move { Ok(mutation) })
    }
}
