//! The companion context source registration subscription of a local
//! subscription (clauses 5.8.1.4 and 5.8.2.4).
//!
//! A local subscription that is not `localOnly` is mirrored by a registration
//! subscription over the same entities, attributes, context source filter and
//! `datasetId` whose notifications reach this broker's receiver; those
//! notifications drive the reduced copies placed at the matching context
//! sources. An update of the original is owed to its companion as it is to every
//! copy.

use crate::{
    error::SubscriptionForwardingError,
    mapping::CompanionState,
    minted_subscription_id::mint_subscription_id,
    receiver::ReceiverEndpoint,
    redirect_ledger::DebtKey,
    service::SubscriptionForwardingService,
};
use andromeda_jsonld::user_context_admission::AdmittedContext;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{
    clearable::Clearable,
    notification_request::NotificationRequest,
    subscription::{Subscription, SubscriptionType},
    subscription_request::SubscriptionRequest,
    written_subscription_terms::WrittenSubscriptionTerms,
};
use andromeda_subscription::{
    creation_origin::CreationOrigin,
    error::SubscriptionError,
    subscription_context::SubscriptionContext,
    subscription_invariant::SubscriptionInvariant,
};
use tracing::{debug, warn};

/// The companion fragment mirroring `subscription` (clause 5.11.2): the same
/// entity selectors, watched attributes, notified attributes, context source
/// filter and `datasetId`, matched against registrations rather than
/// entities, notifying this broker.
///
/// The `csf` is mirrored because Table 5.2.12-1 has it "met by Context Source
/// Registrations describing Context Sources to be used for Entity
/// Subscriptions", and clause 5.11.2.4 matches a registration to the companion
/// only where it is met. The `datasetId` is mirrored because clause 5.12
/// matches a registration listing `datasetId`s only when it shares one, and
/// clause 4.3.6.1 has every constraint a registration specifies respected.
/// Each mirrored member the subscription does not hold
/// is the NGSI-LD Null, so an update leaves the companion holding what the
/// subscription holds and nothing it deleted.
///
/// # Errors
///
/// Returns [`SubscriptionError::Internal`] when a stored name has no written
/// spelling, which the store never holds.
fn companion_request(subscription: &Subscription, receiver: &ReceiverEndpoint) -> Result<SubscriptionRequest, SubscriptionError> {
    let terms = WrittenSubscriptionTerms::try_from(subscription).map_err(SubscriptionInvariant::from)?;
    Ok(SubscriptionRequest {
        entities: Clearable::replacing(terms.entities),
        watched_attributes: Clearable::replacing(terms.watched_attributes),
        csf: Clearable::replacing(terms.csf),
        dataset_id: Clearable::replacing(subscription.filters.dataset_id.clone()),
        notification: Some(NotificationRequest {
            attributes: terms.attributes,
            endpoint: Some(receiver.notification_endpoint()),
            ..NotificationRequest::default()
        }),
        ..SubscriptionRequest::default()
    })
}

/// The create body of the companion mirroring `subscription` under the
/// identifier `id`: the companion fragment without its deletions, which a
/// create refuses (clause 5.2.1), with the identifier and the type.
///
/// # Errors
///
/// As [`companion_request`].
fn companion_creation(subscription: &Subscription, receiver: &ReceiverEndpoint, id: Identifier) -> Result<SubscriptionRequest, SubscriptionError> {
    Ok(SubscriptionRequest {
        id: Some(id),
        type_: Some(SubscriptionType),
        ..companion_request(subscription, receiver)?.without_deletions()
    })
}

impl SubscriptionForwardingService {
    /// Create the companion of `subscription`, linked to it by its creation, and
    /// answer it with the debt that has the copies it calls for placed.
    ///
    /// A step that ends right after the creation leaves a companion the next one
    /// finds linked. One that cannot be owed the copies mirrors nothing the store
    /// brings up to date, so it is deleted again.
    ///
    /// # Errors
    ///
    /// Propagates the failure to write or admit the companion, and to link it.
    async fn create_companion(&self, subscription: &Subscription) -> Result<(Identifier, Option<DebtKey>), SubscriptionForwardingError> {
        let request = companion_creation(subscription, &self.receiver, mint_subscription_id()?)?;
        let admitted = self
            .csource_subscriptions
            .admission()
            .admit(request, SubscriptionContext::CoreOnly.spec())
            .await?;
        let id = self
            .csource_subscriptions
            .create_for(
                &self.live_target,
                admitted,
                SubscriptionContext::CoreOnly,
                CreationOrigin::Mirroring(&subscription.id),
            )
            .await?;
        match self.mappings.link_companion(&subscription.id, &id).await {
            Ok(debt) => {
                debug!(subscription = %subscription.id, companion = %id, "companion context source registration subscription created");
                Ok((id, debt))
            }
            Err(error) => {
                if let Err(error) = self.csource_subscriptions.delete(&self.live_target, &id).await {
                    warn!(subscription = %subscription.id, companion = %id, %error, "a companion subscription that was not linked could not be deleted");
                }
                Err(error)
            }
        }
    }

    /// The companion mirroring `subscription` as it stands, with the debt that
    /// ends once every copy it calls for is recorded: the one of `state`, updated
    /// when it is owed an update, or a new one when none is linked or the store
    /// does not hold it. An updated companion notifies the current receiver.
    ///
    /// # Errors
    ///
    /// Propagates the failure to write the companion and to link a new one.
    pub(crate) async fn mirrored(
        &self,
        subscription: &Subscription,
        state: &CompanionState,
    ) -> Result<(Identifier, Option<DebtKey>), SubscriptionForwardingError> {
        if let Some(companion) = &state.id {
            if state.debt.is_none() {
                return Ok((companion.clone(), None)); // clone: the state stays with the caller, which reads the rest of it
            }
            let request = companion_request(subscription, &self.receiver)?;
            match self
                .csource_subscriptions
                .update(&self.live_target, companion, request, &AdmittedContext::core_only(), None)
                .await
            {
                Ok(()) => return Ok((companion.clone(), state.debt)), // clone: the state stays with the caller, which reads the rest of it
                Err(SubscriptionError::NotFound { .. }) => {
                    debug!(subscription = %subscription.id, %companion, "companion subscription is gone; provisioning a new one");
                    self.router.unregister(companion).await?;
                }
                Err(other) => return Err(other.into()),
            }
        }
        let (companion, linked) = self.create_companion(subscription).await?;
        Ok((companion, state.debt.or(linked)))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        companion::{companion_creation, companion_request},
        receiver::ReceiverEndpoint,
    };
    use andromeda_ngsi_ld_model::subscription::Subscription;
    use sonic_rs::{JsonContainerTrait, JsonValueMutTrait, Value, json};
    use url::Url;

    /// A stored context source filter selecting the registrations whose `tier`
    /// is "gold", its property term expanded.
    const GOLD_TIER: &str = r#""https://uri.etsi.org/ngsi-ld/default-context/tier"=="gold""#;

    fn receiver() -> ReceiverEndpoint {
        ReceiverEndpoint::from_advertised(&Url::parse("http://broker-a:1056").expect("valid URL")).expect("receiver")
    }

    /// A local subscription holding the members of `members`, an object, beside
    /// its notification and its generated members.
    fn local_subscription(members: &Value) -> Subscription {
        let mut document = json!({
            "id": "urn:ngsi-ld:Subscription:local",
            "type": "Subscription",
            "notification": {"endpoint": {"uri": "http://subscriber/notify"}},
            "status": "active",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        });
        if let (Some(target), Some(members)) = (document.as_object_mut(), members.as_object()) {
            for (key, value) in members {
                target.insert(key, value.clone());
            }
        }
        sonic_rs::from_value(&document).expect("valid subscription")
    }

    /// Clauses 5.11.2 and 5.2.12: the companion is created with the
    /// subscription's selectors, notified attributes, `csf` and `datasetId`,
    /// notifying this broker, and with no NGSI-LD Null, which a create refuses.
    #[test]
    fn the_companion_mirrors_the_selection_and_notifies_the_receiver() {
        let subscription = local_subscription(&json!({
            "entities": [{"type": "https://example.org/Vehicle"}],
            "watchedAttributes": ["https://example.org/speed"],
            "csf": GOLD_TIER,
            "datasetId": ["urn:ngsi-ld:Dataset:a", "@none"],
            "notification": {"attributes": ["https://example.org/speed"], "endpoint": {"uri": "http://subscriber/notify"}}
        }));
        let request = companion_creation(&subscription, &receiver(), "urn:ngsi-ld:Subscription:forwarded-1".parse().expect("valid URI"))
            .expect("the companion is writable");
        pretty_assertions::assert_eq!(
            sonic_rs::to_string(&request)
                .and_then(|text| sonic_rs::from_str::<Value>(&text))
                .expect("the request writes"),
            json!({
                "id": "urn:ngsi-ld:Subscription:forwarded-1",
                "type": "Subscription",
                "entities": [{"type": "https://example.org/Vehicle"}],
                "watchedAttributes": ["https://example.org/speed"],
                "csf": GOLD_TIER,
                "datasetId": ["urn:ngsi-ld:Dataset:a", "@none"],
                "notification": {
                    "attributes": ["https://example.org/speed"],
                    "endpoint": {"uri": "http://broker-a:1056/ngsi-ld/andromeda/v1/notifications", "accept": "application/json"}
                }
            })
        );
        let unfiltered = companion_creation(
            &local_subscription(&json!({"entities": [{"type": "https://example.org/Vehicle"}]})),
            &receiver(),
            "urn:ngsi-ld:Subscription:forwarded-2".parse().expect("valid URI"),
        )
        .expect("the companion is writable");
        assert!(unfiltered.deleted_members().next().is_none(), "{unfiltered:?}");
    }

    /// Clause 5.5.8: the companion update deletes each mirrored member the
    /// subscription no longer holds, so a deleted `csf`, `datasetId` or
    /// `watchedAttributes` stops narrowing the registrations the companion
    /// matches.
    #[test]
    fn the_companion_update_deletes_what_the_subscription_no_longer_holds() {
        let subscription = local_subscription(&json!({"entities": [{"type": "https://example.org/Vehicle"}]}));
        let fragment = sonic_rs::to_string(&companion_request(&subscription, &receiver()).expect("the companion is writable"))
            .and_then(|text| sonic_rs::from_str::<Value>(&text))
            .expect("the fragment writes");
        pretty_assertions::assert_eq!(fragment["entities"], json!([{"type": "https://example.org/Vehicle"}]));
        pretty_assertions::assert_eq!(fragment["watchedAttributes"], json!(["urn:ngsi-ld:null"]));
        pretty_assertions::assert_eq!(fragment["csf"], json!("urn:ngsi-ld:null"));
        pretty_assertions::assert_eq!(fragment["datasetId"], json!(["urn:ngsi-ld:null"]));
        let filtered =
            local_subscription(&json!({"watchedAttributes": ["https://example.org/speed"], "csf": GOLD_TIER, "datasetId": ["urn:ngsi-ld:Dataset:a"]}));
        let fragment = sonic_rs::to_string(&companion_request(&filtered, &receiver()).expect("the companion is writable"))
            .and_then(|text| sonic_rs::from_str::<Value>(&text))
            .expect("the fragment writes");
        pretty_assertions::assert_eq!(fragment["entities"], json!(["urn:ngsi-ld:null"]));
        pretty_assertions::assert_eq!(fragment["csf"], json!(GOLD_TIER));
        pretty_assertions::assert_eq!(fragment["datasetId"], json!(["urn:ngsi-ld:Dataset:a"]));
    }
}
