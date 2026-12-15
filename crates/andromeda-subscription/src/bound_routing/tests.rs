use crate::{
    bound_routing::{BoundRouting, Bounded, bound_of, passing_in},
    candidate_index::CandidateIndex,
    change_readings::{ChangeReadings, ChangedStates},
    compiled::CompiledSubscription,
    geo_filter::SubscriptionGeoFilter,
    geo_fixture::{change, selector},
    geo_routing::Placement,
    indexed_subscription::IndexedSubscription,
    q_fixture::filtering,
};
use andromeda_context_commit::subscription_key::SubscriptionKey;
use andromeda_ngsi_ld_entity::{
    entity_state::EntityState,
    reads::{
        attribute_change::{AttributeChange, AttributeChangeKind},
        attribute_instance_key::AttributeInstanceKey,
    },
};
use andromeda_ngsi_ld_model::{
    entity_change::{EntityChange, EntityLifecycle},
    notification::NotificationTrigger,
};
use andromeda_ngsi_ld_query::filter::reading::order_relation::OrderRelation;
use andromeda_ngsi_ld_query_evaluation::queried_entity::linked_entities::NoLinkedEntities;
use andromeda_tenancy::tenant_ref::TenantRef;
use chrono::Utc;
use proptest::{collection::vec, prelude::*};
use rustc_hash::{FxHashMap, FxHashSet};
use sonic_rs::{Value, json};
use std::sync::Arc;

const PROPERTY: &str = "https://uri.etsi.org/ngsi-ld/Property";

/// A subscription keyed `key` filtering on `q`.
fn subscription(key: i64, q: &str) -> Arc<CompiledSubscription> {
    Arc::new(filtering(key, q, vec![NotificationTrigger::EntityCreated], SubscriptionGeoFilter::Unrestricted))
}

/// The routing and the entries of `subscriptions`, each filed under its bound
/// when its `q` has one.
fn routed(subscriptions: &[Arc<CompiledSubscription>]) -> (BoundRouting, FxHashMap<SubscriptionKey, Arc<CompiledSubscription>>) {
    let mut routing = BoundRouting::default();
    let mut entries = FxHashMap::default();
    for subscription in subscriptions {
        if let Some((comparison, bound)) = bound_of(subscription) {
            routing.file(subscription.key, comparison, bound);
        }
        entries.insert(subscription.key, Arc::clone(subscription));
    }
    (routing, entries)
}

/// A Vehicle whose `speed` has one instance per value of `speeds`, and a
/// `load` of 3 when `loaded`.
fn vehicle(speeds: &[Value], loaded: bool) -> EntityState {
    let instances: Vec<Value> = speeds
        .iter()
        .enumerate()
        .map(|(dataset, speed)| {
            json!({
                "@type": [PROPERTY],
                "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": speed}],
                "https://uri.etsi.org/ngsi-ld/datasetId": [{"@id": format!("urn:ngsi-ld:Dataset:{dataset}")}]
            })
        })
        .collect();
    let mut entity = json!({"@id": "urn:ngsi-ld:Vehicle:1", "@type": ["https://example.com/Vehicle"]});
    if !instances.is_empty() {
        entity["https://example.com/speed"] = Value::from(instances);
    }
    if loaded {
        entity["https://example.com/load"] = json!([{"@type": [PROPERTY], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 3}]}]);
    }
    EntityState::from_slice(&sonic_rs::to_vec(&json!([entity])).expect("JSON")).expect("a stored entity decodes")
}

/// The creation of a Vehicle.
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

/// The keys the routing reaches for the creation of `state`.
fn reached(routing: &BoundRouting, entries: &FxHashMap<SubscriptionKey, Arc<CompiledSubscription>>, state: &EntityState) -> Vec<i64> {
    let change = creation();
    let readings = ChangeReadings::of(
        &change,
        ChangedStates {
            current: Some(state),
            previous: None,
        },
        Utc::now(),
    );
    let mut keys = FxHashSet::default();
    routing.route(&Placement::Probed(&readings), entries, &mut keys);
    sorted(keys)
}

/// `keys` as numbers, in order.
fn sorted(keys: impl IntoIterator<Item = SubscriptionKey>) -> Vec<i64> {
    let mut keys: Vec<i64> = keys.into_iter().map(SubscriptionKey::get).collect();
    keys.sort_unstable();
    keys
}

#[test]
fn a_q_ordering_one_attribute_against_a_number_is_bounded_and_no_other_q_is() {
    for (q, relation) in [
        ("speed>5", OrderRelation::Greater),
        ("speed>=5.5", OrderRelation::GreaterOrEqual),
        ("speed<-2", OrderRelation::Less),
        ("speed<=1e3", OrderRelation::LessOrEqual),
        ("speed.unit>5", OrderRelation::Greater),
    ] {
        let (comparison, _) = bound_of(&subscription(1, q)).unwrap_or_else(|| panic!("{q} is bounded"));
        pretty_assertions::assert_eq!(comparison.relation, relation, "{q}");
    }
    for q in [
        "speed>5;speed<9",
        "speed>5|load>1",
        "speed==5",
        "speed!=5",
        "speed>\"5\"",
        "speed>2022-01-01T00:00:00Z",
        "speed==1..5",
        "speed",
        "\"https://example.com/isParkedIn\"{\"https://example.com/category\"}>5",
    ] {
        assert!(bound_of(&subscription(1, q)).is_none(), "{q} is not bounded");
    }
}

#[test]
fn a_group_is_held_in_the_order_of_its_bounds_and_a_subscription_leaves_it_alone() {
    let subscriptions: Vec<_> = [7, 3, 5, 3, 9]
        .iter()
        .zip(1..)
        .map(|(bound, key)| subscription(key, &format!("speed>{bound}")))
        .collect();
    let (mut routing, entries) = routed(&subscriptions);
    let [group] = routing.groups.values().collect::<Vec<_>>()[..] else {
        panic!("one group");
    };
    let bounds: Vec<String> = group.iter().map(|filed: &Bounded| filed.bound.to_string()).collect();
    pretty_assertions::assert_eq!(bounds, ["3", "3", "5", "7", "9"]);
    routing.unfile(SubscriptionKey::try_from(4).expect("a key"));
    let mut everything = FxHashSet::default();
    routing.route(&Placement::Unprobed, &entries, &mut everything);
    pretty_assertions::assert_eq!(sorted(everything), vec![1, 2, 3, 5]);
    for key in [1, 2, 3, 5] {
        routing.unfile(SubscriptionKey::try_from(key).expect("a key"));
    }
    assert!(routing.groups.is_empty() && routing.filed.is_empty());
}

#[test]
fn a_state_reaches_the_bounds_its_value_passes_on_either_side() {
    let greater: Vec<_> = (0..10).map(|bound| subscription(bound + 1, &format!("speed>{bound}"))).collect();
    let less: Vec<_> = (0..10).map(|bound| subscription(bound + 101, &format!("speed<={bound}"))).collect();
    let (routing, entries) = routed(&[greater, less].concat());
    pretty_assertions::assert_eq!(
        reached(&routing, &entries, &vehicle(&[json!(4.5)], false)),
        [vec![1, 2, 3, 4, 5], (106..=110).collect()].concat()
    );
    pretty_assertions::assert_eq!(reached(&routing, &entries, &vehicle(&[], true)), Vec::<i64>::new());
}

#[test]
fn every_value_of_an_attribute_and_every_state_reaches_its_bounds() {
    let greater: Vec<_> = (0..10).map(|bound| subscription(bound + 1, &format!("speed>{bound}"))).collect();
    let (routing, entries) = routed(&greater);
    pretty_assertions::assert_eq!(
        reached(&routing, &entries, &vehicle(&[json!(1), json!(6), json!("9")], false)),
        vec![1, 2, 3, 4, 5, 6]
    );
    let [comparison] = routing.groups.keys().collect::<Vec<_>>()[..] else {
        panic!("one group");
    };
    let slow = vehicle(&[json!(2)], false);
    let fast = vehicle(&[json!(8)], false);
    let filed = routing.groups.get(comparison).expect("the group");
    let passing = passing_in(comparison, filed, &[&slow, &fast], &entries);
    pretty_assertions::assert_eq!(sorted(passing.iter().map(|filed| filed.key)), (1..=8).collect::<Vec<_>>());
    pretty_assertions::assert_eq!(filed.len(), 10);
}

#[test]
fn a_change_without_a_state_reaches_every_bounded_subscription() {
    let subscriptions: Vec<_> = (0..4).map(|bound| subscription(bound + 1, &format!("speed>{bound}"))).collect();
    let (routing, entries) = routed(&subscriptions);
    let mut keys = FxHashSet::default();
    routing.route(&Placement::Unprobed, &entries, &mut keys);
    pretty_assertions::assert_eq!(sorted(keys), vec![1, 2, 3, 4]);
}

#[test]
fn the_index_matches_a_bounded_subscription_its_state_passes_and_its_selector_selects() {
    let mut index = CandidateIndex::new(TenantRef::UnnamedDefault);
    for (offset, entity_type) in [(1, "https://example.com/Vehicle"), (101, "https://example.com/Bus")] {
        for bound in 0..10 {
            let mut compiled = filtering(
                offset + bound,
                &format!("speed>{bound}"),
                vec![NotificationTrigger::EntityCreated],
                SubscriptionGeoFilter::Unrestricted,
            );
            compiled.selectors = vec![selector(entity_type, None)];
            index.insert(IndexedSubscription::new(Arc::new(compiled)));
        }
    }
    let event = change(
        "urn:ngsi-ld:Vehicle:1",
        &["https://example.com/Vehicle"],
        EntityLifecycle::Created,
        &[("https://example.com/speed", AttributeChangeKind::Created)],
    );
    let state = vehicle(&[json!(4.5)], false);
    let readings = ChangeReadings::of(
        &event.change,
        ChangedStates {
            current: Some(&state),
            previous: None,
        },
        Utc::now(),
    );
    let matched = |index: &CandidateIndex, placement| sorted(index.find_matching(&event, placement).matched.iter().map(|subscription| subscription.key));
    pretty_assertions::assert_eq!(matched(&index, Placement::Probed(&readings)), vec![1, 2, 3, 4, 5]);
    pretty_assertions::assert_eq!(matched(&index, Placement::Unprobed), (1..=10).collect::<Vec<_>>());
    index.remove(&"urn:ngsi-ld:Subscription:3".parse().expect("an identifier"));
    pretty_assertions::assert_eq!(matched(&index, Placement::Probed(&readings)), vec![1, 2, 4, 5]);
}

/// One written `q` of the parity property: a relation, an attribute and a
/// bound.
fn written_q() -> impl Strategy<Value = String> {
    (
        prop_oneof![Just(">"), Just(">="), Just("<"), Just("<=")],
        prop_oneof![Just("speed"), Just("load")],
        prop_oneof![
            (-3_i32..12).prop_map(|bound| bound.to_string()),
            (-30_i32..120).prop_map(|tenths| format!("{}.{}", tenths / 10, tenths.rem_euclid(10)))
        ],
    )
        .prop_map(|(relation, attribute, bound)| format!("{attribute}{relation}{bound}"))
}

/// One value of a `speed` instance of the parity property.
fn written_speed() -> impl Strategy<Value = Value> {
    prop_oneof![
        (-5_i32..14).prop_map(|speed| json!(speed)),
        (-50_i32..140).prop_map(|tenths| json!(f64::from(tenths) / 10.0)),
        (0_i32..10).prop_map(|speed| json!(speed.to_string())),
        Just(json!(true)),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(500))]

    /// The routing reaches exactly the bounded subscriptions whose `q` one of
    /// the states passes, as each `q` run on each state finds them.
    #[test]
    fn the_routing_reaches_exactly_the_subscriptions_whose_q_a_state_passes(
        qs in vec(written_q(), 1..40),
        states in vec((vec(written_speed(), 0..4), any::<bool>()), 1..3),
    ) {
        let subscriptions: Vec<_> = qs.iter().zip(1..).map(|(q, key)| subscription(key, q)).collect();
        let (routing, entries) = routed(&subscriptions);
        let states: Vec<EntityState> = states.iter().map(|(speeds, loaded)| vehicle(speeds, *loaded)).collect();
        let held: Vec<&EntityState> = states.iter().collect();
        let mut reached = FxHashSet::default();
        for (comparison, group) in &routing.groups {
            reached.extend(passing_in(comparison, group, &held, &entries).iter().map(|filed| filed.key));
        }
        let expected = subscriptions
            .iter()
            .filter(|subscription| {
                let query = subscription.compiled_q.as_ref().expect("a q");
                held.iter().any(|state| query.prepared().holds(*state, NoLinkedEntities))
            })
            .map(|subscription| subscription.key);
        prop_assert_eq!(sorted(reached), sorted(expected));
    }
}
