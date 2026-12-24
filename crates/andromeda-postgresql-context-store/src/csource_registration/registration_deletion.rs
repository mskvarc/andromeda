//! Deleting registrations: one by its identifier, and every one an expiry sweep
//! finds due.
//!
//! A deletion holds its registration's row with the lock its `DELETE` takes,
//! in a statement of its own, and reads the registration in the next one, so
//! it reads the registration as the update or deletion before it left it. It
//! then owes each copy the registration's context source may hold its deletion,
//! reads every copy owed one there, and removes the information rows and the
//! registration row, with which the records of the copies go, all in one
//! transaction, returning what it removed. So each copy stays named until its
//! route is forgotten, whether or not anybody asks the source for its deletion. A
//! copy under an identifier its source assigned is named by what the deletion
//! returns alone, since no other source may ever be asked about it.
//!
//! A copy recorded before the lock is among the copies it owes. Recording one
//! locks the registration's row against a change, so a copy recorded meanwhile
//! waits for the deletion and then finds no registration. A sweep locks every
//! due registration before it reads them, in identifier order, so two sweeps
//! never wait on each other's rows.

use crate::{
    context_source_change_clock::advance_and_commit,
    csource_registration::{
        registration_hold::{HeldFor, hold},
        registration_read::{due_at, expired_select, registrations_on},
        registration_store::PostgresRegistrationStore,
    },
    store_fault::{persistence_error, undecodable},
    subscription_forwarding::{
        copy_identifiers::RegistrationSelection,
        owed_changes::{OwingChange, owe},
        withdrawal_statements::{forget_assigned_withdrawals_statement, withdrawn_at_statement},
    },
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_postgresql_schema::csr::{Csr, RegistrationInformation};
use andromeda_postgresql_seaquery::{literal::int_literal, statement::Statement, transaction::TransactionStart};
use andromeda_registration::{
    error::RegistrationError,
    store::{
        expired_deletion::ExpiredDeletion,
        mutation::RegistrationMutation,
        removed_registration::{DeletedRegistration, RemovedRegistration},
    },
};
use chrono::{DateTime, Utc};
use sea_query::{Condition, Expr as SeaExpr, ExprTrait, LockType, Order, Query, SelectStatement};
use sqlx::PgConnection;

/// A copy to delete, beside the registration it was held at.
struct HeldCopy {
    /// The registration whose context source may hold the copy.
    held_at: Identifier,
    /// The identifier the copy carries there.
    remote: Identifier,
}

/// Parse a stored identifier back into a URI.
fn uri(raw: &str) -> Result<Identifier, RegistrationError> {
    raw.parse::<Identifier>().map_err(|error| RegistrationError::from(undecodable(&error)))
}

/// Every copy owed its deletion at `registrations`, each of which the transaction
/// open on `connection` removes or has name another context source.
///
/// The deletion of one that carries an identifier its source assigned is owed no
/// more: the source the registration names next, once it is created again or as
/// updated, may hold a subscription of its own under it. This answer is the last
/// that names such a copy.
async fn last_copies_at(connection: &mut PgConnection, registrations: RegistrationSelection<'_>) -> Result<Vec<HeldCopy>, RegistrationError> {
    let assigned: Vec<(String, String)> = forget_assigned_withdrawals_statement(registrations)
        .to_query_as()
        .fetch_all(&mut *connection)
        .await
        .map_err(|error| persistence_error::<RegistrationError>(error))?;
    let owed: Vec<(String, String)> = withdrawn_at_statement(registrations)
        .to_query_as()
        .fetch_all(&mut *connection)
        .await
        .map_err(|error| persistence_error::<RegistrationError>(error))?;
    owed.iter()
        .chain(&assigned)
        .map(|(held_at, remote)| {
            Ok(HeldCopy {
                held_at: uri(held_at)?,
                remote: uri(remote)?,
            })
        })
        .collect()
}

/// The identifier of every copy left at the context source `registration` named
/// before the transaction open on `connection` had it name another.
pub(super) async fn copies_left_at(connection: &mut PgConnection, registration: &Identifier) -> Result<Vec<Identifier>, RegistrationError> {
    let copies = last_copies_at(connection, RegistrationSelection::One(registration)).await?;
    Ok(copies.into_iter().map(|copy| copy.remote).collect())
}

/// Owe every copy recorded at a registration `registrations` reads its deletion
/// in the transaction open on `connection`, and read every copy its source is to
/// be asked about.
async fn withdraw_copies(connection: &mut PgConnection, registrations: &SelectStatement) -> Result<Vec<HeldCopy>, RegistrationError> {
    owe::<RegistrationError>(connection, &ContextTarget::Live, OwingChange::RegistrationsDeleted(registrations)).await?;
    last_copies_at(connection, RegistrationSelection::Each(registrations)).await
}

/// The identifier of every registration `selected` selects.
fn identifiers_of(selected: Condition) -> SelectStatement {
    Query::select().column((Csr::Table, Csr::Id)).from(Csr::Table).cond_where(selected).to_owned()
}

/// Remove the information rows and then the registration rows `removed`
/// selects, in the transaction open on `connection`. The information rows go
/// first, so the removal holds whatever referential action the foreign key
/// carries. The records of the copies held at the context sources go with the
/// registration rows.
async fn remove_rows(connection: &mut PgConnection, removed: Condition) -> Result<(), RegistrationError> {
    Query::delete()
        .from_table(RegistrationInformation::Table)
        .and_where(SeaExpr::col(RegistrationInformation::RegistrationId).in_subquery(identifiers_of(removed.clone())))
        .to_owned()
        .to_query()
        .execute(&mut *connection)
        .await
        .map_err(|error| persistence_error::<RegistrationError>(error))?;
    Query::delete()
        .from_table(Csr::Table)
        .cond_where(removed)
        .to_owned()
        .to_query()
        .execute(&mut *connection)
        .await
        .map_err(|error| persistence_error::<RegistrationError>(error))?;
    Ok(())
}

/// Delete the unexpired registration `id`, its information rows and the
/// records of the copies held at its context source in one transaction,
/// returning the registration as the deletion held it, the copies its context
/// source may hold and the revision it drew. `Missing`, the transaction rolled
/// back, when no unexpired registration carries `id`.
pub(super) async fn delete(store: &PostgresRegistrationStore, id: &Identifier) -> Result<RegistrationMutation<DeletedRegistration>, RegistrationError> {
    let mut transaction = store
        .clock_writers
        .begin(&TransactionStart::default())
        .await
        .map_err(|error| persistence_error::<RegistrationError>(error))?;
    let Some(registration) = hold(&mut transaction, store.attribute_names.as_ref(), id, HeldFor::Deletion).await? else {
        transaction.rollback().await.map_err(|error| persistence_error::<RegistrationError>(error))?;
        return Ok(RegistrationMutation::Missing);
    };
    let removed = Condition::all().add(SeaExpr::col((Csr::Table, Csr::Id)).eq(id.as_str()));
    let forwarded = withdraw_copies(&mut transaction, &identifiers_of(removed.clone()))
        .await?
        .into_iter()
        .map(|held| held.remote)
        .collect();
    remove_rows(&mut transaction, removed).await?;
    let revision = advance_and_commit::<RegistrationError>(transaction).await?;
    Ok(RegistrationMutation::Applied(DeletedRegistration {
        revision,
        removed: RemovedRegistration { registration, forwarded },
    }))
}

/// The statement that locks every registration due at or before `cutoff`, in
/// identifier order, answering a row for each.
fn swept_hold_select(cutoff: DateTime<Utc>) -> SelectStatement {
    let mut select = Query::select();
    select
        .expr(int_literal(1))
        .from(Csr::Table)
        .cond_where(due_at(cutoff))
        .order_by((Csr::Table, Csr::Id), Order::Asc)
        .lock(LockType::Update);
    select
}

/// Delete every registration due at or before `cutoff`, its information rows
/// and the records of the copies held at its context source in one
/// transaction, returning each as the sweep held it with the copies its source
/// may hold, and the revision the sweep drew. `None` when none is due, the change clock
/// then left at its revision.
pub(super) async fn delete_expired(store: &PostgresRegistrationStore, cutoff: DateTime<Utc>) -> Result<Option<ExpiredDeletion>, RegistrationError> {
    let mut transaction = store
        .clock_writers
        .begin(&TransactionStart::default())
        .await
        .map_err(|error| persistence_error::<RegistrationError>(error))?;
    let held = swept_hold_select(cutoff)
        .to_query()
        .fetch_all(&mut *transaction)
        .await
        .map_err(|error| persistence_error::<RegistrationError>(error))?;
    // A sweep that finds nothing due neither deletes nor advances the clock,
    // so its transaction, which wrote nothing, ends in the rollback its drop
    // queues.
    if held.is_empty() {
        return Ok(None);
    }
    let rows = expired_select(cutoff)
        .to_query()
        .fetch_all(&mut *transaction)
        .await
        .map_err(|error| persistence_error::<RegistrationError>(error))?;
    let expired = registrations_on(&mut transaction, store.attribute_names.as_ref(), &rows).await?;
    let mut held_at_removed = withdraw_copies(&mut transaction, &identifiers_of(due_at(cutoff))).await?;
    remove_rows(&mut transaction, due_at(cutoff)).await?;
    let revision = advance_and_commit::<RegistrationError>(transaction).await?;
    let registrations = expired
        .into_iter()
        .map(|registration| {
            let forwarded = held_at_removed
                .extract_if(.., |held| held.held_at == registration.id)
                .map(|held| held.remote)
                .collect();
            RemovedRegistration { registration, forwarded }
        })
        .collect();
    Ok(Some(ExpiredDeletion { revision, registrations }))
}

#[cfg(test)]
mod tests {
    use crate::csource_registration::registration_deletion::swept_hold_select;
    use andromeda_ngsi_ld_lexicon::time::date_time::NgsiLdDateTime;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;

    /// The sweep locks every due registration row as a `DELETE` does, in
    /// identifier order, so two sweeps lock their common rows in the same
    /// order.
    #[test]
    fn the_sweep_locks_every_due_registration_row_in_identifier_order() {
        let cutoff = "2026-01-01T00:00:00Z".parse::<NgsiLdDateTime>().expect("valid instant").get();
        assert_statement_snapshot!(
            "registration-deletion-the-sweep-locks-every-due-registration-row-in-identifier-order",
            swept_hold_select(cutoff)
        );
    }
}
