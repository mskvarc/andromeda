//! The mappings of a re-assembly test as the withdrawal ledger.

use crate::{
    error::SubscriptionForwardingError,
    reassembly_harness::forwarding_maps::{CopyRecord, ForwardingMaps, Withdrawal, due_again, identifiers_of, taking_turns},
    update_retry::UPDATE_RETRY,
    withdrawal_ledger::{SourceDeletions, WithdrawalLedger},
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_subscription::forwarding_hook::ForwardedCopy;
use async_trait::async_trait;
use std::time::Instant;

impl ForwardingMaps {
    /// Take the copies `leaving` picks from the mappings and owe each its
    /// deletion.
    fn withdraw(&self, leaving: impl Fn(&CopyRecord) -> bool) -> Vec<ForwardedCopy> {
        let due = Some(Instant::now() + UPDATE_RETRY.first());
        let mut rows = self.rows();
        let withdrawn: Vec<ForwardedCopy> = rows
            .copies
            .extract_if(.., |copy| leaving(copy))
            .flat_map(|copy| identifiers_of(&copy))
            .collect();
        rows.withdrawals
            .extend(withdrawn.iter().cloned().map(|copy| Withdrawal { copy, due, postponements: 0 }));
        drop(rows);
        withdrawn
    }
}

#[async_trait]
impl WithdrawalLedger for ForwardingMaps {
    async fn withdraw_copy(&self, _local: &Identifier, registration: &Identifier) -> Result<Vec<ForwardedCopy>, SubscriptionForwardingError> {
        Ok(self.withdraw(|copy| copy.registration == *registration))
    }

    async fn withdraw_every_copy(&self, _local: &Identifier) -> Result<Vec<ForwardedCopy>, SubscriptionForwardingError> {
        Ok(self.withdraw(|_| true))
    }

    async fn withdraw_claimed(
        &self,
        _local: &Identifier,
        registration: &Identifier,
        claimed: &Identifier,
    ) -> Result<Option<ForwardedCopy>, SubscriptionForwardingError> {
        let mut rows = self.rows();
        let Some(copy) = rows.copy_mut(registration) else {
            return Ok(None);
        };
        let Some(claim) = copy.claim.take_if(|claim| claim.replacement.as_ref().unwrap_or(&copy.remote) == claimed) else {
            return Ok(None);
        };
        if claim.replacement.is_none() {
            rows.copies.retain(|copy| copy.registration != *registration);
        }
        let withdrawn = ForwardedCopy {
            registration: registration.clone(),
            remote_subscription: claimed.clone(),
        };
        rows.withdrawals.push(Withdrawal {
            copy: withdrawn.clone(),
            due: Some(Instant::now() + UPDATE_RETRY.first()),
            postponements: 0,
        });
        drop(rows);
        Ok(Some(withdrawn))
    }

    async fn owe_withdrawal(&self, copy: &ForwardedCopy) -> Result<(), SubscriptionForwardingError> {
        let mut rows = self.rows();
        if !rows.withdrawals.iter().any(|withdrawal| withdrawal.copy == *copy) {
            rows.withdrawals.push(Withdrawal {
                copy: copy.clone(),
                due: Some(Instant::now() + UPDATE_RETRY.first()),
                postponements: 0,
            });
        }
        drop(rows);
        Ok(())
    }

    async fn withdrawn(&self, remote: &Identifier) -> Result<(), SubscriptionForwardingError> {
        self.rows().withdrawals.retain(|withdrawal| withdrawal.copy.remote_subscription != *remote);
        Ok(())
    }

    async fn postpone_withdrawal(&self, remote: &Identifier) -> Result<(), SubscriptionForwardingError> {
        self.rows()
            .withdrawals
            .iter_mut()
            .filter(|withdrawal| withdrawal.copy.remote_subscription == *remote)
            .for_each(|withdrawal| {
                withdrawal.due = Some(due_again(withdrawal.postponements));
                withdrawal.postponements += 1;
            });
        Ok(())
    }

    async fn suspend_withdrawal(&self, remote: &Identifier) -> Result<(), SubscriptionForwardingError> {
        self.rows()
            .withdrawals
            .iter_mut()
            .filter(|withdrawal| withdrawal.copy.remote_subscription == *remote)
            .for_each(|withdrawal| withdrawal.due = None);
        Ok(())
    }

    async fn overdue_withdrawals(&self, limit: u32) -> Result<Vec<ForwardedCopy>, SubscriptionForwardingError> {
        let now = Instant::now();
        let overdue = self
            .rows()
            .withdrawals
            .iter()
            .filter_map(|withdrawal| {
                let due = withdrawal.due.filter(|due| *due <= now)?;
                Some((withdrawal.copy.registration.clone(), due, withdrawal.copy.clone()))
            })
            .collect();
        Ok(taking_turns(overdue, limit))
    }

    async fn deletions_at(&self, registration: &Identifier) -> Result<SourceDeletions, SubscriptionForwardingError> {
        let outstanding = self
            .rows()
            .withdrawals
            .iter()
            .any(|withdrawal| withdrawal.copy.registration == *registration && (withdrawal.postponements > 0 || withdrawal.due.is_none()));
        Ok(if outstanding {
            SourceDeletions::Outstanding
        } else {
            SourceDeletions::Confirmed
        })
    }
}
