//! The mappings of a re-assembly test as the redirect ledger.

use crate::{
    copy_members::CopyMember,
    error::SubscriptionForwardingError,
    placement_terms::PlacementTerms,
    reassembly_harness::forwarding_maps::{CopyRecord, ForwardingMaps, HeldDebt, due_again, key_of, taking_turns},
    redirect_ledger::{DebtKey, OwedCopy, RedirectLedger, RedirectTarget},
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use async_trait::async_trait;
use enumset::EnumSet;
use std::time::Instant;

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
        let now = Instant::now();
        if last.is_none_or(|last| last.receiver != terms.receiver) {
            rows.owe_companion(now);
        }
        rows.owe_copies(now, |_| true);
        drop(rows);
        Ok(())
    }

    async fn overdue_companions(&self, _limit: u32) -> Result<Vec<Identifier>, SubscriptionForwardingError> {
        let now = Instant::now();
        let due = self.rows().companion_debt.as_ref().and_then(|debt| debt.due);
        Ok(due.filter(|due| *due <= now).map(|_| self.local.clone()).into_iter().collect())
    }

    async fn overdue_copies(&self, limit: u32) -> Result<Vec<OwedCopy>, SubscriptionForwardingError> {
        let now = Instant::now();
        let owed = |copy: &CopyRecord, due: Instant| {
            (
                copy.registration.clone(),
                due,
                OwedCopy {
                    local: self.local.clone(),
                    registration: copy.registration.clone(),
                },
            )
        };
        let rows = self.rows();
        let claimed = rows
            .copies
            .iter()
            .filter_map(|copy| {
                copy.claim
                    .as_ref()
                    .filter(|claim| claim.lease_until <= now)
                    .map(|claim| owed(copy, claim.lease_until))
            })
            .collect();
        let owing = rows
            .copies
            .iter()
            .filter(|copy| copy.claim.as_ref().is_none_or(|claim| claim.lease_until > now))
            .filter_map(|copy| {
                copy.debt
                    .as_ref()
                    .and_then(|debt| debt.due)
                    .filter(|due| *due <= now)
                    .map(|due| owed(copy, due))
            })
            .collect();
        drop(rows);
        let mut overdue = taking_turns(claimed, limit);
        overdue.extend(taking_turns(owing, limit));
        Ok(overdue)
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

    async fn postpone(&self, _local: &Identifier, target: &RedirectTarget) -> Result<(), SubscriptionForwardingError> {
        let mut rows = self.rows();
        match target {
            RedirectTarget::Companion => {
                if let Some(debt) = &mut rows.companion_debt {
                    put_off(debt);
                }
            }
            RedirectTarget::CopyAt(registration) => {
                if let Some(copy) = rows.copy_mut(registration) {
                    if let Some(claim) = &mut copy.claim {
                        claim.lease_until = due_again(claim.postponements);
                        claim.postponements += 1;
                    }
                    if let Some(debt) = &mut copy.debt {
                        put_off(debt);
                    }
                }
            }
        }
        drop(rows);
        Ok(())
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
