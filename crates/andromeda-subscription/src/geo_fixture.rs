//! Subscriptions, Entities and changes placed around Berlin, for the tests of
//! the routing by place.

use crate::{
    cache::SubscriptionCache,
    change_filters::{HopResolution, narrow_by_change_filters},
    change_readings::{ChangeReadings, ChangedStates},
    compiled::CompiledSubscription,
    geo_filter::SubscriptionGeoFilter,
    geo_routing::Placement,
    notified_members::NotifiedMembers,
    notifying_since::NotifyingSince,
};
use andromeda_context_commit::{change_event::ChangeEvent, store_instant::StoreInstant, subscription_key::SubscriptionKey};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_entity::{
    entity_state::EntityState,
    reads::{
        attribute_change::{AttributeChange, AttributeChangeKind},
        attribute_instance_key::AttributeInstanceKey,
    },
};
use andromeda_ngsi_ld_geometry::written_geometry::WrittenGeometry;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{
    entity_change::{EntityChange, EntityLifecycle},
    entity_selector::EntitySelector,
    notification::{ChangeOrigin, NotificationTrigger},
    subscription::{SubscriptionStatus, standing::SubscriptionStanding},
};
use andromeda_ngsi_ld_query::{geo::compiled_geo_query::CompiledGeoQuery, name_stage::Expanded, projection::expanded_projection::ExpandedProjection};
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use andromeda_telemetry::subscription::CandidateFunnel;
use chrono::{DateTime, Utc};
use sonic_rs::{JsonContainerTrait, JsonValueMutTrait, JsonValueTrait, Value, json};
use std::{num::NonZeroU32, sync::Arc};
use url::Url;

/// The NGSI-LD `location` `GeoProperty`.
pub(crate) const LOCATION: &str = "https://uri.etsi.org/ngsi-ld/location";
/// The Building type.
pub(crate) const BUILDING: &str = "https://example.com/Building";
/// The reference place every fixture is placed around.
pub(crate) const HERE: [f64; 2] = [13.4, 52.52];
/// 0.01 degrees of longitude east of `HERE`, 677 m at latitude 52.52.
pub(crate) const AWAY: [f64; 2] = [13.41, 52.52];
/// 0.1 degrees of longitude east of `HERE`, 6.8 km.
pub(crate) const FAR: [f64; 2] = [13.5, 52.52];

/// A `GeoJSON` Point at `at`.
pub(crate) fn point(at: [f64; 2]) -> Value {
    json!({"type": "Point", "coordinates": at})
}

/// A `GeoJSON` Polygon, the square of half side `half` degrees around `at`.
pub(crate) fn square(at: [f64; 2], half: f64) -> Value {
    let [x, y] = at;
    json!({"type": "Polygon", "coordinates": [[[x - half, y - half], [x + half, y - half], [x + half, y + half], [x - half, y + half], [x - half, y - half]]]})
}

/// The `geoQ` `georel` around the `GeoJSON` geometry `geometry` on `geoproperty`.
pub(crate) fn geo_q(georel: &str, geometry: &Value, geoproperty: &str) -> SubscriptionGeoFilter {
    SubscriptionGeoFilter::Restricts(CompiledGeoQuery::new(
        georel.parse().expect("a clause 4.10 relation"),
        WrittenGeometry::from_encoded(&geometry.to_string(), None)
            .expect("JSON text")
            .into_typed()
            .expect("a GeoJSON geometry"),
        geoproperty.parse().expect("an attribute IRI"),
    ))
}

/// A selector of the type expression `type_expression`, naming `id` when given.
pub(crate) fn selector(type_expression: &str, id: Option<&str>) -> EntitySelector<Expanded> {
    EntitySelector {
        id: id.map(|id| vec![id.parse().expect("an entity identifier")]),
        id_pattern: None,
        type_: type_expression.parse().expect("a type selection"),
    }
}

/// The subscription keyed `key`, listening to `triggers`, with `selectors`
/// and `geo_q`.
pub(crate) fn subscription(
    key: i64,
    selectors: Vec<EntitySelector<Expanded>>,
    geo_q: SubscriptionGeoFilter,
    triggers: Vec<NotificationTrigger>,
) -> CompiledSubscription {
    CompiledSubscription {
        id: subscription_id(key),
        key: SubscriptionKey::try_from(key).expect("a valid key"),
        standing: SubscriptionStanding {
            status: SubscriptionStatus::Active,
            expires_at: None,
        },
        endpoint_uri: Url::parse("http://example.com/notify").expect("a valid URL"),
        endpoint_accept: None,
        endpoint_receiver_info: None,
        endpoint_notifier_info: None,
        endpoint_cooldown: None,
        endpoint_timeout: None,
        triggers,
        watched_attrs: None,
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
        compiled_geo_q: geo_q,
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

/// The identifier of the subscription keyed `key`.
pub(crate) fn subscription_id(key: i64) -> Identifier {
    format!("urn:ngsi-ld:Subscription:{key}").parse().expect("a valid identifier")
}

/// The expanded JSON-LD form of `GeoJSON` coordinates: every array a list and
/// every number a value.
fn expanded_coordinates(coordinates: &Value) -> Value {
    coordinates.as_array().map_or_else(
        || json!({"@value": coordinates}),
        |members| json!({"@list": members.iter().map(expanded_coordinates).collect::<Vec<_>>()}),
    )
}

/// One instance of a `GeoProperty` holding `geometry`, tagged `dataset_id`
/// when given.
pub(crate) fn instance(geometry: &Value, dataset_id: Option<&str>) -> Value {
    let mut instance = json!({
        "@type": ["https://uri.etsi.org/ngsi-ld/GeoProperty"],
        "https://uri.etsi.org/ngsi-ld/hasValue": [{
            "@type": [format!("https://purl.org/geojson/vocab#{}", geometry["type"].as_str().expect("a geometry type"))],
            "https://purl.org/geojson/vocab#coordinates": [expanded_coordinates(&geometry["coordinates"])]
        }]
    });
    if let (Some(dataset_id), Some(members)) = (dataset_id, instance.as_object_mut()) {
        members.insert(&"https://uri.etsi.org/ngsi-ld/datasetId", json!([{"@id": dataset_id}]));
    }
    instance
}

/// The Entity `id` of `types`, carrying the instances given under each
/// `GeoProperty`.
pub(crate) fn entity(id: &str, types: &[&str], geo_properties: &[(&str, Vec<Value>)]) -> EntityState {
    let mut node = json!({"@id": id, "@type": types});
    if let Some(members) = node.as_object_mut() {
        for (name, instances) in geo_properties {
            members.insert(name, Value::from(instances.clone()));
        }
    }
    EntityState::from_slice(&sonic_rs::to_vec(&json!([node])).expect("JSON")).expect("a stored entity decodes")
}

/// The change `lifecycle` of the Entity `id` of `types`, through the
/// instances `kind` of each of `attributes`.
pub(crate) fn change(id: &str, types: &[&str], lifecycle: EntityLifecycle, attributes: &[(&str, AttributeChangeKind)]) -> ChangeEvent {
    ChangeEvent::builder()
        .entity_id(id.parse().expect("an entity identifier"))
        .entity_types(types.iter().map(|type_name| type_name.parse().expect("a type name")).collect())
        .change(EntityChange::new(
            lifecycle,
            attributes
                .iter()
                .map(|(attribute, kind)| AttributeChange {
                    key: AttributeInstanceKey {
                        attr: attribute.parse().expect("an attribute name"),
                        dataset_id: None,
                    },
                    kind: *kind,
                })
                .collect(),
        ))
        .occurred_at(Utc::now())
        .origin(ChangeOrigin::Local)
        .build()
}

/// The creation of the Entity `id` of `types`, its `location` created.
pub(crate) fn creation(id: &str, types: &[&str]) -> ChangeEvent {
    change(id, types, EntityLifecycle::Created, &[(LOCATION, AttributeChangeKind::Created)])
}

/// The subscriptions of `target` `event` notifies, taking the Entity from
/// `states`, matched by place and narrowed as the durable path does, with
/// the funnel of the match.
pub(crate) fn notified(
    cache: &SubscriptionCache,
    target: &ContextTarget,
    event: &ChangeEvent,
    states: ChangedStates<'_>,
) -> (Vec<Identifier>, CandidateFunnel) {
    let mut readings = ChangeReadings::of(&event.change, states, Utc::now());
    readings.project_carried();
    let outcome = cache.find_matching(target, event, Placement::Probed(&readings));
    let matching: Vec<Arc<CompiledSubscription>> = narrow_by_change_filters(cache, outcome.matched, &mut readings, HopResolution::Deferred);
    let mut ids: Vec<Identifier> = matching.iter().map(|subscription| subscription.id.clone()).collect();
    ids.sort_by_cached_key(ToString::to_string);
    (ids, outcome.funnel)
}

/// The subscriptions of the live branch the creation of the Entity `id` of
/// `types`, carrying `geo_properties`, notifies, with the funnel.
pub(crate) fn notified_by_creation(
    cache: &SubscriptionCache,
    id: &str,
    types: &[&str],
    geo_properties: &[(&str, Vec<Value>)],
) -> (Vec<Identifier>, CandidateFunnel) {
    let state = entity(id, types, geo_properties);
    let states = ChangedStates {
        current: Some(&state),
        previous: None,
    };
    notified(cache, &ContextTarget::Live, &creation(id, types), states)
}
