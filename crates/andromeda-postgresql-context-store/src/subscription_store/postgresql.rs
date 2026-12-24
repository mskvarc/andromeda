//! The subscription store port implementations for both entity and
//! context-source subscriptions.
//!
//! The four ports and the `SubscriptionFields` type the records port takes belong
//! to the policy crate. The statements that create and replace a subscription's row
//! live in `entity_statements` and `csource_statements`, the delivery counters and
//! their statements in `delivery_state`, and the projection every read shares in
//! `projection`. This module owns the port implementations themselves.

use crate::{
    csource_subscription::repo::CsourceSubscriptionRepository,
    notification_delivery::branches::is_reaped_relation,
    store_fault::persistence_error,
    subscription::repo::SubscriptionRepository,
    subscription_forwarding::{
        companion_link::link_created_statement,
        owed_changes::{OwingChange, owe},
    },
    subscription_store::{
        csource_statements::{csource_create, csource_update},
        delivery_state::{outcome_statement, record_interval_tick_statement, state_insert},
        departure,
        entity_statements::{entity_create, entity_update},
        failure::create_error,
        interned_attributes::intern_attribute_lists,
        mapper::{row_from_pg, row_to_stored_subscription, rows_to_stored_subscriptions},
        periodic_due::{due_interval_select, interval_anchors_select},
        projection::{count_of_kind, listing_page, one_of, projected_select},
        slot_claim::{SlotClaimRow, SlotClaimStatement, slot_claim_statement},
        status_code::status_is,
        stored_kind::{StoredKind, of_kind},
        write_commit::{commit_csource_write, commit_entity_write},
    },
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_http_headers::via::Via;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::subscription::{Subscription, SubscriptionStatus};
use andromeda_ngsi_ld_query::page_window::PageWindow;
use andromeda_postgresql_branch::table_of;
use andromeda_postgresql_pool::{
    idle_checkout::{begin_idle, read_idle},
    pool_share::PoolShare,
};
use andromeda_postgresql_schema::subscriptions::Subscriptions;
use andromeda_postgresql_seaquery::{literal::int_literal, statement::Statement, transaction::TransactionStart};
use andromeda_subscription::{
    creation_origin::CreationOrigin,
    error::SubscriptionError,
    interval_schedule::{interval_duration, next_interval_due as next_interval_grid_due},
    notification_slot::{NotificationSlot, NotificationSlotGate, Suppression},
    notifying_since::NotifyingRestart,
    outcome_tally::OutcomeTally,
    store::{
        SubscriptionFields,
        interval_schedule::IntervalSchedule,
        notification_accounting::NotificationAccounting,
        subscription_lookup::SubscriptionLookup,
        subscription_records::SubscriptionRecords,
    },
    stored_subscription::StoredSubscription,
};
use sea_query::{Expr, Iden, Query};
use sqlx::Row;

/// Whether `error` is a statement against a Snapshot branch that was reaped
/// since the work that reached for it was claimed. The live branch is never
/// reaped, so a missing relation there stays a fault.
fn is_reaped_snapshot_branch(target: &ContextTarget, error: &sqlx::Error) -> bool {
    match target {
        ContextTarget::Snapshot(_) => is_reaped_relation(error),
        ContextTarget::Live => false,
    }
}

/// Generates the implementations of the four subscription store ports backed
/// by the `subscriptions` table and its `subscription_delivery_state` row,
/// their statements built through sea-query.
///
/// `writes` names the repository field a create or a replacement begins its
/// transaction on, and `begin` how it begins there, on an idle connection
/// whose `BEGIN` is the probe. A kind whose writes advance the context source
/// change clock begins them through the tenant's clock-writer share, every
/// other kind on the pool. `commit` ends the transaction of a write that found
/// its row, given the row's surrogate key.
macro_rules! impl_subscription_store {
    (
        $type:ty,
        kind: $kind:expr,
        writes: $writes:ident,
        begin: $begin:path,
        create: $create:path,
        update: $update:path,
        commit: $commit:path
    ) => {
        #[async_trait::async_trait]
        impl SubscriptionLookup for $type {
            async fn get(&self, target: &ContextTarget, id: &Identifier) -> Result<Option<StoredSubscription>, SubscriptionError> {
                let mut select = projected_select(target);
                select.cond_where(one_of(id, $kind));
                let select = &select;
                let pg_row = read_idle(&self.pool, |mut connection| async move {
                    select.to_query().fetch_optional(&mut *connection).await
                })
                .await
                .map_err(|error| persistence_error::<SubscriptionError>(error))?;
                match pg_row {
                    Some(pg) => {
                        let row = row_from_pg(&pg).map_err(|error| persistence_error::<SubscriptionError>(error))?;
                        Ok(Some(row_to_stored_subscription(row)))
                    }
                    None => Ok(None),
                }
            }

            async fn list_active(&self, target: &ContextTarget) -> Result<Vec<StoredSubscription>, SubscriptionError> {
                let mut select = projected_select(target);
                select.and_where(status_is(SubscriptionStatus::Active)).and_where(of_kind($kind));
                let pg_rows = select
                    .to_query()
                    .fetch_all(&self.pool)
                    .await
                    .map_err(|error| persistence_error::<SubscriptionError>(error))?;
                rows_to_stored_subscriptions(&pg_rows).map_err(|error| persistence_error::<SubscriptionError>(error))
            }
        }

        #[async_trait::async_trait]
        impl SubscriptionRecords for $type {
            async fn list(&self, target: &ContextTarget, window: &PageWindow) -> Result<(Vec<Subscription>, i64), SubscriptionError> {
                let total = count_of_kind(&self.pool, target, $kind).await?;

                let (select, read_order) = listing_page($kind, target, window);
                let select = &select;
                let pg_rows = read_idle(
                    &self.pool,
                    |mut connection| async move { select.to_query().fetch_all(&mut *connection).await },
                )
                .await
                .map_err(|error| persistence_error::<SubscriptionError>(error))?;
                // A listing renders resources, so the surrogate key each row
                // carries is dropped rather than threaded into the response.
                let mut subscriptions: Vec<Subscription> = rows_to_stored_subscriptions(&pg_rows)
                    .map_err(|error| persistence_error::<SubscriptionError>(error))?
                    .into_iter()
                    .map(|stored| stored.subscription)
                    .collect();
                // Clause 5.5.9.1: a backward or from-end page was read descending
                // so a single index scan could serve it; present it ascending.
                read_order.present(&mut subscriptions);
                Ok((subscriptions, total))
            }

            async fn delete(&self, target: &ContextTarget, id: &Identifier) -> Result<u64, SubscriptionError> {
                departure::delete(&self.pool, target, id, $kind).await
            }

            async fn exists(&self, target: &ContextTarget, id: &Identifier) -> Result<bool, SubscriptionError> {
                let inner = Query::select()
                    .expr(int_literal(1))
                    .from(table_of(target, Subscriptions::Table))
                    .cond_where(one_of(id, $kind))
                    .to_owned();
                let statement = &Query::select().expr(Expr::exists(inner)).to_owned();
                let row: (bool,) = read_idle(&self.pool, |mut connection| async move {
                    statement.to_query_as().fetch_one(&mut *connection).await
                })
                .await
                .map_err(|error| persistence_error::<SubscriptionError>(error))?;
                Ok(row.0)
            }

            async fn expire_due(&self, target: &ContextTarget, cutoff: chrono::DateTime<chrono::Utc>) -> Result<Vec<Identifier>, SubscriptionError> {
                departure::expire_due(&self.pool, target, cutoff, $kind).await
            }

            /// The subscription row, its delivery-state row and the dictionary
            /// keys of its attribute lists land in one transaction, so a
            /// subscription never exists without the row its counters live on
            /// nor references a key that was rolled back.
            async fn create_subscription(
                &self,
                target: &ContextTarget,
                id: &Identifier,
                fields: &SubscriptionFields<'_>,
                status: SubscriptionStatus,
                origin: CreationOrigin<'_>,
            ) -> Result<(), SubscriptionError> {
                let mut transaction = $begin(&self.$writes, &TransactionStart::default())
                    .await
                    .map_err(|error| persistence_error::<SubscriptionError>(error))?;
                let interned = intern_attribute_lists(self.attribute_names.as_ref(), &mut transaction, fields).await?;
                let created = $create(target, id, fields, interned, status)?
                    .to_query()
                    .fetch_one(&mut *transaction)
                    .await
                    .map_err(|error| create_error(error, id))?;
                let subscription_key: i64 = created
                    .try_get("subscription_key")
                    .map_err(|error| persistence_error::<SubscriptionError>(error))?;
                state_insert(target, subscription_key)?
                    .to_query()
                    .execute(&mut *transaction)
                    .await
                    .map_err(|error| persistence_error::<SubscriptionError>(error))?;
                // The creation and what it owes commit together, so no moment leaves
                // a subscription without a companion that the database does not
                // name, nor a companion that nothing names.
                match ($kind, origin) {
                    (StoredKind::Entity, CreationOrigin::Requested(incoming_via)) => {
                        let created = OwingChange::SubscriptionCreated(subscription_key, incoming_via);
                        owe::<SubscriptionError>(&mut transaction, target, created).await?;
                    }
                    (StoredKind::Csource, CreationOrigin::Requested(_)) => {}
                    (StoredKind::Entity | StoredKind::Csource, CreationOrigin::Mirroring(local)) => {
                        let linked = link_created_statement(local, subscription_key)
                            .map_err(|error| persistence_error::<SubscriptionError>(error))?
                            .to_query()
                            .execute(&mut *transaction)
                            .await
                            .map_err(|error| persistence_error::<SubscriptionError>(error))?;
                        // The creation rolls back with the transaction.
                        if linked.rows_affected() == 0 {
                            return Err(SubscriptionError::not_found(local));
                        }
                    }
                }
                $commit(transaction, target, subscription_key).await?;
                tracing::info!("Created {} subscription: {}", $kind.code().label(), id);
                Ok(())
            }

            async fn update_subscription(
                &self,
                target: &ContextTarget,
                id: &Identifier,
                fields: &SubscriptionFields<'_>,
                status: SubscriptionStatus,
                restart: NotifyingRestart,
                incoming_via: Option<&Via>,
            ) -> Result<u64, SubscriptionError> {
                let mut transaction = $begin(&self.$writes, &TransactionStart::default())
                    .await
                    .map_err(|error| persistence_error::<SubscriptionError>(error))?;
                let interned = intern_attribute_lists(self.attribute_names.as_ref(), &mut transaction, fields).await?;
                let updated = $update(target, id, fields, interned, status, restart)?
                    .to_query()
                    .fetch_optional(&mut *transaction)
                    .await
                    .map_err(|error| persistence_error::<SubscriptionError>(error))?;
                // A missing subscription has nothing to commit, and the names
                // interned for it roll back with the transaction.
                let Some(updated) = updated else {
                    transaction
                        .rollback()
                        .await
                        .map_err(|error| persistence_error::<SubscriptionError>(error))?;
                    return Ok(0);
                };
                let subscription_key: i64 = updated
                    .try_get("subscription_key")
                    .map_err(|error| persistence_error::<SubscriptionError>(error))?;
                // The update and what it owes the copies commit together, so no
                // moment leaves a copy behind that the database does not name.
                match $kind {
                    StoredKind::Entity => {
                        let updated = OwingChange::SubscriptionUpdated(subscription_key, incoming_via);
                        owe::<SubscriptionError>(&mut transaction, target, updated).await?;
                    }
                    StoredKind::Csource => {}
                }
                $commit(transaction, target, subscription_key).await?;
                Ok(1)
            }
        }

        #[async_trait::async_trait]
        impl NotificationAccounting for $type {
            async fn claim_notification_slot(
                &self,
                target: &ContextTarget,
                id: &Identifier,
                gate: NotificationSlotGate,
            ) -> Result<NotificationSlot, SubscriptionError> {
                // Only an active subscription's state row answers, with
                // whether the gate admitted the claim, so no row is a
                // subscription no longer active. A Snapshot branch reaped since
                // the delivery was claimed takes its subscriptions with it, so
                // its slot is refused as for a subscription deleted meanwhile.
                let statement = slot_claim_statement(target, id, $kind, gate);
                let answer = match &statement {
                    SlotClaimStatement::Stamping(claim) => claim.to_query_as::<SlotClaimRow>().fetch_optional(&self.pool).await,
                    SlotClaimStatement::Checking(claim) => {
                        read_idle(&self.pool, |mut connection| async move {
                            claim.to_query_as::<SlotClaimRow>().fetch_optional(&mut *connection).await
                        })
                        .await
                    }
                };
                match answer {
                    Ok(Some(row)) => Ok(row.into_slot(&statement)),
                    Ok(None) => Ok(NotificationSlot::Suppressed(Suppression::Inactive)),
                    Err(error) if is_reaped_snapshot_branch(target, &error) => Ok(NotificationSlot::Suppressed(Suppression::Inactive)),
                    Err(error) => Err(persistence_error::<SubscriptionError>(error)),
                }
            }

            async fn record_outcomes(&self, target: &ContextTarget, id: &Identifier, tally: OutcomeTally) -> Result<(), SubscriptionError> {
                // A Snapshot branch reaped since the slot was claimed leaves no
                // subscription to record the outcome on, as a deleted one does.
                match outcome_statement(tally, target, id, $kind).to_query().execute(&self.pool).await {
                    Ok(_) => Ok(()),
                    Err(error) if is_reaped_snapshot_branch(target, &error) => Ok(()),
                    Err(error) => Err(persistence_error::<SubscriptionError>(error)),
                }
            }
        }

        #[async_trait::async_trait]
        impl IntervalSchedule for $type {
            async fn find_due_interval_subscriptions(
                &self,
                target: &ContextTarget,
                cutoff: chrono::DateTime<chrono::Utc>,
            ) -> Result<Vec<StoredSubscription>, SubscriptionError> {
                let pg_rows = due_interval_select($kind, target, cutoff)
                    .to_query()
                    .fetch_all(&self.pool)
                    .await
                    .map_err(|error| persistence_error::<SubscriptionError>(error))?;
                rows_to_stored_subscriptions(&pg_rows).map_err(|error| persistence_error::<SubscriptionError>(error))
            }

            async fn next_interval_due(
                &self,
                target: &ContextTarget,
                cutoff: chrono::DateTime<chrono::Utc>,
            ) -> Result<Option<chrono::DateTime<chrono::Utc>>, SubscriptionError> {
                let rows = interval_anchors_select($kind, target, cutoff)
                    .to_query()
                    .fetch_all(&self.pool)
                    .await
                    .map_err(|error| persistence_error::<SubscriptionError>(error))?;
                let mut earliest: Option<chrono::DateTime<chrono::Utc>> = None;
                for row in &rows {
                    let anchor: chrono::DateTime<chrono::Utc> = row.try_get("anchor").map_err(|error| persistence_error::<SubscriptionError>(error))?;
                    let interval_seconds: f64 = row
                        .try_get(Subscriptions::TimeInterval.unquoted())
                        .map_err(|error| persistence_error::<SubscriptionError>(error))?;
                    // A stored interval that no longer describes a valid grid is
                    // skipped rather than scheduling an impossible wake.
                    let Some(interval) = interval_duration(interval_seconds) else {
                        continue;
                    };
                    let Some(due) = next_interval_grid_due(anchor, interval, cutoff) else {
                        continue;
                    };
                    earliest = Some(earliest.map_or(due, |current| if due < current { due } else { current }));
                }
                Ok(earliest)
            }

            async fn record_interval_tick(
                &self,
                target: &ContextTarget,
                id: &Identifier,
                cutoff: chrono::DateTime<chrono::Utc>,
            ) -> Result<(), SubscriptionError> {
                record_interval_tick_statement(target, id, $kind, cutoff)
                    .to_query()
                    .execute(&self.pool)
                    .await
                    .map_err(|error| persistence_error::<SubscriptionError>(error))?;
                Ok(())
            }
        }
    };
}

impl_subscription_store!(
    SubscriptionRepository,
    kind: StoredKind::Entity,
    writes: pool,
    begin: begin_idle,
    create: entity_create,
    update: entity_update,
    commit: commit_entity_write
);

impl_subscription_store!(
    CsourceSubscriptionRepository,
    kind: StoredKind::Csource,
    writes: clock_writers,
    begin: PoolShare::begin,
    create: csource_create,
    update: csource_update,
    commit: commit_csource_write
);

#[cfg(test)]
mod tests {
    use crate::{
        csource_subscription::repo::CsourceSubscriptionRepository,
        subscription::repo::SubscriptionRepository,
        subscription_store::postgresql::is_reaped_snapshot_branch,
    };
    use andromeda_context_space::{context_target::ContextTarget, snapshot_key::SnapshotKey, snapshot_target::SnapshotTarget};
    use andromeda_postgresql_pool::fake_database_error::FakeDatabaseError;
    use andromeda_subscription::store::{
        interval_schedule::IntervalSchedule,
        notification_accounting::NotificationAccounting,
        subscription_lookup::SubscriptionLookup,
        subscription_records::SubscriptionRecords,
    };

    fn snapshot_branch() -> ContextTarget {
        ContextTarget::Snapshot(SnapshotTarget::published(
            SnapshotKey::try_from(7_i64).expect("a positive key"),
            "urn:ngsi-ld:Snapshot:reaped".parse().expect("a valid URI"),
        ))
    }

    /// A Snapshot branch reaped since its delivery was claimed answers with a
    /// missing schema or relation, which reads as its subscription being gone.
    #[test]
    fn a_missing_schema_or_relation_of_a_snapshot_branch_is_a_reaped_branch() {
        for state in ["3F000", "42P01"] {
            assert!(
                is_reaped_snapshot_branch(&snapshot_branch(), &FakeDatabaseError::new("gone", state).into_sqlx()),
                "{state}"
            );
        }
        assert!(!is_reaped_snapshot_branch(
            &snapshot_branch(),
            &FakeDatabaseError::new("deadlock", "40P01").into_sqlx()
        ));
    }

    /// The live branch is never reaped, so a missing relation there stays a
    /// fault rather than a subscription quietly treated as gone.
    #[test]
    fn a_missing_relation_of_the_live_branch_is_not_a_reaped_branch() {
        assert!(!is_reaped_snapshot_branch(
            &ContextTarget::Live,
            &FakeDatabaseError::new("gone", "42P01").into_sqlx()
        ));
    }

    fn assert_subscription_store<T: SubscriptionLookup + SubscriptionRecords + NotificationAccounting + IntervalSchedule>() {}

    #[test]
    fn entity_subscription_repository_implements_every_policy_port_directly() {
        assert_subscription_store::<SubscriptionRepository>();
    }

    #[test]
    fn csource_subscription_repository_implements_every_policy_port_directly() {
        assert_subscription_store::<CsourceSubscriptionRepository>();
    }
}
