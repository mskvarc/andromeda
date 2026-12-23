//! What every reduced copy of a subscription is written with, and the
//! notifications of the companion that report which registrations changed
//! (clause 5.8.1.4, `localOnly=false`).

use crate::{
    copy_step::StepNeed,
    error::SubscriptionForwardingError,
    inbound::InboundCsourceNotification,
    reduced_copy::FilterCarriage,
    service::SubscriptionForwardingService,
    step_runner::step_of,
};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_compaction::name_compaction::NameCompaction;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{received::ReceivedElement, registration::ContextSourceRegistration, subscription::Subscription};
use std::sync::Arc;
use tracing::{debug, warn};

/// How every copy of one subscription is written, whichever request or
/// notification led to its placement or update.
pub(crate) struct CopyForm {
    /// How the copy carries the subscription's filters, as its resolved
    /// `splitEntities` prescribes.
    pub(crate) carriage: FilterCarriage,
    /// The `@context` the copy's terms are written under, the subscription's
    /// own `jsonldContext`.
    pub(crate) context: ContextSpec,
}

impl SubscriptionForwardingService {
    /// Look a registration up by identifier.
    pub(crate) async fn stored_registration(&self, registration: &Identifier) -> Result<Option<ContextSourceRegistration>, SubscriptionForwardingError> {
        self.directory.get(registration).await.map_err(SubscriptionForwardingError::from)
    }

    /// How every copy of `subscription` is written.
    pub(crate) fn copy_form(&self, subscription: &Subscription) -> CopyForm {
        CopyForm {
            carriage: FilterCarriage::for_split(self.federation.split_entities(subscription.delivery.split_entities)),
            context: ContextSpec::for_subscription_context(subscription.delivery.jsonld_context.as_ref()),
        }
    }

    /// The compaction of `context`, which spells the filters of a copy written under it.
    ///
    /// # Errors
    ///
    /// Returns [`SubscriptionForwardingError::JsonLd`] when the context does not resolve or does not process.
    pub(crate) async fn names_of(&self, context: &ContextSpec) -> Result<NameCompaction, SubscriptionForwardingError> {
        Ok(NameCompaction::new(self.engine.compactor(context).processed_context().await?))
    }

    /// Handle a notification of a companion subscription: every registration it
    /// names is given, updated on, or relieved of a reduced copy.
    ///
    /// The notification says which registrations changed. What each is to hold
    /// is decided from the registration, the subscription and the copy as the
    /// stores hold them (clause 5.8.1.4): the notification writes a registration
    /// compacted under the companion's `@context`, while the stored subscription
    /// names its entity types and attributes expanded, and a later change may
    /// have overtaken it.
    ///
    /// Nothing is lost when the sources are not waited for: a copy that is
    /// missing is claimed here, and the change of a registration owed an update
    /// to each copy held there. A companion that owes an update itself has the
    /// step that brings it up to date see to every registration it matches.
    ///
    /// # Errors
    ///
    /// Returns [`SubscriptionForwardingError::UnknownSubscription`] when the
    /// notification names a companion this broker holds no local subscription
    /// for. Propagates the mapping-store, registration-store and
    /// subscription-store failures raised while looking at the registrations,
    /// once every one it names was looked at.
    pub async fn handle_csource_notification(self: &Arc<Self>, notification: &InboundCsourceNotification) -> Result<(), SubscriptionForwardingError> {
        let Some(local) = self.mappings.local_of_companion(&notification.subscription_id).await? else {
            return Err(SubscriptionForwardingError::UnknownSubscription {
                subscription: notification.subscription_id.clone(), // clone: the returned error outlives the borrowed notification
            });
        };
        let Some(rule) = self.standing_rule(&local).await? else {
            debug!(subscription = %local, "a companion was notified before it mirrored its subscription");
            return Ok(());
        };
        let mut needing = Vec::new();
        let mut outcome = Ok(());
        for element in &notification.data {
            let notified = match element {
                ReceivedElement::Read(registration) => &registration.id,
                ReceivedElement::Refused(refusal) => {
                    warn!(subscription = %local, %refusal, "companion notification carried a registration that does not parse");
                    continue;
                }
            };
            match self.needs_step(&local, notified, &rule, notification.trigger_reason).await {
                Ok(StepNeed::Needed) => needing.push(notified.clone()), // clone: the step outlives the notification
                Ok(StepNeed::Unneeded) => {}
                Err(error) => {
                    warn!(subscription = %local, registration = %notified, %error, "a registration named by a companion notification could not be looked at");
                    outcome = outcome.and(Err(error));
                }
            }
        }
        if !needing.is_empty() {
            let service = Arc::clone(self);
            self.steps
                .run(step_of(async move { service.bring_copies(&local, &needing, &rule).await }))
                .await;
        }
        outcome
    }
}
