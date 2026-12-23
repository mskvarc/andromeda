//! How a subscription leaves: its deletion, and the transition of an expired
//! one.
//!
//! A local entity subscription has a companion and copies at context sources
//! (clause 5.8.1.4), and it leaves together with them: its deletion deletes the
//! companion and owes each copy its own, and its expiry owes the withdrawal of
//! both. A context source registration
//! subscription has no copy, nor does a subscription of a Snapshot, and either
//! leaves in one statement.

use crate::{
    store_fault::persistence_error,
    subscription_forwarding::owed_changes::{OwingChange, owe},
    subscription_store::{
        mapper::stored_subscription_uri,
        projection::one_of,
        status_code::{status_is_not, stored_status},
        stored_kind::{StoredKind, of_kind},
    },
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::subscription::SubscriptionStatus;
use andromeda_postgresql_branch::table_of;
use andromeda_postgresql_pool::idle_checkout::begin_idle;
use andromeda_postgresql_schema::{subscription_forwarding::SubscriptionCompanions, subscriptions::Subscriptions};
use andromeda_postgresql_seaquery::{statement::Statement, transaction::TransactionStart};
use andromeda_subscription::error::SubscriptionError;
use chrono::{DateTime, Utc};
use sea_query::{DeleteStatement, Expr, ExprTrait, LockType, Query, SelectStatement, UpdateStatement};
use sqlx::PgPool;

/// The deletion of the subscription `id` of the family `kind`.
fn deletion_statement(target: &ContextTarget, id: &Identifier, kind: StoredKind) -> DeleteStatement {
    Query::delete()
        .from_table(table_of(target, Subscriptions::Table))
        .cond_where(one_of(id, kind))
        .to_owned()
}

/// The deletion of the companion of the local subscription of the surrogate key
/// `subscription`, a context source registration subscription that mirrors it.
fn companion_deletion_statement(target: &ContextTarget, subscription: i64) -> DeleteStatement {
    let companion = Query::select()
        .column(SubscriptionCompanions::CompanionSubscriptionKey)
        .from(SubscriptionCompanions::Table)
        .and_where(Expr::col(SubscriptionCompanions::LocalSubscriptionKey).eq(subscription))
        .to_owned();
    Query::delete()
        .from_table(table_of(target, Subscriptions::Table))
        .and_where(Expr::col((Subscriptions::Table, Subscriptions::SubscriptionKey)).in_subquery(companion))
        .to_owned()
}

/// The surrogate key of the subscription `id` of the family `kind`, its row
/// locked as its deletion locks it, so a copy being recorded for it waits and
/// then finds no subscription.
fn hold_for_deletion_statement(target: &ContextTarget, id: &Identifier, kind: StoredKind) -> SelectStatement {
    Query::select()
        .column((Subscriptions::Table, Subscriptions::SubscriptionKey))
        .from(table_of(target, Subscriptions::Table))
        .cond_where(one_of(id, kind))
        .lock(LockType::Update)
        .to_owned()
}

/// The transition to expired of every subscription of the family `kind` due at
/// or before `cutoff`, returning the identifier and the surrogate key of each.
fn expiry_statement(target: &ContextTarget, cutoff: DateTime<Utc>, kind: StoredKind) -> UpdateStatement {
    Query::update()
        .table(table_of(target, Subscriptions::Table))
        .value(Subscriptions::Status, stored_status(SubscriptionStatus::Expired).code())
        .value(Subscriptions::ModifiedAt, Expr::val(cutoff))
        .and_where(status_is_not(SubscriptionStatus::Expired))
        .and_where(Expr::col((Subscriptions::Table, Subscriptions::ExpiresAt)).is_not_null())
        .and_where(Expr::col((Subscriptions::Table, Subscriptions::ExpiresAt)).lte(cutoff))
        .and_where(of_kind(kind))
        .returning(Query::returning().columns([Subscriptions::Id, Subscriptions::SubscriptionKey]))
        .to_owned()
}

/// Delete the subscription `id` of the family `kind`, answering how many rows
/// went.
///
/// # Errors
///
/// Returns the persistence failure of a statement that fails.
pub(super) async fn delete(pool: &PgPool, target: &ContextTarget, id: &Identifier, kind: StoredKind) -> Result<u64, SubscriptionError> {
    let deletion = deletion_statement(target, id, kind);
    match (kind, target) {
        (StoredKind::Entity, ContextTarget::Live) => {}
        (StoredKind::Entity, ContextTarget::Snapshot(_)) | (StoredKind::Csource, ContextTarget::Live | ContextTarget::Snapshot(_)) => {
            let deleted = deletion
                .to_query()
                .execute(pool)
                .await
                .map_err(|error| persistence_error::<SubscriptionError>(error))?;
            return Ok(deleted.rows_affected());
        }
    }
    let mut transaction = begin_idle(pool, &TransactionStart::default())
        .await
        .map_err(|error| persistence_error::<SubscriptionError>(error))?;
    let held: Option<(i64,)> = hold_for_deletion_statement(target, id, kind)
        .to_query_as()
        .fetch_optional(&mut *transaction)
        .await
        .map_err(|error| persistence_error::<SubscriptionError>(error))?;
    let Some((key,)) = held else {
        transaction.rollback().await.map_err(|error| persistence_error::<SubscriptionError>(error))?;
        return Ok(0);
    };
    owe::<SubscriptionError>(&mut transaction, target, OwingChange::SubscriptionDeleted(key)).await?;
    companion_deletion_statement(target, key)
        .to_query()
        .execute(&mut *transaction)
        .await
        .map_err(|error| persistence_error::<SubscriptionError>(error))?;
    let deleted = deletion
        .to_query()
        .execute(&mut *transaction)
        .await
        .map_err(|error| persistence_error::<SubscriptionError>(error))?;
    transaction.commit().await.map_err(|error| persistence_error::<SubscriptionError>(error))?;
    Ok(deleted.rows_affected())
}

/// Expire every subscription of the family `kind` due at or before `cutoff`,
/// answering the identifier of each.
///
/// # Errors
///
/// Returns the persistence failure of a statement that fails, or of an
/// identifier that does not read back.
pub(super) async fn expire_due(pool: &PgPool, target: &ContextTarget, cutoff: DateTime<Utc>, kind: StoredKind) -> Result<Vec<Identifier>, SubscriptionError> {
    let mut transaction = begin_idle(pool, &TransactionStart::default())
        .await
        .map_err(|error| persistence_error::<SubscriptionError>(error))?;
    let expired: Vec<(String, i64)> = expiry_statement(target, cutoff, kind)
        .to_query_as()
        .fetch_all(&mut *transaction)
        .await
        .map_err(|error| persistence_error::<SubscriptionError>(error))?;
    match kind {
        StoredKind::Entity => {
            let keys: Vec<i64> = expired.iter().map(|(_, key)| *key).collect();
            owe::<SubscriptionError>(&mut transaction, target, OwingChange::SubscriptionsExpired(&keys)).await?;
        }
        StoredKind::Csource => {}
    }
    transaction.commit().await.map_err(|error| persistence_error::<SubscriptionError>(error))?;
    expired
        .iter()
        .map(|(id, _)| stored_subscription_uri(id).map_err(|error| persistence_error::<SubscriptionError>(error)))
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::subscription_store::{
        departure::{companion_deletion_statement, expiry_statement, hold_for_deletion_statement},
        stored_kind::StoredKind,
    };
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use chrono::DateTime;

    /// The deletion of a subscription and the recording of a copy of it take
    /// the row in turn, so no copy is recorded between the debts and the
    /// deletion.
    #[test]
    fn a_deletion_holds_the_subscription_before_it_owes_its_copies_theirs() {
        assert_statement_snapshot!(
            "subscription-departure-a-deletion-holds-the-subscription-before-it-owes-its-copies-theirs",
            hold_for_deletion_statement(
                &ContextTarget::Live,
                &"urn:ngsi-ld:Subscription:local".parse().expect("a URI"),
                StoredKind::Entity
            )
        );
    }

    #[test]
    fn the_companion_goes_with_the_subscription_it_mirrors() {
        assert_statement_snapshot!(
            "subscription-departure-the-companion-goes-with-the-subscription-it-mirrors",
            companion_deletion_statement(&ContextTarget::Live, 7)
        );
    }

    #[test]
    fn an_expiry_answers_the_keys_its_withdrawals_are_owed_under() {
        let cutoff = DateTime::from_timestamp(1_767_225_600, 0).expect("an instant");
        assert_statement_snapshot!(
            "subscription-departure-an-expiry-answers-the-keys-its-withdrawals-are-owed-under",
            expiry_statement(&ContextTarget::Live, cutoff, StoredKind::Entity)
        );
    }
}
