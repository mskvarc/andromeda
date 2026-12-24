//! One step of a local subscription across every context source that is to hold
//! a copy of it (clauses 5.8.1.4 and 5.8.2.4).
//!
//! A step first does what only this broker's database is needed for: the
//! companion is brought up to date, and a claim is recorded for every copy that
//! is missing. Only then does it send anything. A step that ends while a source
//! does not answer leaves nothing unrecorded: each copy it did not reach is
//! claimed or owed an update. The companion's own debt ends between the two
//! parts, so it stands for the first part alone.
//!
//! The first parts of one subscription run one after the other. The second
//! reaches the sources beside each other, at most as many at once as the
//! forwarding of one operation may, so a source that answers at once has its
//! copy however long another one hangs.

use crate::{
    copy_rule::{CopyDemand, CopyRule},
    copy_sender::CopySender,
    error::SubscriptionForwardingError,
    forwarded_claim::ForwardedClaim,
    mapping::CompanionState,
    participation::stays_local,
    service::SubscriptionForwardingService,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{entity_selector::EntitySelector, registration::ContextSourceRegistration, subscription::Subscription};
use andromeda_ngsi_ld_query::csr::expanded_entity_specification::ExpandedEntitySpecification;
use andromeda_registration::store::preselect::RegistrationPreselect;
use andromeda_subscription::{compilation::compile_csource_subscription, error::SubscriptionError, forwarding_hook::ForwardedCopy};
use chrono::{DateTime, Utc};
use futures::{FutureExt, StreamExt, stream};
use indexmap::IndexSet;
use std::{sync::Arc, time::Duration};
use tracing::{debug, warn};

/// Registrations read per round trip while the copies of a subscription that
/// selects entities by nothing are claimed.
const REGISTRATION_PAGE: u32 = 200;

/// What the database part of a step leaves to be sent.
pub(crate) enum Distribution {
    /// The companion mirrors the subscription, and every copy it calls for is
    /// recorded.
    Mirrored {
        /// The rule the companion gives copies by.
        rule: Box<CopyRule>,
        /// The registrations a copy is recorded at.
        recorded: Vec<Identifier>,
    },
    /// The subscription stays out of distributed operations, or came back to this
    /// tenant. It has no companion and no copy any more, and these are to be
    /// deleted at their sources.
    Withdrawn(Vec<ForwardedCopy>),
    /// The subscription does not exist.
    Gone,
}

impl SubscriptionForwardingService {
    /// Bring the companion of `local` and every copy of it up to date.
    ///
    /// A subscription that stays out of distributed operations has its companion
    /// and its copies withdrawn, and one an update brings into them is given a
    /// companion and its copies.
    ///
    /// # Errors
    ///
    /// Propagates the failure to bring the companion up to date or to record
    /// the missing copies, which leaves the companion owed. A copy that fails
    /// does not keep the others from being brought up to date, and the first
    /// such failure is returned.
    pub(crate) async fn follow_subscription(self: &Arc<Self>, local: &Identifier) -> Result<(), SubscriptionForwardingError> {
        match self.distribute(local, self.placement_lease).boxed().await? {
            Distribution::Mirrored { rule, recorded } => self.bring_copies(local, &recorded, &rule).await,
            Distribution::Withdrawn(copies) => {
                self.delete_at_sources(&copies).await;
                Ok(())
            }
            Distribution::Gone => Ok(()),
        }
    }

    /// Bring the companion of `local` up to date and claim every missing copy
    /// for `lease`, or withdraw both.
    ///
    /// # Errors
    ///
    /// As [`SubscriptionForwardingService::follow_subscription`], but for what
    /// is sent, since this sends nothing.
    pub(crate) async fn distribute(&self, local: &Identifier, lease: Duration) -> Result<Distribution, SubscriptionForwardingError> {
        let _step = self.lifecycle_steps.async_lock(local.clone()).await;
        let distributed = self.distribute_held(local, lease).boxed().await;
        if let Err(error) = &distributed
            && self.mappings.companion_of(local).await?.is_none()
        {
            debug!(subscription = %local, %error, "a subscription was deleted under a step; its deletion withdraws what it left");
            return Ok(Distribution::Gone);
        }
        distributed
    }

    /// [`SubscriptionForwardingService::distribute`] for the step that holds the
    /// lock of `local`. It fails when `local` is deleted meanwhile, which the
    /// deletion does not wait for.
    async fn distribute_held(&self, local: &Identifier, lease: Duration) -> Result<Distribution, SubscriptionForwardingError> {
        // The companion's debt is read before the subscription it is written
        // from, so an update committed in between stays owed.
        let Some(state) = self.mappings.companion_of(local).await? else {
            debug!(subscription = %local, "a step was asked for by a subscription that no longer exists");
            return Ok(Distribution::Gone);
        };
        let Some(stored) = self.lookup.get(&self.live_target, local).await? else {
            debug!(subscription = %local, "a step was asked for by a subscription that no longer exists");
            return Ok(Distribution::Gone);
        };
        let subscription = stored.subscription;
        if stays_local(&subscription, Utc::now()) || self.came_back(&state) {
            return Ok(Distribution::Withdrawn(self.withdraw(local, &state).await?));
        }
        let (companion, debt) = self.mirrored(&subscription, &state).await?;
        // Routed before the registrations are read, so one that starts to match
        // after the read is notified to a companion whose notifications arrive.
        self.router.register(&companion, &self.tenant).await?;
        let Some(stored) = self.stored_companion(&companion).await? else {
            debug!(subscription = %local, %companion, "a companion was deleted under a step");
            self.router.unregister(&companion).await?;
            return Ok(Distribution::Gone);
        };
        let compiled = compile_csource_subscription(&stored);
        let rule = CopyRule::new(compiled, state, &subscription);
        let mut recorded = self.recorded_at(local).await?;
        self.claim_every_missing(&subscription, &rule, &mut recorded, lease).await?;
        if let Some(debt) = debt {
            self.redirects.companion_updated(local, debt).await?;
        }
        Ok(Distribution::Mirrored {
            rule: Box::new(rule),
            recorded: recorded.into_iter().collect(),
        })
    }

    /// The companion `companion` as the store holds it, `None` when it was deleted,
    /// as it is with its subscription.
    async fn stored_companion(&self, companion: &Identifier) -> Result<Option<Subscription>, SubscriptionForwardingError> {
        match self.csource_subscriptions.get(&self.live_target, companion).await {
            Ok(stored) => Ok(Some(stored)),
            Err(SubscriptionError::NotFound { .. }) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// Whether the subscription recorded as `state` had passed through this
    /// tenant before it came here, as an operation on entities is found to have
    /// (clause 6.3.18). What it asks for reached this tenant with the one it is a
    /// copy of, and a further copy would go round between the same brokers
    /// without end, so it is placed nowhere.
    fn came_back(&self, state: &CompanionState) -> bool {
        self.federation.is_loop_detected(state.came_through.as_ref())
    }

    /// The rule the companion of `local` gives copies by, `None` when it does not
    /// mirror `local` as it stands or `local` is to have none. The step that
    /// brings the companion up to date then sees to every copy.
    ///
    /// The subscription is read before the companion's debt, so a companion that
    /// owes nothing mirrors at least what was read. A step that is bringing the
    /// companion up to date is waited for: it read the registrations before it
    /// clears the debt, and would miss the one a notification names meanwhile.
    ///
    /// # Errors
    ///
    /// Propagates the failure to read the subscription and its companion.
    pub(crate) async fn standing_rule(&self, local: &Identifier) -> Result<Option<Box<CopyRule>>, SubscriptionForwardingError> {
        let _step = self.lifecycle_steps.async_lock(local.clone()).await;
        Ok(self.mirrored_as_it_stands(local).await?.map(|(_, rule)| rule))
    }

    /// `local` with the rule its companion gives copies by, read as
    /// [`SubscriptionForwardingService::standing_rule`] says by the step of `local`
    /// that holds its lock.
    async fn mirrored_as_it_stands(&self, local: &Identifier) -> Result<Option<(Subscription, Box<CopyRule>)>, SubscriptionForwardingError> {
        let Some(stored) = self.lookup.get(&self.live_target, local).await? else {
            return Ok(None);
        };
        if stays_local(&stored.subscription, Utc::now()) {
            return Ok(None);
        }
        match self.mappings.companion_of(local).await? {
            Some(state) if state.debt.is_none() && !self.came_back(&state) => {
                let Some(companion) = &state.id else {
                    return Ok(None);
                };
                let Some(stored_companion) = self.stored_companion(companion).await? else {
                    return Ok(None);
                };
                let compiled = compile_csource_subscription(&stored_companion);
                let rule = Box::new(CopyRule::new(compiled, state, &stored.subscription));
                Ok(Some((stored.subscription, rule)))
            }
            Some(_) | None => Ok(None),
        }
    }

    /// Claim, under a claim of `lease`, a copy of `local` at each registration
    /// written since `since` that calls for one and has none. A companion that is
    /// behind is left to the step that brings it up to date, which compares it with
    /// every registration.
    ///
    /// The registrations are asked for first, by the subscription alone, since most
    /// subscriptions select the entities of none of them.
    ///
    /// # Errors
    ///
    /// Propagates the failure to read the subscription, its companion and the
    /// registrations, and to record a claim.
    pub(crate) async fn compare_companion(&self, local: &Identifier, since: DateTime<Utc>, lease: Duration) -> Result<(), SubscriptionForwardingError> {
        let _step = self.lifecycle_steps.async_lock(local.clone()).await;
        let Some(stored) = self.lookup.get(&self.live_target, local).await? else {
            return Ok(());
        };
        let candidates = self.candidates(&stored.subscription, Some(since)).await?;
        if candidates.is_empty() {
            return Ok(());
        }
        let Some((subscription, rule)) = self.mirrored_as_it_stands(local).await? else {
            return Ok(());
        };
        let mut recorded = self.recorded_at(local).await?;
        self.claim_missing_among(&subscription, candidates, &rule, &mut recorded, lease).await
    }

    /// The identifiers of the registrations written since `since` that have not
    /// expired.
    ///
    /// # Errors
    ///
    /// Propagates the registration store's failure.
    pub(crate) async fn written_since(&self, since: DateTime<Utc>) -> Result<Vec<Identifier>, SubscriptionForwardingError> {
        let every = RegistrationPreselect { entities: &[], geo: None };
        Ok(self.routing.find_matching_identifiers(&every, Some(since)).await?)
    }

    /// The registrations a copy of `local` is recorded at.
    async fn recorded_at(&self, local: &Identifier) -> Result<IndexSet<Identifier>, SubscriptionForwardingError> {
        Ok(self.mappings.forwarded_of(local).await?.into_iter().map(|copy| copy.registration).collect())
    }

    /// The identifiers of the registrations of the entities `subscription` selects,
    /// or of every one when it selects by nothing, that were written since `since`
    /// when it is given.
    async fn candidates(&self, subscription: &Subscription, since: Option<DateTime<Utc>>) -> Result<Vec<Identifier>, SubscriptionForwardingError> {
        let selectors = subscription.selection.entities.as_deref().unwrap_or_default();
        let entities: Vec<ExpandedEntitySpecification<'_>> = selectors.iter().map(EntitySelector::registration_specification).collect();
        let preselect = RegistrationPreselect {
            entities: &entities,
            geo: None,
        };
        Ok(self.routing.find_matching_identifiers(&preselect, since).await?)
    }

    /// Claim a copy of `subscription` at each of `candidates` that is to be given
    /// one and is not among `recorded`, adding each to it. A page of registrations
    /// is held at a time.
    async fn claim_missing_among(
        &self,
        subscription: &Subscription,
        mut candidates: Vec<Identifier>,
        rule: &CopyRule,
        recorded: &mut IndexSet<Identifier>,
        lease: Duration,
    ) -> Result<(), SubscriptionForwardingError> {
        candidates.retain(|registration| !recorded.contains(registration));
        for page in candidates.chunks(REGISTRATION_PAGE as usize) {
            let registrations = self.directory.get_active(page).await?;
            self.claim_missing_at(subscription, &registrations, rule, recorded, lease).await?;
        }
        Ok(())
    }

    /// Claim a copy of `subscription` at every registration of the tenant that
    /// is to be given one and is not among `recorded`, adding each to it.
    ///
    /// The registrations of the entities the subscription selects are found by
    /// them, and those without a copy are read. One that selects entities by
    /// nothing is matched against every registration. Either way a page of
    /// registrations is held at a time.
    async fn claim_every_missing(
        &self,
        subscription: &Subscription,
        rule: &CopyRule,
        recorded: &mut IndexSet<Identifier>,
        lease: Duration,
    ) -> Result<(), SubscriptionForwardingError> {
        if !subscription.selection.entities.as_deref().unwrap_or_default().is_empty() {
            let candidates = self.candidates(subscription, None).await?;
            return self.claim_missing_among(subscription, candidates, rule, recorded, lease).await;
        }
        let mut after: Option<Identifier> = None;
        loop {
            let page = self.directory.find_all_active(after.as_ref(), REGISTRATION_PAGE).await?;
            self.claim_missing_at(subscription, &page, rule, recorded, lease).await?;
            if page.len() < REGISTRATION_PAGE as usize {
                return Ok(());
            }
            after = page.last().map(|registration| registration.id.clone()); // clone: the cursor outlives the page it was read from
        }
    }

    /// Claim a copy of `subscription` at each of `registrations` that is to be
    /// given one and is not among `recorded`, adding each to it.
    async fn claim_missing_at(
        &self,
        subscription: &Subscription,
        registrations: &[ContextSourceRegistration],
        rule: &CopyRule,
        recorded: &mut IndexSet<Identifier>,
        lease: Duration,
    ) -> Result<(), SubscriptionForwardingError> {
        for registration in registrations {
            if !recorded.contains(&registration.id)
                && self.demand(rule, registration).await? == CopyDemand::Wanted
                && self.claim_placement(&subscription.id, registration, lease).await? == ForwardedClaim::Claimed
            {
                recorded.insert(registration.id.clone()); // clone: the registrations are only borrowed
            }
        }
        Ok(())
    }

    /// Bring the copy of `local` at each of `registrations` up to date.
    ///
    /// # Errors
    ///
    /// Returns the first failure, once every copy was tried.
    pub(crate) async fn bring_copies(
        self: &Arc<Self>,
        local: &Identifier,
        registrations: &[Identifier],
        rule: &CopyRule,
    ) -> Result<(), SubscriptionForwardingError> {
        let steps: Vec<_> = registrations
            .iter()
            .map(|registration| {
                self.bring_copy(local, registration, rule, CopySender::Step)
                    .map(move |outcome| (registration, outcome))
                    .boxed()
            })
            .collect();
        let mut settled = stream::iter(steps).buffer_unordered(self.federation.forwarding_concurrency().get());
        let mut outcome = Ok(());
        while let Some((registration, brought)) = settled.next().await {
            if let Err(error) = brought.map(drop) {
                warn!(subscription = %local, %registration, %error, "a reduced subscription copy could not be brought up to date");
                outcome = outcome.and(Err(error));
            }
        }
        outcome
    }
}
