//! `SubscriptionForwardingStore` implementation over the two mapping tables
//! and the claims of the copies their source has not confirmed.

use crate::{
    store_fault::persistence_error,
    subscription_forwarding::{
        claim_statements::{claim_replacement_statement, lease_claim_statement, settle_claim_statement, settle_claimed_debt_statement},
        companion_link::{CompanionRow, companion_of_statement, companion_state, link_companion_statement, local_of_companion_statement, owe_linked_statement},
        comparison_statements::is_reconsidered_statement,
        copy_identifiers::{CopySelection, identifiers_statement},
        redirect_statements::copy_updated_statement,
        repo::{SubscriptionForwardingRepository, committed, execute},
        statements::{
            copy_at_statement,
            notifying_copy_statement,
            notifying_replacement_statement,
            record_absent_copy_statement,
            settle_copy_statement,
            standing_statement,
        },
        stored_copy::{CopyRow, forwarded_copy, recorded_copy, uri},
        withdrawal_statements::owe_replaced_statement,
    },
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_postgresql_pool::idle_checkout::read_idle;
use andromeda_postgresql_seaquery::statement::Statement;
use andromeda_subscription::{error::SubscriptionError, forwarding_hook::ForwardedCopy};
use andromeda_subscription_forwarding::{
    error::SubscriptionForwardingError,
    forwarded_claim::{ForwardedClaim, HeldCopy, PlacementRecord, SettledPlacement},
    mapping::{CompanionState, NotifyingCopy, NotifyingRecord, RecordedCopy, RegistrationWrite, SubscriptionForwardingStore},
    redirect_ledger::{CopyStanding, DebtKey},
};
use chrono::{DateTime, Utc};
use futures::future::BoxFuture;
use sea_query::SelectStatement;
use std::time::Duration;

impl SubscriptionForwardingRepository {
    /// The copy `named` routes a notification to, if there is one.
    async fn routed(&self, named: &SelectStatement) -> Result<Option<NotifyingCopy>, SubscriptionForwardingError> {
        let row: Option<(String, String, bool)> = read_idle(self.pool(), |mut connection| async move {
            named.to_query_as().fetch_optional(&mut *connection).await
        })
        .await
        .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
        row.map(|(local, registration, is_claimed)| {
            Ok(NotifyingCopy {
                local: uri(&local)?,
                sender: uri(&registration)?,
                record: if is_claimed { NotifyingRecord::Claimed } else { NotifyingRecord::Settled },
            })
        })
        .transpose()
    }
}

/// Whether a statement that writes one row at most claimed it.
const fn claim(rows: u64) -> ForwardedClaim {
    match rows {
        0 => ForwardedClaim::Declined,
        _ => ForwardedClaim::Claimed,
    }
}

impl SubscriptionForwardingStore for SubscriptionForwardingRepository {
    fn link_companion<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
        companion: &'life2 Identifier,
    ) -> BoxFuture<'async_trait, Result<Option<DebtKey>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            // One transaction, so a companion is never linked without a debt that
            // has the copies it calls for placed.
            let mut transaction = self.begin().await?;
            if execute(&mut transaction, &link_companion_statement(local, companion)?).await? == 0 {
                return Err(SubscriptionError::not_found(local).into());
            }
            let debt: Option<(i64,)> = owe_linked_statement(local)?
                .to_query_as()
                .fetch_optional(&mut *transaction)
                .await
                .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
            committed(transaction).await?;
            Ok(debt.map(|(debt,)| DebtKey::from(debt)))
        })
    }

    fn companion_of<'life0, 'life1, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<Option<CompanionState>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            let statement = &companion_of_statement(local);
            let row: Option<CompanionRow> = read_idle(self.pool(), |mut connection| async move {
                statement.to_query_as().fetch_optional(&mut *connection).await
            })
            .await
            .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
            row.map(companion_state).transpose()
        })
    }

    fn local_of_companion<'life0, 'life1, 'async_trait>(
        &'life0 self,
        companion: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<Option<Identifier>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            let statement = &local_of_companion_statement(companion);
            let row: Option<(String,)> = read_idle(self.pool(), |mut connection| async move {
                statement.to_query_as().fetch_optional(&mut *connection).await
            })
            .await
            .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
            row.map(|(local,)| uri(&local)).transpose()
        })
    }

    fn forwarded_of<'life0, 'life1, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<Vec<ForwardedCopy>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            let statement = &identifiers_statement(CopySelection::OfSubscription(local));
            let rows: Vec<(String, String, Option<DateTime<Utc>>)> = read_idle(self.pool(), |mut connection| async move {
                statement.to_query_as().fetch_all(&mut *connection).await
            })
            .await
            .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
            rows.into_iter()
                .map(|(registration, remote, _)| forwarded_copy(&(registration, remote)))
                .collect()
        })
    }

    fn copy_at<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
        registration: &'life2 Identifier,
    ) -> BoxFuture<'async_trait, Result<Option<RecordedCopy>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            let statement = &copy_at_statement(local, registration);
            let row: Option<CopyRow> = read_idle(self.pool(), |mut connection| async move {
                statement.to_query_as().fetch_optional(&mut *connection).await
            })
            .await
            .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
            row.map(recorded_copy).transpose()
        })
    }

    fn last_write_of<'life0, 'life1, 'async_trait>(
        &'life0 self,
        registration: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<RegistrationWrite, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            let statement = &is_reconsidered_statement(registration);
            let is_reconsidered: bool = read_idle(self.pool(), |mut connection| async move {
                statement.to_query_scalar().fetch_one(&mut *connection).await
            })
            .await
            .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
            Ok(if is_reconsidered {
                RegistrationWrite::Reconsidered
            } else {
                RegistrationWrite::Renewed
            })
        })
    }

    fn notifying_copy<'life0, 'life1, 'async_trait>(
        &'life0 self,
        remote_subscription: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<Option<NotifyingCopy>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            match self.routed(&notifying_copy_statement(remote_subscription)).await? {
                Some(copy) => Ok(Some(copy)),
                None => self.routed(&notifying_replacement_statement(remote_subscription)).await,
            }
        })
    }

    fn standing_of<'life0, 'life1, 'async_trait>(
        &'life0 self,
        remote_subscription: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<Option<CopyStanding>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            let statement = &standing_statement(remote_subscription);
            let row: Option<(Option<i64>, bool)> = read_idle(self.pool(), |mut connection| async move {
                statement.to_query_as().fetch_optional(&mut *connection).await
            })
            .await
            .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
            Ok(row.map(|standing| match standing {
                (None, false) => CopyStanding::UpToDate,
                (Some(_), _) | (None, true) => CopyStanding::Outdated,
            }))
        })
    }

    fn claim_forwarded<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
        registration: &'life2 Identifier,
        remote: &'life3 Identifier,
        lease: Duration,
    ) -> BoxFuture<'async_trait, Result<ForwardedClaim, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            // One transaction, so a copy is never recorded without the claim that
            // tells a placement under way from one that has settled.
            let mut transaction = self.begin().await?;
            let recorded = claim(execute(&mut transaction, &record_absent_copy_statement(local, registration, remote)?).await?);
            match recorded {
                ForwardedClaim::Claimed => {
                    execute(&mut transaction, &lease_claim_statement(local, registration, lease)?).await?;
                }
                ForwardedClaim::Declined => {}
            }
            committed(transaction).await?;
            Ok(recorded)
        })
    }

    fn claim_replacement<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
        registration: &'life2 Identifier,
        replacement: &'life3 Identifier,
        debt: DebtKey,
        lease: Duration,
    ) -> BoxFuture<'async_trait, Result<ForwardedClaim, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            let mut transaction = self.begin().await?;
            let claimed = claim(execute(&mut transaction, &claim_replacement_statement(local, registration, replacement, debt, lease)?).await?);
            committed(transaction).await?;
            Ok(claimed)
        })
    }

    fn settle_forwarded<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
        registration: &'life2 Identifier,
        settled: &'life3 SettledPlacement,
    ) -> BoxFuture<'async_trait, Result<PlacementRecord, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            let SettledPlacement { claimed, assigned, held } = settled;
            let members = match held {
                HeldCopy::AsSent { members, .. } => Some(*members),
                HeldCopy::EarlierSend => None,
            };
            // One transaction, so a source holds one copy the mappings name and at
            // most one owed its deletion, whatever moment the broker stops at.
            let mut transaction = self.begin().await?;
            let replaced = owe_replaced_statement(local, registration, claimed).map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
            execute(&mut transaction, &replaced).await?;
            let recorded = execute(&mut transaction, &settle_copy_statement(local, registration, claimed, assigned, members)).await?;
            if recorded == 0 {
                transaction
                    .rollback()
                    .await
                    .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
                return Ok(PlacementRecord::Gone);
            }
            match held {
                HeldCopy::AsSent { settles: Some(debt), .. } => {
                    execute(&mut transaction, &copy_updated_statement(local, registration, *debt)).await?;
                }
                HeldCopy::AsSent { settles: None, .. } => {}
                HeldCopy::EarlierSend => {
                    execute(&mut transaction, &settle_claimed_debt_statement(local, registration)).await?;
                }
            }
            execute(&mut transaction, &settle_claim_statement(local, registration)).await?;
            committed(transaction).await?;
            Ok(PlacementRecord::Settled)
        })
    }
}
