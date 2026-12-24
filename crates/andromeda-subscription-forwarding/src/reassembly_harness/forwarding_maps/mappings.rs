//! The mappings of a re-assembly test as the subscription forwarding store.

use crate::{
    error::SubscriptionForwardingError,
    forwarded_claim::{ForwardedClaim, HeldCopy, OpenClaim, PlacementRecord, SettledPlacement},
    mapping::{CompanionState, NotifyingCopy, NotifyingRecord, RecordedCopy, RegistrationWrite, SubscriptionForwardingStore},
    reassembly_harness::forwarding_maps::{
        CompanionLinks,
        CopyRecord,
        ForwardingMaps,
        HeldClaim,
        LocalStanding,
        PlacedUnder,
        Withdrawal,
        identifiers_of,
        key_of,
    },
    redirect_ledger::{CopyStanding, DebtKey},
    update_retry::UPDATE_RETRY,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_subscription::forwarding_hook::ForwardedCopy;
use async_trait::async_trait;
use enumset::EnumSet;
use std::time::{Duration, Instant};

#[async_trait]
impl SubscriptionForwardingStore for ForwardingMaps {
    async fn link_companion(&self, _local: &Identifier, companion: &Identifier) -> Result<Option<DebtKey>, SubscriptionForwardingError> {
        let mut rows = self.rows();
        if rows.local == LocalStanding::Deleted || rows.links == CompanionLinks::Refused {
            return Err(SubscriptionForwardingError::StoreUnavailable);
        }
        rows.companion = Some(companion.clone());
        if rows.companion_debt.is_some() {
            return Ok(None);
        }
        rows.owe_companion(Instant::now() + UPDATE_RETRY.first());
        Ok(key_of(rows.companion_debt.as_ref()))
    }

    async fn companion_of(&self, local: &Identifier) -> Result<Option<CompanionState>, SubscriptionForwardingError> {
        let rows = self.rows();
        Ok((*local == self.local && rows.local == LocalStanding::Held).then(|| CompanionState {
            id: rows.companion.clone(),
            came_through: rows.came_through.clone(),
            origin_unknown_since: rows.origin_unknown_since,
            debt: key_of(rows.companion_debt.as_ref()),
        }))
    }

    async fn local_of_companion(&self, companion: &Identifier) -> Result<Option<Identifier>, SubscriptionForwardingError> {
        Ok((Some(companion) == self.companion().as_ref()).then(|| self.local.clone()))
    }

    async fn forwarded_of(&self, _local: &Identifier) -> Result<Vec<ForwardedCopy>, SubscriptionForwardingError> {
        Ok(self.rows().copies.iter().flat_map(identifiers_of).collect())
    }

    async fn copy_at(&self, _local: &Identifier, registration: &Identifier) -> Result<Option<RecordedCopy>, SubscriptionForwardingError> {
        Ok(self.rows().copy_mut(registration).map(|copy| RecordedCopy {
            remote: copy.remote.clone(),
            held: copy.held,
            debt: key_of(copy.debt.as_ref()),
            claim: copy
                .claim
                .as_ref()
                .map(|claim| claim.replacement.clone().map_or(OpenClaim::Recorded, OpenClaim::Replacement)),
            refused_since: copy.claim.as_ref().and_then(|claim| claim.refused_since),
        }))
    }

    async fn last_write_of(&self, registration: &Identifier) -> Result<RegistrationWrite, SubscriptionForwardingError> {
        Ok(if self.rows().reconsidered.contains(registration) {
            RegistrationWrite::Reconsidered
        } else {
            RegistrationWrite::Renewed
        })
    }

    async fn notifying_copy(&self, remote_subscription: &Identifier) -> Result<Option<NotifyingCopy>, SubscriptionForwardingError> {
        let rows = self.rows();
        let named = |record| {
            move |copy: &CopyRecord| NotifyingCopy {
                local: self.local.clone(),
                sender: copy.registration.clone(),
                record,
            }
        };
        let recorded = rows.copies.iter().find(|copy| copy.remote == *remote_subscription).map(|copy| {
            let is_claimed = copy.claim.as_ref().is_some_and(|claim| claim.replacement.is_none());
            named(if is_claimed { NotifyingRecord::Claimed } else { NotifyingRecord::Settled })(copy)
        });
        let replacing = rows
            .copies
            .iter()
            .find(|copy| copy.claim.as_ref().is_some_and(|claim| claim.replacement.as_ref() == Some(remote_subscription)))
            .map(named(NotifyingRecord::Claimed));
        Ok(recorded.or(replacing).or_else(|| {
            (self.unlisted_copy.as_ref() == Some(remote_subscription)).then(|| NotifyingCopy {
                local: self.local.clone(),
                sender: self.sender.clone(),
                record: NotifyingRecord::Settled,
            })
        }))
    }

    async fn standing_of(&self, remote_subscription: &Identifier) -> Result<Option<CopyStanding>, SubscriptionForwardingError> {
        let rows = self.rows();
        let recorded = rows.copies.iter().find(|copy| copy.remote == *remote_subscription);
        Ok(recorded
            .map(CopyRecord::standing)
            .or_else(|| (self.unlisted_copy.as_ref() == Some(remote_subscription)).then_some(CopyStanding::UpToDate)))
    }

    async fn claim_forwarded(
        &self,
        _local: &Identifier,
        registration: &Identifier,
        remote: &Identifier,
        lease: Duration,
    ) -> Result<ForwardedClaim, SubscriptionForwardingError> {
        let mut rows = self.rows();
        if rows.copy_mut(registration).is_some() || rows.local == LocalStanding::Deleted {
            return Ok(ForwardedClaim::Declined);
        }
        rows.copies.push(CopyRecord {
            registration: registration.clone(),
            remote: remote.clone(),
            held: EnumSet::all(),
            debt: None,
            claim: Some(HeldClaim {
                replacement: None,
                debt: None,
                lease_until: Instant::now() + lease,
                postponements: 0,
                refused_since: None,
            }),
            placed_under: PlacedUnder::AdoptedTerms,
        });
        drop(rows);
        self.note_claim(registration, remote);
        Ok(ForwardedClaim::Claimed)
    }

    async fn claim_replacement(
        &self,
        _local: &Identifier,
        registration: &Identifier,
        replacement: &Identifier,
        debt: DebtKey,
        lease: Duration,
    ) -> Result<ForwardedClaim, SubscriptionForwardingError> {
        let mut rows = self.rows();
        let Some(copy) = rows.copy_mut(registration).filter(|copy| copy.claim.is_none()) else {
            return Ok(ForwardedClaim::Declined);
        };
        copy.claim = Some(HeldClaim {
            replacement: Some(replacement.clone()),
            debt: Some(i64::from(debt)),
            lease_until: Instant::now() + lease,
            postponements: 0,
            refused_since: None,
        });
        drop(rows);
        self.note_claim(registration, replacement);
        Ok(ForwardedClaim::Claimed)
    }

    async fn settle_forwarded(
        &self,
        _local: &Identifier,
        registration: &Identifier,
        settled: &SettledPlacement,
    ) -> Result<PlacementRecord, SubscriptionForwardingError> {
        let mut rows = self.rows();
        let Some(copy) = rows
            .copy_mut(registration)
            .filter(|copy| identifiers_of(copy).iter().any(|identifier| identifier.remote_subscription == settled.claimed))
        else {
            return Ok(PlacementRecord::Gone);
        };
        let replaced = (copy.remote != settled.claimed).then(|| ForwardedCopy {
            registration: registration.clone(),
            remote_subscription: copy.remote.clone(),
        });
        copy.remote = settled.assigned.clone();
        let sent_for = copy.claim.take().and_then(|claim| claim.debt);
        match &settled.held {
            HeldCopy::AsSent { members, settles } => {
                copy.held = *members;
                if key_of(copy.debt.as_ref()) == *settles {
                    copy.debt = None;
                }
            }
            HeldCopy::EarlierSend => {
                copy.held = EnumSet::all();
                if copy.debt.as_ref().map(|debt| debt.key) == sent_for {
                    copy.debt = None;
                }
            }
        }
        rows.withdrawals.extend(replaced.map(|copy| Withdrawal::of(copy, None)));
        Ok(PlacementRecord::Settled)
    }
}
