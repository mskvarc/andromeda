//! One change against many `near` Subscriptions placed over a city: the cost
//! of finding the few whose reach holds the changed Entity, which a change
//! routed by type alone pays once per Subscription of the type.

use crate::{ENTITY_TYPE, SetupError, subscription};
use andromeda_context_commit::change_event::ChangeEvent;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_entity::{
    entity_state::EntityState,
    reads::{
        attribute_change::{AttributeChange, AttributeChangeKind},
        attribute_instance_key::AttributeInstanceKey,
    },
};
use andromeda_ngsi_ld_geometry::written_geometry::WrittenGeometry;
use andromeda_ngsi_ld_model::{
    entity_change::{EntityChange, EntityLifecycle},
    notification::ChangeOrigin,
};
use andromeda_ngsi_ld_query::{filter::language_matching::LanguageMatching, geo::compiled_geo_query::CompiledGeoQuery};
use andromeda_ngsi_ld_query_evaluation::q::term_memo::TermInterner;
use andromeda_ngsi_ld_vocabulary::expanded::properties::LOCATION;
use andromeda_subscription::{
    cache::SubscriptionCache,
    change_filters::{HopResolution, narrow_by_change_filters},
    change_readings::{ChangeReadings, ChangedStates},
    geo_filter::SubscriptionGeoFilter,
    geo_routing::Placement,
};
use andromeda_tenancy::tenant_ref::TenantRef;
use chrono::Utc;
use criterion::{BenchmarkId, Criterion};
use std::{f64::consts::TAU, hint::black_box};

/// The south-west corner of the grid, in Berlin.
const ORIGIN: (f64, f64) = (13.4, 52.52);

/// The degrees of longitude and of latitude 300 m spans at 52.52 N.
const STEP: (f64, f64) = (0.004_429, 0.002_695);

/// Cells along each side of the grid: 50 steps of 300 m make 15 km.
const SIDE: u32 = 50;

/// The middle of cell `cell` of the grid, 212 m from its four corners and so
/// beyond the 200 m every Subscription on a corner reaches.
fn middle(cell: u32) -> (f64, f64) {
    corner(cell, 0.5)
}

/// The grid point `cell` names, shifted by `shift` steps along both axes.
pub(crate) fn corner(cell: u32, shift: f64) -> (f64, f64) {
    let (column, row) = (f64::from(cell % SIDE), f64::from(cell / SIDE % SIDE));
    (ORIGIN.0 + (column + shift) * STEP.0, ORIGIN.1 + (row + shift) * STEP.1)
}

/// `near;maxDistance==200` around `at` on `location`.
fn near(at: (f64, f64)) -> Result<SubscriptionGeoFilter, SetupError> {
    near_geometry("near;maxDistance==200", &format!(r#"{{"type": "Point", "coordinates": [{}, {}]}}"#, at.0, at.1))
}

/// The `georel` `relation` around the `GeoJSON` geometry `text` on `location`.
fn near_geometry(relation: &str, text: &str) -> Result<SubscriptionGeoFilter, SetupError> {
    Ok(SubscriptionGeoFilter::Restricts(CompiledGeoQuery::new(
        relation.parse()?,
        WrittenGeometry::from_encoded(text, None)?.into_geometry()?,
        LOCATION.as_str().parse()?,
    )))
}

/// A route polygon of 1 000 vertices on a circle of 0.01 degrees around
/// `ORIGIN`, as `GeoJSON`.
fn route() -> String {
    let positions: Vec<String> = (0..=1_000_u32)
        .map(|vertex| {
            let angle = f64::from(vertex % 1_000) / 1_000.0 * TAU;
            format!("[{}, {}]", ORIGIN.0 + 0.01 * angle.cos(), ORIGIN.1 + 0.01 * angle.sin())
        })
        .collect();
    format!(r#"{{"type": "Polygon", "coordinates": [[{}]]}}"#, positions.join(", "))
}

/// `count` Subscriptions on grid corners spread over the city by a stride
/// coprime to the cell count, and ten more around the middle of `HIT_CELL`.
fn city(count: u32, terms: &TermInterner) -> Result<SubscriptionCache, SetupError> {
    let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
    for key in 1..=count {
        let cell = key.wrapping_mul(7_919) % (SIDE * SIDE);
        cache.insert(&ContextTarget::Live, subscription(i64::from(key), None, near(corner(cell, 0.0))?, terms)?);
    }
    for key in 1..=10 {
        cache.insert(
            &ContextTarget::Live,
            subscription(i64::from(count + key), None, near(middle(HIT_CELL))?, terms)?,
        );
    }
    Ok(cache)
}

/// The cell whose middle ten Subscriptions reach.
const HIT_CELL: u32 = 25 * SIDE + 25;

/// The cell whose middle no Subscription reaches.
const MISS_CELL: u32 = 10 * SIDE + 10;

/// The creation of a Vehicle at `at`, and the Vehicle.
fn located_creation(at: (f64, f64)) -> Result<(ChangeEvent, EntityState), SetupError> {
    let entity = EntityState::from_slice(
        format!(
            r#"[{{"@id": "urn:ngsi-ld:Vehicle:geo", "@type": ["{}"], "{}": [{{"@type": ["https://uri.etsi.org/ngsi-ld/GeoProperty"], "https://uri.etsi.org/ngsi-ld/hasValue": [{{"@type": ["https://purl.org/geojson/vocab#Point"], "https://purl.org/geojson/vocab#coordinates": [{{"@list": [{{"@value": {}}}, {{"@value": {}}}]}}]}}]}}]}}]"#,
            ENTITY_TYPE.as_str(),
            LOCATION.as_str(),
            at.0,
            at.1
        )
        .as_bytes(),
    )?;
    let change = ChangeEvent::builder()
        .entity_id("urn:ngsi-ld:Vehicle:geo".parse()?)
        .entity_types(vec![ENTITY_TYPE.as_str().parse()?])
        .change(EntityChange::new(
            EntityLifecycle::Created,
            vec![AttributeChange {
                key: AttributeInstanceKey {
                    attr: LOCATION.as_str().parse()?,
                    dataset_id: None,
                },
                kind: AttributeChangeKind::Created,
            }],
        ))
        .occurred_at(Utc::now())
        .origin(ChangeOrigin::Local)
        .build();
    Ok((change, entity))
}

/// The Subscriptions of `cache` the creation notifies, matched and filtered as
/// a durable write does.
fn notified(cache: &SubscriptionCache, change: &ChangeEvent, entity: &EntityState) -> usize {
    let states = ChangedStates {
        current: Some(entity),
        previous: None,
    };
    let mut readings = ChangeReadings::of(&change.change, states, Utc::now());
    readings.project_carried();
    let matched = cache.find_matching(&ContextTarget::Live, change, Placement::Probed(&readings)).matched;
    narrow_by_change_filters(cache, matched, &mut readings, HopResolution::Deferred).len()
}

/// One change at a place no Subscription reaches and one at a place ten
/// reach, against 1 000 to 100 000 Subscriptions of the changed type.
pub(crate) fn one_change_against_many_placed_subscriptions(criterion: &mut Criterion, terms: &TermInterner) -> Result<(), SetupError> {
    let mut group = criterion.benchmark_group("geo-match");
    group.sample_size(10);
    for count in [1_000, 10_000, 100_000] {
        let cache = city(count, terms)?;
        for (name, cell, expected) in [("miss", MISS_CELL, 0), ("hit", HIT_CELL, 10)] {
            let (change, entity) = located_creation(middle(cell))?;
            let found = notified(&cache, &change, &entity);
            if found != expected {
                return Err(SetupError::Notified(found));
            }
            group.bench_with_input(BenchmarkId::new(name, count), &cache, |bencher, cache| {
                bencher.iter(|| notified(black_box(cache), &change, &entity));
            });
        }
    }
    group.finish();
    let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
    for key in 1..=10 {
        cache.insert(
            &ContextTarget::Live,
            subscription(key, None, near_geometry("near;maxDistance==50", &route())?, terms)?,
        );
    }
    // 0.000 3 degrees of longitude east of the polygon's east vertex is 20 m.
    let (change, entity) = located_creation((ORIGIN.0 + 0.010_3, ORIGIN.1))?;
    let found = notified(&cache, &change, &entity);
    if found != 10 {
        return Err(SetupError::Notified(found));
    }
    let mut group = criterion.benchmark_group("geo-match-polygon");
    group.sample_size(10);
    group.bench_function("route/10", |bencher| bencher.iter(|| notified(black_box(&cache), &change, &entity)));
    group.finish();
    Ok(())
}
