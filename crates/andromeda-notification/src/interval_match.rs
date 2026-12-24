//! Matching entity states against a periodic subscription's filters (clause
//! 5.8.6).
//!
//! The store reads a periodic notification's candidates through the query
//! engine, which keeps only the entities the subscription's `q`, `geoQ` and
//! `scopeQ` accept and its `pick` and `omit` leave a member of. The entity
//! filters a change-driven notification applies decide them again here, at the
//! instant the store judged them at, so an entity is notified only when both
//! executions accept it.

use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity::{error::EntityError, query::EntityQueryService};
use andromeda_ngsi_ld_entity::{entity_state::EntityState, queried::linked_states::LinkedStates};
use andromeda_ngsi_ld_query::{filter::Filter, name_stage::Expanded};
use andromeda_subscription::{compiled::CompiledSubscription, matching::matches_entity_filters};
use chrono::{DateTime, Utc};

/// The entities of a page the subscription's filters accept as they stand at
/// `at`, the entities a `rel{…}` hop of its `q` crosses into read
/// from the store (clause 4.9).
///
/// # Errors
///
/// Returns the store's [`EntityError`] when the linked entities cannot be read.
pub(crate) async fn matching_entities(
    entity_query: &EntityQueryService,
    target: &ContextTarget,
    sub: &CompiledSubscription,
    entities: Vec<EntityState>,
    at: DateTime<Utc>,
) -> Result<Vec<EntityState>, EntityError> {
    let entities = standing_at(entities, at);
    let hops: Vec<&Filter<Expanded>> = sub.hopping_filters().collect();
    let linked = if hops.is_empty() {
        LinkedStates::new()
    } else {
        let roots: Vec<&EntityState> = entities.iter().collect();
        entity_query.linked_filter_states(target, &roots, &hops, at).await?
    };
    Ok(admitted(sub, entities, &linked, at))
}

/// The entities as they stand at `at`.
///
/// Clause 4.22: an Entity or attribute instance past its `expiresAt` is
/// invalid, so it is removed before any filter reads the entity, and the
/// entities returned, the ones the notification carries, no longer hold it
/// either.
fn standing_at(mut entities: Vec<EntityState>, at: DateTime<Utc>) -> Vec<EntityState> {
    entities.retain(|entity| !entity.expired_at(at));
    for entity in &mut entities {
        entity.remove_expired_instances(at);
    }
    entities
}

/// The entities the subscription's entity filters admit, a hop crossing into
/// `linked`, that its `pick` and `omit` leave a member of at `at`.
fn admitted(sub: &CompiledSubscription, entities: Vec<EntityState>, linked: &LinkedStates, at: DateTime<Utc>) -> Vec<EntityState> {
    entities
        .into_iter()
        .filter(|entity| matches_entity_filters(sub, entity, linked) && sub.notified_members.left_in(entity, at))
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::{
        interval_match::{admitted, standing_at},
        periodic_fixture::stored_projection,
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
    use andromeda_ngsi_ld_lexicon::time::date_time::NgsiLdDateTime;
    use andromeda_ngsi_ld_model::{
        entity_change::{EntityChange, EntityLifecycle},
        subscription::Subscription,
    };
    use andromeda_ngsi_ld_query::filter::language_matching::LanguageMatching;
    use andromeda_subscription::{
        cache::SubscriptionCache,
        change_filters::{HopResolution, narrow_by_change_filters},
        change_readings::{ChangeReadings, ChangedStates},
        compilation::compile_subscription,
        compiled::CompiledSubscription,
        notifying_since::NotifyingSince,
        stored_subscription::StoredSubscription,
    };
    use andromeda_tenancy::tenant_ref::TenantRef;
    use chrono::{DateTime, Utc};
    use pretty_assertions::assert_eq;
    use sonic_rs::{Value, json};
    use std::sync::Arc;

    const SPEED: &str = "https://example.org/speed";

    /// A periodic subscription on `q=speed>10`, its `q` already expanded.
    fn speeding() -> Subscription {
        sonic_rs::from_value(&json!({
            "id": "urn:ngsi-ld:Subscription:speeding",
            "type": "Subscription",
            "entities": [{"type": "https://example.org/Vehicle"}],
            "q": format!("\"{SPEED}\">10"),
            "timeInterval": 60,
            "notification": {"endpoint": {"uri": "http://subscriber.example.org/notify", "accept": "application/json"}},
            "status": "active",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        }))
        .expect("valid subscription")
    }

    /// The entities `subscription` notifies of, as they stand at `at`, a hop
    /// crossing into `linked`.
    fn filtered(subscription: Subscription, entities: Vec<EntityState>, at: DateTime<Utc>, linked: &LinkedStates) -> Vec<EntityState> {
        admitted(&compiled(subscription), standing_at(entities, at), linked, at)
    }

    fn compiled(subscription: Subscription) -> CompiledSubscription {
        compile_subscription(
            &StoredSubscription {
                key: SubscriptionKey::try_from(1).expect("a valid key"),
                subscription,
                notifying_since: NotifyingSince {
                    active: StoreInstant::new(DateTime::<Utc>::MIN_UTC),
                    selected: StoreInstant::new(DateTime::<Utc>::MIN_UTC),
                },
            },
            LanguageMatching::TagEquality,
        )
    }

    fn instant(raw: &str) -> DateTime<Utc> {
        raw.parse::<NgsiLdDateTime>().expect("instant parses").get()
    }

    /// A Vehicle whose `speed` is 20 until `expires_at`.
    fn vehicle(expires_at: &str) -> EntityState {
        let document = json!([{
            "@id": "urn:ngsi-ld:Vehicle:1",
            "@type": ["https://example.org/Vehicle"],
            SPEED: [{
                "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
                "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 20}],
                "https://uri.etsi.org/ngsi-ld/expiresAt": [{"@type": "https://uri.etsi.org/ngsi-ld/DateTime", "@value": expires_at}]
            }]
        }]);
        EntityState::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect("a stored entity decodes")
    }

    /// Clause 4.22: an instance past its `expiresAt` is invalid, so a periodic
    /// `q` cannot match through it while the sweep has yet to delete it.
    #[test]
    fn a_periodic_q_does_not_match_through_an_expired_instance() {
        let matched = filtered(
            speeding(),
            vec![vehicle("2030-01-01T00:00:00Z")],
            instant("2030-01-01T00:00:00Z"),
            &LinkedStates::new(),
        );
        assert_eq!(matched, Vec::<EntityState>::new());
    }

    /// A Vehicle whose `speed` is 20 and never expires, the Vehicle itself
    /// expiring at `expires_at`.
    fn expiring_vehicle(expires_at: &str) -> EntityState {
        let document = json!([{
            "@id": "urn:ngsi-ld:Vehicle:1",
            "@type": ["https://example.org/Vehicle"],
            "https://uri.etsi.org/ngsi-ld/expiresAt": [{"@type": "https://uri.etsi.org/ngsi-ld/DateTime", "@value": expires_at}],
            SPEED: [{
                "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
                "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 20}]
            }]
        }]);
        EntityState::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect("a stored entity decodes")
    }

    /// Clause 4.22: an Entity past its `expiresAt` is invalid, so a periodic
    /// evaluation leaves it out while the sweep has yet to delete it, and
    /// carries it while it stands.
    #[test]
    fn a_periodic_evaluation_leaves_out_an_entity_past_its_own_expiry() {
        let at_expiry = filtered(
            speeding(),
            vec![expiring_vehicle("2030-01-01T00:00:00Z")],
            instant("2030-01-01T00:00:00Z"),
            &LinkedStates::new(),
        );
        assert_eq!(at_expiry, Vec::<EntityState>::new());
        let before = filtered(
            speeding(),
            vec![expiring_vehicle("2030-01-01T00:00:00Z")],
            instant("2029-01-01T00:00:00Z"),
            &LinkedStates::new(),
        );
        assert_eq!(before, vec![expiring_vehicle("2030-01-01T00:00:00Z")]);
    }

    /// Clause 4.22 decides at the tick's one instant: an instance expiring a
    /// second after it still stands for the tick, however late the
    /// evaluation ends.
    #[test]
    fn a_periodic_q_matches_through_an_instance_expiring_after_the_tick_instant() {
        let matched = filtered(
            speeding(),
            vec![vehicle("2030-01-01T00:00:01Z")],
            instant("2030-01-01T00:00:00Z"),
            &LinkedStates::new(),
        );
        assert_eq!(matched, vec![vehicle("2030-01-01T00:00:01Z")]);
    }

    #[test]
    fn a_periodic_q_matches_through_a_standing_instance() {
        let matched = filtered(
            speeding(),
            vec![vehicle("2030-01-01T00:00:00Z")],
            instant("2029-01-01T00:00:00Z"),
            &LinkedStates::new(),
        );
        assert_eq!(matched, vec![vehicle("2030-01-01T00:00:00Z")]);
    }

    /// Clause 5.8.6: an entity the `pick` leaves no member of at the tick's
    /// instant is not one the notification carries.
    #[test]
    fn a_periodic_pick_carries_only_the_entities_it_leaves_a_member_of() {
        let picking = |attribute: &str| {
            let mut subscription = sonic_rs::to_string(&speeding())
                .and_then(|text| sonic_rs::from_str::<Value>(&text))
                .expect("the subscription serialises");
            subscription["q"] = Value::new_null();
            subscription["notification"]["pick"] = stored_projection(&[attribute]);
            sonic_rs::from_value(&subscription).expect("valid subscription")
        };
        let carried = |attribute: &str, at: &str| filtered(picking(attribute), vec![vehicle("2030-01-01T00:00:00Z")], instant(at), &LinkedStates::new()).len();
        assert_eq!(carried(SPEED, "2029-01-01T00:00:00Z"), 1);
        assert_eq!(carried(SPEED, "2030-01-01T00:00:00Z"), 0);
        assert_eq!(carried("https://example.org/brand", "2029-01-01T00:00:00Z"), 0);
    }

    /// Clause 5.8.6: "If none of query, geoquery and Scope query are defined,
    /// then all subscribed Entities shall be included". A stored `geoQ` that no
    /// longer compiles is defined, so the periodic notification carries no
    /// entity rather than every one.
    #[test]
    fn a_periodic_geo_q_that_no_longer_compiles_carries_no_entity() {
        let mut subscription = sonic_rs::to_string(&speeding())
            .and_then(|text| sonic_rs::from_str::<Value>(&text))
            .expect("the subscription serialises");
        subscription["q"] = Value::new_null();
        // Coordinates a string encodes are read when the `geoQ` is compiled, so
        // ones that are no JSON make a stored `geoQ` that no longer compiles.
        subscription["geoQ"] = json!({"georel": "near;maxDistance==2000", "geometry": "Point", "coordinates": "[1, "});
        let subscription: Subscription = sonic_rs::from_value(&subscription).expect("valid subscription");
        let matched = filtered(
            subscription,
            vec![vehicle("2030-01-01T00:00:00Z")],
            instant("2029-01-01T00:00:00Z"),
            &LinkedStates::new(),
        );
        assert_eq!(matched, Vec::<EntityState>::new());
    }

    /// Clause 4.9 EXAMPLE 13: a periodic `q` hop reads the entity the
    /// Relationship names, as the sweep gathered it.
    #[test]
    fn a_periodic_hop_reads_the_linked_entity() {
        let subscription: Subscription = sonic_rs::from_value(&json!({
            "id": "urn:ngsi-ld:Subscription:parked",
            "type": "Subscription",
            "entities": [{"type": "https://example.org/Vehicle"}],
            "q": "\"https://example.org/isParkedIn\"{\"https://example.org/category\"}==\"commercial\"",
            "timeInterval": 60,
            "notification": {"endpoint": {"uri": "http://subscriber.example.org/notify", "accept": "application/json"}},
            "status": "active",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        }))
        .expect("valid subscription");
        let parked = |vehicle: &str, parking: &str| {
            let document = json!([{
                "@id": vehicle,
                "@type": ["https://example.org/Vehicle"],
                "https://example.org/isParkedIn": [{
                    "@type": ["https://uri.etsi.org/ngsi-ld/Relationship"],
                    "https://uri.etsi.org/ngsi-ld/hasObject": [{"@id": parking}]
                }]
            }]);
            EntityState::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect("a stored entity decodes")
        };
        let mut linked = LinkedStates::new();
        for (parking, category) in [("urn:p1", "commercial"), ("urn:p2", "residential")] {
            let document = json!([{
                "@id": parking,
                "@type": ["https://example.org/Parking"],
                "https://example.org/category": [{
                    "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
                    "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": category}]
                }]
            }]);
            linked.insert(Arc::new(
                EntityState::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect("a stored entity decodes"),
            ));
        }
        let matched = filtered(
            subscription,
            vec![parked("urn:v1", "urn:p1"), parked("urn:v2", "urn:p2")],
            instant("2029-01-01T00:00:00Z"),
            &linked,
        );
        assert_eq!(matched, vec![parked("urn:v1", "urn:p1")]);
    }

    /// Table 5.2.12-1 matches `csf` against Context Source Registrations, so on
    /// an entity subscription it does not decide which entities a periodic
    /// notification carries, whatever it says of them.
    #[test]
    fn a_periodic_subscription_ignores_its_csf() {
        let mut subscription = sonic_rs::to_string(&speeding())
            .and_then(|text| sonic_rs::from_str::<Value>(&text))
            .expect("the subscription serialises");
        subscription["q"] = Value::new_null();
        subscription["csf"] = json!(format!("\"{SPEED}\">30"));
        let subscription: Subscription = sonic_rs::from_value(&subscription).expect("valid subscription");

        let carried = filtered(
            subscription,
            vec![vehicle("2030-01-01T00:00:00Z")],
            instant("2029-01-01T00:00:00Z"),
            &LinkedStates::new(),
        );

        assert_eq!(carried, vec![vehicle("2030-01-01T00:00:00Z")]);
    }

    /// A Vehicle with a `speed` of 20 until `expires_at`, a `location` in
    /// Heidelberg and the scope `/Spain`.
    fn located_vehicle(expires_at: &str) -> EntityState {
        let document = json!([{
            "@id": "urn:ngsi-ld:Vehicle:1",
            "@type": ["https://example.org/Vehicle"],
            SPEED: [{
                "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
                "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 20}],
                "https://uri.etsi.org/ngsi-ld/expiresAt": [{"@type": "https://uri.etsi.org/ngsi-ld/DateTime", "@value": expires_at}]
            }],
            "https://uri.etsi.org/ngsi-ld/location": [{
                "@type": ["https://uri.etsi.org/ngsi-ld/GeoProperty"],
                "https://uri.etsi.org/ngsi-ld/hasValue": [{
                    "@type": ["https://purl.org/geojson/vocab#Point"],
                    "https://purl.org/geojson/vocab#coordinates": [{"@list": [{"@value": 8.684_783}, {"@value": 49.406_132}]}]
                }]
            }],
            "https://uri.etsi.org/ngsi-ld/scope": [{"@value": "/Spain"}]
        }]);
        EntityState::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect("a stored entity decodes")
    }

    /// A periodic subscription whose only entity filter is `member`.
    fn filtering_on(member: &str, filter: &Value) -> Subscription {
        let mut subscription = sonic_rs::to_string(&speeding())
            .and_then(|text| sonic_rs::from_str::<Value>(&text))
            .expect("the subscription serialises");
        subscription["q"] = Value::new_null();
        subscription[member] = filter.clone();
        sonic_rs::from_value(&subscription).expect("valid subscription")
    }

    /// Whether the periodic notification at `at` carries the entity.
    fn interval_carries(subscription: Subscription, entity: EntityState, at: DateTime<Utc>) -> bool {
        !filtered(subscription, vec![entity], at, &LinkedStates::new()).is_empty()
    }

    /// Whether the creation of the entity notifies the subscription, its
    /// `geoQ` decided by the predicate the change filters share.
    fn change_notifies(subscription: Subscription, entity: &EntityState) -> bool {
        let creation = EntityChange::new(
            EntityLifecycle::Created,
            vec![AttributeChange {
                key: AttributeInstanceKey {
                    attr: SPEED.parse().expect("valid attribute name"),
                    dataset_id: None,
                },
                kind: AttributeChangeKind::Created,
            }],
        );
        let states = ChangedStates {
            current: Some(entity),
            previous: None,
        };
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        let mut readings = ChangeReadings::of(&creation, states, Utc::now());
        !narrow_by_change_filters(&cache, vec![Arc::new(compiled(subscription))], &mut readings, HopResolution::Deferred).is_empty()
    }

    /// Clause 5.8.6: a periodic notification and a change-driven one decide
    /// `q`, `geoQ` and `scopeQ` alike, so one entity is kept or
    /// refused by both.
    #[test]
    fn an_interval_and_a_change_keep_and_refuse_the_same_entity_by_each_filter() {
        let at = instant("2029-01-01T00:00:00Z");
        let live = "2099-01-01T00:00:00Z";
        let near = json!({"georel": "near;maxDistance==100000", "geometry": "Point", "coordinates": "[8.6724, 49.3988]"});
        let far = json!({"georel": "near;maxDistance==10", "geometry": "Point", "coordinates": "[8.6724, 49.3988]"});
        let cases = [
            ("q", json!(format!("\"{SPEED}\">10")), json!(format!("\"{SPEED}\">30"))),
            ("scopeQ", json!("/Spain"), json!("/France")),
            ("geoQ", near, far),
        ];
        for (member, kept, refused) in cases {
            assert_eq!(
                (
                    member,
                    interval_carries(filtering_on(member, &kept), located_vehicle(live), at),
                    change_notifies(filtering_on(member, &kept), &located_vehicle(live)),
                ),
                (member, true, true),
            );
            assert_eq!(
                (
                    member,
                    interval_carries(filtering_on(member, &refused), located_vehicle(live), at),
                    change_notifies(filtering_on(member, &refused), &located_vehicle(live)),
                ),
                (member, false, false),
            );
        }
    }

    /// Clause 4.22: an instance past its `expiresAt` is invalid on both paths,
    /// so a filter reading it refuses the entity on both.
    #[test]
    fn an_interval_and_a_change_refuse_an_entity_whose_instance_has_expired() {
        let filter = || filtering_on("q", &json!(format!("\"{SPEED}\">10")));
        let expired = "2020-01-01T00:00:00Z";
        assert_eq!(
            (
                interval_carries(filter(), located_vehicle(expired), instant("2029-01-01T00:00:00Z")),
                change_notifies(filter(), &located_vehicle(expired)),
            ),
            (false, false)
        );
    }
}
