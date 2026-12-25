//! Entity event notification evaluation: which compiled subscriptions a
//! committed change reaches, and the delivery of one notification to each.

/// Why notifying one subscription failed, and the failed attempts of one change.
pub mod attempt_failure;
/// Who one committed change is evaluated for, and what its filters admit.
mod change_audience;
/// The entity state a change event is notified with.
mod change_payload;
/// Why a queued delivery is retried or failed.
mod delivery_failure;
/// Delivery of a durably queued event through the processor.
mod durable_delivery;
/// Which identifier a notification carries.
mod notification_identity;
pub(crate) mod payload;
/// Notifying one subscription of one committed entity change.
mod subscription_notification;

use crate::{
    error::NotificationError,
    outcome_batching::OutcomeBatcher,
    pending_change::{PendingChange, PendingCommits},
    processor::{
        attempt_failure::{FailedAttempts, NotificationAttemptFailure},
        change_audience::{ChangeAudience, addressed, admitted_by_entity_filters, changed_states, in_force_versions, owed_since_commit},
        change_payload::notified_state,
        notification_identity::NotificationIdentity,
        payload::cache::NotificationCompactionCache,
        subscription_notification::{NotifiedChange, SubscriptionNotified},
    },
};
use andromeda_context_commit::{change_event::ChangeEvent, context_change_event::ContextChangeEvent, store_instant::StoreInstant};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_delivery::{
    dispatch::TransportDispatcher,
    endpoint::{
        error::EndpointParseError,
        transport::{EndpointTransport, parse_endpoint_transport},
    },
    failure_class::FailureClass,
};
use andromeda_entity::{error::EntityError, port::entity_state_reader::EntityStateReader, query::EntityQueryService};
use andromeda_fan_out::bounded::fan_out_unordered;
use andromeda_jsonld::engine::processor::JsonLdEngine;
use andromeda_ngsi_ld_entity::queried::linked_states::LinkedStates;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::{filter::Filter, name_stage::Expanded};
use andromeda_retry::retry_delay::RetryDelay;
use andromeda_subscription::{
    cache::SubscriptionCache,
    change_readings::{ChangeReadings, ChangedStates},
    compiled::CompiledSubscription,
    error::SubscriptionError,
    geo_routing::Placement,
    notification_slot::Withholding,
    store::{notification_accounting::NotificationAccounting, subscription_lookup::SubscriptionLookup},
};
use andromeda_tenancy::tenant_ref::TenantRef;
use chrono::Utc;
use futures::StreamExt;
use std::{cmp, sync::Arc};
use tracing::{debug, warn};

/// Subscriptions one committed change notifies at once.
const NOTIFICATION_CONCURRENCY: usize = 20;

/// Parse the endpoint and notifier info of a compiled subscription into its
/// transport binding.
///
/// # Errors
///
/// Returns the parse failure, logged at debug level, when the stored endpoint
/// is not deliverable.
fn compiled_transport(subscription: &CompiledSubscription) -> Result<EndpointTransport, EndpointParseError> {
    parse_endpoint_transport(&subscription.endpoint_uri, subscription.endpoint_notifier_info.as_deref())
        .inspect_err(|error| debug!(subscription = %subscription.id, %error, "Compiled subscription endpoint is no longer deliverable"))
}

/// Fold the notifications of one committed change into its aggregate
/// outcome: each failure under its class, and of the notifications a window
/// withheld, the longest wait; a subscription owed nothing contributes
/// nothing.
fn aggregate_delivery_outcomes(notified: Vec<SubscriptionNotified>) -> NotificationEvaluationOutcome {
    notified.into_iter().fold(NotificationEvaluationOutcome::default(), |mut outcome, notified| {
        match notified {
            SubscriptionNotified::Delivered => outcome.delivered += 1,
            SubscriptionNotified::Failed(failure) => match failure.class() {
                FailureClass::Unavailable => FailedAttempts::count(&mut outcome.unavailable, failure),
                FailureClass::ServerError => FailedAttempts::count(&mut outcome.server_error, failure),
                FailureClass::Permanent => FailedAttempts::count(&mut outcome.permanent, failure),
            },
            SubscriptionNotified::Withheld(withholding) => {
                outcome.withheld = Some(
                    outcome
                        .withheld
                        .map_or(withholding, |longest| cmp::max_by_key(longest, withholding, |withheld| withheld.reopens_after)),
                );
            }
            SubscriptionNotified::NotOwed => {}
        }
        outcome
    })
}

/// Applies subscription and entity changes to entity-notification policy.
pub struct NotificationProcessor {
    /// The tenant's live branch, the one the cache is reloaded from.
    live_target: ContextTarget,
    /// The subscription reads the cache is loaded and refreshed with.
    lookup: Arc<dyn SubscriptionLookup>,
    /// Slot claims and the outcomes of notifications that fail before they
    /// are sent.
    accounting: Arc<dyn NotificationAccounting>,
    /// Records each delivery's outcome, one write in flight per subscription.
    outcomes: OutcomeBatcher,
    /// Reads the changed entity once per change, shared by every notification.
    entity_states: Arc<dyn EntityStateReader>,
    /// Language targeting, linked-entity reads for `rel{…}` hops and `join`.
    entity_query: Arc<EntityQueryService>,
    /// The compiled subscriptions, with the superseded selections still held.
    cache: Arc<SubscriptionCache>,
    /// Sends each notification over its endpoint's binding.
    transport: Arc<TransportDispatcher>,
    /// Compacts the notification payload.
    engine: JsonLdEngine,
    /// The tenant named in each delivery request.
    tenant: TenantRef,
    /// The changes not yet evaluated; their floor bounds which superseded
    /// selections are released.
    pending_commits: Arc<PendingCommits>,
}

#[derive(Clone)]
/// Focused capabilities used by entity-notification evaluation.
pub struct NotificationProcessorDeps {
    /// Tenant live branch loaded during worker startup.
    pub live_target: ContextTarget,
    /// The entity subscriptions the cache is loaded and refreshed from.
    pub lookup: Arc<dyn SubscriptionLookup>,
    /// Where each notification claims its subscription's slot and records its
    /// outcome.
    pub accounting: Arc<dyn NotificationAccounting>,
    /// Current entity reads used to assemble notification data.
    pub entity_states: Arc<dyn EntityStateReader>,
    /// Linked-entity query policy used by join projection.
    pub entity_query: Arc<EntityQueryService>,
    /// Tenant JSON-LD processor.
    pub engine: JsonLdEngine,
    /// Selected notification delivery capability.
    pub transport: Arc<TransportDispatcher>,
    /// Tenant partition for spatial matching and delivery metadata.
    pub tenant: TenantRef,
    /// Compiled subscription matching state.
    pub subscription_cache: Arc<SubscriptionCache>,
    /// The changes handed to live evaluation and not yet evaluated, which
    /// bound how long a superseded selection is kept.
    pub pending_commits: Arc<PendingCommits>,
}

/// Aggregate endpoint outcomes from evaluating one committed entity change.
#[derive(Debug, Default)]
pub struct NotificationEvaluationOutcome {
    /// Endpoints that accepted a notification.
    pub delivered: usize,
    /// Failures an unreachable or unavailable endpoint or store explains,
    /// `None` when there were none.
    pub unavailable: Option<FailedAttempts>,
    /// Server errors endpoints answered and failed on, `None` when there were
    /// none.
    pub server_error: Option<FailedAttempts>,
    /// Endpoint or payload failures that retry cannot repair, `None` when
    /// there were none.
    pub permanent: Option<FailedAttempts>,
    /// Of the notifications a `throttling` or `cooldown` window withheld, the
    /// one that waits longest for its windows to pass; `None` when none was
    /// withheld.
    pub withheld: Option<Withholding>,
}

impl NotificationProcessor {
    /// Construct event evaluation from its focused capabilities, inside a
    /// Tokio runtime: the task recording its notification outcomes runs on it.
    #[must_use]
    pub fn new(deps: NotificationProcessorDeps) -> NotificationProcessor {
        NotificationProcessor {
            live_target: deps.live_target,
            outcomes: OutcomeBatcher::new(Arc::clone(&deps.accounting)),
            lookup: deps.lookup,
            accounting: deps.accounting,
            entity_states: deps.entity_states,
            entity_query: deps.entity_query,
            cache: deps.subscription_cache,
            transport: deps.transport,
            engine: deps.engine,
            tenant: deps.tenant,
            pending_commits: deps.pending_commits,
        }
    }

    /// Reload compiled subscriptions after startup or an event-stream gap.
    ///
    /// # Errors
    ///
    /// Returns [`NotificationError::Subscription`] when the subscription store
    /// cannot list the tenant's subscriptions; the cache is then left as it was.
    pub async fn reload_cache(&self) -> Result<(), NotificationError> {
        self.cache.reload(&self.live_target, self.lookup.as_ref()).await.map_err(Into::into)
    }

    /// Read again the subscriptions whose store the cache could not reach
    /// when they changed, retrying on `delay`.
    pub async fn reconcile_subscriptions(&self, delay: &dyn RetryDelay) {
        self.cache.reconcile_dirty(self.lookup.as_ref(), delay).await;
    }

    /// Evaluate and deliver notifications for one committed entity change,
    /// then stop holding it.
    pub async fn apply_entity_change(&self, pending: PendingChange) -> NotificationEvaluationOutcome {
        let PendingChange { change, hold } = pending;
        let ContextChangeEvent { target, event, committed_at } = change;
        let outcome = self
            .apply_entity_change_for(target, event, committed_at, ChangeAudience::Live, NotificationIdentity::Live)
            .await;
        drop(hold);
        self.release_superseded();
        outcome
    }

    /// Drop the superseded selections no change still held for evaluation can
    /// have committed under.
    ///
    /// Subscription changes reach the cache through the change sink that
    /// published them, so the processor only releases what they superseded.
    pub fn release_superseded(&self) {
        self.cache.release_superseded(self.pending_commits.floor());
    }

    /// Evaluate one committed change for `audience` and deliver a
    /// notification under `identity` to every subscription it is owed to,
    /// at most [`NOTIFICATION_CONCURRENCY`] at once.
    async fn apply_entity_change_for(
        &self,
        target: ContextTarget,
        event: ChangeEvent,
        committed_at: StoreInstant,
        audience: ChangeAudience<'_>,
        identity: NotificationIdentity,
    ) -> NotificationEvaluationOutcome {
        debug!(
            entity = %event.entity_id,
            lifecycle = ?event.change.lifecycle,
            types = ?event.entity_types,
            attributes = ?event.change.attributes(),
            "Change event received"
        );
        // A live change of a type some subscription is routed by place for is
        // matched through the instances of the state it is notified with, so
        // that state is read first; any other change reads it only once a
        // subscription is a candidate.
        let read_first = matches!(audience, ChangeAudience::Live) && self.cache.places_by_geo(&target, &event.entity_types);
        let early = if read_first {
            notified_state(self.entity_states.as_ref(), &target, &event).await
        } else {
            None
        };
        let routed_by_type = (!read_first).then(|| self.candidate_subscriptions(&target, &event, committed_at, audience, Placement::Unprobed));
        if routed_by_type.as_ref().is_some_and(Vec::is_empty) {
            debug!(entity = %event.entity_id, "No matching subscriptions for the change");
            return NotificationEvaluationOutcome::default();
        }
        // The entity is read once and shared by every notification the change produces.
        let notified = if read_first {
            early
        } else {
            notified_state(self.entity_states.as_ref(), &target, &event).await
        };
        let states = changed_states(&event, notified.as_deref());
        let mut readings = ChangeReadings::of(&event.change, states, Utc::now());
        let candidates = routed_by_type.unwrap_or_else(|| {
            readings.project_carried();
            self.candidate_subscriptions(&target, &event, committed_at, audience, Placement::Probed(&readings))
        });
        if candidates.is_empty() {
            debug!(entity = %event.entity_id, "No matching subscriptions for the change");
            return NotificationEvaluationOutcome::default();
        }
        debug!("Found {} matching subscriptions for event {}", candidates.len(), event.entity_id);

        let linked = match self.linked_states_for(&target, &event, &candidates, states).await {
            Ok(linked) => linked,
            // The hops cannot be decided without their linked entities; a
            // queued delivery is retried, as for any read that may answer the
            // next attempt.
            Err(error) => {
                return NotificationEvaluationOutcome {
                    unavailable: Some(FailedAttempts::new(NotificationAttemptFailure::LinkedEntitiesUnread(error))),
                    ..NotificationEvaluationOutcome::default()
                };
            }
        };
        let matching = in_force_versions(
            &self.cache,
            &target,
            admitted_by_entity_filters(audience, &self.cache, candidates, &mut readings, &linked),
        );
        if matching.is_empty() {
            return NotificationEvaluationOutcome::default();
        }

        let compaction_cache = NotificationCompactionCache::default();
        let change = NotifiedChange {
            target: &target,
            event: &event,
            notified: notified.as_ref(),
            now: Utc::now(),
            compaction_cache: &compaction_cache,
            identity,
        };
        let notified: Vec<SubscriptionNotified> = fan_out_unordered(matching, NOTIFICATION_CONCURRENCY, |compiled_sub| {
            let change = &change;
            async move { self.notify_subscription(&compiled_sub, change).await }
        })
        .collect()
        .await;
        aggregate_delivery_outcomes(notified)
    }

    /// Re-read one subscription from the store before the change is matched
    /// against it.
    ///
    /// A durably queued delivery may be drained by another instance of this
    /// broker, which shares the store but not the in-memory cache the
    /// subscription's own lifecycle changes refreshed. Reconciling first means
    /// a stale cache neither drops a subscription created elsewhere nor
    /// notifies one deleted there (clause 5.8.6).
    ///
    /// # Errors
    ///
    /// Returns the store's failure when the subscription cannot be read back;
    /// the cache is then left as it was.
    async fn refresh_cached_subscription(&self, target: &ContextTarget, subscription_id: &Identifier) -> Result<(), SubscriptionError> {
        let refreshed = self.cache.refresh(target, subscription_id, self.lookup.as_ref()).await;
        self.release_superseded();
        refreshed
    }

    /// The compiled subscriptions the change committed at `committed_at` is
    /// owed to before entity filters are evaluated: every one it reaches for a
    /// live change, under the selection that stood at its commit, the one a
    /// durably queued delivery is addressed to.
    ///
    /// The subscription's own state is read as it stands now, so a subscription
    /// deleted, paused or expired since the change was queued is not notified
    /// of it, while nothing here reads the entity. Clause 5.8.6 notifies only
    /// an active subscription, so one that became active after the change
    /// committed was paused, expired or absent when it happened and is owed
    /// nothing for it; and one whose selection changed after the commit is
    /// judged by the superseded selection while the cache keeps it, and owed
    /// nothing once it does not.
    fn candidate_subscriptions(
        &self,
        target: &ContextTarget,
        event: &ChangeEvent,
        committed_at: StoreInstant,
        audience: ChangeAudience<'_>,
        placement: Placement<'_, '_>,
    ) -> Vec<Arc<CompiledSubscription>> {
        owed_since_commit(audience, committed_at, addressed(audience, &self.cache, target, event, committed_at, placement))
    }

    /// The entities the `rel{…}` hops of the candidates' filters cross into
    /// (clause 4.9), read from the store as they stand now; none when no
    /// candidate's filters hop.
    ///
    /// # Errors
    ///
    /// Returns the store's failure when a level of linked entities cannot be
    /// read.
    async fn linked_states_for(
        &self,
        target: &ContextTarget,
        event: &ChangeEvent,
        candidates: &[Arc<CompiledSubscription>],
        states: ChangedStates<'_>,
    ) -> Result<LinkedStates, EntityError> {
        let filters: Vec<&Filter<Expanded>> = candidates.iter().flat_map(|candidate| candidate.hopping_filters()).collect();
        if filters.is_empty() {
            return Ok(LinkedStates::new());
        }
        let roots = states.filtered(&event.change);
        self.entity_query
            .linked_filter_states(target, &roots, &filters, Utc::now())
            .await
            .inspect_err(|error| warn!(entity = %event.entity_id, %error, "the entities a subscription filter links to could not be read"))
    }
}

#[cfg(test)]
mod tests {
    use crate::processor::change_audience::{ChangeAudience, CommitFilters, addressed, admitted_by_entity_filters, in_force_versions, owed_since_commit};
    use andromeda_context_commit::{change_event::ChangeEvent, store_instant::StoreInstant, subscription_key::SubscriptionKey};
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_ngsi_ld_entity::{
        entity_state::EntityState,
        queried::linked_states::LinkedStates,
        reads::{
            attribute_change::{AttributeChange, AttributeChangeKind},
            attribute_instance_key::AttributeInstanceKey,
        },
    };
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::{
        entity_change::{EntityChange, EntityLifecycle},
        entity_selector::EntitySelector,
        notification::ChangeOrigin,
        subscription::{SubscriptionStatus, standing::SubscriptionStanding},
    };
    use andromeda_ngsi_ld_query::{
        filter::{Filter, compiled_filter::CompiledFilter, language_matching::LanguageMatching},
        name_stage::{Expanded, Written},
        namespace_expander::EXAMPLE_NAMESPACE,
        projection::expanded_projection::ExpandedProjection,
        scope::scope_query::ScopeQuery,
    };
    use andromeda_ngsi_ld_query_evaluation::queried_entity::linked_entities::NoLinkedEntities;
    use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
    use andromeda_subscription::{
        cache::SubscriptionCache,
        change_readings::{ChangeReadings, ChangedStates},
        compiled::CompiledSubscription,
        geo_filter::SubscriptionGeoFilter,
        geo_routing::Placement,
        matching::{matches_entity_filters, matches_subscription},
        notified_members::NotifiedMembers,
        notifying_since::NotifyingSince,
        subscription_query::SubscriptionQuery,
    };
    use andromeda_tenancy::tenant_ref::TenantRef;
    use chrono::{DateTime, Utc};
    use std::{num::NonZeroU32, sync::Arc};
    use url::Url;

    /// A modification that `kind`s the default instance of every attribute in
    /// `attrs`.
    fn make_event(entity_id: &str, types: Vec<&str>, kind: AttributeChangeKind, attrs: Vec<&str>) -> ChangeEvent {
        let instances = attrs
            .into_iter()
            .map(|attribute| AttributeChange {
                key: AttributeInstanceKey {
                    attr: format!("https://example.com/{attribute}").parse().expect("valid test attribute name"),
                    dataset_id: None,
                },
                kind,
            })
            .collect();
        ChangeEvent::builder()
            .entity_id(entity_id.parse().expect("valid test URI"))
            .entity_types(
                types
                    .into_iter()
                    .map(|t| format!("https://example.com/{t}").parse().expect("valid test type name"))
                    .collect(),
            )
            .change(EntityChange::new(EntityLifecycle::Modified, instances))
            .occurred_at(Utc::now())
            .origin(ChangeOrigin::Local)
            .build()
    }

    fn make_sub(id: &str, selectors: Vec<EntitySelector<Expanded>>, triggers: Vec<&str>, watched: Option<Vec<&str>>) -> CompiledSubscription {
        CompiledSubscription {
            id: format!("urn:ngsi-ld:Subscription:{id}").parse().expect("a valid subscription URI"),
            key: SubscriptionKey::try_from(1).expect("a valid subscription key"),
            standing: SubscriptionStanding {
                status: SubscriptionStatus::Active,
                expires_at: None,
            },
            endpoint_uri: Url::parse("http://example.com/notify").expect("a valid endpoint URI"),
            endpoint_accept: None,
            endpoint_receiver_info: None,
            endpoint_notifier_info: None,
            endpoint_cooldown: None,
            endpoint_timeout: None,
            triggers: triggers.into_iter().map(|t| t.parse().expect("valid trigger")).collect(),
            watched_attrs: watched.map(|attributes| {
                attributes
                    .into_iter()
                    .map(|attribute| format!("https://example.com/{attribute}").parse().expect("valid test attribute name"))
                    .collect()
            }),
            selectors,
            throttling_secs: None,
            time_interval_secs: None,
            notification_attributes: Vec::new(),
            notification_format: None,
            notification_sys_attrs: SysAttrsInclusion::Strip,
            notification_show_changes: false,
            jsonld_context: None,
            notifying_since: NotifyingSince {
                active: StoreInstant::new(DateTime::<Utc>::MIN_UTC),
                selected: StoreInstant::new(DateTime::<Utc>::MIN_UTC),
            },
            compiled_q: None,
            compiled_geo_q: SubscriptionGeoFilter::Unrestricted,
            compiled_scope_q: None,
            dataset_id: None,
            notification_join: None,
            notification_join_level: NonZeroU32::MIN,
            local_only: false,
            split_entities: None,
            ngsild_conformance: None,
            lang: None,
            notification_projection: ExpandedProjection::default(),
            notified_members: NotifiedMembers::default(),
        }
    }

    #[test]
    fn matches_by_type_and_trigger() {
        let sub = make_sub(
            "sub1",
            vec![EntitySelector {
                id: None,
                id_pattern: None,
                type_: "https://example.com/Vehicle".parse().expect("valid type expression"),
            }],
            vec!["attributeUpdated"],
            None,
        );
        let event = make_event("urn:ngsi-ld:Vehicle:A1", vec!["Vehicle"], AttributeChangeKind::Updated, vec!["speed"]);
        assert!(matches_subscription(&sub, &event));
    }

    #[test]
    fn no_match_wrong_type() {
        let sub = make_sub(
            "sub1",
            vec![EntitySelector {
                id: None,
                id_pattern: None,
                type_: "https://example.com/Parking".parse().expect("valid type expression"),
            }],
            vec!["attributeUpdated"],
            None,
        );
        let event = make_event("urn:ngsi-ld:Vehicle:A1", vec!["Vehicle"], AttributeChangeKind::Updated, vec!["speed"]);
        assert!(!matches_subscription(&sub, &event));
    }

    #[test]
    fn no_match_wrong_trigger() {
        let sub = make_sub(
            "sub1",
            vec![EntitySelector {
                id: None,
                id_pattern: None,
                type_: "https://example.com/Vehicle".parse().expect("valid type expression"),
            }],
            vec!["entityCreated"],
            None,
        );
        let event = make_event("urn:ngsi-ld:Vehicle:A1", vec!["Vehicle"], AttributeChangeKind::Updated, vec!["speed"]);
        assert!(!matches_subscription(&sub, &event));
    }

    #[test]
    fn matches_watched_attributes() {
        let sub = make_sub(
            "sub1",
            vec![EntitySelector {
                id: None,
                id_pattern: None,
                type_: "https://example.com/Vehicle".parse().expect("valid type expression"),
            }],
            vec!["attributeUpdated"],
            Some(vec!["speed"]),
        );
        let event = make_event(
            "urn:ngsi-ld:Vehicle:A1",
            vec!["Vehicle"],
            AttributeChangeKind::Updated,
            vec!["speed", "location"],
        );
        assert!(matches_subscription(&sub, &event));
    }

    #[test]
    fn no_match_unwatched_attribute() {
        let sub = make_sub(
            "sub1",
            vec![EntitySelector {
                id: None,
                id_pattern: None,
                type_: "https://example.com/Vehicle".parse().expect("valid type expression"),
            }],
            vec!["attributeUpdated"],
            Some(vec!["speed"]),
        );
        let event = make_event("urn:ngsi-ld:Vehicle:A1", vec!["Vehicle"], AttributeChangeKind::Updated, vec!["location"]);
        assert!(!matches_subscription(&sub, &event));
    }

    #[test]
    fn an_id_takes_precedence_over_a_non_matching_id_pattern() {
        let sub = make_sub(
            "sub1",
            vec![EntitySelector {
                id: Some(vec!["urn:ngsi-ld:Vehicle:A1".parse().expect("valid id")]),
                id_pattern: Some("urn:ngsi-ld:Parking:.*".parse().expect("valid pattern")),
                type_: "https://example.com/Vehicle".parse().expect("valid type expression"),
            }],
            vec!["attributeUpdated"],
            None,
        );
        let event = make_event("urn:ngsi-ld:Vehicle:A1", vec!["Vehicle"], AttributeChangeKind::Updated, vec!["speed"]);
        assert!(matches_subscription(&sub, &event));
    }

    #[test]
    fn matches_with_id_pattern() {
        let sub = make_sub(
            "sub1",
            vec![EntitySelector {
                id: None,
                id_pattern: Some("urn:ngsi-ld:Vehicle:.*".parse().expect("valid pattern")),
                type_: "https://example.com/Vehicle".parse().expect("valid type expression"),
            }],
            vec!["attributeUpdated"],
            None,
        );
        let event = make_event("urn:ngsi-ld:Vehicle:A1", vec!["Vehicle"], AttributeChangeKind::Updated, vec!["speed"]);
        assert!(matches_subscription(&sub, &event));
    }

    #[test]
    fn no_match_id_pattern_mismatch() {
        let sub = make_sub(
            "sub1",
            vec![EntitySelector {
                id: None,
                id_pattern: Some("urn:ngsi-ld:Parking:.*".parse().expect("valid pattern")),
                type_: "https://example.com/Vehicle".parse().expect("valid type expression"),
            }],
            vec!["attributeUpdated"],
            None,
        );
        let event = make_event("urn:ngsi-ld:Vehicle:A1", vec!["Vehicle"], AttributeChangeKind::Updated, vec!["speed"]);
        assert!(!matches_subscription(&sub, &event));
    }

    #[test]
    fn matches_specific_entity_id() {
        let sub = make_sub(
            "sub1",
            vec![EntitySelector {
                id: Some(vec!["urn:ngsi-ld:Vehicle:A1".parse().expect("valid uri")]),
                id_pattern: None,
                type_: "https://example.com/Vehicle".parse().expect("valid type expression"),
            }],
            vec!["attributeUpdated"],
            None,
        );
        let event = make_event("urn:ngsi-ld:Vehicle:A1", vec!["Vehicle"], AttributeChangeKind::Updated, vec!["speed"]);
        assert!(matches_subscription(&sub, &event));
    }

    #[test]
    fn no_match_different_entity_id() {
        let sub = make_sub(
            "sub1",
            vec![EntitySelector {
                id: Some(vec!["urn:ngsi-ld:Vehicle:B2".parse().expect("valid uri")]),
                id_pattern: None,
                type_: "https://example.com/Vehicle".parse().expect("valid type expression"),
            }],
            vec!["attributeUpdated"],
            None,
        );
        let event = make_event("urn:ngsi-ld:Vehicle:A1", vec!["Vehicle"], AttributeChangeKind::Updated, vec!["speed"]);
        assert!(!matches_subscription(&sub, &event));
    }

    #[test]
    fn expired_subscription_does_not_match() {
        let mut sub = make_sub(
            "sub1",
            vec![EntitySelector {
                id: None,
                id_pattern: None,
                type_: "https://example.com/Vehicle".parse().expect("valid type expression"),
            }],
            vec!["attributeUpdated"],
            None,
        );
        sub.standing.expires_at = Some(Utc::now() - chrono::Duration::hours(1));
        let event = make_event("urn:ngsi-ld:Vehicle:A1", vec!["Vehicle"], AttributeChangeKind::Updated, vec!["speed"]);
        assert!(!matches_subscription(&sub, &event));
    }

    #[test]
    fn no_selectors_matches_all_entities() {
        let sub = make_sub("sub1", vec![], vec!["attributeUpdated"], None);
        let event = make_event("urn:ngsi-ld:Vehicle:A1", vec!["Vehicle"], AttributeChangeKind::Updated, vec!["speed"]);
        assert!(matches_subscription(&sub, &event));
    }

    #[test]
    fn paused_subscription_does_not_match() {
        let mut sub = make_sub(
            "sub1",
            vec![EntitySelector {
                id: None,
                id_pattern: None,
                type_: "https://example.com/Vehicle".parse().expect("valid type expression"),
            }],
            vec!["attributeUpdated"],
            None,
        );
        sub.standing.status = SubscriptionStatus::Paused;
        let event = make_event("urn:ngsi-ld:Vehicle:A1", vec!["Vehicle"], AttributeChangeKind::Updated, vec!["speed"]);
        assert!(!matches_subscription(&sub, &event));
    }

    fn at(unix_seconds: i64) -> StoreInstant {
        StoreInstant::new(DateTime::from_timestamp(unix_seconds, 0).expect("a fixture timestamp in range"))
    }

    /// A Vehicle subscription active since `active` and selecting as it does
    /// since `selected`.
    fn vehicle_sub_since(active: i64, selected: i64) -> Arc<CompiledSubscription> {
        let mut sub = make_sub("since", vec![], vec!["attributeUpdated"], None);
        sub.notifying_since = NotifyingSince {
            active: at(active),
            selected: at(selected),
        };
        Arc::new(sub)
    }

    fn owed_ids(audience: ChangeAudience<'_>, committed_at: StoreInstant, candidates: Vec<Arc<CompiledSubscription>>) -> usize {
        owed_since_commit(audience, committed_at, candidates).len()
    }

    /// Table 5.2.12-1 `isActive` and clause 5.8.6: the Subscription was paused
    /// when the change committed at 1 500 and set active again at 2 000; the
    /// change is evaluated only now, after the reactivation, and still owes
    /// nothing.
    #[test]
    fn a_change_committed_while_paused_and_evaluated_after_reactivation_sends_nothing() {
        pretty_assertions::assert_eq!(owed_ids(ChangeAudience::Live, at(1_500), vec![vehicle_sub_since(2_000, 1_000)]), 0);
    }

    #[test]
    fn a_change_committed_after_the_subscription_was_set_active_is_notified() {
        pretty_assertions::assert_eq!(owed_ids(ChangeAudience::Live, at(2_500), vec![vehicle_sub_since(2_000, 1_000)]), 1);
    }

    /// Clause 5.2.12 has no initial notification: a Subscription created at
    /// 2 000 is owed nothing for a change committed at 1 000, however late it
    /// is evaluated.
    #[test]
    fn a_change_committed_before_the_subscription_was_created_is_not_notified_to_it() {
        pretty_assertions::assert_eq!(owed_ids(ChangeAudience::Live, at(1_000), vec![vehicle_sub_since(2_000, 2_000)]), 0);
    }

    /// The selection changed at 2 000, after the change committed at 1 500.
    /// A live change is judged now, by a selection that did not exist when it
    /// happened; a queued delivery was matched by the commit, under the
    /// selection of its commit, unless the commit left its filters undecided.
    #[test]
    fn a_selection_changed_after_the_commit_drops_only_what_is_judged_after_it() {
        let subscription = vehicle_sub_since(1_000, 2_000);
        let id = subscription.id.clone();
        pretty_assertions::assert_eq!(owed_ids(ChangeAudience::Live, at(1_500), vec![Arc::clone(&subscription)]), 0);
        let decided = ChangeAudience::Queued {
            subscription: &id,
            filters: CommitFilters::Decided,
        };
        pretty_assertions::assert_eq!(owed_ids(decided, at(1_500), vec![Arc::clone(&subscription)]), 1);
        let undecided = ChangeAudience::Queued {
            subscription: &id,
            filters: CommitFilters::Undecided,
        };
        pretty_assertions::assert_eq!(owed_ids(undecided, at(1_500), vec![subscription]), 0);
    }

    /// A queued delivery is owed only while the Subscription has been active
    /// since its commit: one paused and set active again in between is not.
    #[test]
    fn a_queued_delivery_reactivated_after_its_commit_is_not_sent() {
        let subscription = vehicle_sub_since(2_000, 1_000);
        let id = subscription.id.clone();
        let decided = ChangeAudience::Queued {
            subscription: &id,
            filters: CommitFilters::Decided,
        };
        pretty_assertions::assert_eq!(owed_ids(decided, at(1_500), vec![subscription]), 0);
    }

    /// A Truck subscription watching `heading`, which a Vehicle `speed` update
    /// does not reach.
    fn truck_heading_sub(id: &str) -> CompiledSubscription {
        make_sub(
            id,
            vec![EntitySelector {
                id: None,
                id_pattern: None,
                type_: "https://example.com/Truck".parse().expect("valid type expression"),
            }],
            vec!["attributeUpdated"],
            Some(vec!["heading"]),
        )
    }

    fn addressed_ids(audience: ChangeAudience<'_>, cache: &SubscriptionCache, event: &ChangeEvent) -> Vec<String> {
        addressed(audience, cache, &ContextTarget::Live, event, StoreInstant::new(Utc::now()), Placement::Unprobed)
            .iter()
            .map(|candidate| candidate.id.to_string())
            .collect()
    }

    /// Clauses 5.8.2 and 5.8.6: the commit queued the `speed` update for the
    /// Subscription while it selected Vehicles and watched `speed`; an update
    /// to Trucks and `heading` before delivery changes what later writes
    /// notify, not the notification already owed.
    #[test]
    fn a_queued_delivery_is_addressed_to_its_subscription_however_its_selection_moved_since() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        let moved = truck_heading_sub("moved");
        let id = moved.id.clone();
        cache.insert(&ContextTarget::Live, moved);
        let event = make_event("urn:ngsi-ld:Vehicle:A1", vec!["Vehicle"], AttributeChangeKind::Updated, vec!["speed"]);
        pretty_assertions::assert_eq!(addressed_ids(ChangeAudience::Live, &cache, &event), Vec::<String>::new());
        for filters in [CommitFilters::Decided, CommitFilters::Undecided] {
            let queued = ChangeAudience::Queued { subscription: &id, filters };
            pretty_assertions::assert_eq!(addressed_ids(queued, &cache, &event), vec!["urn:ngsi-ld:Subscription:moved".to_owned()]);
        }
    }

    /// Clause 5.8.6 notifies only an active Subscription, and Table 5.2.12-1
    /// sends a periodic one its notifications on its own grid: a queued
    /// delivery whose Subscription was paused, turned periodic or deleted
    /// before delivery is addressed to nobody.
    #[test]
    fn a_queued_delivery_addresses_no_subscription_paused_periodic_or_gone() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        let mut paused = truck_heading_sub("paused");
        paused.standing.status = SubscriptionStatus::Paused;
        let mut periodic = truck_heading_sub("periodic");
        periodic.key = SubscriptionKey::try_from(2).expect("a valid subscription key");
        periodic.time_interval_secs = Some(10.0);
        let ids: Vec<Identifier> = [&paused, &periodic].iter().map(|candidate| candidate.id.clone()).collect();
        cache.insert(&ContextTarget::Live, paused);
        cache.insert(&ContextTarget::Live, periodic);
        let gone: Identifier = "urn:ngsi-ld:Subscription:gone".parse().expect("a valid subscription URI");
        let event = make_event("urn:ngsi-ld:Vehicle:A1", vec!["Vehicle"], AttributeChangeKind::Updated, vec!["speed"]);
        for id in ids.iter().chain([&gone]) {
            let queued = ChangeAudience::Queued {
                subscription: id,
                filters: CommitFilters::Decided,
            };
            pretty_assertions::assert_eq!(addressed_ids(queued, &cache, &event), Vec::<String>::new(), "{id}");
        }
    }

    /// A Vehicle subscription watching `attribute` since `selected`.
    fn vehicle_watching_since(attribute: &str, selected: i64) -> CompiledSubscription {
        let mut sub = make_sub("reselected", vec![], vec!["attributeUpdated"], Some(vec![attribute]));
        sub.notifying_since = NotifyingSince {
            active: at(0),
            selected: at(selected),
        };
        sub
    }

    /// Clause 5.8.6: the `speed` update committed at 1 500, while `speed` was
    /// watched, is owed though the Subscription watches `heading` since 2 000
    /// by the time the change is evaluated; it is sent as the Subscription now
    /// stands.
    #[test]
    fn a_live_change_committed_before_a_reselection_is_owed_under_the_selection_of_its_commit() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        cache.insert(&ContextTarget::Live, vehicle_watching_since("speed", 1_000));
        cache.insert(&ContextTarget::Live, vehicle_watching_since("heading", 2_000));
        let event = make_event("urn:ngsi-ld:Vehicle:A1", vec!["Vehicle"], AttributeChangeKind::Updated, vec!["speed"]);
        let watched = |candidates: &[Arc<CompiledSubscription>]| -> Vec<String> {
            candidates
                .iter()
                .flat_map(|candidate| candidate.watched_attrs.iter().flatten().map(ToString::to_string))
                .collect()
        };

        let owed = owed_since_commit(
            ChangeAudience::Live,
            at(1_500),
            addressed(ChangeAudience::Live, &cache, &ContextTarget::Live, &event, at(1_500), Placement::Unprobed),
        );
        pretty_assertions::assert_eq!(watched(&owed), vec!["https://example.com/speed".to_owned()]);
        pretty_assertions::assert_eq!(
            watched(&in_force_versions(&cache, &ContextTarget::Live, owed)),
            vec!["https://example.com/heading".to_owned()]
        );

        let later = owed_since_commit(
            ChangeAudience::Live,
            at(2_500),
            addressed(ChangeAudience::Live, &cache, &ContextTarget::Live, &event, at(2_500), Placement::Unprobed),
        );
        pretty_assertions::assert_eq!(later.len(), 0, "a speed update after the reselection is not owed");
    }

    /// Clause 5.8.6 sends nothing once the Subscription is gone, whichever
    /// selection the change was matched under.
    #[test]
    fn a_matched_subscription_deleted_before_it_is_notified_is_dropped() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        let matched = Arc::new(vehicle_watching_since("speed", 1_000));
        pretty_assertions::assert_eq!(in_force_versions(&cache, &ContextTarget::Live, vec![matched]).len(), 0);
    }

    /// The candidates [`admitted_by_entity_filters`] keeps for `event` and
    /// `audience`, its Entity read from `states`.
    fn admitted_on(
        audience: ChangeAudience<'_>,
        cache: &SubscriptionCache,
        event: &ChangeEvent,
        candidates: Vec<Arc<CompiledSubscription>>,
        states: ChangedStates<'_>,
        linked: &LinkedStates,
    ) -> Vec<Arc<CompiledSubscription>> {
        let mut readings = ChangeReadings::of(&event.change, states, Utc::now());
        admitted_by_entity_filters(audience, cache, candidates, &mut readings, linked)
    }

    /// The states a modification leaving `state` is filtered against.
    const fn current(state: &EntityState) -> ChangedStates<'_> {
        ChangedStates {
            current: Some(state),
            previous: None,
        }
    }

    /// A Vehicle with a `speed` of 80, a `location` and two scopes.
    fn entity_with_geo_and_scope() -> EntityState {
        let document = sonic_rs::json!([{
            "@id": "urn:ngsi-ld:Vehicle:A1",
            "@type": ["https://example.com/Vehicle"],
            "https://example.com/speed": [{
                "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
                "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 80}]
            }],
            "https://uri.etsi.org/ngsi-ld/location": [{
                "@type": ["https://uri.etsi.org/ngsi-ld/GeoProperty"],
                "https://uri.etsi.org/ngsi-ld/hasValue": [{
                    "@type": ["https://purl.org/geojson/vocab#Point"],
                    "https://purl.org/geojson/vocab#coordinates": [{"@list": [{"@value": 8.684_783}, {"@value": 49.406_132}]}]
                }]
            }],
            "https://uri.etsi.org/ngsi-ld/scope": [{"@value": "/Madrid/Gardens"}, {"@value": "/Spain"}]
        }]);
        EntityState::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect("a stored entity decodes")
    }

    #[test]
    fn matches_entity_filters_q_match() {
        let mut sub = make_sub("sub1", vec![], vec!["attributeUpdated"], None);
        sub.compiled_q = Some(SubscriptionQuery::new(CompiledFilter::new(
            EXAMPLE_NAMESPACE
                .expanded("\"https://example.com/speed\">50".parse::<Filter<Written>>().expect("valid q"))
                .expect("the names expand"),
            LanguageMatching::TagEquality,
        )));
        assert!(matches_entity_filters(&sub, &entity_with_geo_and_scope(), NoLinkedEntities));
    }

    #[test]
    fn matches_entity_filters_q_no_match() {
        let mut sub = make_sub("sub1", vec![], vec!["attributeUpdated"], None);
        sub.compiled_q = Some(SubscriptionQuery::new(CompiledFilter::new(
            EXAMPLE_NAMESPACE
                .expanded("\"https://example.com/speed\">100".parse::<Filter<Written>>().expect("valid q"))
                .expect("the names expand"),
            LanguageMatching::TagEquality,
        )));
        assert!(!matches_entity_filters(&sub, &entity_with_geo_and_scope(), NoLinkedEntities));
    }

    #[test]
    fn matches_entity_filters_scope_exact() {
        let mut sub = make_sub("sub1", vec![], vec!["attributeUpdated"], None);
        sub.compiled_scope_q = Some("/Spain".parse::<ScopeQuery>().expect("valid scope query"));
        assert!(matches_entity_filters(&sub, &entity_with_geo_and_scope(), NoLinkedEntities));
    }

    #[test]
    fn matches_entity_filters_scope_no_match() {
        let mut sub = make_sub("sub1", vec![], vec!["attributeUpdated"], None);
        sub.compiled_scope_q = Some("/France".parse::<ScopeQuery>().expect("valid scope query"));
        assert!(!matches_entity_filters(&sub, &entity_with_geo_and_scope(), NoLinkedEntities));
    }

    #[test]
    fn matches_entity_filters_scope_hash_wildcard() {
        let mut sub = make_sub("sub1", vec![], vec!["attributeUpdated"], None);
        sub.compiled_scope_q = Some("/Madrid/#".parse::<ScopeQuery>().expect("valid scope query"));
        assert!(matches_entity_filters(&sub, &entity_with_geo_and_scope(), NoLinkedEntities));
    }

    #[test]
    fn matches_entity_filters_scope_and() {
        let mut sub = make_sub("sub1", vec![], vec!["attributeUpdated"], None);
        sub.compiled_scope_q = Some("(/Spain;/Madrid/Gardens)".parse::<ScopeQuery>().expect("valid scope query"));
        assert!(matches_entity_filters(&sub, &entity_with_geo_and_scope(), NoLinkedEntities));
    }

    #[test]
    fn matches_entity_filters_scope_or() {
        let mut sub = make_sub("sub1", vec![], vec!["attributeUpdated"], None);
        sub.compiled_scope_q = Some("/France,/Spain".parse::<ScopeQuery>().expect("valid scope query"));
        assert!(matches_entity_filters(&sub, &entity_with_geo_and_scope(), NoLinkedEntities));
    }

    #[test]
    fn matches_entity_filters_geo_near() {
        let mut sub = make_sub("sub1", vec![], vec!["attributeUpdated"], None);
        let stored = sonic_rs::from_value(&sonic_rs::json!({"georel": "near;maxDistance==100000", "geometry": "Point", "coordinates": "[8.6724, 49.3988]"}))
            .expect("a readable geoQ");
        sub.compiled_geo_q = SubscriptionGeoFilter::from_stored(Some(&stored), "test");
        assert!(matches_entity_filters(&sub, &entity_with_geo_and_scope(), NoLinkedEntities));
    }

    #[test]
    fn matches_entity_filters_geo_near_too_far() {
        let mut sub = make_sub("sub1", vec![], vec!["attributeUpdated"], None);
        let stored = sonic_rs::from_value(&sonic_rs::json!({"georel": "near;maxDistance==10", "geometry": "Point", "coordinates": "[8.6724, 49.3988]"}))
            .expect("a readable geoQ");
        sub.compiled_geo_q = SubscriptionGeoFilter::from_stored(Some(&stored), "test");
        assert!(!matches_entity_filters(&sub, &entity_with_geo_and_scope(), NoLinkedEntities));
    }

    #[test]
    fn matches_entity_filters_no_filters() {
        let sub = make_sub("sub1", vec![], vec!["attributeUpdated"], None);
        assert!(matches_entity_filters(&sub, &entity_with_geo_and_scope(), NoLinkedEntities));
    }

    /// Design: the commit matched a durable delivery's `q`, `geoQ` and
    /// `scopeQ` on the state queued with it, so delivery does not evaluate
    /// them again; a live change is filtered now.
    #[test]
    fn durable_delivery_does_not_re_evaluate_a_matched_filter() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        let mut sub = make_sub("sub1", vec![], vec!["attributeUpdated"], None);
        sub.compiled_q = Some(SubscriptionQuery::new(CompiledFilter::new(
            EXAMPLE_NAMESPACE
                .expanded("\"https://example.com/speed\">100".parse::<Filter<Written>>().expect("valid q"))
                .expect("the names expand"),
            LanguageMatching::TagEquality,
        )));
        let subscription_id = sub.id.clone();
        let candidates = vec![Arc::new(sub)];
        let state = entity_with_geo_and_scope();
        let event = make_event(
            "urn:ngsi-ld:Vehicle:A1",
            vec!["https://example.com/Vehicle"],
            AttributeChangeKind::Updated,
            vec!["https://example.com/speed"],
        );

        let live = admitted_on(ChangeAudience::Live, &cache, &event, candidates.clone(), current(&state), &LinkedStates::new());
        assert!(live.is_empty(), "a live change is filtered by the q it fails");

        let decided = ChangeAudience::Queued {
            subscription: &subscription_id,
            filters: CommitFilters::Decided,
        };
        let queued = admitted_on(decided, &cache, &event, candidates.clone(), current(&state), &LinkedStates::new());
        pretty_assertions::assert_eq!(queued.iter().map(|sub| &sub.id).collect::<Vec<_>>(), vec![&subscription_id]);

        // A commit that had no state to read admitted the change undecided, so
        // its delivery decides the filters on the entity it reads.
        let undecided = ChangeAudience::Queued {
            subscription: &subscription_id,
            filters: CommitFilters::Undecided,
        };
        assert!(admitted_on(undecided, &cache, &event, candidates, current(&state), &LinkedStates::new()).is_empty());
    }

    /// The commit cannot read the entities a `rel{…}` hop crosses into, so it
    /// recorded a hopping subscription undecided: its delivery decides the hop
    /// on the linked entities it reads, even for a delivery whose other
    /// filters the commit decided.
    #[test]
    fn a_queued_delivery_decided_at_commit_still_decides_a_hopping_filter() {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        let mut sub = make_sub("sub1", vec![], vec!["attributeUpdated"], None);
        sub.compiled_q = Some(SubscriptionQuery::new(CompiledFilter::new(
            EXAMPLE_NAMESPACE
                .expanded(
                    "\"https://example.com/isParkedIn\"{\"https://example.com/category\"}==\"commercial\""
                        .parse::<Filter<Written>>()
                        .expect("valid q"),
                )
                .expect("the names expand"),
            LanguageMatching::TagEquality,
        )));
        let subscription_id = sub.id.clone();
        let candidates = vec![Arc::new(sub)];
        let vehicle = EntityState::from_slice(
            &sonic_rs::to_vec(&sonic_rs::json!([{
                "@id": "urn:ngsi-ld:Vehicle:A1",
                "@type": ["https://example.com/Vehicle"],
                "https://example.com/isParkedIn": [{
                    "@type": ["https://uri.etsi.org/ngsi-ld/Relationship"],
                    "https://uri.etsi.org/ngsi-ld/hasObject": [{"@id": "urn:ngsi-ld:Parking:1"}]
                }]
            }]))
            .expect("JSON"),
        )
        .expect("a stored entity decodes");
        let parking = |category: &str| {
            let mut linked = LinkedStates::new();
            linked.insert(Arc::new(
                EntityState::from_slice(
                    &sonic_rs::to_vec(&sonic_rs::json!([{
                        "@id": "urn:ngsi-ld:Parking:1",
                        "@type": ["https://example.com/Parking"],
                        "https://example.com/category": [{
                            "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
                            "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": category}]
                        }]
                    }]))
                    .expect("JSON"),
                )
                .expect("a stored entity decodes"),
            ));
            linked
        };
        let event = make_event(
            "urn:ngsi-ld:Vehicle:A1",
            vec!["https://example.com/Vehicle"],
            AttributeChangeKind::Updated,
            vec!["https://example.com/isParkedIn"],
        );
        let decided = ChangeAudience::Queued {
            subscription: &subscription_id,
            filters: CommitFilters::Decided,
        };
        let residential = admitted_on(decided, &cache, &event, candidates.clone(), current(&vehicle), &parking("residential"));
        assert!(residential.is_empty(), "the hop is decided at delivery, and fails");
        let commercial = admitted_on(decided, &cache, &event, candidates, current(&vehicle), &parking("commercial"));
        pretty_assertions::assert_eq!(commercial.iter().map(|sub| &sub.id).collect::<Vec<_>>(), vec![&subscription_id]);
    }
}
