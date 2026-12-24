//! `RedirectLedger` implementation over `subscription_placement_terms`,
//! `subscription_companion_redirects` and `forwarded_subscription_redirects`.

use crate::{
    store_fault::persistence_error,
    subscription_forwarding::{
        claim_statements::{postpone_claim_statement, postpone_refused_claim_statement},
        redirect_statements::{
            CompanionChange,
            CompanionPage,
            ConcernedCopies,
            CopyChange,
            CopyPage,
            companion_updated_statement,
            copy_updated_statement,
            overdue_companions_statement,
            owe_companions_statement,
            owe_copies_statement,
            postpone_companion_statement,
            postpone_copy_statement,
            suspend_copy_statement,
        },
        repo::{SubscriptionForwardingRepository, committed, execute},
        statements::hold_members_statement,
        stored_copy::uri,
        terms_backlog_statements::{
            CopyKey,
            companion_backlog_statement,
            companions_owed_statement,
            copies_owed_statement,
            copy_backlog_statement,
            next_copies_statement,
        },
        terms_statements::{AdoptedTerms, TermsChange, adopt_receiver_statement, adopt_split_default_statement, adopted_terms_statement},
    },
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_postgresql_schema::subscription_forwarding::SubscriptionCompanionRedirects;
use andromeda_postgresql_seaquery::{clock::now, statement::Statement};
use andromeda_subscription_forwarding::{
    copy_members::CopyMember,
    error::SubscriptionForwardingError,
    placement_terms::PlacementTerms,
    redirect_ledger::{DebtKey, OwedTarget, RedirectLedger, RedirectTarget},
};
use enumset::EnumSet;
use futures::future::BoxFuture;
use sea_query::UpdateStatement;

/// Whether a target was owed anything, by how many of its rows a statement wrote.
const fn owed_target(rows: u64) -> OwedTarget {
    match rows {
        0 => OwedTarget::Nothing,
        _ => OwedTarget::Something,
    }
}

impl SubscriptionForwardingRepository {
    /// Put off the update the copy of `local` at `registration` is owed, and the
    /// claim of its placement as `claim` does.
    async fn postpone_copy(&self, local: &Identifier, registration: &Identifier, claim: &UpdateStatement) -> Result<OwedTarget, SubscriptionForwardingError> {
        // One transaction, so the two rows of one copy are never due at different
        // attempts. The debt goes first, as in the settlement of a placement, so
        // neither waits for a row the other holds.
        let mut transaction = self.begin().await?;
        let owed = execute(&mut transaction, &postpone_copy_statement(local, registration)).await?;
        let claimed = execute(&mut transaction, claim).await?;
        committed(transaction).await?;
        Ok(owed_target(owed + claimed))
    }
}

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
            // One transaction, so terms adopted beside these are not taken for the
            // last ones.
            let mut transaction = self.begin().await?;
            let last: Option<AdoptedTerms> = adopted_terms_statement()
                .to_query_as()
                .fetch_optional(&mut *transaction)
                .await
                .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
            match TermsChange::between(last.as_ref(), terms) {
                TermsChange::Unchanged => return Ok(()),
                TermsChange::Receiver => execute(&mut transaction, &adopt_receiver_statement(terms)?).await?,
                TermsChange::SplitDefault => execute(&mut transaction, &adopt_split_default_statement(terms)).await?,
            };
            committed(transaction).await
        })
    }

    fn owe_adopted_receiver<'life0, 'async_trait>(&'life0 self, limit: u32) -> BoxFuture<'async_trait, Result<u64, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            // One transaction, so the next page begins where the debts of this one
            // end.
            let mut transaction = self.begin().await?;
            let backlog: Option<(i64, i64)> = companion_backlog_statement()
                .to_query_as()
                .fetch_optional(&mut *transaction)
                .await
                .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
            let Some((after, last)) = backlog else {
                return Ok(0);
            };
            let mut page = owe_companions_statement(CompanionChange::Receiver(CompanionPage { after, last, limit }), now())
                .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
            page.returning_col(SubscriptionCompanionRedirects::LocalSubscriptionKey);
            let owed: Vec<i64> = page
                .to_query_scalar()
                .fetch_all(&mut *transaction)
                .await
                .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
            // A page can be short of its limit because a subscription was deleted
            // meanwhile, so an empty one alone is the last.
            execute(&mut transaction, &companions_owed_statement(owed.iter().max().copied())).await?;
            committed(transaction).await?;
            Ok(owed.len() as u64)
        })
    }

    fn owe_adopted_terms<'life0, 'async_trait>(&'life0 self, limit: u32) -> BoxFuture<'async_trait, Result<u64, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            // One transaction, so a copy the row of the terms counts as owed them
            // holds its debt.
            let mut transaction = self.begin().await?;
            let backlog: Option<(i64, Option<String>, i64, bool)> = copy_backlog_statement()
                .to_query_as()
                .fetch_optional(&mut *transaction)
                .await
                .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
            let Some((subscription, registration, last, concerns_every_copy)) = backlog else {
                return Ok(0);
            };
            let after = CopyKey {
                subscription,
                registration: registration.as_deref().unwrap_or_default(),
            };
            let copies: Vec<(i64, String)> = next_copies_statement(after, last, limit)
                .to_query_as()
                .fetch_all(&mut *transaction)
                .await
                .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
            let end = copies.last().map(|(subscription, registration)| CopyKey {
                subscription: *subscription,
                registration,
            });
            if let Some(last) = end {
                let concerned = if concerns_every_copy {
                    ConcernedCopies::All
                } else {
                    ConcernedCopies::FollowingTheDefault
                };
                let owed = owe_copies_statement(CopyChange::Terms(CopyPage { after, last, concerned }), now())
                    .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
                execute(&mut transaction, &owed).await?;
            }
            execute(&mut transaction, &copies_owed_statement(end)).await?;
            committed(transaction).await?;
            Ok(copies.len() as u64)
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
        Box::pin(async move { self.run(&companion_updated_statement(local, debt)).await.map(drop) })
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
        Box::pin(async move { self.run(&hold_members_statement(local, registration, members)).await.map(drop) })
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
    ) -> BoxFuture<'async_trait, Result<OwedTarget, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            match target {
                RedirectTarget::Companion => self.run(&postpone_companion_statement(local)).await.map(owed_target),
                RedirectTarget::CopyAt(registration) => self.postpone_copy(local, registration, &postpone_claim_statement(local, registration)).await,
            }
        })
    }

    fn postpone_refused<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        local: &'life1 Identifier,
        registration: &'life2 Identifier,
    ) -> BoxFuture<'async_trait, Result<OwedTarget, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            self.postpone_copy(local, registration, &postpone_refused_claim_statement(local, registration))
                .await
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
        Box::pin(async move { self.run(&suspend_copy_statement(local, registration, debt)).await.map(drop) })
    }
}
