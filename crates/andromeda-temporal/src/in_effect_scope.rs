//! The Scopes a split temporal query's scope filter reads in force in its window,
//! merged over every part of an entity (clauses 4.18 and 5.7.4.4).
//!
//! Clause 4.18 makes the Scope valid from the time it has been set, so the
//! Scope in force when a window opens is the latest Scope event placed before
//! the start (Annex C clause C.5.16), and every event inside the window sets or ends
//! one there. Under clause 5.7.4.4 one entity may be held in several parts, so the
//! events are those of all of them, whichever has an Attribute instance in the
//! window. An event is placed at its instant on the window's Temporal Property and a
//! removal carrying none there at the instant it was deleted (clause 4.5.7).
//! Of the events at one instant of `createdAt` or `modifiedAt`, which one write
//! gives all of its events, the one observed last is in force and the others are at
//! no time. A removal leaves no Scope in force.
//!
//! The filters that read attribute instances (`q` and the geo-query) read the
//! instances inside the window alone (clause 5.7.4.4 steps S2 and S3), and each part
//! is judged by its own, so this entity names no attribute instance.

use crate::reified_scope::reified_paths;
use andromeda_ngsi_ld_entity::document::{attribute_member::AttributeMember, instance_document::InstanceDocument};
use andromeda_ngsi_ld_geometry::form::GeometryForm;
use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, entity_type_name::EntityTypeName, scope::path::ScopePath};
use andromeda_ngsi_ld_model::temporal::temporal_document::{MergeMode, TemporalDocument, scope_history::lasting_events};
use andromeda_ngsi_ld_query::temporal::window::TemporalWindow;
use andromeda_ngsi_ld_query_evaluation::queried_entity::{attribute_reading::QueriedEntity, located_entity::LocatedEntity, scoped_entity::ScopedEntity};
use andromeda_ngsi_ld_vocabulary::expanded::properties as expanded_properties;
use std::iter;

/// The Scopes in force in a window, as the filters of a split query read the
/// entity.
#[derive(Debug)]
pub(crate) struct InEffectScope<'a> {
    /// The paths they name.
    scopes: Vec<ScopePath>,
    /// The events that set or ended them, as a part of the entity which names nothing
    /// else of it. An event several parts hold is in it once.
    history: Option<TemporalDocument>,
    /// The entity's types, as the first part naming any names them: a part
    /// this broker read from its history names none.
    types: &'a [EntityTypeName],
}

impl<'a> InEffectScope<'a> {
    /// The Scopes `parts` hold in force in `window`, merged; `None` where none can
    /// be ([`TemporalWindow::scope_reach`]).
    pub(crate) fn merged(parts: &[&'a TemporalDocument], window: TemporalWindow) -> Option<InEffectScope<'a>> {
        window.scope_reach()?;
        let events = parts.iter().map(|part| part.scope_part()).filter(|part| part.instance_count() > 0);
        let history = events.reduce(|mut held, part| {
            held.merge(part, MergeMode::Inclusive, window.timeproperty);
            held
        });
        let history = history.and_then(|mut history| {
            history.retain_valid_scope(window);
            (history.instance_count() > 0).then_some(history)
        });
        let in_effect = history
            .as_ref()
            .and_then(|history| history.entity().attributes().get(expanded_properties::SCOPE.as_str()))
            .map_or(&[][..], AttributeMember::instances);
        Some(InEffectScope {
            scopes: reified_paths(lasting_events(in_effect, window.timeproperty)),
            history,
            types: parts
                .iter()
                .map(|part| part.entity().types())
                .find(|types| !types.is_empty())
                .unwrap_or_default(),
        })
    }

    /// The events as a part of the entity; `None` when no part holds one in effect in
    /// the window.
    pub(crate) fn into_history(self) -> Option<TemporalDocument> {
        self.history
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
    /// before it across the parts, and one set inside the window is in force from
    /// there on, whichever part holds it.
    #[tokio::test]
    async fn the_latest_scope_before_the_start_and_every_one_set_inside_are_in_force() {
        let local = scoped(&json!([scope_event("/Madrid", "2020-08-01T11:00:00Z")])).await;
        let remote = scoped(&json!([scope_event("/Spain", "2020-08-01T11:30:00Z")])).await;
        let inside = scoped(&json!([scope_event("/Madrid", "2020-08-01T12:30:00Z")])).await;
        let after = scoped(&json!([scope_event("/Madrid", "2020-08-01T13:00:00Z")])).await;
        assert!(holds(&madrid(), &[&local]));
        assert!(!holds(&madrid(), &[&local, &remote]));
        assert!(holds(&madrid(), &[&local, &remote, &inside]));
        assert!(!holds(&madrid(), &[&remote, &after]));
        let history = |parts: &[&TemporalDocument]| {
            let merged = InEffectScope::merged(parts, noon_to_one()).expect("a window");
            merged.into_history().map_or(0, |history| history.instance_count())
        };
        assert_eq!((history(&[&local, &remote, &inside]), history(&[&after])), (2, 0));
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

    /// Clause 4.11 opens the window inclusively, so a Scope set at the start is in
    /// force in it and the one it took the place of isn't.
    #[tokio::test]
    async fn a_scope_event_at_the_start_ends_the_one_before() {
        let before = scoped(&json!([scope_event("/Madrid", "2020-08-01T11:00:00Z")])).await;
        let spain = scoped(&json!([scope_event("/Spain", "2020-08-01T12:00:00Z")])).await;
        let madrid_then = scoped(&json!([scope_event("/Madrid", "2020-08-01T12:00:00Z")])).await;
        assert!(!holds(&madrid(), &[&before, &spain]));
        assert!(holds(&madrid(), &[&madrid_then]));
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

    /// A window with no start holds every Scope before its end. On `deletedAt`
    /// removals alone stand, and no Scope is in force.
    #[tokio::test]
    async fn every_scope_before_the_end_is_in_force_in_a_window_without_a_start() {
        let part = scoped(&json!([
            scope_event("/Madrid", "2020-08-01T11:00:00Z"),
            scope_event("/Spain", "2020-08-01T11:30:00Z")
        ]))
        .await;
        let before = |timeproperty| {
            TemporalWindow::builder()
                .timeproperty(timeproperty)
                .interval(TimeInterval::Before(
                    "2020-08-01T13:00:00Z".parse::<NgsiLdDateTime>().expect("a valid instant").get(),
                ))
                .build()
        };
        let merged = InEffectScope::merged(&[&part], before(TimeProp::Observed)).expect("a window");
        let selection = madrid();
        let filter = SplitFilter::of(&selection);
        assert!(filter.holds(&leaf_truths(&filter, &merged, NoLinkedEntities)));
        assert!(InEffectScope::merged(&[&part], before(TimeProp::Deleted)).is_none());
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
    /// the one observed last is in force from there on, before the window opens or
    /// inside it, and none is where that is a removal.
    #[tokio::test]
    async fn of_the_scopes_of_one_write_the_one_observed_last_is_in_force() {
        let event = |value: &str, observed: &str| json!({"type": "Property", "value": value, "observedAt": observed, "createdAt": "2020-08-01T11:00:00Z"});
        let (early, late) = ("2020-08-01T07:00:00Z", "2020-08-01T09:00:00Z");
        let after = |raw: &str| {
            TemporalWindow::builder()
                .timeproperty(TimeProp::Created)
                .interval(TimeInterval::After(raw.parse::<NgsiLdDateTime>().expect("a valid instant").get()))
                .build()
        };
        let selection = madrid();
        let filter = SplitFilter::of(&selection);
        for (events, in_madrid) in [
            ([event("/Madrid", early), event("/Spain", late)], false),
            ([event("/Madrid", late), event("/Spain", early)], true),
            ([event("/Madrid", early), event("urn:ngsi-ld:null", late)], false),
            ([event("/Madrid", late), event("urn:ngsi-ld:null", early)], true),
        ] {
            let vehicle = scoped(&json!(events)).await;
            for window in [after("2020-08-01T12:00:00Z"), after("2020-08-01T10:00:00Z")] {
                let in_force = InEffectScope::merged(&[&vehicle], window).expect("a window with a start");
                pretty_assertions::assert_eq!(filter.holds(&leaf_truths(&filter, &in_force, NoLinkedEntities)), in_madrid, "{events:?}");
            }
        }
    }
}
