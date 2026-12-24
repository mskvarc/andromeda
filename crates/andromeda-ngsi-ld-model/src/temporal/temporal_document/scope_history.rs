//! The reified Scope among the instances of a Temporal Evolution (clause 4.18).
//!
//! Clause 4.5.6 names the Scope beside "each Property and Relationship" rather
//! than among them, and clause 4.18 makes a Scope valid "from the time it has
//! been set until the time it has been explicitly removed". Each event of its
//! history opens a span the entity's next event closes, so the history has no
//! place on the time axis: what counts, cuts or spans the instants there reads
//! the instances of the other attributes and leaves the history whole. The
//! window of a read alone bounds it, by the span of each event.

use crate::temporal::temporal_document::TemporalDocument;
use andromeda_ngsi_ld_entity::document::{attribute_member::AttributeMember, instance_document::InstanceDocument};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, time::date_time::NgsiLdDateTime, time_prop::TimeProp};
use andromeda_ngsi_ld_query::temporal::window::TemporalWindow;
use chrono::{DateTime, Utc};
use std::collections::HashMap;

impl TemporalDocument {
    /// Every attribute whose instances the time axis places, the Scope aside,
    /// with those instances.
    pub(super) fn axis_members(&self) -> impl Iterator<Item = (&AttributeName, &[InstanceDocument])> {
        let members = self.entity.attributes().iter();
        members.filter(|(name, _)| !name.is_scope()).map(|(name, member)| (name, member.instances()))
    }

    /// Every instance the time axis places, the Scope history aside, with the
    /// attribute it belongs to.
    pub fn axis_instances(&self) -> impl Iterator<Item = (&AttributeName, &InstanceDocument)> {
        self.axis_members()
            .flat_map(|(name, instances)| instances.iter().map(move |instance| (name, instance)))
    }

    /// Whether any Property or Relationship holds an instance. The Scope is
    /// neither (clause 4.5.6), so an entity left with its Scope alone holds none.
    #[must_use]
    pub fn holds_data(&self) -> bool {
        self.axis_instances().next().is_some()
    }

    /// Reshape the instances of every attribute the time axis places with
    /// `reshape`, given the attribute's name, recording the family of one that
    /// ends up with none.
    pub(super) fn reshape_axis_instances(&mut self, mut reshape: impl FnMut(&AttributeName, &mut Vec<InstanceDocument>)) {
        self.reshape_instances(|name, instances| {
            if !name.is_scope() {
                reshape(name, instances);
            }
        });
    }

    /// Keep of the Scope history the events valid at some instant of `window`,
    /// the one in force when it opens being the latest placed by then, and no
    /// Scope when none is.
    pub fn retain_valid_scope(&mut self, window: TemporalWindow) {
        self.entity.attributes_mut().retain(|name, member| match member {
            AttributeMember::Instances(events) if name.is_scope() => {
                retain_valid_events(events, window);
                !events.is_empty()
            }
            AttributeMember::Instances(_) | AttributeMember::Remove => true,
        });
    }
}

/// Where a Scope event stands among the others of its history on one Temporal
/// Property: at its instant there, and among the events at that instant by when it
/// was observed. One write may state several, which share their `createdAt` and
/// their `modifiedAt`, and the one observed last is in force from there on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ScopePlace {
    /// Its instant on the Temporal Property.
    pub at: DateTime<Utc>,
    /// When it was observed, `None` coming before every instant.
    observed: Option<DateTime<Utc>>,
}

impl ScopePlace {
    /// Where `event` stands on `timeproperty`; `None` when it has no instant there.
    #[must_use]
    pub fn of(event: &InstanceDocument, timeproperty: TimeProp) -> Option<ScopePlace> {
        Some(ScopePlace {
            at: scope_instant(event, timeproperty)?,
            observed: scope_instant(event, TimeProp::Observed),
        })
    }
}

/// The events of `events` that are in force for some time on `timeproperty`: every
/// one but those another at the same instant there takes the place of. An event
/// without an instant there is among them.
pub fn lasting_events(events: &[InstanceDocument], timeproperty: TimeProp) -> impl Iterator<Item = &InstanceDocument> {
    let place = move |event: &InstanceDocument| ScopePlace::of(event, timeproperty);
    let mut last: HashMap<DateTime<Utc>, ScopePlace> = HashMap::new();
    for placed in events.iter().filter_map(place) {
        last.entry(placed.at).and_modify(|held| *held = placed.max(*held)).or_insert(placed);
    }
    let last = last;
    events
        .iter()
        .filter(move |event| place(event).is_none_or(|placed| last.get(&placed.at) == Some(&placed)))
}

/// Keep of the Scope events `events`, answered for `window`, those the
/// representation of it holds: the ones placed inside it, and the one in force
/// when it opens, which is the last placed by then (annex C, clause C.5.16). An
/// event with no place on the window's Temporal Property opens no span there.
///
/// A removal is dated by the time its broker recorded it (clause 4.8), which
/// lies past the window it took effect in where a client dated it back. Its
/// holder answered it for the window, so it stays, and says nothing of which
/// Scope it ended.
pub(super) fn retain_valid_events(events: &mut Vec<InstanceDocument>, window: TemporalWindow) {
    let placed = |event: &InstanceDocument| ScopePlace::of(event, window.timeproperty);
    let in_force = window
        .interval
        .opening()
        .and_then(|opening| events.iter().filter_map(placed).filter(|place| place.at <= *opening).max());
    let recorded_later = |event: &InstanceDocument, instant: DateTime<Utc>| {
        event.instant_on(window.timeproperty).is_none() && window.interval.closing().is_some_and(|closing| *closing <= instant)
    };
    events.retain(|event| placed(event).is_some_and(|place| window.interval.holds(place.at) || Some(place) == in_force || recorded_later(event, place.at)));
}

/// Where the Scope event `event` stands on `timeproperty`: at its instant
/// there, or, for a removal carrying none, at the instant it was deleted (clause
/// 4.5.7).
#[must_use]
pub fn scope_instant(event: &InstanceDocument, timeproperty: TimeProp) -> Option<DateTime<Utc>> {
    event.instant_on(timeproperty).or_else(|| event.deleted_at().map(NgsiLdDateTime::get))
}

#[cfg(test)]
mod tests {
    use crate::{
        entity_system_times::EntitySystemTimes,
        temporal::temporal_document::{MergeMode, TemporalDocument},
    };
    use andromeda_ngsi_ld_entity::document::{EntityDocument, attribute_member::AttributeMember, instance_document::InstanceDocument, slot::Slot};
    use andromeda_ngsi_ld_lexicon::{
        attribute_name::AttributeName,
        attribute_type::AttributeType,
        time::{date_time::NgsiLdDateTime, system_instant::SystemInstant},
        time_prop::TimeProp,
    };
    use andromeda_ngsi_ld_query::temporal::window::{TemporalWindow, TimeInterval};
    use andromeda_ngsi_ld_vocabulary::expanded::properties;
    use chrono::{DateTime, Datelike, Utc};
    use indexmap::IndexMap;
    use pretty_assertions::assert_eq;
    use std::num::NonZeroU32;

    const SPEED: &str = "https://example.com/speed";

    fn stamp(day: u32) -> NgsiLdDateTime {
        format!("2024-01-{day:02}T00:00:00Z").parse().expect("a valid instant")
    }

    fn at(day: u32) -> DateTime<Utc> {
        stamp(day).get()
    }

    /// An instance observed on `day` of January.
    fn observed(day: u32) -> InstanceDocument {
        InstanceDocument::builder()
            .family(Some(AttributeType::Property))
            .observed_at(Some(Slot::Set(stamp(day))))
            .build()
    }

    /// The removal of a Scope on `day` of January, which carries no `observedAt`.
    fn removed(day: u32) -> InstanceDocument {
        InstanceDocument::builder()
            .family(Some(AttributeType::Property))
            .deleted_at(Some(stamp(day)))
            .build()
    }

    /// A Zone whose `speed` was observed on each of `speeds`, in the Scope of
    /// each of `scopes`.
    fn zone(speeds: &[u32], scopes: Vec<InstanceDocument>) -> TemporalDocument {
        let member = |raw: &str, instances| {
            (
                raw.parse::<AttributeName>().expect("a valid attribute name"),
                AttributeMember::Instances(instances),
            )
        };
        let entity = EntityDocument::new(
            Some("urn:ngsi-ld:Zone:1".parse().expect("an identifier")),
            vec!["https://example.com/Zone".parse().expect("a type")],
            None,
            None,
            IndexMap::from([
                member(SPEED, speeds.iter().copied().map(observed).collect()),
                member(properties::SCOPE.as_str(), scopes),
            ]),
        );
        TemporalDocument::new(entity, EntitySystemTimes::default(), IndexMap::new())
    }

    /// The days of January `document` holds a `speed` on, and those its Scope
    /// was set or removed on.
    fn held(document: &TemporalDocument) -> (Vec<u32>, Vec<u32>) {
        let days = |attribute: &str| -> Vec<u32> {
            document
                .instances()
                .filter(|(name, _)| name.as_str() == attribute)
                .filter_map(|(_, instance)| instance.instant_on(TimeProp::Observed).or_else(|| instance.instant_on(TimeProp::Deleted)))
                .map(|instant| instant.day())
                .collect()
        };
        (days(SPEED), days(properties::SCOPE.as_str()))
    }

    /// Clause 4.18: a Scope holds over a span, so `lastN` counts instances of
    /// the Attributes alone, and an event with no instant on the axis stays too.
    #[test]
    fn last_n_keeps_the_scope_whole() {
        let mut document = zone(&[1, 2, 3], vec![observed(1), observed(4), removed(5)]);
        document.keep_last(TimeProp::Observed, NonZeroU32::MIN);
        assert_eq!(held(&document), (vec![3], vec![1, 4, 5]));
    }

    #[test]
    fn a_bound_leaves_the_scope_on_either_side_of_it() {
        for (kept, speeds) in [(1..=2, vec![2]), (3..=9, vec![3])] {
            let mut document = zone(&[2, 3], vec![observed(1), observed(4)]);
            document.retain_instants(TimeProp::Observed, |instant| kept.contains(&instant.day()));
            assert_eq!(held(&document), (speeds, vec![1, 4]));
        }
    }

    #[test]
    fn the_span_is_of_the_attributes_and_none_of_a_scope_alone() {
        let scopes = || vec![observed(1), observed(4)];
        assert_eq!(zone(&[2, 3], scopes()).instant_span(TimeProp::Observed), Some((at(2), at(3))));
        assert_eq!(zone(&[], scopes()).instant_span(TimeProp::Observed), None);
        assert_eq!(zone(&[], scopes()).fewest_stream_instances(TimeProp::Observed, |_| true), None);
    }

    /// Clause 4.5.6 names the Scope beside the Properties and Relationships.
    #[test]
    fn a_scope_alone_is_no_data() {
        assert!(zone(&[2], vec![observed(1)]).holds_data());
        assert!(!zone(&[], vec![observed(1)]).holds_data());
    }

    /// Annex C, clause C.5.16: the Scope in force when the window opens is
    /// answered with the time it was set. One an event placed at the opening
    /// or before it ended is none, a removal standing at its `deletedAt`, and a
    /// window that opens nowhere is preceded by none. A removal recorded past the
    /// end of the window stays, and a Scope set there doesn't.
    #[test]
    fn a_window_keeps_the_scopes_valid_in_it() {
        let events = || vec![observed(1), observed(3), removed(5), observed(8)];
        for (interval, expected) in [
            (TimeInterval::Unbounded, vec![1, 3, 5, 8]),
            (TimeInterval::Before(at(5)), vec![1, 3, 5]),
            (TimeInterval::After(at(4)), vec![3, 5, 8]),
            (TimeInterval::After(at(5)), vec![5, 8]),
            (TimeInterval::After(at(9)), vec![8]),
            (TimeInterval::Between { from: at(2), to: at(4) }, vec![1, 3, 5]),
        ] {
            let window = TemporalWindow::builder().timeproperty(TimeProp::Observed).interval(interval).build();
            let speeds: Vec<u32> = [2, 6].into_iter().filter(|day| interval.holds(at(*day))).collect();
            let mut narrowed = zone(&[2, 6], events());
            narrowed.retain_within(window);
            assert_eq!(held(&narrowed), (speeds, expected.clone()), "{interval:?}");
            let mut scoped = zone(&[2, 6], events());
            scoped.retain_valid_scope(window);
            assert_eq!(held(&scoped), (vec![2, 6], expected), "{interval:?}");
        }
    }

    /// One write gives all of its events one `createdAt`, though the Zone was in one
    /// Scope after the other. A window that holds them keeps them all, and one that
    /// opens later the one observed last, in whatever order they come.
    #[test]
    fn of_the_events_of_one_write_the_one_observed_last_is_in_force() {
        let created = |day: u32| {
            InstanceDocument::builder()
                .family(Some(AttributeType::Property))
                .observed_at(Some(Slot::Set(stamp(day))))
                .created_at(Some(SystemInstant::new(at(10))))
                .build()
        };
        for (opening, expected) in [(9, vec![3, 7, 5]), (10, vec![3, 7, 5]), (11, vec![7])] {
            let window = TemporalWindow::builder()
                .timeproperty(TimeProp::Created)
                .interval(TimeInterval::After(at(opening)))
                .build();
            let mut document = zone(&[], vec![created(3), created(7), created(5)]);
            document.retain_valid_scope(window);
            assert_eq!(held(&document).1, expected, "from day {opening}");
        }
    }

    #[test]
    fn a_window_no_scope_is_valid_in_leaves_no_scope() {
        let window = TemporalWindow::builder()
            .timeproperty(TimeProp::Observed)
            .interval(TimeInterval::Before(at(4)))
            .build();
        let mut document = zone(&[2], vec![observed(8)]);
        document.retain_valid_scope(window);
        assert_eq!(document.entity().attributes().keys().map(AttributeName::as_str).collect::<Vec<_>>(), [SPEED]);
    }

    /// Clause 5.7.3.4: an auxiliary holder's removal is added where no Scope event
    /// of another holder stands at its `deletedAt`.
    #[test]
    fn an_auxiliary_removal_joins_where_no_scope_event_stands() {
        let mut document = zone(&[], vec![observed(1), observed(5)]);
        document.merge(zone(&[], vec![removed(3), removed(5)]), MergeMode::Auxiliary, TimeProp::Observed);
        assert_eq!(held(&document), (vec![], vec![1, 3, 5]));
    }

    /// Clause 4.5.7: a removed Scope has the instant of its `deletedAt`.
    #[test]
    fn a_merge_lists_a_removed_scope_where_it_was_removed() {
        let mut document = zone(&[], vec![observed(1), removed(5)]);
        document.merge(zone(&[], vec![observed(3), observed(8)]), MergeMode::Inclusive, TimeProp::Observed);
        assert_eq!(held(&document), (vec![], vec![1, 3, 5, 8]));
    }
}
