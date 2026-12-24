//! The mappings of a re-assembly test as the withdrawal ledger.

use crate::{
    error::SubscriptionForwardingError,
    reassembly_harness::forwarding_maps::{CopyRecord, ForwardingMaps, HeldClaim, OwedReads, Rows, Withdrawal, due_again, identifiers_of},
    update_retry::UPDATE_RETRY,
    withdrawal_ledger::{CopyAbsence, CopyArrival, SourceDeletions, WithdrawalLedger, WithdrawalStanding},
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_subscription::forwarding_hook::ForwardedCopy;
use async_trait::async_trait;
use std::time::Instant;

impl Withdrawal {
    /// The deletion `copy` is owed from now on, which may be on its way until
    /// `may_arrive_until`.
    pub(super) fn of(copy: ForwardedCopy, may_arrive_until: Option<Instant>) -> Withdrawal {
        Withdrawal {
            copy,
            due: Some(Instant::now() + UPDATE_RETRY.first()),
            postponements: 0,
            may_arrive_until,
        }
    }
}

/// Until when what was sent under `claim` may still reach its source: until its
/// lease ends, which putting the claim off moves to the next attempt.
fn arrival_bound(claim: &HeldClaim) -> Instant {
    if claim.postponements > 0 {
        claim.lease_until.min(Instant::now() + UPDATE_RETRY.first())
    } else {
        claim.lease_until
    }
}

/// The deletions owed for `record` when it leaves the mappings: of the recorded
/// copy and of the one claimed to replace it, the claimed one being the one that
/// may be on its way.
pub(super) fn withdrawals_of(record: &CopyRecord) -> Vec<Withdrawal> {
    let claimed = record.claim.as_ref();
    identifiers_of(record)
        .into_iter()
        .map(|copy| {
            let is_claimed = claimed.is_some_and(|claim| *claim.replacement.as_ref().unwrap_or(&record.remote) == copy.remote_subscription);
            Withdrawal::of(copy, claimed.filter(|_| is_claimed).map(arrival_bound))
        })
        .collect()
}

impl ForwardingMaps {
    /// Make every deletion owed due now, whether or not the copy may still be on its
    /// way.
    pub(crate) fn make_deletions_due(&self) {
        let now = Instant::now();
        for withdrawal in &mut self.rows().withdrawals {
            withdrawal.due = Some(now);
        }
    }

    /// Take the copies `leaving` picks from the mappings and owe each its
    /// deletion.
    fn withdraw(&self, leaving: impl Fn(&CopyRecord) -> bool) -> Vec<ForwardedCopy> {
        let mut rows = self.rows();
        let left: Vec<CopyRecord> = rows.copies.extract_if(.., |copy| leaving(copy)).collect();
        let withdrawn: Vec<Withdrawal> = left.iter().flat_map(withdrawals_of).collect();
        rows.withdrawals.extend(withdrawn.iter().cloned());
        drop(rows);
        withdrawn.into_iter().map(|withdrawal| withdrawal.copy).collect()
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
        rows.withdrawals.push(Withdrawal::of(withdrawn.clone(), None));
        drop(rows);
        Ok(Some(withdrawn))
    }

    async fn owe_withdrawal(&self, copy: &ForwardedCopy, arrival: CopyArrival) -> Result<(), SubscriptionForwardingError> {
        let may_arrive_until = match arrival {
            CopyArrival::Settled => None,
            CopyArrival::OpenFor(lease) => Some(Instant::now() + lease),
        };
        let mut rows = self.rows();
        match rows.withdrawals.iter_mut().find(|withdrawal| withdrawal.copy == *copy) {
            Some(owed) => owed.may_arrive_until = owed.may_arrive_until.max(may_arrive_until),
            None => rows.withdrawals.push(Withdrawal::of(copy.clone(), may_arrive_until)),
        }
        drop(rows);
        Ok(())
    }

    async fn withdrawn(&self, remote: &Identifier) -> Result<(), SubscriptionForwardingError> {
        self.rows().withdrawals.retain(|withdrawal| withdrawal.copy.remote_subscription != *remote);
        Ok(())
    }

    async fn await_arrival(&self, remote: &Identifier) -> Result<CopyAbsence, SubscriptionForwardingError> {
        let now = Instant::now();
        Ok(self
            .rows()
            .withdrawals
            .iter_mut()
            .filter(|withdrawal| withdrawal.copy.remote_subscription == *remote)
            .find_map(|withdrawal| {
                let arrived_by = withdrawal.may_arrive_until.filter(|until| *until > now)?;
                withdrawal.due = Some(arrived_by);
                Some(CopyAbsence::Open)
            })
            .unwrap_or(CopyAbsence::Final))
    }

    async fn forget_orphan(&self, remote: &Identifier) -> Result<CopyAbsence, SubscriptionForwardingError> {
        let mut rows = self.rows();
        let Rows { withdrawals, unswept, .. } = &mut *rows;
        let is_named = |withdrawal: &Withdrawal| withdrawal.copy.remote_subscription == *remote;
        if withdrawals
            .iter()
            .any(|withdrawal| is_named(withdrawal) && unswept.contains(&withdrawal.copy.registration))
        {
            return Ok(CopyAbsence::Open);
        }
        withdrawals.retain(|withdrawal| !is_named(withdrawal));
        drop(rows);
        Ok(CopyAbsence::Final)
    }

    async fn owed_at(&self, registration: &Identifier) -> Result<Vec<Identifier>, SubscriptionForwardingError> {
        let rows = self.rows();
        if rows.owed_reads == OwedReads::Refused {
            return Err(SubscriptionForwardingError::StoreUnavailable);
        }
        Ok(rows
            .withdrawals
            .iter()
            .filter(|withdrawal| withdrawal.copy.registration == *registration)
            .map(|withdrawal| withdrawal.copy.remote_subscription.clone())
            .collect())
    }

    async fn standing_of_withdrawal(&self, copy: &ForwardedCopy) -> Result<WithdrawalStanding, SubscriptionForwardingError> {
        Ok(if self.rows().withdrawals.iter().any(|withdrawal| withdrawal.copy == *copy) {
            WithdrawalStanding::Owed
        } else {
            WithdrawalStanding::Settled
        })
    }

    async fn defer_withdrawal(&self, remote: &Identifier) -> Result<(), SubscriptionForwardingError> {
        self.rows()
            .withdrawals
            .iter_mut()
            .filter(|withdrawal| withdrawal.copy.remote_subscription == *remote)
            .for_each(|withdrawal| withdrawal.due = Some(Instant::now() + UPDATE_RETRY.first()));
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
