//! Bounded context-source registration expiry policy.

use crate::{
    RegistrationChangeSink,
    error::RegistrationError,
    registration_census::RegistrationCensus,
    removal_hook::RegistrationRemovalHook,
    store::{expired_deletion::ExpiredDeletion, expired_registrations::ExpiredRegistrations},
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::notification::{CsrChange, CsrChangeEvent};
use chrono::{DateTime, Utc};
use std::sync::Arc;

/// Result of one bounded registration expiry execution.
#[derive(Debug, Eq, PartialEq)]
pub struct RegistrationExpiryOutcome {
    /// Identifiers deleted by clause 5.9.2.4 expiry semantics.
    pub expired: Vec<Identifier>,
}

/// Independently scheduled semantic deletion of expired registrations
/// (clause 5.9.2.4).
///
/// The scheduler that owns the cadence lives in broker composition; this type
/// is one sweep. Between sweeps the store's reads already hide a registration
/// past its `expiresAt`, so the sweep is what frees the row and announces the
/// deletion, not what makes it invisible.
pub struct RegistrationExpiry {
    /// The registrations past their `expiresAt` the sweep deletes.
    expired: Arc<dyn ExpiredRegistrations>,
    /// How many registrations the tenant holds, which the sweep's deletions
    /// lower.
    census: RegistrationCensus,
    /// Where each deletion is announced.
    change_sink: Option<Arc<dyn RegistrationChangeSink>>,
    /// The distributed side of each removal, absent when forwarding is off.
    removal_hook: Option<Arc<dyn RegistrationRemovalHook>>,
}

impl RegistrationExpiry {
    /// Construct expiry deleting through `expired`, with the census of what
    /// the tenant holds, and the change and removal ports.
    pub const fn new(
        expired: Arc<dyn ExpiredRegistrations>,
        census: RegistrationCensus,
        change_sink: Option<Arc<dyn RegistrationChangeSink>>,
        removal_hook: Option<Arc<dyn RegistrationRemovalHook>>,
    ) -> RegistrationExpiry {
        RegistrationExpiry {
            expired,
            census,
            change_sink,
            removal_hook,
        }
    }

    /// Delete every registration due at `cutoff`, tear down the copies held at
    /// its context source, and publish its deletion with the registration as
    /// the sweep removed it.
    ///
    /// # Errors
    ///
    /// Returns [`RegistrationError::Persistence`] when the store cannot read or
    /// delete the due registrations.
    pub async fn execute(&self, cutoff: DateTime<Utc>) -> Result<RegistrationExpiryOutcome, RegistrationError> {
        // The census counts a registration past its `expiresAt` until a sweep
        // deletes it, so a tenant it finds holding none has nothing due and
        // the store is not read.
        if self.census.holds_none() {
            return Ok(RegistrationExpiryOutcome { expired: Vec::new() });
        }
        let Some(ExpiredDeletion { revision, registrations }) = self.expired.delete_expired(cutoff).await? else {
            return Ok(RegistrationExpiryOutcome { expired: Vec::new() });
        };
        self.census.release(registrations.len());
        if let Some(hook) = &self.removal_hook {
            for removed in &registrations {
                Arc::clone(hook).removed(removed.clone()).await; // clone: the announced changes name the registrations too
            }
        }
        let mut expired = Vec::with_capacity(registrations.len());
        for removed in registrations {
            let identifier = removed.registration.id.clone();
            if let Some(ref sink) = self.change_sink {
                sink.publish(CsrChangeEvent {
                    csr_id: identifier.clone(),
                    change: CsrChange::Deleted {
                        before: Box::new(removed.registration),
                    },
                    revision,
                })
                .await;
            }
            expired.push(identifier);
        }
        Ok(RegistrationExpiryOutcome { expired })
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        error::RegistrationError,
        expiry::RegistrationExpiry,
        fixed_store::registration,
        registration_census::RegistrationCensus,
        store::{expired_deletion::ExpiredDeletion, expired_registrations::ExpiredRegistrations, removed_registration::RemovedRegistration},
    };
    use andromeda_ngsi_ld_model::{csource_change_revision::CsourceChangeRevision, registration::ContextSourceRegistration};
    use chrono::{DateTime, Utc};
    use futures::future::BoxFuture;
    use pretty_assertions::assert_eq;
    use sonic_rs::json;
    use std::sync::Arc;

    /// Registrations past their `expiresAt`, which every sweep deletes in one
    /// revision, each with no copy held at its context source.
    struct DueRegistrations(Vec<ContextSourceRegistration>);

    impl ExpiredRegistrations for DueRegistrations {
        fn delete_expired<'life0, 'async_trait>(
            &'life0 self,
            _cutoff: DateTime<Utc>,
        ) -> BoxFuture<'async_trait, Result<Option<ExpiredDeletion>, RegistrationError>>
        where
            'life0: 'async_trait,
        {
            let deletion = (!self.0.is_empty()).then(|| ExpiredDeletion {
                revision: CsourceChangeRevision::from(1),
                registrations: self
                    .0
                    .iter()
                    .map(|registration| RemovedRegistration {
                        registration: registration.clone(),
                        forwarded: Vec::new(),
                    })
                    .collect(),
            });
            Box::pin(async { Ok(deletion) })
        }
    }

    /// A sweep whose expiry deletes `count` registrations.
    fn sweep_deleting(count: usize, census: &RegistrationCensus) -> RegistrationExpiry {
        let information = json!([{"entities": [{"type": "https://example.org/Vehicle"}]}]);
        let due = (0..count)
            .map(|index| registration(&format!("urn:ngsi-ld:ContextSourceRegistration:expired-{index}"), "inclusive", &information))
            .collect();
        RegistrationExpiry::new(Arc::new(DueRegistrations(due)), census.clone(), None, None)
    }

    fn cutoff() -> DateTime<Utc> {
        "2026-01-01T00:00:00Z".parse().expect("a valid instant")
    }

    #[tokio::test]
    async fn every_registration_the_sweep_deletes_is_no_longer_counted() {
        let census = RegistrationCensus::new(3);
        let outcome = sweep_deleting(2, &census).execute(cutoff()).await.expect("the sweep runs");
        assert_eq!(outcome.expired.len(), 2);
        assert_eq!(census.release(0), 1);
    }

    #[tokio::test]
    async fn a_sweep_deleting_nothing_keeps_the_count() {
        let census = RegistrationCensus::new(1);
        sweep_deleting(0, &census).execute(cutoff()).await.expect("the sweep runs");
        assert_eq!(census.release(0), 1);
    }

    /// The census never counts fewer registrations than the store holds, so
    /// one counting none has a store with nothing due, and a store that would
    /// still answer a deletion is not asked.
    #[tokio::test]
    async fn a_sweep_in_a_tenant_holding_no_registration_reads_no_store() {
        let census = RegistrationCensus::new(0);
        let outcome = sweep_deleting(2, &census).execute(cutoff()).await.expect("the sweep runs");
        assert_eq!(outcome.expired.len(), 0);
        assert!(census.holds_none());
    }
}
