//! The write side of the registration persistence port: every creation and
//! replacement rewrites the registration's information rows in the same
//! transaction as its registration row.
//!
//! A creation or a replacement runs in the transaction of a
//! [`PostgresRegistrationWrite`], in which a write that makes a proxied claim
//! takes the tenant's claim lock, a creation as it begins and an update once it
//! holds its registration, and asks the local Entities and reads the claims of
//! the other proxied registrations before it writes.

use crate::{
    context_source_change_clock::advance_and_commit,
    csource_registration::{
        claim_lock::{claim_statement, update_start, write_start},
        information_write::{prepare_information, replace_registration_information},
        local_presence::local_presence,
        registration_columns::{RegistrationFields, registration_columns},
        registration_deletion::withdrawn_copies,
        registration_hold::{HeldFor, hold},
        registration_lookup::overlap_select,
        registration_read::{registrations_on, written},
        registration_statements::{csr_create_statement, csr_update_statement, delivery_state_insert, health_update},
        registration_store::{PostgresRegistrationStore, create_error},
    },
    store_fault::persistence_error,
    subscription_forwarding::{
        copy_identifiers::RegistrationSelection,
        owed_changes::{OwingChange, owe},
    },
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_ngsi_ld_query::entity::compiled::CompiledEntityQuery;
use andromeda_postgresql_name_dictionary::name_lookup::NameLookup;
use andromeda_postgresql_pool::pool_share::SharedTransaction;
use andromeda_postgresql_seaquery::{
    externally_bound::ExternallyBound,
    statement::Statement,
    statement_arguments::StatementArguments,
    transaction::TransactionStart,
};
use andromeda_registration::{
    error::RegistrationError,
    resolved_update::ResolvedCsrUpdate,
    store::{
        create_params::CreateCsrParams,
        entity_presence::EntityPresence,
        forwarding_outcome::ForwardingOutcome,
        held_registration::HeldRegistration,
        mutation::RegistrationMutation,
        registration_claim::RegistrationClaim,
        registration_write::RegistrationWrite,
        written_registration::WrittenRegistration,
    },
};
use andromeda_subscription_forwarding::registration_change::{CopyEligibility, CopyRelevance};
use async_trait::async_trait;
use chrono::{DateTime, Utc};

/// A registration write in progress, held as the transaction that asks the
/// local Entities and reads the claims of the other proxied registrations and
/// then creates or replaces the registration.
pub(super) struct PostgresRegistrationWrite<'store> {
    /// The transaction, begun through the tenant's clock-writer share, which
    /// the write's last statement advances the change clock in and commits.
    transaction: SharedTransaction,
    /// The tenant's attribute-name dictionary, which the information rows
    /// intern registered property and relationship names through.
    attribute_names: &'store dyn NameLookup<AttributeName>,
    /// The tenant's entity-type-name dictionary, which a question to the local
    /// Entities reads registered types through.
    entity_type_names: &'store dyn NameLookup<EntityTypeName>,
    /// The claim the write makes, a proxied one holding the claim lock alone.
    claim: RegistrationClaim,
    /// The registration an update holds, as it stands before the write, `None`
    /// for a creation.
    held: Option<Box<ContextSourceRegistration>>,
}

impl PostgresRegistrationWrite<'_> {
    /// Begin a write of `store` as `start` says, making `claim`.
    async fn begin_as<'store>(
        store: &'store PostgresRegistrationStore,
        start: &TransactionStart,
        claim: RegistrationClaim,
    ) -> Result<PostgresRegistrationWrite<'store>, RegistrationError> {
        let transaction = store
            .clock_writers
            .begin(start)
            .await
            .map_err(|error| persistence_error::<RegistrationError>(error))?;
        Ok(PostgresRegistrationWrite {
            transaction,
            attribute_names: store.attribute_names.as_ref(),
            entity_type_names: store.entity_type_names.as_ref(),
            claim,
            held: None,
        })
    }

    /// Begin a write of `store` that may make `claim`, holding the tenant's
    /// claim lock alone when the claim is proxied.
    pub(super) async fn begin(store: &PostgresRegistrationStore, claim: RegistrationClaim) -> Result<PostgresRegistrationWrite<'_>, RegistrationError> {
        PostgresRegistrationWrite::begin_as(store, &write_start(claim), claim).await
    }

    /// Begin the update of the registration `id` of `store`, holding it, and
    /// read it under the hold: `None`, the transaction rolled back, when no
    /// unexpired registration carries `id`.
    pub(super) async fn begin_update<'store>(
        store: &'store PostgresRegistrationStore,
        id: &Identifier,
    ) -> Result<Option<HeldRegistration<'store>>, RegistrationError> {
        let mut write = PostgresRegistrationWrite::begin_as(store, &update_start(), RegistrationClaim::Additive).await?;
        let Some(registration) = hold(&mut write.transaction, write.attribute_names, id, HeldFor::Update).await? else {
            write
                .transaction
                .rollback()
                .await
                .map_err(|error| persistence_error::<RegistrationError>(error))?;
            return Ok(None);
        };
        write.held = Some(Box::new(registration.clone())); // clone: the caller resolves its update against the registration while the write keeps what it replaces
        Ok(Some(HeldRegistration {
            registration,
            write: Box::new(write),
        }))
    }
}

#[async_trait]
impl RegistrationWrite for PostgresRegistrationWrite<'_> {
    async fn claim(&mut self, claim: RegistrationClaim) -> Result<(), RegistrationError> {
        match (self.claim, claim) {
            (RegistrationClaim::Additive, RegistrationClaim::Proxied) => {
                claim_statement()
                    .to_query()
                    .execute(&mut *self.transaction)
                    .await
                    .map_err(|error| persistence_error::<RegistrationError>(error))?;
                self.claim = RegistrationClaim::Proxied;
                Ok(())
            }
            (RegistrationClaim::Proxied, RegistrationClaim::Additive | RegistrationClaim::Proxied)
            | (RegistrationClaim::Additive, RegistrationClaim::Additive) => Ok(()),
        }
    }

    async fn local_presence(&mut self, question: &CompiledEntityQuery) -> Result<EntityPresence, RegistrationError> {
        local_presence(&mut self.transaction, question, self.attribute_names, self.entity_type_names)
            .await
            .map_err(|error| persistence_error::<RegistrationError>(error))
    }

    async fn find_overlapping(
        &mut self,
        entity_id: Option<&Identifier>,
        attributes: &[AttributeName],
    ) -> Result<Vec<ContextSourceRegistration>, RegistrationError> {
        let rows = overlap_select(entity_id, attributes)
            .to_query()
            .fetch_all(&mut *self.transaction)
            .await
            .map_err(|error| persistence_error::<RegistrationError>(error))?;
        registrations_on(&mut self.transaction, self.attribute_names, &rows).await
    }

    async fn create(self: Box<Self>, id: &Identifier, params: &CreateCsrParams) -> Result<WrittenRegistration, RegistrationError> {
        create(self.transaction, self.attribute_names, id, params).await
    }

    async fn update(self: Box<Self>, id: &Identifier, values: &ResolvedCsrUpdate) -> Result<RegistrationMutation<WrittenRegistration>, RegistrationError> {
        update(self.transaction, self.attribute_names, self.held.as_deref(), id, values).await
    }
}

/// Persist a new registration, its delivery state and its information rows
/// in `transaction` and commit it, returning the registration as written and
/// the revision the write drew.
async fn create(
    mut transaction: SharedTransaction,
    attribute_names: &dyn NameLookup<AttributeName>,
    id: &Identifier,
    params: &CreateCsrParams,
) -> Result<WrittenRegistration, RegistrationError> {
    let information = prepare_information(&mut transaction, &params.information, attribute_names)
        .await
        .map_err(|error| persistence_error::<RegistrationError>(error))?;
    let mut external = StatementArguments::default();
    let columns = registration_columns(&RegistrationFields::from(params), information.pattern_forms_revision(), &mut external)?;
    ExternallyBound::new(csr_create_statement(id, columns)?, external)
        .into_query()
        .execute(&mut *transaction)
        .await
        .map_err(|error| create_error(error, id))?;
    delivery_state_insert(id)?
        .to_query()
        .execute(&mut *transaction)
        .await
        .map_err(|error| persistence_error::<RegistrationError>(error))?;
    replace_registration_information(&mut transaction, id, &information)
        .await
        .map_err(|error| persistence_error::<RegistrationError>(error))?;
    let registration = written(&mut transaction, id, &information.key_names()).await?;
    match CopyEligibility::of(&registration) {
        CopyEligibility::Eligible => owe::<RegistrationError>(&mut transaction, &ContextTarget::Live, OwingChange::RegistrationCreated).await?,
        CopyEligibility::Ineligible => {}
    }
    let revision = advance_and_commit::<RegistrationError>(transaction).await?;
    Ok(WrittenRegistration {
        revision,
        registration,
        left_behind: Vec::new(),
    })
}

/// Replace the registration `held` with a resolved value set and its
/// information rows in `transaction` and commit it, returning the registration as
/// written.
async fn update(
    mut transaction: SharedTransaction,
    attribute_names: &dyn NameLookup<AttributeName>,
    held: Option<&ContextSourceRegistration>,
    id: &Identifier,
    values: &ResolvedCsrUpdate,
) -> Result<RegistrationMutation<WrittenRegistration>, RegistrationError> {
    let information = prepare_information(&mut transaction, &values.information, attribute_names)
        .await
        .map_err(|error| persistence_error::<RegistrationError>(error))?;
    let mut external = StatementArguments::default();
    let columns = registration_columns(&RegistrationFields::from(values), information.pattern_forms_revision(), &mut external)?;
    let result = ExternallyBound::new(csr_update_statement(id, columns), external)
        .into_query()
        .execute(&mut *transaction)
        .await
        .map_err(|error| persistence_error::<RegistrationError>(error))?;
    // A missing registration has no information rows to replace, and the
    // names interned for it roll back with the transaction.
    if result.rows_affected() == 0 {
        transaction.rollback().await.map_err(|error| persistence_error::<RegistrationError>(error))?;
        return Ok(RegistrationMutation::Missing);
    }
    replace_registration_information(&mut transaction, id, &information)
        .await
        .map_err(|error| persistence_error::<RegistrationError>(error))?;
    let registration = written(&mut transaction, id, &information.key_names()).await?;
    // Each copy held at the context source is reduced to what the registration
    // matches, so the update and what it owes them commit together.
    // One that changes nothing they are written from, such as a renewal, owes
    // them nothing.
    // One that names another source leaves them at the one before.
    let left_behind = match held.map_or(CopyRelevance::Relevant, |held| CopyRelevance::of_update(held, &registration)) {
        CopyRelevance::Relevant => {
            owe::<RegistrationError>(&mut transaction, &ContextTarget::Live, OwingChange::RegistrationUpdated(id)).await?;
            Vec::new()
        }
        CopyRelevance::Moved => {
            owe::<RegistrationError>(&mut transaction, &ContextTarget::Live, OwingChange::RegistrationMoved(id)).await?;
            let copies = withdrawn_copies(&mut transaction, RegistrationSelection::One(id)).await?;
            copies.into_iter().map(|copy| copy.remote).collect()
        }
        CopyRelevance::Irrelevant => Vec::new(),
    };
    let revision = advance_and_commit::<RegistrationError>(transaction).await?;
    Ok(RegistrationMutation::Applied(WrittenRegistration {
        revision,
        registration,
        left_behind,
    }))
}

/// Record one distributed operation on the health members of Table 5.2.9-2.
pub(super) async fn record_forwarding_outcome(
    store: &PostgresRegistrationStore,
    id: &Identifier,
    outcome: ForwardingOutcome,
    at: DateTime<Utc>,
) -> Result<(), RegistrationError> {
    health_update(id, outcome, at)
        .to_query()
        .execute(&store.pool)
        .await
        .map_err(|error| persistence_error::<RegistrationError>(error))?;
    Ok(())
}
