//! The mappings of a re-assembly test as the redirect ledger.

use crate::{
    copy_members::CopyMember,
    error::SubscriptionForwardingError,
    placement_terms::PlacementTerms,
    reassembly_harness::forwarding_maps::{ForwardingMaps, HeldDebt, PlacedUnder, due_again, key_of},
    redirect_ledger::{DebtKey, OwedTarget, RedirectLedger, RedirectTarget},
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use async_trait::async_trait;
use chrono::Utc;
use enumset::EnumSet;
use std::{mem, time::Instant};

/// Put `debt` off once more.
fn put_off(debt: &mut HeldDebt) {
    debt.due = Some(due_again(debt.postponements));
    debt.postponements += 1;
}

#[async_trait]
impl RedirectLedger for ForwardingMaps {
    async fn adopt_terms(&self, terms: &PlacementTerms) -> Result<(), SubscriptionForwardingError> {
        let mut rows = self.rows();
        let last = rows.adopted.replace(terms.clone());
        if last.as_ref() == Some(terms) {
            return Ok(());
        }
        if last.is_none_or(|last| last.receiver != terms.receiver) {
            rows.companion_placed_under = PlacedUnder::EarlierTerms;
        }
        rows.copies.iter_mut().for_each(|copy| copy.placed_under = PlacedUnder::EarlierTerms);
        drop(rows);
        Ok(())
    }

    async fn owe_adopted_receiver(&self, _limit: u32) -> Result<u64, SubscriptionForwardingError> {
        let mut rows = self.rows();
        match mem::take(&mut rows.companion_placed_under) {
            PlacedUnder::AdoptedTerms => Ok(0),
            PlacedUnder::EarlierTerms => {
                rows.owe_companion(Instant::now());
                Ok(1)
            }
        }
    }

    async fn owe_adopted_terms(&self, limit: u32) -> Result<u64, SubscriptionForwardingError> {
        let due = Instant::now();
        let mut rows = self.rows();
        let behind: Vec<usize> = (0..rows.copies.len())
            .filter(|copy| rows.copies[*copy].placed_under == PlacedUnder::EarlierTerms)
            .take(usize::try_from(limit).unwrap_or(usize::MAX))
            .collect();
        for copy in &behind {
            let debt = rows.new_debt(due);
            let copy = &mut rows.copies[*copy];
            copy.debt = Some(debt);
            copy.placed_under = PlacedUnder::AdoptedTerms;
        }
        drop(rows);
        Ok(u64::try_from(behind.len()).unwrap_or(u64::MAX))
    }

    async fn overdue_companions(&self, _limit: u32) -> Result<Vec<Identifier>, SubscriptionForwardingError> {
        let now = Instant::now();
        let due = self.rows().companion_debt.as_ref().and_then(|debt| debt.due);
        Ok(due.filter(|due| *due <= now).map(|_| self.local.clone()).into_iter().collect())
    }

    async fn companion_updated(&self, _local: &Identifier, debt: DebtKey) -> Result<(), SubscriptionForwardingError> {
        let mut rows = self.rows();
        if key_of(rows.companion_debt.as_ref()) == Some(debt) {
            rows.companion_debt = None;
        }
        drop(rows);
        Ok(())
    }

    async fn record_held(&self, _local: &Identifier, registration: &Identifier, members: EnumSet<CopyMember>) -> Result<(), SubscriptionForwardingError> {
        if let Some(copy) = self.rows().copy_mut(registration) {
            copy.held = members;
        }
        Ok(())
    }

    async fn copy_updated(
        &self,
        _local: &Identifier,
        registration: &Identifier,
        debt: DebtKey,
        members: EnumSet<CopyMember>,
    ) -> Result<(), SubscriptionForwardingError> {
        if let Some(copy) = self.rows().copy_mut(registration) {
            copy.held = members;
            if key_of(copy.debt.as_ref()) == Some(debt) {
                copy.debt = None;
            }
        }
        Ok(())
    }

    async fn postpone(&self, _local: &Identifier, target: &RedirectTarget) -> Result<OwedTarget, SubscriptionForwardingError> {
        let mut owed = OwedTarget::Nothing;
        let mut rows = self.rows();
        match target {
            RedirectTarget::Companion => {
                if let Some(debt) = &mut rows.companion_debt {
                    put_off(debt);
                    owed = OwedTarget::Something;
                }
            }
            RedirectTarget::CopyAt(registration) => {
                if let Some(copy) = rows.copy_mut(registration) {
                    if let Some(claim) = &mut copy.claim {
                        claim.lease_until = due_again(claim.postponements);
                        claim.postponements += 1;
                        owed = OwedTarget::Something;
                    }
                    if let Some(debt) = &mut copy.debt {
                        put_off(debt);
                        owed = OwedTarget::Something;
                    }
                }
            }
        }
        drop(rows);
        Ok(owed)
    }

    async fn postpone_refused(&self, local: &Identifier, registration: &Identifier) -> Result<OwedTarget, SubscriptionForwardingError> {
        let owed = self.postpone(local, &RedirectTarget::CopyAt(registration.clone())).await?;
        if let Some(claim) = self.rows().copy_mut(registration).and_then(|copy| copy.claim.as_mut()) {
            claim.refused_since.get_or_insert_with(Utc::now);
        }
        Ok(owed)
    }

    async fn suspend(&self, _local: &Identifier, registration: &Identifier, debt: DebtKey) -> Result<(), SubscriptionForwardingError> {
        if let Some(held) = self
            .rows()
            .copy_mut(registration)
            .and_then(|copy| copy.debt.as_mut())
            .filter(|held| held.key == i64::from(debt))
        {
            held.due = None;
        }
        Ok(())
    }
}
