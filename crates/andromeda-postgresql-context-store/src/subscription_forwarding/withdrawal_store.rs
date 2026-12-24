//! `WithdrawalLedger` implementation over `withdrawn_subscription_copies`.

use crate::{
    store_fault::persistence_error,
    subscription_forwarding::{
        claim_statements::settle_claim_statement,
        copy_identifiers::{CopySelection, RegistrationSelection, forget_copies_statement, forget_copy_statement, hold_copies_statement},
        repo::{SubscriptionForwardingRepository, committed, execute},
        stored_copy::{forwarded_copy, uri},
        withdrawal_statements::{
            await_arrival_statement,
            defer_withdrawal_statement,
            forget_orphan_statement,
            forget_withdrawal_statement,
            outstanding_deletion_statement,
            owe_claimed_statement,
            owe_withdrawal_statement,
            owe_withdrawals_statement,
            owed_withdrawal_statement,
            postpone_withdrawal_statement,
            suspend_withdrawal_statement,
            withdrawn_at_statement,
        },
    },
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_postgresql_pool::idle_checkout::read_idle;
use andromeda_postgresql_seaquery::statement::Statement;
use andromeda_subscription::forwarding_hook::ForwardedCopy;
use andromeda_subscription_forwarding::{
    error::SubscriptionForwardingError,
    withdrawal_ledger::{CopyAbsence, CopyArrival, SourceDeletions, WithdrawalLedger, WithdrawalStanding},
};
use futures::future::BoxFuture;

impl SubscriptionForwardingRepository {
    /// Take the copies `copies` names from the mappings and owe each its
    /// deletion, in one transaction, so a copy is always in one of the two.
    async fn withdraw(&self, copies: CopySelection<'_>) -> Result<Vec<ForwardedCopy>, SubscriptionForwardingError> {
        let mut transaction = self.begin().await?;
        // Held, so the identifier a source assigned meanwhile is in the record
        // before it is read, or its placement finds the record gone.
        execute(&mut transaction, &hold_copies_statement(copies)).await?;
        let withdrawn: Vec<(String, String)> = owe_withdrawals_statement(copies)
            .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?
            .to_query_as()
            .fetch_all(&mut *transaction)
            .await
            .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
        execute(&mut transaction, &forget_copies_statement(copies)).await?;
        committed(transaction).await?;
        withdrawn.iter().map(forwarded_copy).collect()
    }
}

impl WithdrawalLedger for SubscriptionForwardingRepository {
    fn withdraw_copy<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
        registration: &'life2 Identifier,
    ) -> BoxFuture<'async_trait, Result<Vec<ForwardedCopy>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move { self.withdraw(CopySelection::At(local, registration)).await })
    }

    fn withdraw_every_copy<'life0, 'life1, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<Vec<ForwardedCopy>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move { self.withdraw(CopySelection::OfSubscription(local)).await })
    }

    fn withdraw_claimed<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
        registration: &'life2 Identifier,
        claimed: &'life3 Identifier,
    ) -> BoxFuture<'async_trait, Result<Option<ForwardedCopy>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            // One transaction, so the copy is owed its deletion once nothing sends it
            // again, and never while something does.
            let mut transaction = self.begin().await?;
            // Held, so a notification that settles the claim is waited for or finds
            // it ended.
            execute(&mut transaction, &hold_copies_statement(CopySelection::At(local, registration))).await?;
            let withdrawn: Option<(String, String)> = owe_claimed_statement(local, registration, claimed)
                .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?
                .to_query_as()
                .fetch_optional(&mut *transaction)
                .await
                .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
            let Some(withdrawn) = withdrawn else {
                transaction
                    .rollback()
                    .await
                    .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
                return Ok(None);
            };
            execute(&mut transaction, &settle_claim_statement(local, registration)).await?;
            execute(&mut transaction, &forget_copy_statement(local, registration, claimed)).await?;
            committed(transaction).await?;
            forwarded_copy(&withdrawn).map(Some)
        })
    }

    fn owe_withdrawal<'life0, 'life1, 'async_trait>(
        &'life0 self,
        copy: &'life1 ForwardedCopy,
        arrival: CopyArrival,
    ) -> BoxFuture<'async_trait, Result<(), SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            self.run(&owe_withdrawal_statement(copy, arrival).map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?)
                .await
                .map(drop)
        })
    }

    fn withdrawn<'life0, 'life1, 'async_trait>(&'life0 self, remote: &'life1 Identifier) -> BoxFuture<'async_trait, Result<(), SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move { self.run(&forget_withdrawal_statement(remote)).await.map(drop) })
    }

    fn await_arrival<'life0, 'life1, 'async_trait>(
        &'life0 self,
        remote: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<CopyAbsence, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            Ok(match self.run(&await_arrival_statement(remote)).await? {
                0 => CopyAbsence::Final,
                _ => CopyAbsence::Open,
            })
        })
    }

    fn forget_orphan<'life0, 'life1, 'async_trait>(
        &'life0 self,
        remote: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<CopyAbsence, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            Ok(match self.run(&forget_orphan_statement(remote)).await? {
                0 => CopyAbsence::Open,
                _ => CopyAbsence::Final,
            })
        })
    }

    fn owed_at<'life0, 'life1, 'async_trait>(
        &'life0 self,
        registration: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<Vec<Identifier>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            let statement = &withdrawn_at_statement(RegistrationSelection::One(registration));
            let owed: Vec<(String, String)> = read_idle(self.pool(), |mut connection| async move {
                statement.to_query_as().fetch_all(&mut *connection).await
            })
            .await
            .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
            owed.iter().map(|(_, remote)| uri(remote)).collect()
        })
    }

    fn standing_of_withdrawal<'life0, 'life1, 'async_trait>(
        &'life0 self,
        copy: &'life1 ForwardedCopy,
    ) -> BoxFuture<'async_trait, Result<WithdrawalStanding, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            let statement = &owed_withdrawal_statement(copy);
            let owed = read_idle(self.pool(), |mut connection| async move {
                statement.to_query_scalar::<bool>().fetch_one(&mut *connection).await
            })
            .await
            .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
            Ok(if owed { WithdrawalStanding::Owed } else { WithdrawalStanding::Settled })
        })
    }

    fn defer_withdrawal<'life0, 'life1, 'async_trait>(
        &'life0 self,
        remote: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<(), SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move { self.run(&defer_withdrawal_statement(remote)).await.map(drop) })
    }

    fn postpone_withdrawal<'life0, 'life1, 'async_trait>(
        &'life0 self,
        remote: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<(), SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move { self.run(&postpone_withdrawal_statement(remote)).await.map(drop) })
    }

    fn suspend_withdrawal<'life0, 'life1, 'async_trait>(
        &'life0 self,
        remote: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<(), SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move { self.run(&suspend_withdrawal_statement(remote)).await.map(drop) })
    }

    fn deletions_at<'life0, 'life1, 'async_trait>(
        &'life0 self,
        registration: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<SourceDeletions, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            let statement = &outstanding_deletion_statement(registration);
            let outstanding = read_idle(self.pool(), |mut connection| async move {
                statement.to_query_scalar::<bool>().fetch_one(&mut *connection).await
            })
            .await
            .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
            Ok(if outstanding {
                SourceDeletions::Outstanding
            } else {
                SourceDeletions::Confirmed
            })
        })
    }
}
