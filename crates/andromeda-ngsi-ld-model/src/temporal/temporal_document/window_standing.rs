//! What the part one holder has of an Entity is to a read of a window (clauses
//! 4.18 and 5.7.3.4).
//!
//! Clause 5.7.3.4 leaves out an Entity whose time series "does not include data
//! corresponding to the temporal query interval". An Attribute instance in the
//! interval is such data, and so is a Scope set or removed in it. The Scope in
//! force when the interval opens was set before it. It is no such data, though it is
//! answered with the Entity (annex C, clause C.5.16).
//!
//! An Entity may be held in parts, and no holder knows the others. Whether it has
//! data in the window is therefore asked of all of them together: a part that has
//! nothing but that Scope makes no Entity on its own, and gives the Scope to the
//! Entity another part has data of.

use crate::{
    entity_system_times::EntitySystemTimes,
    temporal::temporal_document::{TemporalDocument, scope_history::scope_instant},
};
use andromeda_ngsi_ld_entity::document::EntityDocument;
use andromeda_ngsi_ld_query::temporal::window::{TemporalWindow, TimeInterval};
use chrono::{DateTime, Utc};
use indexmap::IndexMap;

/// What a part of an Entity has of a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowStanding {
    /// Data in it.
    Data,
    /// No data in it, and the Scope in force when it opens.
    ScopeInForce,
    /// Neither.
    Nothing,
}

/// Whether a part holds an instance of a Property or Relationship in the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttributeData {
    /// It holds one.
    InTheWindow,
    /// It holds none.
    Missing,
}

impl WindowStanding {
    /// What a part has of `interval` that holds `attributes` in it and the Scope
    /// events placed at `scope`, `None` for one with no place on the Temporal
    /// Property.
    pub fn of(interval: TimeInterval, attributes: AttributeData, scope: impl IntoIterator<Item = Option<DateTime<Utc>>>) -> WindowStanding {
        if attributes == AttributeData::InTheWindow {
            return WindowStanding::Data;
        }
        let mut standing = WindowStanding::Nothing;
        for place in scope {
            if !interval.is_bounded() || place.is_some_and(|instant| interval.holds(instant)) {
                return WindowStanding::Data;
            }
            standing = WindowStanding::ScopeInForce;
        }
        standing
    }
}

impl TemporalDocument {
    /// What the part the document is has of `window`.
    #[must_use]
    pub fn standing_in(&self, window: TemporalWindow) -> WindowStanding {
        let in_the_window = self.axis_instances().any(|(_, instance)| instance.lies_within(window));
        let attributes = if in_the_window { AttributeData::InTheWindow } else { AttributeData::Missing };
        let events = self.instances().filter(|(name, _)| name.is_scope());
        WindowStanding::of(window.interval, attributes, events.map(|(_, event)| scope_instant(event, window.timeproperty)))
    }

    /// The Scope history of the part alone. It names nothing else of the Entity: a
    /// part without data in the window is no part of it but for its Scope.
    #[must_use]
    pub fn scope_part(&self) -> TemporalDocument {
        // clone: the Scope joins what other holders have of the entity, beside the part it is of
        let scope = self.entity().attributes().iter().filter(|(name, _)| name.is_scope());
        let scope = scope.map(|(name, events)| (name.clone(), events.clone())).collect();
        TemporalDocument::new(
            EntityDocument::new(self.id().cloned(), Vec::new(), None, None, scope),
            EntitySystemTimes::default(),
            IndexMap::new(),
        )
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        entity_system_times::EntitySystemTimes,
        temporal::temporal_document::{TemporalDocument, window_standing::WindowStanding},
    };
    use andromeda_ngsi_ld_entity::document::{EntityDocument, attribute_member::AttributeMember, instance_document::InstanceDocument, slot::Slot};
    use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, time::date_time::NgsiLdDateTime, time_prop::TimeProp};
    use andromeda_ngsi_ld_query::temporal::window::{TemporalWindow, TimeInterval};
    use andromeda_ngsi_ld_vocabulary::expanded::properties;
    use indexmap::IndexMap;
    use pretty_assertions::assert_eq;

    fn stamp(day: u32) -> NgsiLdDateTime {
        format!("2024-01-{day:02}T00:00:00Z").parse().expect("a valid instant")
    }

    fn observed(day: u32) -> InstanceDocument {
        InstanceDocument::builder().observed_at(Some(Slot::Set(stamp(day)))).build()
    }

    /// The removal of a Scope, which its `deletedAt` alone dates.
    fn removed(day: u32) -> InstanceDocument {
        InstanceDocument::builder().deleted_at(Some(stamp(day))).build()
    }

    fn zone(speeds: Vec<InstanceDocument>, scopes: Vec<InstanceDocument>) -> TemporalDocument {
        let member = |raw: &str, instances: Vec<InstanceDocument>| {
            let name = raw.parse::<AttributeName>().expect("a valid attribute name");
            (!instances.is_empty()).then(|| (name, AttributeMember::Instances(instances)))
        };
        let attributes = [member("https://example.com/speed", speeds), member(properties::SCOPE.as_str(), scopes)];
        let entity = EntityDocument::new(
            Some("urn:ngsi-ld:Zone:1".parse().expect("an identifier")),
            vec!["https://example.com/Zone".parse().expect("a type")],
            None,
            None,
            attributes.into_iter().flatten().collect(),
        );
        TemporalDocument::new(entity, EntitySystemTimes::default(), IndexMap::new())
    }

    /// Clause 4.5.7 dates a removal by its `deletedAt`. A Scope set or removed in the
    /// window is data of it, and the one it opens with is none.
    #[test]
    fn a_scope_event_is_data_of_the_window_it_stands_in() {
        let from_the_fifth_to_the_ninth = TemporalWindow::builder()
            .timeproperty(TimeProp::Observed)
            .interval(TimeInterval::Between {
                from: stamp(5).get(),
                to: stamp(9).get(),
            })
            .build();
        let unbounded = TemporalWindow::builder().timeproperty(TimeProp::Observed).build();
        for (speeds, scopes, standing, without_a_window) in [
            (vec![], vec![], WindowStanding::Nothing, WindowStanding::Nothing),
            (vec![], vec![observed(2)], WindowStanding::ScopeInForce, WindowStanding::Data),
            (vec![], vec![removed(2)], WindowStanding::ScopeInForce, WindowStanding::Data),
            (vec![], vec![observed(2), removed(6)], WindowStanding::Data, WindowStanding::Data),
            (vec![], vec![observed(5)], WindowStanding::Data, WindowStanding::Data),
            (vec![observed(2)], vec![], WindowStanding::Nothing, WindowStanding::Data),
            (vec![observed(2)], vec![observed(2)], WindowStanding::ScopeInForce, WindowStanding::Data),
            (vec![observed(6)], vec![observed(2)], WindowStanding::Data, WindowStanding::Data),
        ] {
            let part = zone(speeds, scopes);
            assert_eq!(part.standing_in(from_the_fifth_to_the_ninth), standing, "{part:?}");
            assert_eq!(part.standing_in(unbounded), without_a_window, "{part:?}");
        }
    }

    #[test]
    fn the_scope_part_names_nothing_else_of_the_entity() {
        let scope = zone(vec![observed(6)], vec![observed(2), removed(3)]).scope_part();
        assert_eq!(scope.id().map(ToString::to_string).as_deref(), Some("urn:ngsi-ld:Zone:1"));
        assert!(scope.types().is_empty() && scope.instances().all(|(name, _)| name.is_scope()));
        assert_eq!(scope.instance_count(), 2);
    }
}
