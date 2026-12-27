//! Re-assembling an inbound notification for the local subscriber (clause 5.8.6).
//!
//! A notification arriving under a forwarded copy's identifier is copied for
//! the local subscription. Each entity in its `data` is read into the model
//! under the context it was written in and reduced to the Attributes the
//! registration of its sender covers (clause 4.3.6.1). Unless entities may be
//! split, the sender has decided the filters its copy carries and the entity
//! is relayed as the sender matched it, unless its copy was behind when it did.
//! When they may be split, the entity is completed on the model from this
//! broker's own copy and from every other registered source that holds it (never
//! the sender, which already supplied its part), and this broker drops the
//! entities that fail those filters. An entity the sender deleted and another of
//! them still holds is not reported as deleted. Whatever remains is written the
//! way a notification of the local subscription writes a local entity, with the
//! previous values the sender reported when the local subscription asks for them
//! (`showChanges`), and delivered to the local endpoint under the local
//! subscription's identifier.

use crate::{
    carried_filters::{CarriedFilters, FilterDecider},
    error::SubscriptionForwardingError,
    forwarded_claim::{HeldCopy, SettledPlacement},
    forwarding_invariant::ForwardingInvariant,
    inbound::{InboundData, InboundNotification},
    mapping::{NotifyingCopy, NotifyingRecord},
    notification_narrowing::{narrow_entity, notified_part},
    received_entity::read_notified,
    redirect_ledger::CopyStanding,
    reduced_copy::FilterCarriage,
    relay_admission::{is_selected, may_be_asked_for},
    relayed_entities::RelayedEntities,
    sender_coverage::covered_part,
    service::SubscriptionForwardingService,
};
use andromeda_delivery::{endpoint::transport::parse_endpoint_transport, notification_context::NotificationContext, request::NotificationDelivery};
use andromeda_entity::query::attribute_expansion::AttributeExpansions;
use andromeda_federation::split_entities::SplitEntities;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_compaction::entity_compactor::EntityCompactor;
use andromeda_ngsi_ld_entity::document::EntityDocument;
use andromeda_ngsi_ld_expansion::{entity_expansion::EntityExpansion, received_state::ReceivedDocument};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{
    entity::Entity,
    received::{ContextualEntity, ReceivedElement},
    registration::ContextSourceRegistration,
    subscription::Subscription,
};
use andromeda_ngsi_ld_render::{geometry_selection::GeometrySelection, notification_data::DataShape};
use andromeda_subscription::{
    compilation::compile_subscription,
    compiled::CompiledSubscription,
    notification_slot::{NotificationOutcome, NotificationSlot, NotificationSlotGate},
    outcome_tally::OutcomeTally,
};
use chrono::{DateTime, Utc};
use tracing::{debug, warn};

impl SubscriptionForwardingService {
    /// What of one notified entity is relayed: the part its sender's
    /// registration covers (clause 4.3.6.1), and only when the local
    /// subscription admits it (clause 5.8.6).
    ///
    /// Without split entities the source decided the filters on the entity as
    /// it holds it, so only the selectors are decided here, on what it notified
    /// before that is narrowed to what the registration covers. An outdated copy
    /// leaves open what the source decided, so the filters and whether the
    /// change is one the subscription asks for are decided here as well, and a
    /// source whose version lacks a filter leaves the filters to this broker.
    /// With split entities the covered part is completed from this
    /// broker and every other holder, and both are decided on the completed
    /// entity.
    async fn relayed_document(
        &self,
        part: ReceivedDocument,
        reading: &ReassemblyReading<'_, '_>,
    ) -> Result<Option<ReceivedDocument>, SubscriptionForwardingError> {
        if reading.standing == CopyStanding::Outdated && !may_be_asked_for(reading.compiled, &part) {
            return Ok(None);
        }
        match reading.completion {
            SplitEntities::Complete => {
                let admitted = is_selected(reading.compiled, &part.document)
                    && match (reading.standing, reading.decider) {
                        (CopyStanding::UpToDate, FilterDecider::Source) => true,
                        (CopyStanding::Outdated, _) | (CopyStanding::UpToDate, FilterDecider::ThisBroker) => {
                            self.meets_filters(reading.compiled, &part.document).await?
                        }
                    };
                Ok(admitted.then(|| covered_part(part, reading.sender)).flatten())
            }
            SplitEntities::Split => {
                let Some(part) = covered_part(part, reading.sender) else {
                    return Ok(None);
                };
                let Some(completed) = self.reassemble_entity(part, &reading.sender.id, reading.local_context).await? else {
                    return Ok(None);
                };
                let admitted = is_selected(reading.compiled, &completed.document) && self.meets_filters(reading.compiled, &completed.document).await?;
                Ok(admitted.then_some(completed))
            }
        }
    }

    /// Every entity of an inbound notification re-assembled for the local
    /// subscription, in the local subscription's terms; an entity that cannot
    /// be read, that its sender's registration covers nothing of, or that the
    /// local subscription does not admit, leaves the copy (clause 5.8.6).
    async fn reassembled_entities(
        &self,
        received: &[ReceivedElement<ContextualEntity>],
        reading: &ReassemblyReading<'_, '_>,
        local: &Identifier,
    ) -> Result<RelayedEntities, SubscriptionForwardingError> {
        let local_terms = self.engine.prepare_term_context(reading.local_context);
        let mut local_expansions = AttributeExpansions::new(&self.engine, &local_terms);
        let mut data = RelayedEntities::with_capacity(received.len());
        for element in received {
            let contextual = match element {
                ReceivedElement::Read(contextual) => contextual,
                ReceivedElement::Refused(refusal) => {
                    warn!(subscription = %local, %refusal, "inbound notification carried an entity that is refused");
                    continue;
                }
            };
            let part = match read_notified(&self.engine, reading.inbound, contextual, self.federation.received_entity_values()).await {
                Ok(part) => part,
                Err(refusal) => {
                    warn!(subscription = %local, %refusal, "inbound notification carried an entity that does not read");
                    continue;
                }
            };
            let Some(ReceivedDocument {
                document,
                system_times,
                previous,
            }) = self
                .relayed_document(part, reading)
                .await?
                .and_then(|part| notified_part(part, reading.compiled))
            else {
                continue;
            };
            let mut entity = match reading.local_compactor.document_entity(&document).await {
                Ok(entity) => entity,
                Err(error) => {
                    warn!(subscription = %local, %error, "a re-assembled entity does not compact under the local context");
                    continue;
                }
            };
            system_times.restore(&mut entity);
            // The typed entity always holds its `id` and `type`; the projection
            // is applied to both as the copy is written.
            narrow_entity(&mut entity, reading.compiled, &mut local_expansions).await?;
            let previous = self.relayed_previous(previous.as_ref(), reading, local).await;
            data.push(entity, previous);
        }
        Ok(data)
    }

    /// The instances a relayed entity held before the change, as its source
    /// reported them, in the local subscription's terms: only when the local
    /// subscription asks for them (Table 5.2.14-1 `showChanges`). Previous
    /// values that do not compact under the local context leave the entity
    /// without them, as an entity whose previous values do not exist.
    async fn relayed_previous(&self, previous: Option<&EntityDocument>, reading: &ReassemblyReading<'_, '_>, local: &Identifier) -> Option<Entity> {
        if !reading.compiled.notification_show_changes {
            return None;
        }
        match reading.local_compactor.document_entity(previous?).await {
            Ok(previous) => Some(previous),
            Err(error) => {
                warn!(subscription = %local, %error, "the previous values of a relayed entity do not compact under the local context");
                None
            }
        }
    }

    /// Settle the claim of the copy `remote`, whose source `sender` just showed
    /// that it holds it. Without that, a refusal of the copy sent again would have
    /// it deleted. A copy it replaces is owed its deletion, and what the source
    /// notifies under that one is refused, so each later change reaches the
    /// subscriber once.
    async fn settle_notified(&self, local: &Identifier, sender: &Identifier, remote: &Identifier) -> Result<(), SubscriptionForwardingError> {
        let settled = SettledPlacement {
            claimed: remote.clone(), // clone: the settlement names the identifier twice, as claimed and as the source holds it
            assigned: remote.clone(),
            held: HeldCopy::EarlierSend,
        };
        self.mappings.settle_forwarded(local, sender, &settled).await?;
        debug!(subscription = %local, %sender, %remote, "a source notified under a copy it had not answered for, so it holds it");
        Ok(())
    }

    /// Handle a notification arriving under a forwarded copy's identifier.
    ///
    /// # Errors
    ///
    /// Returns [`SubscriptionForwardingError::UnknownSubscription`] when the
    /// notification's identifier maps to no local subscription. Propagates the
    /// mapping-store, subscription-store, registration-store, JSON-LD, local
    /// entity read and federation failures raised while re-assembling the
    /// entities, and
    /// [`SubscriptionForwardingError::Internal`] when a notification identifier
    /// cannot be minted, an entity cannot be rendered, or the local
    /// subscription's endpoint names no deliverable transport.
    pub async fn handle_notification(&self, notification: &InboundNotification, context: &ContextSpec) -> Result<(), SubscriptionForwardingError> {
        let unknown = || SubscriptionForwardingError::UnknownSubscription {
            subscription: notification.subscription_id.clone(), // clone: the returned error outlives the borrowed notification
        };
        let NotifyingCopy { local, sender, record } = self.mappings.notifying_copy(&notification.subscription_id).await?.ok_or_else(unknown)?;
        match record {
            NotifyingRecord::Settled => {}
            NotifyingRecord::Claimed => self.settle_notified(&local, &sender, &notification.subscription_id).await?,
        }
        // Every forwarded copy asks its source for `application/json`, so its
        // notifications carry an Entity array (Table 5.3.1-1); a
        // FeatureCollection names no Entity this copy can be re-assembled from.
        let InboundData::Entities(received) = &notification.data else {
            warn!(subscription = %local, sender = %sender, "inbound notification carried a FeatureCollection its forwarded copy did not ask for");
            return Ok(());
        };
        let Some(stored) = self.lookup.get(&self.live_target, &local).await? else {
            debug!(subscription = %local, "notification for a forwarded copy whose local subscription no longer exists");
            return Ok(());
        };
        let Some(registration) = self.stored_registration(&sender).await? else {
            debug!(subscription = %local, sender = %sender, "notification for a forwarded copy whose registration no longer exists");
            return Ok(());
        };
        // Read after the subscription, so an update committed between the two is
        // one the copy owes.
        let recorded = self.mappings.standing_of(&notification.subscription_id).await?.ok_or_else(unknown)?;
        let compiled = compile_subscription(&stored, self.entity_query.language_targeting().matching());
        let subscription = stored.subscription;
        let standing = standing_when_notified(recorded, notification.notified_at, &subscription);
        // Clause 5.8.6: the copy is delivered under the local subscription's
        // `jsonldContext`. The sender spelled its part under the context of the
        // copy it holds, and every part is read into the model under the
        // context it was written in before the parts are merged and the result
        // is written under the local context.
        let local_context = ContextSpec::for_subscription_context(subscription.delivery.jsonld_context.as_ref());
        let inbound = match EntityExpansion::prepare(&self.engine, context).await {
            Ok(inbound) => inbound.bounded_as_received(self.federation.received_entity_values()),
            Err(error) => {
                warn!(subscription = %local, %error, "inbound notification names a context its entities cannot be read under");
                return Ok(());
            }
        };
        let completion = self.federation.split_entities(subscription.delivery.split_entities);
        let filters = CarriedFilters::at(&registration, &subscription, FilterCarriage::for_split(completion))?;
        let context_compactor = self.engine.compactor(&local_context);
        let local_compactor = EntityCompactor::new(&context_compactor);
        let reading = ReassemblyReading {
            sender: &registration,
            standing,
            decider: filters.decider(),
            completion,
            compiled: &compiled,
            inbound: &inbound,
            local_context: &local_context,
            local_compactor: &local_compactor,
        };
        let data = self.reassembled_entities(&received.0, &reading, &local).await?;
        if data.is_empty() {
            debug!(subscription = %local, "re-assembled notification carries no entity; nothing delivered");
            return Ok(());
        }

        let endpoint = &subscription.notification.endpoint;
        let transport = parse_endpoint_transport(endpoint.uri.url(), endpoint.notifier_info.as_deref()).map_err(ForwardingInvariant::LocalEndpoint)?;
        let context = NotificationContext::resolve(subscription.delivery.jsonld_context.as_ref(), &self.engine).await?;
        let delivery = NotificationDelivery::builder()
            .endpoint_uri(endpoint.uri.url())
            .accept(endpoint.accept)
            .receiver_info(endpoint.receiver_info.as_deref())
            .context(&context)
            .tenant(self.tenant.tenant_name())
            .timeout(endpoint.timeout.as_ref())
            .subscription_id(&local)
            .build();
        let shape = DataShape {
            media_type: delivery.content_type(),
            selection: GeometrySelection::new(None, subscription.filters.dataset_id.as_deref().unwrap_or_default()),
            context: delivery.body_context(),
        };
        let written = self.written_relay(&compiled, &subscription, &local_context, &data, shape).await?;
        // Clause 5.8.1.4: no notification is sent once `expiresAt` is reached.
        // Re-assembling the copy reads this broker and the other holders, so
        // the local subscription is admitted at the instant its `notifiedAt`
        // carries, not at the instant the copy arrived.
        let generated_at = Utc::now();
        if !subscription.lifecycle.standing.notifies_at(generated_at) {
            debug!(subscription = %local, "re-assembled notification dropped: the local subscription is no longer notified");
            return Ok(());
        }
        let request = delivery.notification(written, generated_at).map_err(ForwardingInvariant::WrittenNotification)?;
        // Clause 5.2.12 `throttling` and Table 5.2.15-1 `cooldown` gate every
        // notification the local subscription sends, and a re-assembled copy is
        // no less one of them: it goes to the subscriber's own endpoint, under
        // the local subscription's own identifier, and it writes the same
        // `last_failure` and `last_notification` that suppress the
        // subscription's other notifications. The slot is claimed only once
        // the copy is ready to send, so a copy that failed before it was sent
        // spends no slot and the sender's retry is delivered.
        let gate = NotificationSlotGate::at(generated_at, compiled.cadence(), compiled.endpoint_cooldown.as_ref());
        let record = match self.accounting.claim_notification_slot(&self.live_target, &local, gate).await? {
            NotificationSlot::Claimed(record) => record,
            NotificationSlot::Suppressed(_) => {
                debug!(subscription = %local, "re-assembled notification suppressed by the subscription's throttling or its endpoint's cooldown");
                return Ok(());
            }
        };
        let outcome = if self.transport.deliver(&transport, &request).await.is_delivered() {
            NotificationOutcome::Success
        } else {
            NotificationOutcome::Failure
        };
        self.accounting
            .record_outcomes(&self.live_target, &local, OutcomeTally::new(outcome, record))
            .await?;
        Ok(())
    }
}

/// The standing of a copy when its source notified under it at `notified_at`,
/// given the one it has now, `recorded`.
///
/// A source decides the filters its copy carries as it notifies, and a
/// notification can arrive after the source has taken an update, since it was on
/// its way or is delivered again. One generated before `subscription` was last
/// written was so decided by an earlier state of it.
fn standing_when_notified(recorded: CopyStanding, notified_at: DateTime<Utc>, subscription: &Subscription) -> CopyStanding {
    if notified_at < subscription.lifecycle.modified_at {
        CopyStanding::Outdated
    } else {
        recorded
    }
}

/// How the entities of one inbound notification are read for the local
/// subscription.
struct ReassemblyReading<'r, 'c> {
    /// The registration of the source that sent the notification, which
    /// bounds what is taken of each entity (clause 4.3.6.1).
    sender: &'r ContextSourceRegistration,
    /// Whether the copy the source evaluated holds the local subscription as it
    /// stands.
    standing: CopyStanding,
    /// Which broker decides the filters of the local subscription on what the
    /// copy notifies.
    decider: FilterDecider,
    /// Whether the entities are completed from their other holders.
    completion: SplitEntities,
    /// The local subscription, which decides what the copy carries.
    compiled: &'r CompiledSubscription,
    /// The notification's context, its entities read under it.
    inbound: &'r EntityExpansion<'c>,
    /// The local subscription's context.
    local_context: &'r ContextSpec,
    /// The compactor of the local subscription's context.
    local_compactor: &'r EntityCompactor<'c>,
}
