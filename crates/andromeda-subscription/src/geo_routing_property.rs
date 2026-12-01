//! A property test pinning the routing by place to the authoritative matcher.
//!
//! Over random `geoQ`s and located Entities, routing a change by place and
//! judging the box hits must admit exactly the Subscriptions that judging
//! every one of them with [`matches_subscription`] and
//! [`matches_entity_filters`] admits: the place routing may only narrow what
//! the matcher would have refused.

use crate::{
    cache::SubscriptionCache,
    change_readings::ChangedStates,
    compiled::CompiledSubscription,
    geo_filter::SubscriptionGeoFilter,
    geo_fixture::{HERE, LOCATION, creation, entity, geo_q, instance, notified, point, selector, square, subscription},
    matching::{matches_entity_filters, matches_subscription},
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_model::notification::NotificationTrigger;
use andromeda_ngsi_ld_query::filter::language_matching::LanguageMatching;
use andromeda_ngsi_ld_query_evaluation::queried_entity::linked_entities::NoLinkedEntities;
use andromeda_tenancy::tenant_ref::TenantRef;
use proptest::{
    collection::vec,
    option,
    prelude::{Strategy, prop_assert_eq, prop_oneof, proptest},
    sample::subsequence,
    test_runner::Config,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// The types a placed Subscription and a located Entity draw from.
const PLACE_TYPES: [&str; 4] = [
    "https://example.com/Building",
    "https://example.com/Vehicle",
    "https://example.com/Sensor",
    "https://example.com/Tower",
];

/// The clause 4.10 relations a `geoQ` draws from, `near` bounded above and
/// below.
const RELATIONS: [&str; 8] = [
    "near;maxDistance==300",
    "near;minDistance==300",
    "within",
    "contains",
    "intersects",
    "disjoint",
    "overlaps",
    "equals",
];

/// A geometry placed on a grid of 0.004 degrees around `HERE`, so that
/// coinciding, nested and overlapping pairs are drawn often.
#[derive(Debug, Clone)]
enum ShapeDesc {
    /// A point at the grid offset.
    Point([i8; 2]),
    /// A square of half side `steps` grid steps around the grid offset.
    Square([i8; 2], u8),
    /// A line between two grid offsets.
    Line([i8; 2], [i8; 2]),
}

/// One placed Subscription: its selector types (none for no selector), the
/// Entity it names, and its `geoQ`.
#[derive(Debug, Clone)]
struct PlacedDesc {
    types: Option<Vec<usize>>,
    id: Option<usize>,
    geo_q: Option<(usize, ShapeDesc)>,
}

/// One located Entity: its types, its identifier and its `location` instances.
#[derive(Debug, Clone)]
struct LocatedDesc {
    types: Vec<usize>,
    id: usize,
    instances: Vec<ShapeDesc>,
}

fn offset() -> impl Strategy<Value = [i8; 2]> {
    [-3_i8..=3, -3_i8..=3]
}

fn shape_desc() -> impl Strategy<Value = ShapeDesc> {
    prop_oneof![
        offset().prop_map(ShapeDesc::Point),
        (offset(), 1_u8..=2).prop_map(|(at, steps)| ShapeDesc::Square(at, steps)),
        (offset(), offset()).prop_map(|(from, to)| ShapeDesc::Line(from, to)),
    ]
}

fn placed_desc() -> impl Strategy<Value = PlacedDesc> {
    (
        option::weighted(0.85, subsequence((0..PLACE_TYPES.len()).collect::<Vec<_>>(), 1..=3)),
        option::of(0..3_usize),
        option::weighted(0.85, (0..RELATIONS.len(), shape_desc())),
    )
        .prop_map(|(types, id, geo_q)| PlacedDesc { types, id, geo_q })
}

fn located_desc() -> impl Strategy<Value = LocatedDesc> {
    (
        subsequence((0..PLACE_TYPES.len()).collect::<Vec<_>>(), 1..=2),
        0..3_usize,
        vec(shape_desc(), 0..=2),
    )
        .prop_map(|(types, id, instances)| LocatedDesc { types, id, instances })
}

/// The position of the grid offset `at`.
fn grid(at: [i8; 2]) -> [f64; 2] {
    [HERE[0] + f64::from(at[0]) * 0.004, HERE[1] + f64::from(at[1]) * 0.004]
}

/// The `GeoJSON` geometry `shape` describes.
fn geometry(shape: &ShapeDesc) -> Value {
    match shape {
        ShapeDesc::Point(at) => point(grid(*at)),
        ShapeDesc::Square(at, steps) => square(grid(*at), f64::from(*steps) * 0.002),
        // A line needs two distinct positions, so a drawn pair that coincides
        // is stretched one step east.
        ShapeDesc::Line(from, to) if from == to => json!({"type": "LineString", "coordinates": [grid(*from), grid([to[0] + 1, to[1]])]}),
        ShapeDesc::Line(from, to) => json!({"type": "LineString", "coordinates": [grid(*from), grid(*to)]}),
    }
}

/// The identifier of the Entity numbered `id`.
fn located_id(id: usize) -> String {
    format!("urn:ngsi-ld:E:{id}")
}

/// The Subscription `desc` describes, keyed `ordinal + 1` and notified of
/// creations.
fn placed_subscription(ordinal: usize, desc: &PlacedDesc) -> CompiledSubscription {
    let id = desc.id.map(located_id);
    let selectors = desc.types.as_ref().map_or_else(Vec::new, |types| {
        let expression = types.iter().map(|index| PLACE_TYPES[*index]).collect::<Vec<_>>().join("|");
        vec![selector(&expression, id.as_deref())]
    });
    let geo_q = desc.geo_q.as_ref().map_or(SubscriptionGeoFilter::Unrestricted, |(relation, shape)| {
        geo_q(RELATIONS[*relation], &geometry(shape), LOCATION)
    });
    let key = i64::try_from(ordinal + 1).expect("a small ordinal");
    subscription(key, selectors, geo_q, vec![NotificationTrigger::EntityCreated])
}

proptest! {
    #![proptest_config(Config::with_cases(400))]

    #[test]
    fn routing_by_place_never_drops_a_subscription_the_matcher_accepts(
        subscriptions in vec(placed_desc(), 1..10),
        located in located_desc(),
    ) {
        let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
        for (ordinal, desc) in subscriptions.iter().enumerate() {
            cache.insert(&ContextTarget::Live, placed_subscription(ordinal, desc));
        }
        let id = located_id(located.id);
        let types: Vec<&str> = located.types.iter().map(|index| PLACE_TYPES[*index]).collect();
        // One default instance at most (clause 4.5.5); the second carries a
        // `datasetId`.
        let instances: Vec<Value> = located
            .instances
            .iter()
            .zip([None, Some("urn:ngsi-ld:Dataset:second")])
            .map(|(shape, dataset_id)| instance(&geometry(shape), dataset_id))
            .collect();
        let geo_properties = if instances.is_empty() { Vec::new() } else { vec![(LOCATION, instances)] };
        let state = entity(&id, &types, &geo_properties);
        let event = creation(&id, &types);
        let states = ChangedStates { current: Some(&state), previous: None };
        let routed: BTreeSet<String> = notified(&cache, &ContextTarget::Live, &event, states).0.iter().map(ToString::to_string).collect();
        let judged: BTreeSet<String> = subscriptions
            .iter()
            .enumerate()
            .map(|(ordinal, desc)| placed_subscription(ordinal, desc))
            .filter(|subscription| matches_subscription(subscription, &event) && matches_entity_filters(subscription, &state, NoLinkedEntities))
            .map(|subscription| subscription.id.to_string())
            .collect();
        prop_assert_eq!(routed, judged);
    }
}
