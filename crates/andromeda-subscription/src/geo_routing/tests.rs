//! Matching changes against subscriptions routed by place, through the
//! candidate index and the entity filters as the durable path runs them.
//!
//! Every `near` below is `near;maxDistance==200` unless it says otherwise.

use crate::{
    cache::SubscriptionCache,
    change_readings::{ChangeReadings, ChangedStates},
    geo_filter::SubscriptionGeoFilter,
    geo_fixture::{
        AWAY,
        BUILDING,
        FAR,
        HERE,
        LOCATION,
        change,
        creation,
        entity,
        geo_q,
        instance,
        notified,
        notified_by_creation,
        point,
        selector,
        square,
        subscription,
        subscription_id,
    },
    geo_routing::Placement,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_entity::reads::attribute_change::AttributeChangeKind;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{entity_change::EntityLifecycle, notification::NotificationTrigger};
use andromeda_ngsi_ld_query::filter::language_matching::LanguageMatching;
use andromeda_tenancy::tenant_ref::TenantRef;
use chrono::Utc;
use pretty_assertions::assert_eq;
use serde_json::Value;
use std::collections::HashSet;

const TOWER: &str = "https://example.com/Tower";
const VEHICLE: &str = "https://example.com/Vehicle";
const OBSERVATION_POINT: &str = "https://example.com/observationPoint";

/// 7 m east of `HERE`.
const BESIDE: [f64; 2] = [13.4001, 52.52];

/// `near;maxDistance==200` around the point `at` on `location`.
fn near(at: [f64; 2]) -> SubscriptionGeoFilter {
    geo_q("near;maxDistance==200", &point(at), LOCATION)
}

/// A live cache holding `subscriptions`, each `(key, selectors, geoQ)` listening
/// to `entityCreated`.
fn cached(subscriptions: Vec<(i64, Vec<&str>, SubscriptionGeoFilter)>) -> SubscriptionCache {
    let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
    for (key, types, geo_q) in subscriptions {
        let selectors = types.into_iter().map(|type_expression| selector(type_expression, None)).collect();
        cache.insert(
            &ContextTarget::Live,
            subscription(key, selectors, geo_q, vec![NotificationTrigger::EntityCreated]),
        );
    }
    cache
}

/// The `location` of a Building at `at`.
fn located(at: [f64; 2]) -> Vec<(&'static str, Vec<Value>)> {
    vec![(LOCATION, vec![instance(&point(at), None)])]
}

/// The identifiers of the subscriptions keyed `keys`.
fn ids(keys: &[i64]) -> Vec<Identifier> {
    keys.iter().copied().map(subscription_id).collect()
}

#[test]
fn a_typed_near_subscription_is_matched_only_by_a_change_inside_its_reach() {
    let cache = cached(vec![
        (1, vec![BUILDING], near(HERE)),
        (2, vec![BUILDING], near(AWAY)),
        (3, vec![BUILDING], near(FAR)),
    ]);
    let (matched, funnel) = notified_by_creation(&cache, "urn:ngsi-ld:Building:1", &[BUILDING], &located(BESIDE));
    assert_eq!(matched, ids(&[1]));
    assert_eq!((funnel.placed, funnel.routed), (1, 1));
}

#[test]
fn a_change_outside_every_reach_evaluates_no_geo_subscription() {
    let cache = cached(vec![
        (1, vec![BUILDING], near(HERE)),
        (2, vec![BUILDING], near(AWAY)),
        (3, vec![BUILDING], near(FAR)),
    ]);
    let (matched, funnel) = notified_by_creation(&cache, "urn:ngsi-ld:Building:1", &[BUILDING], &located([0.0, 0.0]));
    assert_eq!(matched, ids(&[]));
    assert_eq!(funnel.evaluated, 0);
}

/// Clause 4.10: `disjoint` matches away from the reference, where no box
/// reaches, so the subscription is routed by its type and judged.
#[test]
fn a_disjoint_subscription_is_routed_by_its_type_and_judged() {
    let cache = cached(vec![(1, vec![BUILDING], geo_q("disjoint", &square(HERE, 0.01), LOCATION))]);
    let (far, funnel) = notified_by_creation(&cache, "urn:ngsi-ld:Building:1", &[BUILDING], &located(FAR));
    assert_eq!(far, ids(&[1]));
    assert_eq!((funnel.placed, funnel.routed), (0, 1));
    assert_eq!(notified_by_creation(&cache, "urn:ngsi-ld:Building:1", &[BUILDING], &located(HERE)).0, ids(&[]));
}

/// Clause 4.10: a lone `minDistance` matches arbitrarily far from the
/// reference; `AWAY` is 677 m from `HERE`, `BESIDE` 7 m.
#[test]
fn a_lone_minimum_distance_subscription_is_routed_by_its_type() {
    let cache = cached(vec![(1, vec![BUILDING], geo_q("near;minDistance==300", &point(HERE), LOCATION))]);
    assert_eq!(notified_by_creation(&cache, "urn:ngsi-ld:Building:1", &[BUILDING], &located(AWAY)).0, ids(&[1]));
    assert_eq!(
        notified_by_creation(&cache, "urn:ngsi-ld:Building:1", &[BUILDING], &located(BESIDE)).0,
        ids(&[])
    );
}

#[test]
fn a_subscription_selecting_an_id_is_routed_by_its_id_not_its_place() {
    let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
    cache.insert(
        &ContextTarget::Live,
        subscription(
            1,
            vec![selector(BUILDING, Some("urn:ngsi-ld:Building:1"))],
            near(HERE),
            vec![NotificationTrigger::EntityCreated],
        ),
    );
    let (far, funnel) = notified_by_creation(&cache, "urn:ngsi-ld:Building:1", &[BUILDING], &located(FAR));
    assert_eq!((far, funnel.routed), (ids(&[]), 1));
    let (other, funnel) = notified_by_creation(&cache, "urn:ngsi-ld:Building:2", &[BUILDING], &located(HERE));
    assert_eq!((other, funnel.routed), (ids(&[]), 0));
}

#[test]
fn a_geo_subscription_without_a_selector_is_routed_through_the_any_type_partition() {
    let cache = cached(vec![(1, Vec::new(), near(HERE))]);
    assert_eq!(notified_by_creation(&cache, "urn:ngsi-ld:Vehicle:1", &[VEHICLE], &located(HERE)).0, ids(&[1]));
}

/// Clause 4.17: `Building|Tower` is placed under both types, and an Entity of
/// both reaches it through both partitions.
#[test]
fn a_type_expression_is_matched_once_for_an_entity_of_both_types() {
    let cache = cached(vec![(1, vec!["https://example.com/Building|https://example.com/Tower"], near(HERE))]);
    let (matched, funnel) = notified_by_creation(&cache, "urn:ngsi-ld:Building:1", &[BUILDING, TOWER], &located(HERE));
    assert_eq!((matched, funnel.placed), (ids(&[1]), 1));
}

#[test]
fn an_unprobed_match_lists_every_placed_subscription_of_the_types() {
    let cache = cached(vec![(1, vec![BUILDING], near(HERE)), (2, vec![BUILDING], near(AWAY))]);
    let outcome = cache.find_matching(&ContextTarget::Live, &creation("urn:ngsi-ld:Building:1", &[BUILDING]), Placement::Unprobed);
    let matched: HashSet<Identifier> = outcome.matched.iter().map(|matched| matched.id.clone()).collect();
    assert_eq!(matched, HashSet::from([subscription_id(1), subscription_id(2)]));
}

/// Clause 5.8.6: the removal is owed to the subscription, so the state before
/// it is read, and routed by too.
#[test]
fn a_change_removing_the_location_is_routed_by_the_state_before_it() {
    let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
    cache.insert(
        &ContextTarget::Live,
        subscription(1, vec![selector(BUILDING, None)], near(HERE), vec![NotificationTrigger::AttributeDeleted]),
    );
    let before = entity("urn:ngsi-ld:Building:1", &[BUILDING], &located(HERE));
    let after = entity("urn:ngsi-ld:Building:1", &[BUILDING], &[]);
    let removal = change(
        "urn:ngsi-ld:Building:1",
        &[BUILDING],
        EntityLifecycle::Modified,
        &[(LOCATION, AttributeChangeKind::Deleted)],
    );
    let states = ChangedStates {
        current: Some(&after),
        previous: Some(&before),
    };
    assert_eq!(notified(&cache, &ContextTarget::Live, &removal, states).0, ids(&[1]));
}

/// Clause 4.10: one instance meeting the restriction is enough.
#[test]
fn a_dataset_instance_reaches_a_placed_subscription() {
    let cache = cached(vec![(1, vec![BUILDING], near(HERE))]);
    let instances = vec![(
        LOCATION,
        vec![instance(&point(AWAY), None), instance(&point(HERE), Some("urn:ngsi-ld:Dataset:a"))],
    )];
    assert_eq!(notified_by_creation(&cache, "urn:ngsi-ld:Building:1", &[BUILDING], &instances).0, ids(&[1]));
}

/// Clause 4.10: an Entity without the `GeoProperty` the geoquery names does
/// not meet it.
#[test]
fn an_entity_without_the_named_geo_property_reaches_no_placed_subscription() {
    let cache = cached(vec![(1, vec![BUILDING], geo_q("near;maxDistance==200", &point(HERE), OBSERVATION_POINT))]);
    assert_eq!(notified_by_creation(&cache, "urn:ngsi-ld:Building:1", &[BUILDING], &located(HERE)).0, ids(&[]));
}

/// Table 5.2.12-1: a `timeInterval` subscription notifies on its own grid.
#[test]
fn a_periodic_subscription_is_routed_by_nothing() {
    let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
    let mut periodic = subscription(1, vec![selector(BUILDING, None)], near(HERE), vec![NotificationTrigger::EntityCreated]);
    periodic.time_interval_secs = Some(60.0);
    cache.insert(&ContextTarget::Live, periodic);
    let (matched, funnel) = notified_by_creation(&cache, "urn:ngsi-ld:Building:1", &[BUILDING], &located(HERE));
    assert_eq!((matched, funnel.routed), (ids(&[]), 0));
    assert!(cache.get(&ContextTarget::Live, &subscription_id(1)).is_some());
}

/// Bremen, the reference point the polygon fixtures sit around.
const BREMEN: [f64; 2] = [8.8072, 53.0758];

/// A square whose west wall is 100.06 m east of Bremen and whose centroid is
/// 170.10 m east of it.
fn east_square() -> Value {
    serde_json::json!({"type": "Polygon", "coordinates": [[
        [8.808_693, 53.075_171], [8.810_783, 53.075_171], [8.810_783, 53.076_429], [8.808_693, 53.076_429], [8.808_693, 53.075_171]
    ]]})
}

/// Clause 4.10 `near` measures the minimum distance, so a building whose
/// nearest wall is in range is notified though its centroid is not.
#[test]
fn a_near_subscription_matches_a_polygon_whose_nearest_wall_is_in_range() {
    let cache = cached(vec![(1, vec![BUILDING], geo_q("near;maxDistance==150", &point(BREMEN), LOCATION))]);
    let walls = vec![(LOCATION, vec![instance(&east_square(), None)])];
    assert_eq!(notified_by_creation(&cache, "urn:ngsi-ld:Building:1", &[BUILDING], &walls).0, ids(&[1]));
}

#[test]
fn a_min_distance_subscription_ignores_a_polygon_whose_nearest_wall_is_too_close() {
    let cache = cached(vec![(1, vec![BUILDING], geo_q("near;minDistance==150", &point(BREMEN), LOCATION))]);
    let walls = vec![(LOCATION, vec![instance(&east_square(), None)])];
    assert_eq!(notified_by_creation(&cache, "urn:ngsi-ld:Building:1", &[BUILDING], &walls).0, ids(&[]));
}

/// Clause 4.10: a reference with no coordinates meets nothing, so `disjoint`
/// holds for every Entity carrying the `GeoProperty` and no other relation
/// does.
#[test]
fn a_geo_q_with_an_empty_reference_is_met_only_through_disjoint() {
    let empty = serde_json::json!({"type": "Polygon", "coordinates": []});
    let cache = cached(vec![
        (1, vec![BUILDING], geo_q("disjoint", &empty, LOCATION)),
        (2, vec![BUILDING], geo_q("within", &empty, LOCATION)),
        (3, vec![BUILDING], geo_q("intersects", &empty, LOCATION)),
        (4, vec![BUILDING], geo_q("near;maxDistance==200", &empty, LOCATION)),
    ]);
    assert_eq!(notified_by_creation(&cache, "urn:ngsi-ld:Building:1", &[BUILDING], &located(HERE)).0, ids(&[1]));
}

/// Instances not projected before the routing cannot rule a subscription out,
/// so every subscription of the partition is listed and the matcher decides.
#[test]
fn a_probe_with_unprojected_instances_lists_every_placed_subscription() {
    let cache = cached(vec![(1, vec![BUILDING], near(HERE)), (2, vec![BUILDING], near(FAR))]);
    let creation = creation("urn:ngsi-ld:Building:1", &[BUILDING]);
    let building = entity("urn:ngsi-ld:Building:1", &[BUILDING], &located(BESIDE));
    let states = ChangedStates {
        current: Some(&building),
        previous: None,
    };
    let mut readings = ChangeReadings::of(&creation.change, states, Utc::now());
    let unprojected = cache.find_matching(&ContextTarget::Live, &creation, Placement::Probed(&readings));
    assert_eq!(unprojected.funnel.placed, 2);
    readings.project_carried();
    let projected = cache.find_matching(&ContextTarget::Live, &creation, Placement::Probed(&readings));
    assert_eq!(projected.funnel.placed, 1);
}
