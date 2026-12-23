//! `RedirectLedger` implementation over `subscription_placement_terms`,
//! `subscription_companion_redirects`, `forwarded_subscription_redirects` and
//! the claims whose lease has run out.

use crate::{
    store_fault::persistence_error,
    subscription_forwarding::{
        claim_statements::{postpone_claim_statement, stale_claims_statement},
        redirect_statements::{
            CompanionChange,
            CopyChange,
            companion_updated_statement,
            copy_updated_statement,
            overdue_companions_statement,
            overdue_copies_statement,
            owe_companions_statement,
            owe_copies_statement,
            postpone_companion_statement,
            postpone_copy_statement,
            suspend_copy_statement,
        },
        repo::{SubscriptionForwardingRepository, committed, execute},
        statements::hold_members_statement,
        stored_copy::uri,
        terms_statements::{adopted_terms_statement, is_split_by_default, record_terms_statement},
    },
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_postgresql_seaquery::{clock::now, statement::Statement};
use andromeda_subscription_forwarding::{
    copy_members::CopyMember,
    error::SubscriptionForwardingError,
    placement_terms::PlacementTerms,
    redirect_ledger::{DebtKey, OwedCopy, RedirectLedger, RedirectTarget},
};
use enumset::EnumSet;
use futures::future::BoxFuture;

impl RedirectLedger for SubscriptionForwardingRepository {
    fn adopt_terms<'life0, 'life1, 'async_trait>(
        &'life0 self,
        terms: &'life1 PlacementTerms,
    ) -> BoxFuture<'async_trait, Result<(), SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            // One transaction, so terms are never recorded without the companions and
            // copies placed before them owing an update.
            let mut transaction = self.begin().await?;
            let adopted: Option<(bool, String)> = adopted_terms_statement()
                .to_query_as()
                .fetch_optional(&mut *transaction)
                .await
                .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
            let change = match adopted {
                Some((split_by_default, receiver)) if receiver == terms.receiver.url().as_str() => {
                    if split_by_default == is_split_by_default(terms) {
                        return Ok(());
                    }
                    CopyChange::SplitDefault
                }
                Some(_) | None => {
                    let companions =
                        owe_companions_statement(CompanionChange::Receiver, now()).map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
                    execute(&mut transaction, &companions).await?;
                    CopyChange::Receiver
                }
            };
            let copies = owe_copies_statement(change, now()).map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
            execute(&mut transaction, &copies).await?;
            execute(&mut transaction, &record_terms_statement(terms)?).await?;
            committed(transaction).await
        })
    }

    fn overdue_companions<'life0, 'async_trait>(&'life0 self, limit: u32) -> BoxFuture<'async_trait, Result<Vec<Identifier>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            let companions: Vec<(String,)> = overdue_companions_statement(limit)
                .to_query_as()
                .fetch_all(self.pool())
                .await
                .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
            companions.iter().map(|(local,)| uri(local)).collect()
        })
    }

    fn overdue_copies<'life0, 'async_trait>(&'life0 self, limit: u32) -> BoxFuture<'async_trait, Result<Vec<OwedCopy>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            let claimed: Vec<(String, String)> = stale_claims_statement(limit)
                .to_query_as()
                .fetch_all(self.pool())
                .await
                .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
            let mut copies: Vec<(String, String)> = overdue_copies_statement(limit)
                .to_query_as()
                .fetch_all(self.pool())
                .await
                .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
            // The step a claim calls for sends what the copy is owed as well.
            copies.retain(|copy| !claimed.contains(copy));
            claimed
                .iter()
                .chain(&copies)
                .map(|(local, registration)| {
                    Ok(OwedCopy {
                        local: uri(local)?,
                        registration: uri(registration)?,
                    })
                })
                .collect()
        })
    }

    fn companion_updated<'life0, 'life1, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
        debt: DebtKey,
    ) -> BoxFuture<'async_trait, Result<(), SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move { self.run(&companion_updated_statement(local, debt)).await })
    }

    fn record_held<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
        registration: &'life2 Identifier,
        members: EnumSet<CopyMember>,
    ) -> BoxFuture<'async_trait, Result<(), SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move { self.run(&hold_members_statement(local, registration, members)).await })
    }

    fn copy_updated<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
        registration: &'life2 Identifier,
        debt: DebtKey,
        members: EnumSet<CopyMember>,
    ) -> BoxFuture<'async_trait, Result<(), SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            // One transaction, so a copy never owes nothing while its record names
            // members the update deleted, or lacks some it set.
            let mut transaction = self.begin().await?;
            execute(&mut transaction, &hold_members_statement(local, registration, members)).await?;
            execute(&mut transaction, &copy_updated_statement(local, registration, debt)).await?;
            committed(transaction).await
        })
    }

    fn postpone<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
        target: &'life2 RedirectTarget,
    ) -> BoxFuture<'async_trait, Result<(), SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            match target {
                RedirectTarget::Companion => self.run(&postpone_companion_statement(local)).await,
                RedirectTarget::CopyAt(registration) => {
                    // One transaction, so the two rows of one copy are never due at
                    // different attempts.
                    let mut transaction = self.begin().await?;
                    execute(&mut transaction, &postpone_claim_statement(local, registration)).await?;
                    execute(&mut transaction, &postpone_copy_statement(local, registration)).await?;
                    committed(transaction).await
                }
            }
        })
    }

    fn suspend<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
        registration: &'life2 Identifier,
        debt: DebtKey,
    ) -> BoxFuture<'async_trait, Result<(), SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move { self.run(&suspend_copy_statement(local, registration, debt)).await })
    }
}
