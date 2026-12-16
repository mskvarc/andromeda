//! Deleting registrations: one by its identifier, and every one an expiry sweep
//! finds due.
//!
//! A deletion holds its registration's row with the lock its `DELETE` takes,
//! in a statement of its own, and reads the registration in the next one, so
//! it reads the registration as the update or deletion before it left it. It
//! then forgets the copies held at the registration's context source and
//! removes the information rows and the registration row, all in one
//! transaction, returning what it removed. A copy recorded before the lock is
//! among the copies it forgets. Recording one takes a lock on the
//! registration's row for the reference, so a copy recorded meanwhile waits
//! for the deletion and then finds no registration. A sweep locks every due
//! registration before it reads them, in identifier order, so two sweeps never
//! wait on each other's rows.

use crate::{
    context_source_change_clock::advance_and_commit,
    csource_registration::{
        registration_hold::{HeldFor, hold},
        registration_read::{due_at, expired_select, registrations_on},
        registration_store::PostgresRegistrationStore,
    },
    store_fault::{persistence_error, undecodable},
    subscription_forwarding::statements::{forget_copies_at_any_statement, forget_copies_at_statement},
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_postgresql_schema::csr::{Csr, RegistrationInformation};
use andromeda_postgresql_seaquery::{literal::int_literal, statement::Statement, transaction::TransactionStart};
use andromeda_registration::{
    error::RegistrationError,
    store::{
        expired_deletion::ExpiredDeletion,
        mutation::RegistrationMutation,
        removed_registration::{DeletedRegistration, ForwardedSubscriptionCopy, RemovedRegistration},
    },
};
use chrono::{DateTime, Utc};
use sea_query::{Condition, DeleteStatement, Expr as SeaExpr, ExprTrait, LockType, Order, Query, SelectStatement};
use sqlx::PgConnection;

/// A copy forgotten with a registration, beside the registration it was held
/// at.
struct ForgottenCopy {
    /// The registration whose context source holds the copy.
    held_at: Identifier,
    /// The copy.
    copy: ForwardedSubscriptionCopy,
}

/// Parse a stored identifier back into a URI.
fn uri(raw: &str) -> Result<Identifier, RegistrationError> {
    raw.parse::<Identifier>().map_err(|error| RegistrationError::from(undecodable(&error)))
}

/// The copies `forget` forgets in the transaction open on `connection`.
async fn forget_copies(connection: &mut PgConnection, forget: &DeleteStatement) -> Result<Vec<ForgottenCopy>, RegistrationError> {
    let rows: Vec<(String, String, String)> = forget
        .to_query_as()
        .fetch_all(&mut *connection)
        .await
        .map_err(|error| persistence_error::<RegistrationError>(error))?;
    rows.iter()
        .map(|(held_at, local_subscription, remote_subscription)| {
            Ok(ForgottenCopy {
                held_at: uri(held_at)?,
                copy: ForwardedSubscriptionCopy {
                    local_subscription: uri(local_subscription)?,
                    remote_subscription: uri(remote_subscription)?,
                },
            })
        })
        .collect()
}

/// Remove the information rows and then the registration rows `removed`
/// selects, in the transaction open on `connection`. The information rows go
/// first, so the removal holds whatever referential action the foreign key
/// carries.
async fn remove_rows(connection: &mut PgConnection, removed: Condition) -> Result<(), RegistrationError> {
    let removed_ids = Query::select()
        .column((Csr::Table, Csr::Id))
        .from(Csr::Table)
        .cond_where(removed.clone())
        .to_owned();
    Query::delete()
        .from_table(RegistrationInformation::Table)
        .and_where(SeaExpr::col(RegistrationInformation::RegistrationId).in_subquery(removed_ids))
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
/// returning the registration as the deletion held it, the copies it forgot
/// and the revision it drew. `Missing`, the transaction rolled back, when no
/// unexpired registration carries `id`.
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
    let forwarded = forget_copies(&mut transaction, &forget_copies_at_statement(id))
        .await?
        .into_iter()
        .map(|forgotten| forgotten.copy)
        .collect();
    remove_rows(&mut transaction, Condition::all().add(SeaExpr::col((Csr::Table, Csr::Id)).eq(id.as_str()))).await?;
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
/// transaction, returning each as the sweep held it with the copies it forgot,
/// and the revision the sweep drew. `None` when none is due, the change clock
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
    let due_ids = Query::select()
        .column((Csr::Table, Csr::Id))
        .from(Csr::Table)
        .cond_where(due_at(cutoff))
        .to_owned();
    let mut forgotten = forget_copies(&mut transaction, &forget_copies_at_any_statement(due_ids)).await?;
    remove_rows(&mut transaction, due_at(cutoff)).await?;
    let revision = advance_and_commit::<RegistrationError>(transaction).await?;
    let registrations = expired
        .into_iter()
        .map(|registration| {
            let forwarded = forgotten
                .extract_if(.., |forgotten| forgotten.held_at == registration.id)
                .map(|forgotten| forgotten.copy)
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
