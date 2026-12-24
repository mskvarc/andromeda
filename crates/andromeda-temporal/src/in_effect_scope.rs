//! The Scope a split temporal query's scope filter reads in force when its
//! window opens, merged over every part of an entity (clauses 4.18 and
//! 5.7.4.4).
//!
//! Clause 4.18 makes the Scope valid from the time it has been set, so the
//! Scope in force when a window opens is the latest Scope event placed before
//! the start (Annex C clause C.5.16). Under clause 5.7.4.4 one entity may be
//! held in several parts, so that event is the latest across all of them. An
//! event is placed at its instant on the window's Temporal Property and a
//! removal carrying none there at the instant it was deleted (clause 4.5.7).
//! Of the events at one instant of `createdAt` or `modifiedAt`, which one write
//! gives all of its events, the one observed last is in force. A removal at the
//! winning placement leaves no Scope in force.
//!
//! The filters that read attribute instances (`q` and the geo-query) read the
//! instances inside the window alone (clause 5.7.4.4 steps S2 and S3), so this
//! entity names no attribute instance.

use crate::reified_scope::reified_paths;
use andromeda_ngsi_ld_entity::document::{EntityDocument, attribute_member::AttributeMember, instance_document::InstanceDocument};
use andromeda_ngsi_ld_geometry::form::GeometryForm;
use andromeda_ngsi_ld_lexicon::{
    attribute_iri::AttributeIri,
    attribute_name::AttributeName,
    entity_type_name::EntityTypeName,
    identifier::Identifier,
    scope::path::ScopePath,
    time_prop::TimeProp,
};
use andromeda_ngsi_ld_model::{
    entity_system_times::EntitySystemTimes,
    temporal::temporal_document::{MergeMode, TemporalDocument, scope_history::ScopePlace},
};
use andromeda_ngsi_ld_query::temporal::window::TemporalWindow;
use andromeda_ngsi_ld_query_evaluation::queried_entity::{attribute_reading::QueriedEntity, located_entity::LocatedEntity, scoped_entity::ScopedEntity};
use andromeda_ngsi_ld_vocabulary::expanded::properties as expanded_properties;
use indexmap::IndexMap;
use std::iter;

/// The Scope in force when a window opens, as the filters of a split query
/// read the entity.
#[derive(Debug)]
pub(crate) struct InEffectScope<'a> {
    /// The paths the Scope in force names.
    scopes: Vec<ScopePath>,
    /// The events that set it, or the removals that ended the one before.
    events: Vec<&'a InstanceDocument>,
    /// The entity's types, as the first part naming any names them: a part
    /// this broker read from its history names none.
    types: &'a [EntityTypeName],
}

/// The last Scope events placed before the start among the parts read so far.
#[derive(Debug)]
struct Latest<'a> {
    /// The place they share.
    placed: ScopePlace,
    /// Every event at that placement.
    instances: Vec<&'a InstanceDocument>,
}

impl<'a> Latest<'a> {
    /// The latest of one event placed at `placed`.
    fn of(placed: ScopePlace, instance: &'a InstanceDocument) -> Latest<'a> {
        Latest {
            placed,
            instances: vec![instance],
        }
    }

    /// Take `instance`, placed at `placed`, into account.
    fn offer(&mut self, placed: ScopePlace, instance: &'a InstanceDocument) {
        if placed > self.placed {
            *self = Latest::of(placed, instance);
        } else if placed == self.placed {
            self.instances.push(instance);
        }
    }
}

impl<'a> InEffectScope<'a> {
    /// The Scope `parts` hold in force when `window` opens, merged; `None`
    /// when the window has no Scope in effect before it.
    pub(crate) fn merged(parts: &[&'a TemporalDocument], window: TemporalWindow) -> Option<InEffectScope<'a>> {
        let start = window.in_effect_start()?;
        let mut scope: Option<Latest<'a>> = None;
        for part in parts {
            let instances = part
                .entity()
                .attributes()
                .get(expanded_properties::SCOPE.as_str())
                .into_iter()
                .flat_map(AttributeMember::instances);
            for instance in instances {
                let Some(placed) = ScopePlace::of(instance, window.timeproperty).filter(|placed| placed.at < start) else {
                    continue;
                };
                match &mut scope {
                    Some(latest) => latest.offer(placed, instance),
                    None => scope = Some(Latest::of(placed, instance)),
                }
            }
        }
        let events = scope.map_or_default(|latest| latest.instances);
        Some(InEffectScope {
            scopes: reified_paths(events.iter().copied()),
            events,
            types: parts
                .iter()
                .map(|part| part.entity().types())
                .find(|types| !types.is_empty())
                .unwrap_or_default(),
        })
    }
}

impl InEffectScope<'_> {
    /// The Scope in force as a part of the entity `entity_id`, which names nothing
    /// else of it; `None` when no part holds a Scope event before the window. An
    /// event several parts hold is in it once.
    pub(crate) fn part_of(&self, entity_id: &Identifier, timeproperty: TimeProp) -> Option<TemporalDocument> {
        let scope: AttributeName = expanded_properties::SCOPE.as_str().parse().ok()?;
        let part = |event: &InstanceDocument| {
            // clone: the Scope joins an entity whose parts it was read from
            let events = AttributeMember::Instances(vec![event.clone()]);
            let entity = EntityDocument::new(Some(entity_id.clone()), Vec::new(), None, None, [(scope.clone(), events)].into_iter().collect());
            TemporalDocument::new(entity, EntitySystemTimes::default(), IndexMap::new())
        };
        self.events.iter().map(|event| part(event)).reduce(|mut held, event| {
            held.merge(event, MergeMode::Inclusive, timeproperty);
            held
        })
    }
}

impl<'a> QueriedEntity<'a> for &'a InEffectScope<'a> {
    type Instance = &'a InstanceDocument;

    fn attribute_instances(self, _attribute: &AttributeIri) -> impl Iterator<Item = &'a InstanceDocument> {
        iter::empty()
    }

    fn types(self) -> impl Iterator<Item = &'a EntityTypeName> {
        self.types.iter()
    }
}

impl<'a> LocatedEntity<'a> for &'a InEffectScope<'a> {
    fn geo_property_geometries(self, _attribute: &AttributeIri) -> impl Iterator<Item = &'a GeometryForm> {
        iter::empty()
    }
}

impl<'a> ScopedEntity<'a> for &'a InEffectScope<'a> {
    fn scopes(self) -> impl Iterator<Item = &'a ScopePath> + Clone {
        self.scopes.iter()
    }
}

#[cfg(test)]
mod tests {
    use crate::{answered_fixture::answered, in_effect_scope::InEffectScope};
    use andromeda_ngsi_ld_geometry::{geo_rel::GeoRel, geometry::Geometry};
    use andromeda_ngsi_ld_lexicon::{time::date_time::NgsiLdDateTime, time_prop::TimeProp};
    use andromeda_ngsi_ld_model::temporal::temporal_document::TemporalDocument;
    use andromeda_ngsi_ld_query::{
        entity_selection::EntitySelection,
        filter::{Filter, compiled_filter::CompiledFilter, language_matching::LanguageMatching},
        geo::compiled_geo_query::CompiledGeoQuery,
        name_stage::Written,
        scope::scope_query::ScopeQuery,
        split_filter::SplitFilter,
        temporal::window::{TemporalWindow, TimeInterval},
    };
    use andromeda_ngsi_ld_query_evaluation::{queried_entity::linked_entities::NoLinkedEntities, split_filter::leaf_truths};
    use sonic_rs::{Value, json};

    /// The window from 12:00 to 13:00 on `observedAt`.
    fn noon_to_one() -> TemporalWindow {
        let at = |raw: &str| raw.parse::<NgsiLdDateTime>().expect("a valid instant").get();
        TemporalWindow::builder()
            .timeproperty(TimeProp::Observed)
            .interval(TimeInterval::Between {
                from: at("2020-08-01T12:00:00Z"),
                to: at("2020-08-01T13:00:00Z"),
            })
            .build()
    }

    /// A part of Vehicle 1 holding the Scope events `instances`.
    async fn scoped(instances: &Value) -> TemporalDocument {
        answered(&json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "scope": instances})).await
    }

    /// A Scope event naming `path`, observed at `at`.
    fn scope_event(path: &str, at: &str) -> Value {
        json!({"type": "Property", "value": path, "observedAt": at})
    }

    /// The query for the Scope `/Madrid`.
    fn madrid() -> EntitySelection {
        EntitySelection::builder()
            .scope_q(Some("/Madrid".parse::<ScopeQuery>().expect("a valid scopeQ")))
            .build()
    }

    /// Whether the filters of `selection` hold over the Scope in force of
    /// `parts`.
    fn holds(selection: &EntitySelection, parts: &[&TemporalDocument]) -> bool {
        let filter = SplitFilter::of(selection);
        let merged = InEffectScope::merged(parts, noon_to_one()).expect("a window with a start");
        filter.holds(&leaf_truths(&filter, &merged, NoLinkedEntities))
    }

    /// Clause 4.18: the Scope in force at the start is the latest Scope event
    /// before it across the parts, an event inside the window none of it.
    #[tokio::test]
    async fn the_latest_scope_before_the_start_is_in_force() {
        let local = scoped(&json!([scope_event("/Madrid", "2020-08-01T11:00:00Z")])).await;
        let remote = scoped(&json!([scope_event("/Spain", "2020-08-01T11:30:00Z")])).await;
        let later = scoped(&json!([scope_event("/Madrid", "2020-08-01T12:30:00Z")])).await;
        assert!(holds(&madrid(), &[&local]));
        assert!(!holds(&madrid(), &[&local, &remote, &later]));
    }

    /// Clause 4.5.7: a removal places the Scope at the instant it was deleted
    /// and leaves no Scope in force, so a newer removal in another part ends
    /// the older event.
    #[tokio::test]
    async fn a_newer_removal_ends_the_scope_in_force() {
        let local = scoped(&json!([scope_event("/Madrid", "2020-08-01T11:00:00Z")])).await;
        let remote = scoped(&json!([{"type": "Property", "value": "urn:ngsi-ld:null", "deletedAt": "2020-08-01T11:30:00Z"}])).await;
        assert!(holds(&madrid(), &[&local]));
        assert!(!holds(&madrid(), &[&local, &remote]));
    }

    /// Clause 4.11 opens the window inclusively: a Scope event at the start,
    /// or later, lies inside the window and is never the one in force.
    #[tokio::test]
    async fn a_scope_event_at_or_after_the_start_is_not_in_force() {
        let at_start = scoped(&json!([scope_event("/Madrid", "2020-08-01T12:00:00Z")])).await;
        let later = scoped(&json!([scope_event("/Madrid", "2020-08-01T12:30:00Z")])).await;
        assert!(!holds(&madrid(), &[&at_start, &later]));
    }

    /// The Scope in force is what a scope query reads of the parts, and no
    /// Attribute: clause 5.7.4.4 steps S2 and S3 read the instances inside the
    /// window, which the window leaves read, so the in-force Scope offers `q`
    /// and the geo-query no instance, whatever the parts hold before the start.
    #[tokio::test]
    async fn the_scope_in_force_offers_a_value_or_geo_filter_no_instance() {
        let part = answered(&json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "speed": [{"type": "Property", "value": 60, "observedAt": "2020-08-01T11:00:00Z"}],
            "location": [{"type": "GeoProperty", "value": {"type": "Point", "coordinates": [13.4, 52.5]}, "observedAt": "2020-08-01T11:00:00Z"}]
        }))
        .await;
        let above = EntitySelection::builder()
            .q(Some(CompiledFilter::new(
                "\"https://example.com/speed\">50"
                    .parse::<Filter<Written>>()
                    .expect("a valid q")
                    .into_expanded()
                    .expect("absolute names"),
                LanguageMatching::TagEquality,
            )))
            .build();
        let within_berlin = EntitySelection::builder()
            .geo(Some(CompiledGeoQuery::new(
                GeoRel::Within,
                sonic_rs::from_value::<Geometry>(&json!({
                    "type": "Polygon",
                    "coordinates": [[[13.0, 52.0], [14.0, 52.0], [14.0, 53.0], [13.0, 53.0], [13.0, 52.0]]]
                }))
                .expect("a polygon"),
                "https://uri.etsi.org/ngsi-ld/location".parse().expect("a valid attribute name"),
            )))
            .build();
        assert!(!holds(&above, &[&part]));
        assert!(!holds(&within_berlin, &[&part]));
    }

    /// A window with no start holds every instance before its end already, so
    /// no Scope is in force before it.
    #[tokio::test]
    async fn a_window_without_a_start_merges_nothing() {
        let part = scoped(&json!([scope_event("/Madrid", "2020-08-01T11:00:00Z")])).await;
        let before = TemporalWindow::builder()
            .timeproperty(TimeProp::Observed)
            .interval(TimeInterval::Before(
                "2020-08-01T13:00:00Z".parse::<NgsiLdDateTime>().expect("a valid instant").get(),
            ))
            .build();
        assert!(InEffectScope::merged(&[&part], before).is_none());
    }

    /// Clause 5.2.21: the window's axis places the Scope events, so on
    /// `modifiedAt` the latest modification wins whatever was observed.
    #[tokio::test]
    async fn the_window_axis_places_the_scope_events() {
        let event = |path: &str, observed: &str, modified: &str| json!([{"type": "Property", "value": path, "observedAt": observed, "modifiedAt": modified}]);
        let older = scoped(&event("/Madrid", "2020-08-01T11:50:00Z", "2020-08-01T11:00:00Z")).await;
        let newer = scoped(&event("/Spain", "2020-08-01T11:10:00Z", "2020-08-01T11:30:00Z")).await;
        let at = |raw: &str| raw.parse::<NgsiLdDateTime>().expect("a valid instant").get();
        let on = |timeproperty| {
            TemporalWindow::builder()
                .timeproperty(timeproperty)
                .interval(TimeInterval::After(at("2020-08-01T12:00:00Z")))
                .build()
        };
        let selection = madrid();
        let filter = SplitFilter::of(&selection);
        let observed = InEffectScope::merged(&[&older, &newer], on(TimeProp::Observed)).expect("a window with a start");
        assert!(filter.holds(&leaf_truths(&filter, &observed, NoLinkedEntities)));
        let modified = InEffectScope::merged(&[&older, &newer], on(TimeProp::Modified)).expect("a window with a start");
        assert!(!filter.holds(&leaf_truths(&filter, &modified, NoLinkedEntities)));
    }

    /// Clause 4.18: of the Scopes one write stated, which share their `createdAt`,
    /// the one observed last is in force as the window opens, and none is where that
    /// is a removal.
    #[tokio::test]
    async fn of_the_scopes_of_one_write_the_one_observed_last_is_in_force() {
        let event = |value: &str, observed: &str| json!({"type": "Property", "value": value, "observedAt": observed, "createdAt": "2020-08-01T11:00:00Z"});
        let (early, late) = ("2020-08-01T07:00:00Z", "2020-08-01T09:00:00Z");
        let window = TemporalWindow::builder()
            .timeproperty(TimeProp::Created)
            .interval(TimeInterval::After(
                "2020-08-01T12:00:00Z".parse::<NgsiLdDateTime>().expect("a valid instant").get(),
            ))
            .build();
        let selection = madrid();
        let filter = SplitFilter::of(&selection);
        for (events, in_madrid) in [
            ([event("/Madrid", early), event("/Spain", late)], false),
            ([event("/Madrid", late), event("/Spain", early)], true),
            ([event("/Madrid", early), event("urn:ngsi-ld:null", late)], false),
            ([event("/Madrid", late), event("urn:ngsi-ld:null", early)], true),
        ] {
            let vehicle = scoped(&json!(events)).await;
            let in_force = InEffectScope::merged(&[&vehicle], window).expect("a window with a start");
            pretty_assertions::assert_eq!(filter.holds(&leaf_truths(&filter, &in_force, NoLinkedEntities)), in_madrid, "{events:?}");
        }
    }
}
