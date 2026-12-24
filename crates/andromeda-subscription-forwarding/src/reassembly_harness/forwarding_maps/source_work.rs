//! The mappings of a re-assembly test as the worklist of the sources.

use crate::{
    error::SubscriptionForwardingError,
    reassembly_harness::forwarding_maps::{CopyRecord, ForwardingMaps, HeldDebt},
    source_worklist::{DueWork, SourceWorklist},
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use async_trait::async_trait;
use std::time::Instant;

/// Whether the claim of `copy` has run out or the update it is owed is due at
/// `now`.
fn is_due(copy: &CopyRecord, now: Instant) -> bool {
    copy.claim.as_ref().is_some_and(|claim| claim.lease_until <= now) || copy.debt.as_ref().and_then(|debt: &HeldDebt| debt.due).is_some_and(|due| due <= now)
}

#[async_trait]
impl SourceWorklist for ForwardingMaps {
    async fn next_source(&self, after: Option<&Identifier>) -> Result<Option<Identifier>, SubscriptionForwardingError> {
        let now = Instant::now();
        let rows = self.rows();
        let copies = rows.copies.iter().filter(|copy| is_due(copy, now)).map(|copy| &copy.registration);
        let deletions = rows
            .withdrawals
            .iter()
            .filter(|withdrawal| withdrawal.due.is_some_and(|due| due <= now))
            .map(|withdrawal| &withdrawal.copy.registration);
        Ok(copies
            .chain(deletions)
            .filter(|registration| after.is_none_or(|after| registration.as_str() > after.as_str()))
            .min_by(|one, other| one.as_str().cmp(other.as_str()))
            .cloned())
    }

    async fn due_at(&self, registration: &Identifier, limit: u32) -> Result<Vec<DueWork>, SubscriptionForwardingError> {
        let now = Instant::now();
        let limit = usize::try_from(limit).unwrap_or(usize::MAX);
        let rows = self.rows();
        let copies = rows.copies.iter().filter(|copy| copy.registration == *registration && is_due(copy, now));
        let deletions = rows
            .withdrawals
            .iter()
            .filter(|withdrawal| withdrawal.copy.registration == *registration && withdrawal.due.is_some_and(|due| due <= now));
        Ok(copies
            .map(|_| DueWork::Copy(self.local.clone()))
            .chain(
                deletions
                    .map(|withdrawal| DueWork::Deletion(withdrawal.copy.remote_subscription.clone()))
                    .take(limit),
            )
            .collect())
    }
}
