//! Which candidate subscriptions an entity change satisfies the entity filters
//! of (clause 5.8.6).
//!
//! Each candidate is judged once per state it reads, against the states and
//! the projected `GeoProperty` instances its [`ChangeReadings`] hold, so the
//! routing of the change by place and this judgement project an instance once
//! between them. The durable path that queues a notification in the write's
//! transaction and the live path that sends it at once both decide it here.

use crate::{
    cache::SubscriptionCache,
    change_readings::ChangeReadings,
    compiled::CompiledSubscription,
    matching::{matches_entity_filters_memoised, matches_geo_filter},
};
use andromeda_ngsi_ld_entity::{entity_state::EntityState, queried::linked_states::LinkedStates};
use andromeda_ngsi_ld_geometry::planar::PlanarGeometry;
use andromeda_ngsi_ld_query_evaluation::{q::term_memo::TermMemo, queried_entity::linked_entities::NoLinkedEntities};
use std::sync::Arc;

/// How the `rel{…}` hops of a subscription's filters are decided (clause 4.9).
#[derive(Clone, Copy, Debug)]
pub enum HopResolution<'a> {
    /// The linked entities cannot be read where the change is filtered: the
    /// commit filters inside the write's transaction. A subscription whose
    /// filters hop is admitted with its `q` undecided, and its delivery
    /// decides it; its `geoQ` never hops and is judged here.
    Deferred,
    /// The linked entities the hops reach, read from the store.
    Resolved(&'a LinkedStates),
}

/// The candidates whose `q`, `geoQ` and `scopeQ` hold on a state the
/// change is filtered against, in candidate order.
///
/// With no state to read, no filter can be evaluated and the candidates stand.
/// A candidate whose filters hop is decided as `hops` says.
#[must_use]
pub fn narrow_by_change_filters(
    cache: &SubscriptionCache,
    candidates: Vec<Arc<CompiledSubscription>>,
    readings: &mut ChangeReadings<'_>,
    hops: HopResolution<'_>,
) -> Vec<Arc<CompiledSubscription>> {
    if readings.is_empty() {
        return candidates;
    }
    for geo_q in candidates.iter().filter_map(|candidate| candidate.compiled_geo_q.restriction()) {
        readings.project(&geo_q.geoproperty);
    }
    let readings = &*readings;
    let mut matching: Vec<Arc<CompiledSubscription>> = Vec::with_capacity(candidates.len());
    let mut remaining = candidates;
    let mut memo = cache.take_memo();
    for reading in 0..readings.len() {
        let Some(state) = readings.state(reading) else {
            continue;
        };
        memo.begin_pass();
        let (admitted_here, rest): (Vec<Arc<CompiledSubscription>>, Vec<Arc<CompiledSubscription>>) = remaining.into_iter().partition(|subscription| {
            let located = subscription
                .compiled_geo_q
                .restriction()
                .and_then(|geo_q| readings.projected(reading, &geo_q.geoproperty));
            readings.reads_for(reading, subscription) && admitted(subscription, state, located, hops, &mut memo)
        });
        matching.extend(admitted_here);
        remaining = rest;
    }
    cache.return_memo(memo);
    matching
}

/// Whether one candidate's entity filters admit `state`, its `geoQ` read over
/// `located`, the projected instances of the `GeoProperty` it names.
fn admitted(
    subscription: &CompiledSubscription,
    state: &EntityState,
    located: Option<&[PlanarGeometry]>,
    hops: HopResolution<'_>,
    memo: &mut TermMemo,
) -> bool {
    if !subscription.filters_hop() {
        return matches_entity_filters_memoised(subscription, state, NoLinkedEntities, memo, located);
    }
    match hops {
        HopResolution::Deferred => matches_geo_filter(subscription, state, located),
        HopResolution::Resolved(linked) => matches_entity_filters_memoised(subscription, state, linked, memo, located),
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        cache::SubscriptionCache,
        change_filters::{HopResolution, narrow_by_change_filters},
        change_readings::{ChangeReadings, ChangedStates},
        compiled::CompiledSubscription,
        geo_filter::SubscriptionGeoFilter,
        geo_fixture::{FAR, HERE, LOCATION, entity, geo_q, instance as geo_instance, point, square},
        notifying_since::NotifyingSince,
        subscription_query::SubscriptionQuery,
    };
    use andromeda_context_commit::{store_instant::StoreInstant, subscription_key::SubscriptionKey};
    use andromeda_ngsi_ld_entity::{
        entity_state::EntityState,
        queried::linked_states::LinkedStates,
        reads::{
            attribute_change::{AttributeChange, AttributeChangeKind},
            attribute_instance_key::AttributeInstanceKey,
        },
    };
    use andromeda_ngsi_ld_model::{
        entity_change::{EntityChange, EntityLifecycle},
        notification::{DEFAULT_NOTIFICATION_TRIGGERS, NotificationTrigger, effective_notification_triggers},
        subscription::{SubscriptionStatus, standing::SubscriptionStanding},
    };
    use andromeda_ngsi_ld_query::{
        filter::{Filter, compiled_filter::CompiledFilter, language_matching::LanguageMatching},
        name_stage::Written,
        namespace_expander::EXAMPLE_NAMESPACE,
        projection::expanded_projection::ExpandedProjection,
    };
    use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
    use andromeda_tenancy::tenant_ref::TenantRef;
    use chrono::{DateTime, Utc};
    use serde_json::json;
    use std::{num::NonZeroU32, sync::Arc};
    use url::Url;

    const PROPERTY: &str = "https://uri.etsi.org/ngsi-ld/Property";
    const PARKING: &str = "urn:ngsi-ld:OffStreetParking:Downtown1";

    /// A subscription filtering on `q`, keyed `key`, listening to
    /// `entityCreated`.
    fn subscription(key: i64, q: &str) -> Arc<CompiledSubscription> {
        listening(key, q, vec![NotificationTrigger::EntityCreated])
    }

    /// A subscription filtering on `q`, keyed `key`, listening to `triggers`.
    fn listening(key: i64, q: &str, triggers: Vec<NotificationTrigger>) -> Arc<CompiledSubscription> {
        placed(key, q, triggers, SubscriptionGeoFilter::Unrestricted)
    }

    /// A subscription filtering on `q` and `geo_q`, keyed `key`, listening to
    /// `triggers`.
    fn placed(key: i64, q: &str, triggers: Vec<NotificationTrigger>, geo_q: SubscriptionGeoFilter) -> Arc<CompiledSubscription> {
        Arc::new(CompiledSubscription {
            id: format!("urn:ngsi-ld:Subscription:{key}").parse().expect("valid URI"),
            key: SubscriptionKey::try_from(key).expect("a valid key"),
            standing: SubscriptionStanding {
                status: SubscriptionStatus::Active,
                expires_at: None,
            },
            endpoint_uri: Url::parse("http://example.com/notify").expect("valid URL"),
            endpoint_accept: None,
            endpoint_receiver_info: None,
            endpoint_notifier_info: None,
            endpoint_cooldown: None,
            endpoint_timeout: None,
            triggers,
            watched_attrs: None,
            selectors: Vec::new(),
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
            compiled_q: Some(SubscriptionQuery::new(CompiledFilter::new(
                EXAMPLE_NAMESPACE
                    .expanded(q.parse::<Filter<Written>>().expect("the filter parses"))
                    .expect("the names expand"),
                LanguageMatching::TagEquality,
            ))),
            compiled_geo_q: geo_q,
            compiled_scope_q: None,
            dataset_id: None,
            notification_join: None,
            notification_join_level: NonZeroU32::MIN,
            local_only: false,
            ngsild_conformance: None,
            lang: None,
            notification_projection: ExpandedProjection::default(),
        })
    }

    fn state(document: &serde_json::Value) -> EntityState {
        EntityState::from_slice(&serde_json::to_vec(document).expect("JSON")).expect("a stored entity decodes")
    }

    /// A Vehicle parked in the Downtown parking, travelling at 80.
    fn vehicle() -> EntityState {
        state(&json!([{
            "@id": "urn:ngsi-ld:Vehicle:1",
            "@type": ["https://example.com/Vehicle"],
            "https://example.com/speed": [{"@type": [PROPERTY], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 80}]}],
            "https://example.com/isParkedIn": [{
                "@type": ["https://uri.etsi.org/ngsi-ld/Relationship"],
                "https://uri.etsi.org/ngsi-ld/hasObject": [{"@id": PARKING}]
            }]
        }]))
    }

    /// The Downtown parking of `category`.
    fn parking(category: &str) -> LinkedStates {
        let mut linked = LinkedStates::new();
        linked.insert(Arc::new(state(&json!([{
            "@id": PARKING,
            "@type": ["https://example.com/OffStreetParking"],
            "https://example.com/category": [{"@type": [PROPERTY], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": category}]}]
        }]))));
        linked
    }

    fn creation() -> EntityChange {
        EntityChange::new(
            EntityLifecycle::Created,
            vec![AttributeChange {
                key: AttributeInstanceKey {
                    attr: "https://example.com/speed".parse().expect("valid attribute name"),
                    dataset_id: None,
                },
                kind: AttributeChangeKind::Created,
            }],
        )
    }

    const COMMERCIAL_HOP: &str = "\"https://example.com/isParkedIn\"{\"https://example.com/category\"}==\"commercial\"";

    /// The keys of the candidates `hops` admits for the creation of the
    /// Vehicle.
    fn admitted_keys(candidates: Vec<Arc<CompiledSubscription>>, hops: HopResolution<'_>) -> Vec<String> {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        let current = vehicle();
        let states = ChangedStates {
            current: Some(&current),
            previous: None,
        };
        let creation = creation();
        let mut readings = ChangeReadings::of(&creation, states, Utc::now());
        narrow_by_change_filters(&cache, candidates, &mut readings, hops)
            .into_iter()
            .map(|subscription| subscription.id.to_string())
            .collect()
    }

    /// The commit cannot read the linked Parking, so the hopping subscription
    /// is admitted for its delivery to decide.
    #[test]
    fn a_deferred_hop_admits_the_subscription_undecided() {
        pretty_assertions::assert_eq!(
            admitted_keys(vec![subscription(1, COMMERCIAL_HOP)], HopResolution::Deferred),
            vec!["urn:ngsi-ld:Subscription:1".to_owned()]
        );
    }

    /// The geoQ never hops, so a commit that cannot read the linked Parking
    /// still judges it: a write inside the square a `disjoint` geoQ excludes is
    /// not admitted, one outside it is.
    #[test]
    fn a_deferred_hop_still_judges_the_geo_q() {
        let hopping = || {
            placed(
                1,
                COMMERCIAL_HOP,
                vec![NotificationTrigger::EntityCreated],
                geo_q("disjoint", &square(HERE, 0.01), LOCATION),
            )
        };
        let written_at = |at: [f64; 2]| {
            let vehicle = entity(
                "urn:ngsi-ld:Vehicle:1",
                &["https://example.com/Vehicle"],
                &[(LOCATION, vec![geo_instance(&point(at), None)])],
            );
            let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
            let states = ChangedStates {
                current: Some(&vehicle),
                previous: None,
            };
            let creation = creation();
            let mut readings = ChangeReadings::of(&creation, states, Utc::now());
            narrow_by_change_filters(&cache, vec![hopping()], &mut readings, HopResolution::Deferred).len()
        };
        pretty_assertions::assert_eq!(written_at(HERE), 0);
        pretty_assertions::assert_eq!(written_at(FAR), 1);
    }

    /// Clause 4.9 EXAMPLE 13: with the Parking read, the hop decides.
    #[test]
    fn a_resolved_hop_decides_the_subscription() {
        let commercial = parking("commercial");
        let residential = parking("residential");
        pretty_assertions::assert_eq!(
            admitted_keys(vec![subscription(1, COMMERCIAL_HOP)], HopResolution::Resolved(&commercial)),
            vec!["urn:ngsi-ld:Subscription:1".to_owned()]
        );
        pretty_assertions::assert_eq!(
            admitted_keys(vec![subscription(1, COMMERCIAL_HOP)], HopResolution::Resolved(&residential)),
            Vec::<String>::new()
        );
    }

    /// The Vehicle as the write left it, its speed removed.
    fn vehicle_without_speed() -> EntityState {
        state(&json!([{
            "@id": "urn:ngsi-ld:Vehicle:1",
            "@type": ["https://example.com/Vehicle"],
            "https://example.com/isParkedIn": [{
                "@type": ["https://uri.etsi.org/ngsi-ld/Relationship"],
                "https://uri.etsi.org/ngsi-ld/hasObject": [{"@id": PARKING}]
            }]
        }]))
    }

    /// The keys of the candidates admitted for a write that took the Vehicle
    /// from `previous` to `current` through `instances`.
    fn admitted_through(
        candidates: Vec<Arc<CompiledSubscription>>,
        previous: &EntityState,
        current: &EntityState,
        instances: Vec<AttributeChange>,
    ) -> Vec<String> {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        let states = ChangedStates {
            current: Some(current),
            previous: Some(previous),
        };
        let change = EntityChange::new(EntityLifecycle::Modified, instances);
        let mut readings = ChangeReadings::of(&change, states, Utc::now());
        narrow_by_change_filters(&cache, candidates, &mut readings, HopResolution::Deferred)
            .into_iter()
            .map(|subscription| subscription.id.to_string())
            .collect()
    }

    /// The instance of `attribute` going through `kind`.
    fn instance(attribute: &str, kind: AttributeChangeKind) -> AttributeChange {
        AttributeChange {
            key: AttributeInstanceKey {
                attr: attribute.parse().expect("valid attribute name"),
                dataset_id: None,
            },
            kind,
        }
    }

    /// Clause 5.8.6: the candidates the state the write left admits come
    /// first, then those the removal is owed to that only the state before it
    /// admits, each once.
    #[test]
    fn a_removal_lists_what_the_state_left_admits_before_what_only_the_previous_state_admits() {
        let deleted = || vec![NotificationTrigger::AttributeDeleted];
        let candidates = vec![
            listening(1, "\"https://example.com/speed\">50", deleted()),
            listening(2, "\"https://example.com/isParkedIn\"", deleted()),
            listening(3, "\"https://example.com/speed\">100", deleted()),
        ];
        let removal = vec![instance("https://example.com/speed", AttributeChangeKind::Deleted)];
        pretty_assertions::assert_eq!(
            admitted_through(candidates, &vehicle(), &vehicle_without_speed(), removal),
            vec!["urn:ngsi-ld:Subscription:2".to_owned(), "urn:ngsi-ld:Subscription:1".to_owned()]
        );
    }

    /// Clause 5.8.6 matches the Entity that changed: a subscription the
    /// removal is not owed to, under the default triggers of Table 5.2.12-1,
    /// reads the state the write left alone, so a Replace that leaves the
    /// Vehicle outside its `q` notifies it nothing.
    #[test]
    fn a_removal_matches_the_previous_state_only_for_a_subscription_listening_to_the_removal() {
        let defaults = || DEFAULT_NOTIFICATION_TRIGGERS.to_vec();
        let candidates = vec![
            listening(1, "\"https://example.com/speed\">50", defaults()),
            listening(2, "\"https://example.com/isParkedIn\"", defaults()),
            listening(
                3,
                "\"https://example.com/speed\">50",
                effective_notification_triggers(Some(&[NotificationTrigger::EntityUpdated])),
            ),
        ];
        let replace = vec![
            instance("https://example.com/speed", AttributeChangeKind::Deleted),
            instance("https://example.com/isParkedIn", AttributeChangeKind::Updated),
        ];
        pretty_assertions::assert_eq!(
            admitted_through(candidates, &vehicle(), &vehicle_without_speed(), replace),
            vec!["urn:ngsi-ld:Subscription:2".to_owned(), "urn:ngsi-ld:Subscription:3".to_owned()]
        );
    }

    /// Clause 4.9: an attribute path alone holds when the entity defines it,
    /// so a `q` of `speed` admits the Vehicle that has a speed and not the one
    /// without.
    #[test]
    fn an_existence_q_admits_only_an_entity_defining_the_attribute() {
        let defaults = || DEFAULT_NOTIFICATION_TRIGGERS.to_vec();
        let update = || vec![instance("https://example.com/isParkedIn", AttributeChangeKind::Updated)];
        pretty_assertions::assert_eq!(
            admitted_through(
                vec![listening(1, "\"https://example.com/speed\"", defaults())],
                &vehicle(),
                &vehicle(),
                update()
            ),
            vec!["urn:ngsi-ld:Subscription:1".to_owned()]
        );
        pretty_assertions::assert_eq!(
            admitted_through(
                vec![listening(1, "\"https://example.com/speed\"", defaults())],
                &vehicle_without_speed(),
                &vehicle_without_speed(),
                update()
            ),
            Vec::<String>::new()
        );
    }

    /// A filter without a hop is decided wherever the change is filtered.
    #[test]
    fn a_subscription_without_a_hop_is_decided_either_way() {
        let commercial = parking("commercial");
        for hops in [HopResolution::Deferred, HopResolution::Resolved(&commercial)] {
            pretty_assertions::assert_eq!(
                admitted_keys(
                    vec![
                        subscription(1, "\"https://example.com/speed\">50"),
                        subscription(2, "\"https://example.com/speed\">100")
                    ],
                    hops
                ),
                vec!["urn:ngsi-ld:Subscription:1".to_owned()]
            );
        }
    }
}
