//! The attributes whose value in effect keys the groups of an aggregate, and
//! the Scope in force where that does (temporal aggregation grouping extension),
//! and the queries a holder is asked for them with.
//!
//! An aggregated instance falls under the value the key attribute held at its
//! instant: the latest one placed not after it. The instances that decide it
//! are those of the window and the last one before it. A holder is asked for
//! them with standard parameters alone (clause 5.7.4), so it needs no extension
//! of its own, and as they are: a value is in effect whatever the filters, the
//! `datasetId`s and the projection of the query keep of the aggregated ones.
//!
//! A deletion ends the value of a key. It has a `deletedAt` and, made through the
//! Core API, no `observedAt`, `createdAt` or `modifiedAt` (clause 4.5.7), so no
//! other request brings it: it is asked for on `deletedAt`.
//!
//! The Scope is no Attribute. Clause 5.7.4.4 selects an Entity by its Attribute
//! instances alone and `attrs` names no Scope in a retrieval (Table 6.19.3.1-1),
//! so a holder gives its Scope with an answer that names no Attribute, and only
//! for an Entity it holds an Attribute instance of in the interval asked about.
//! An instance may carry no `observedAt`, and each has a `createdAt` (clause 4.8),
//! so the Scope is asked for on that, over every instant: the events come with
//! their `observedAt`, and are placed on the axis of the query here. `lastN`
//! leaves the Scope whole, since clause 5.7.4.4 counts Attribute instances with it.
//!
//! The events one request wrote share a `createdAt`, and a holder may answer
//! those at one instant as one event. It is then asked for them on `observedAt`,
//! which tells them apart ([`ScopeDating`]).

use crate::query::temporal::TemporalQueryParameters;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier, time_prop::TimeProp};
use andromeda_ngsi_ld_query::temporal::{grouping::aggregation_grouping::AggregationGrouping, window::TimeInterval};
use chrono::{DateTime, Utc};
use std::num::NonZeroU32;

/// The first instant of the year 1, the earliest a clause 4.6.3 `DateTime`
/// spells with the four digits every reader takes.
const EARLIEST: DateTime<Utc> = match DateTime::from_timestamp(-62_135_596_800, 0) {
    Some(instant) => instant,
    None => DateTime::<Utc>::UNIX_EPOCH,
};

/// Every instant, as an interval a query may state: it needs a `timerel`.
pub(super) const EVERY_INSTANT: TimeInterval = TimeInterval::After(EARLIEST);

/// The Temporal Property a holder is asked for a Scope history on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeDating {
    /// `createdAt`, which every instance of the Entity carries.
    Creation,
    /// `observedAt`, which tells apart the events of one request.
    Observation,
}

impl TemporalQueryParameters {
    /// The attributes `aggrGroupBy` keys by the value in effect of, each once,
    /// as the client wrote them; none for a query of another representation.
    #[must_use]
    pub fn value_key_attributes(&self) -> Vec<AttributeName> {
        let Some(grouping) = self.grouping() else {
            return Vec::new();
        };
        let mut attributes: Vec<AttributeName> = Vec::new();
        for path in grouping.value_keys() {
            if !attributes.contains(&path.attribute) {
                attributes.push(path.attribute.clone()); // clone: the names outlive the grouping parsed to read them
            }
        }
        attributes
    }

    /// Whether `aggrGroupBy` keys by the Scope in force.
    #[must_use]
    pub fn groups_by_the_scope(&self) -> bool {
        self.grouping().is_some_and(|grouping| grouping.keys_on_the_scope())
    }

    /// Whether `aggrGroupBy` keys by what an entity held at an instant, a value
    /// or its Scope, which another holder than that of the aggregated instances
    /// may know.
    #[must_use]
    pub fn groups_by_what_was_in_effect(&self) -> bool {
        self.groups_by_the_scope() || !self.value_key_attributes().is_empty()
    }

    /// The grouping of a query of the grouped representation; `None` for one of
    /// another and for a grouping that does not parse, which the request is
    /// refused for.
    fn grouping(&self) -> Option<AggregationGrouping> {
        if !self.parse_format().is_ok_and(|format| format.is_grouped()) {
            return None;
        }
        self.aggr_group_by.as_deref()?.parse().ok()
    }

    /// The query for every instance of `attributes` in the window of this one,
    /// of the `entities` its selection has already matched.
    #[must_use]
    pub fn key_instances_in_window(&self, attributes: &[AttributeName], entities: Vec<Identifier>) -> TemporalQueryParameters {
        let window = TemporalQueryParameters::builder()
            .timerel(self.timerel)
            .time_at(self.time_at)
            .end_time_at(self.end_time_at)
            .timeproperty(self.timeproperty)
            .build();
        self.asking_keys(window, attributes, entities)
    }

    /// The query for the instance of each of `attributes` in effect when the
    /// window of this one opens, of the `entities` its selection has already
    /// matched; `None` when nothing placed before the window can be.
    #[must_use]
    pub fn key_instances_before_window(&self, attributes: &[AttributeName], entities: Vec<Identifier>) -> Option<TemporalQueryParameters> {
        let start = self.window().ok().and_then(|window| window.in_effect_start())?;
        let latest = TemporalQueryParameters::latest_before(start, self.timeproperty_or_default());
        Some(self.asking_keys(latest, attributes, entities))
    }

    /// The query for the deletions of `attributes` made before the window of this
    /// one ends, of the `entities` its selection has already matched; `None` on
    /// `deletedAt`, where no value is in effect.
    #[must_use]
    pub fn key_deletions_before_the_end(&self, attributes: &[AttributeName], entities: Vec<Identifier>) -> Option<TemporalQueryParameters> {
        let window = self.window().ok().filter(|window| sets_a_key(window.timeproperty))?;
        let closing = window.interval.closing().copied();
        let deletions = whole_history(closing.map_or(EVERY_INSTANT, TimeInterval::Before), TimeProp::Deleted);
        Some(self.asking_keys(deletions, attributes, entities))
    }

    /// The query for the Scope history of the `entities` the selection of this one
    /// has already matched, asked for on the property `dating` names. The latest
    /// instance of each Attribute comes with it; `None` on `deletedAt`, where
    /// removals alone stand and no Scope is in force.
    #[must_use]
    pub fn scope_history(&self, dating: ScopeDating, entities: Vec<Identifier>) -> Option<TemporalQueryParameters> {
        self.window().ok().filter(|window| sets_a_key(window.timeproperty))?;
        let mut history = whole_history(
            EVERY_INSTANT,
            match dating {
                ScopeDating::Creation => TimeProp::Created,
                ScopeDating::Observation => TimeProp::Observed,
            },
        );
        history.last_n = Some(NonZeroU32::MIN);
        Some(self.of_the_selection(history, entities))
    }

    /// `asking` for `attributes` of `entities`, under the entity selection and
    /// the context source filter of this query.
    fn asking_keys(&self, mut asking: TemporalQueryParameters, attributes: &[AttributeName], entities: Vec<Identifier>) -> TemporalQueryParameters {
        asking.attrs = Some(attributes.to_vec());
        self.of_the_selection(asking, entities)
    }

    /// `asking` about `entities`, under the entity selection and the context
    /// source filter of this query.
    fn of_the_selection(&self, mut asking: TemporalQueryParameters, entities: Vec<Identifier>) -> TemporalQueryParameters {
        asking.entity_type.clone_from(&self.entity_type);
        asking.id_pattern.clone_from(&self.id_pattern);
        asking.entity_selectors.clone_from(&self.entity_selectors);
        asking.csf.clone_from(&self.csf);
        asking.select_only(entities);
        asking
    }
}

/// Whether an instance or a Scope event placed on `timeproperty` can set a key: a
/// deletion alone is placed on `deletedAt`.
const fn sets_a_key(timeproperty: TimeProp) -> bool {
    match timeproperty {
        TimeProp::Observed | TimeProp::Created | TimeProp::Modified => true,
        TimeProp::Deleted => false,
    }
}

/// The query for what stands in `interval` on `timeproperty`.
fn whole_history(interval: TimeInterval, timeproperty: TimeProp) -> TemporalQueryParameters {
    let (timerel, time_at, end_time_at) = interval.parts();
    TemporalQueryParameters::builder()
        .timerel(timerel)
        .time_at(time_at)
        .end_time_at(end_time_at)
        .timeproperty(Some(timeproperty))
        .build()
}

#[cfg(test)]
mod tests {
    use crate::query::temporal::{TemporalQueryParameters, group_keys::ScopeDating};
    use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time::rendering::instant_text, time_prop::TimeProp, time_rel::TimeRel};
    use pct::form;
    use pretty_assertions::assert_eq;
    use std::num::NonZeroU32;

    const WINDOW: &str = "timerel=between&timeAt=2026-11-06T08:00:00Z&endTimeAt=2026-11-06T12:00:00Z";

    fn query(raw: &str) -> TemporalQueryParameters {
        form::from_str(raw).expect("a valid temporal query")
    }

    fn truck() -> Identifier {
        "urn:ngsi-ld:Truck:1".parse().expect("a valid identifier")
    }

    #[test]
    fn only_a_value_key_of_the_grouped_representation_names_an_attribute() {
        for (raw, named) in [
            ("format=groupedValues&aggrGroupBy=zone,unitCode,driver,zone", vec!["zone", "driver"]),
            ("format=groupedValues&aggrGroupBy=observedAt;month,type", vec![]),
            ("format=groupedValues", vec![]),
            ("format=aggregatedValues&aggrGroupBy=zone", vec![]),
        ] {
            let attributes: Vec<String> = query(raw).value_key_attributes().iter().map(ToString::to_string).collect();
            assert_eq!(attributes, named, "{raw}");
        }
    }

    /// The key is read whatever the query keeps of the aggregated instances, so
    /// nothing but the selection, the window and the context source filter of
    /// the client's query is asked.
    #[test]
    fn the_instances_of_a_key_are_asked_for_without_the_filters_of_the_query() {
        let client = query(&format!(
            "type=Truck&attrs=speed&q=speed%3E5&scopeQ=/x&datasetId=urn:ngsi-ld:Dataset:a&lang=en&csf=region==1&{WINDOW}\
             &format=groupedValues&aggrMethods=avg&aggrPeriodDuration=PT1H&aggrGroupBy=zone"
        ));
        let keys = client.value_key_attributes();
        let inside = client.key_instances_in_window(&keys, vec![truck()]);
        let before = client.key_instances_before_window(&keys, vec![truck()]).expect("the window has a start");
        for asked in [&inside, &before] {
            assert_eq!(asked.attrs.as_deref(), Some(keys.as_slice()));
            assert_eq!(asked.id, Some(vec![truck()]));
            assert_eq!((&asked.entity_type, &asked.csf), (&client.entity_type, &client.csf));
            assert!(asked.q.is_none() && asked.scope_q.is_none() && asked.dataset_id.is_none() && asked.lang.is_none());
            assert!(asked.format.is_none() && asked.aggr_methods.is_none() && asked.aggr_group_by.is_none());
        }
        assert_eq!(
            (inside.timerel, inside.time_at, inside.end_time_at),
            (client.timerel, client.time_at, client.end_time_at)
        );
        assert_eq!(inside.last_n, None);
        assert_eq!((before.timerel, before.last_n), (Some(TimeRel::Before), Some(NonZeroU32::MIN)));
        assert_eq!(before.time_at.map(instant_text).as_deref(), Some("2026-11-06T08:00:00Z"));
    }

    /// Clause 5.7.4.4 selects an Entity by its Attribute instances, which may carry
    /// no `observedAt`, so the Scope is asked for on `createdAt` whatever the
    /// window of the query is and whichever property it reads.
    #[test]
    fn the_scope_is_asked_for_over_every_instant_and_with_no_attribute() {
        for window in [WINDOW, "timerel=before&timeAt=2026-11-06T09:00:00Z&timeproperty=modifiedAt"] {
            let client = query(&format!(
                "type=Truck&attrs=speed&q=speed%3E5&scopeQ=/x&csf=region==1&{window}&format=groupedValues&aggrGroupBy=scope"
            ));
            for (dating, timeproperty) in [(ScopeDating::Creation, TimeProp::Created), (ScopeDating::Observation, TimeProp::Observed)] {
                let asked = client.scope_history(dating, vec![truck()]).expect("a Scope may be in force");
                assert_eq!(
                    (asked.timerel, asked.time_at.map(instant_text).as_deref(), asked.end_time_at),
                    (Some(TimeRel::After), Some("0001-01-01T00:00:00Z"), None),
                    "{window}"
                );
                assert_eq!((asked.timeproperty, asked.last_n), (Some(timeproperty), Some(NonZeroU32::MIN)));
                assert_eq!(asked.id.as_deref(), Some([truck()].as_slice()));
                assert_eq!((&asked.entity_type, &asked.csf), (&client.entity_type, &client.csf));
                assert!(asked.attrs.is_none() && asked.q.is_none() && asked.scope_q.is_none() && asked.format.is_none());
            }
        }
    }

    /// Clause 4.5.7: a deletion carries `deletedAt`, and of those before the window
    /// ends each may have ended the value in effect.
    #[test]
    fn the_deletions_of_a_key_are_asked_for_on_the_property_that_dates_them() {
        for (window, relation, instant) in [
            (WINDOW, TimeRel::Before, "2026-11-06T12:00:00Z"),
            ("timerel=before&timeAt=2026-11-06T09:00:00Z", TimeRel::Before, "2026-11-06T09:00:00Z"),
            ("timerel=after&timeAt=2026-11-06T09:00:00Z", TimeRel::After, "0001-01-01T00:00:00Z"),
        ] {
            let client = query(&format!("type=Truck&attrs=speed&q=speed%3E5&{window}&format=groupedValues&aggrGroupBy=zone"));
            let keys = client.value_key_attributes();
            let asked = client.key_deletions_before_the_end(&keys, vec![truck()]).expect("a value may be in effect");
            assert_eq!(
                (asked.timerel, asked.time_at.map(instant_text).as_deref()),
                (Some(relation), Some(instant)),
                "{window}"
            );
            assert_eq!((asked.timeproperty, asked.last_n), (Some(TimeProp::Deleted), None));
            assert_eq!((asked.attrs.as_deref(), asked.q.is_none()), (Some(keys.as_slice()), true));
        }
    }

    #[test]
    fn nothing_is_asked_for_where_deletions_alone_stand() {
        let client = query(&format!(
            "type=Truck&timeproperty=deletedAt&{WINDOW}&format=groupedValues&aggrGroupBy=scope,zone"
        ));
        assert!(client.scope_history(ScopeDating::Creation, vec![truck()]).is_none());
        assert!(client.key_deletions_before_the_end(&client.value_key_attributes(), vec![truck()]).is_none());
    }

    #[test]
    fn a_value_and_the_scope_group_by_what_was_in_effect() {
        for (grouping, scope, in_effect) in [
            ("format=groupedValues&aggrGroupBy=scope", true, true),
            ("format=groupedValues&aggrGroupBy=type,zone", false, true),
            ("format=groupedValues&aggrGroupBy=type,unitCode", false, false),
            ("format=aggregatedValues&aggrGroupBy=scope", false, false),
        ] {
            let client = query(grouping);
            assert_eq!(
                (client.groups_by_the_scope(), client.groups_by_what_was_in_effect()),
                (scope, in_effect),
                "{grouping}"
            );
        }
    }

    #[test]
    fn a_window_without_a_start_has_no_key_before_it() {
        let client = query("type=Truck&timerel=before&timeAt=2026-11-06T12:00:00Z&format=groupedValues&aggrGroupBy=zone");
        assert!(client.key_instances_before_window(&client.value_key_attributes(), vec![truck()]).is_none());
    }
}
