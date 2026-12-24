//! The aggregated representation of the Temporal Evolution of an Entity (ETSI
//! GS CIM 009 clause 4.5.19, and the grouping extension).
//!
//! An aggregated attribute holds no instance: for every requested method it
//! holds one `[value, start, end]` triple per period, and, under the grouped
//! extension, those triples nested one map key per grouping term. Clause
//! 4.5.19 gives one aggregate value per attribute, `datasetId` and period, and
//! the store returns exactly that: one row per period of one attribute
//! instance, in period order, so each row becomes at most one triple per
//! method. The first member of a triple is "the value obtained after applying
//! the aggregation method over the period" and clause 4.5.0 rules null out as a
//! value, so a period a method obtains no value for has no triple of that
//! method: one holding no Attribute instance, which has no row, one whose data
//! type the method is N/A for, and one whose single number has no standard
//! deviation. The example of annex C clause C.5.14 answers likewise only the
//! periods holding instances. A method obtaining no value for any period keeps
//! its member with no triple in it, and the attribute keeps the periods it was
//! aggregated over, so it still counts as holding history there.

/// Where a method obtained no value for a period.
mod missing_values;
mod row_triples;

use crate::{
    entity_type::EntityTypeValue,
    temporal::{
        aggregated_entity::row_triples::nested,
        aggregation_row::{GroupKeyValue, TemporalAggregationRow},
        period_bounds::PeriodBounds,
        queried_periods::QueriedPeriods,
        temporal_document::MergeMode,
    },
};
use andromeda_ngsi_ld_lexicon::{
    aggr_method::AggrMethod,
    attribute_name::AttributeName,
    attribute_type::AttributeType,
    identifier::Identifier,
    time::rendering::instant_text,
};
use andromeda_ngsi_ld_number::JsonNumber;
use andromeda_ngsi_ld_query::temporal::{aggregation_period::AggregationPeriod, window::TimeInterval};
use chrono::{DateTime, Utc};
use indexmap::IndexMap;
use serde::{Serialize, Serializer, ser::SerializeSeq};
use std::collections::BTreeSet;

/// The key one attribute instance is grouped under: its name plus the
/// `datasetId` that clause 4.5.5 uses to tell the instances of one attribute
/// apart.
type InstanceKey = (AttributeName, Option<Identifier>);

/// The value one period of one method aggregates to.
#[derive(Clone, Debug, PartialEq)]
pub enum AggregateValue {
    /// An exact number, in the shape the stored values have.
    Number(JsonNumber),
    /// A count of observations or of distinct values.
    Count(i64),
    /// A string extremum, or the mean time of day of a `Time` (Table
    /// 4.5.19.1-2), in the lexical form its family defines.
    Text(String),
    /// A boolean extremum.
    Boolean(bool),
    /// A `DateTime` extremum, in the sub-second precision it was observed with.
    Instant(DateTime<Utc>),
}

/// One `[value, start, end]` triple of an aggregation period, of a method that
/// obtained a value for it.
///
/// The bounds are derived from the client's `timeAt` and `aggrPeriodDuration`,
/// so one carrying milliseconds renders them, or the period it names would be
/// mislabelled.
#[derive(Clone, Debug, PartialEq)]
pub struct AggregatedTriple {
    /// The aggregate over the period.
    pub value: AggregateValue,
    /// The period.
    pub period: PeriodBounds,
}

/// What one method aggregates to: the triples, or the triples nested by group
/// key (the grouped extension).
#[derive(Clone, Debug, PartialEq)]
pub enum AggregatedValues {
    /// The triples of the standard format, in period order.
    Triples(Vec<AggregatedTriple>),
    /// The triples nested under one map key per grouping term.
    Grouped(IndexMap<GroupKeyValue, AggregatedValues>),
}

impl AggregatedValues {
    /// Keep only the triples of the periods `admits` admits, at whatever
    /// depth.
    fn retain(&mut self, admits: &impl Fn(&PeriodBounds) -> bool) {
        match self {
            AggregatedValues::Triples(triples) => triples.retain(|triple| admits(&triple.period)),
            AggregatedValues::Grouped(groups) => groups.values_mut().for_each(|values| values.retain(admits)),
        }
    }

    /// Give every triple the bounds of `period`, at whatever depth.
    fn close_to(&mut self, period: PeriodBounds) {
        match self {
            AggregatedValues::Triples(triples) => triples.iter_mut().for_each(|triple| triple.period = period),
            AggregatedValues::Grouped(groups) => groups.values_mut().for_each(|values| values.close_to(period)),
        }
    }
}

/// One method of one aggregated attribute and what it aggregates to.
#[derive(Clone, Debug, PartialEq)]
pub struct MethodAggregate {
    /// The method, whose clause 4.5.19 name is the member it is written under.
    pub method: AggrMethod,
    /// What it aggregates to.
    pub values: AggregatedValues,
}

/// One aggregated attribute instance: the family, the `datasetId`, the periods
/// it was aggregated over and the requested methods.
#[derive(Clone, Debug, PartialEq)]
pub struct AggregatedAttribute {
    /// The family of the attribute.
    pub family: AttributeType,
    /// The dataset the aggregate is of, absent for the default instance.
    pub dataset_id: Option<Identifier>,
    /// The periods aggregated, whether a method obtained a value for them or
    /// not. Empty for the answer of a Context Source whose methods obtained no
    /// value at all: it names no period, although it holds history.
    pub periods: BTreeSet<PeriodBounds>,
    /// The requested methods, in the order requested.
    pub aggregates: Vec<MethodAggregate>,
}

impl AggregatedAttribute {
    /// Keep only the periods `admits` admits, and the triples of every method
    /// over them.
    fn retain_periods(&mut self, admits: &impl Fn(&PeriodBounds) -> bool) {
        self.periods.retain(admits);
        for aggregate in &mut self.aggregates {
            aggregate.values.retain(admits);
        }
    }

    /// Whether an aggregate is of one of the periods `queried`; one that names no
    /// period is.
    fn holds_data_of(&self, queried: &QueriedPeriods) -> bool {
        self.periods.is_empty() || self.periods.iter().any(|period| queried.hold(period))
    }

    /// Report `period` as the bounds of every period aggregated.
    fn close_to(&mut self, period: PeriodBounds) {
        if self.periods.is_empty() {
            return;
        }
        self.periods = BTreeSet::from([period]);
        for aggregate in &mut self.aggregates {
            aggregate.values.close_to(period);
        }
    }
}

/// An entity in its aggregated representation.
#[derive(Clone, Debug, PartialEq)]
pub struct AggregatedTemporalEntity {
    /// The entity's identifier.
    pub id: Identifier,
    /// The entity's types.
    pub type_: EntityTypeValue,
    /// The aggregated attributes, an attribute holding one object per
    /// `datasetId`.
    pub attrs: IndexMap<AttributeName, Vec<AggregatedAttribute>>,
}

impl AggregatedTemporalEntity {
    /// The aggregated entity `rows` make of `id`, each attribute named as
    /// `name` names it.
    ///
    /// `grouping_depth` is how many grouping terms nest the triples of each
    /// method, none for the standard format.
    #[must_use]
    pub fn from_rows(
        id: Identifier,
        type_: EntityTypeValue,
        rows: &[TemporalAggregationRow],
        methods: &[AggrMethod],
        grouping_depth: usize,
        name: impl Fn(&AttributeName) -> AttributeName,
    ) -> AggregatedTemporalEntity {
        // The family is carried on the group rather than re-read from a row,
        // which is what removes the "no rows in this group" case an index
        // built by pushing can never actually produce.
        let mut groups: IndexMap<InstanceKey, (AttributeType, Vec<&TemporalAggregationRow>)> = IndexMap::with_capacity(rows.len().min(64));
        for row in rows {
            groups
                .entry((row.attribute_name.clone(), row.dataset_id.clone())) // clone: the index owns the key its borrowed rows are filed under
                .or_insert_with(|| (row.attribute_type, Vec::new()))
                .1
                .push(row);
        }
        let mut attrs: IndexMap<AttributeName, Vec<AggregatedAttribute>> = IndexMap::with_capacity(groups.len());
        for ((attribute, dataset_id), (family, bucket_rows)) in groups {
            let aggregates = methods
                .iter()
                .map(|method| MethodAggregate {
                    method: *method,
                    values: nested(&bucket_rows, *method, 0, grouping_depth),
                })
                .collect();
            attrs.entry(name(&attribute)).or_default().push(AggregatedAttribute {
                family,
                dataset_id,
                periods: bucket_rows.iter().map(|row| row.period).collect(),
                aggregates,
            });
        }
        AggregatedTemporalEntity { id, type_, attrs }
    }

    /// The aggregated entity of an `id` none of whose attributes is aggregated:
    /// step S8 of clause 5.7.4.4 removes "all Attributes without remaining
    /// Attribute instances" and leaves the Entity.
    #[must_use]
    pub fn without_attributes(id: Identifier, type_: EntityTypeValue) -> AggregatedTemporalEntity {
        AggregatedTemporalEntity {
            id,
            type_,
            attrs: IndexMap::new(),
        }
    }

    /// Whether the entity holds no aggregated attribute.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.attrs.is_empty()
    }

    /// Whether an attribute the entity holds has an instance aggregated: one
    /// whose methods all obtained no value is history of the entity too.
    #[must_use]
    pub fn holds_instances(&self) -> bool {
        self.attrs.values().any(|instances| !instances.is_empty())
    }

    /// The least recent start and the most recent end of any period the
    /// entity was aggregated over, whether a method obtained a value for it or
    /// not.
    #[must_use]
    pub fn period_span(&self) -> Option<PeriodBounds> {
        PeriodBounds::widest(self.attrs.values().flatten().flat_map(|attribute| attribute.periods.iter().copied()))
    }

    /// Report `period` as the bounds of every period the entity was aggregated
    /// over, so a whole-range aggregation names the one range of its response.
    pub fn close_periods_to(&mut self, period: PeriodBounds) {
        self.attrs.values_mut().flatten().for_each(|attribute| attribute.close_to(period));
    }

    /// Keep only the attributes `keep` admits, given the name each is written
    /// under.
    pub fn retain_attributes(&mut self, keep: impl Fn(&AttributeName) -> bool) {
        self.attrs.retain(|name, _| keep(name));
    }

    /// Keep only the aggregates of the datasets `keep` admits, `None` standing
    /// for the default instance, and no attribute left without one.
    pub fn retain_datasets(&mut self, keep: impl Fn(Option<&Identifier>) -> bool) {
        self.attrs.retain(|_, instances| {
            instances.retain(|instance| keep(instance.dataset_id.as_ref()));
            !instances.is_empty()
        });
    }

    /// Keep only the periods both of whose bounds `keep` admits: the periods
    /// lying wholly on the admitted side of a bound.
    pub fn retain_periods(&mut self, keep: impl Fn(DateTime<Utc>) -> bool) {
        for attribute in self.attrs.values_mut().flatten() {
            attribute.retain_periods(&|period| keep(period.start) && keep(period.end));
        }
    }

    /// The periods a query over `interval` cuts by `duration` has among the ones
    /// this entity names.
    fn queried_periods(&self, interval: TimeInterval, duration: Option<AggregationPeriod>) -> QueriedPeriods {
        QueriedPeriods {
            interval,
            grid: duration.zip(self.period_span().map(|span| span.start)),
        }
    }

    /// Keep only the periods of a query over `interval` cut by `duration`.
    /// An attribute instance whose every period lies outside it is removed, and
    /// an attribute left without an instance with it, as an aggregation of the
    /// window answers no period for either. An instance that names no period
    /// stays: its holder was asked for the window and holds history in it no
    /// method obtains a value for.
    pub fn retain_periods_within(&mut self, interval: TimeInterval, duration: Option<AggregationPeriod>) {
        let queried = self.queried_periods(interval, duration);
        self.attrs.retain(|_, instances| {
            instances.retain_mut(|instance| {
                let holds_data = instance.holds_data_of(&queried);
                instance.retain_periods(&|period| queried.hold(period));
                holds_data
            });
            !instances.is_empty()
        });
    }

    /// Whether [`AggregatedTemporalEntity::retain_periods_within`] leaves the entity
    /// an aggregate.
    #[must_use]
    pub fn holds_data_within(&self, interval: TimeInterval, duration: Option<AggregationPeriod>) -> bool {
        let queried = self.queried_periods(interval, duration);
        self.attrs.values().flatten().any(|instance| instance.holds_data_of(&queried))
    }

    /// Put `other`'s aggregates of the same entity beside this one, as `mode`
    /// says.
    ///
    /// Two aggregates of one period are no aggregate of their union, so an
    /// aggregate already held is never combined with another: an attribute
    /// only `other` holds joins whole, and an inclusive holder's instance of
    /// a `datasetId` this entity holds none of joins its attribute.
    ///
    /// The types `other` names join in either mode, after the ones held
    /// (clause 4.16): a type overrides nothing, so an auxiliary holder's
    /// supplements (clause 4.3.6.2).
    pub fn merge(&mut self, other: AggregatedTemporalEntity, mode: MergeMode) {
        self.type_.add(other.type_);
        for (name, received) in other.attrs {
            match (self.attrs.get_mut(&name), mode) {
                (Some(held), MergeMode::Inclusive | MergeMode::SameHolder) => {
                    for attribute in received {
                        if !held.iter().any(|known| known.dataset_id == attribute.dataset_id) {
                            held.push(attribute);
                        }
                    }
                }
                (Some(_), MergeMode::Auxiliary) => {}
                (None, MergeMode::Inclusive | MergeMode::SameHolder | MergeMode::Auxiliary) => {
                    self.attrs.insert(name, received);
                }
            }
        }
    }
}

// Hand-written: the triples are written as arrays, and the grouped values as a
// map keyed by the group value's own map key.
impl Serialize for AggregatedValues {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            AggregatedValues::Triples(triples) => serializer.collect_seq(triples),
            AggregatedValues::Grouped(groups) => serializer.collect_map(groups.iter().map(|(key, values)| (key.as_map_key(), values))),
        }
    }
}

// Hand-written: a triple is an array of three elements.
impl Serialize for AggregatedTriple {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut triple = serializer.serialize_seq(Some(3))?;
        triple.serialize_element(&self.value)?;
        triple.serialize_element(&Instant(self.period.start))?;
        triple.serialize_element(&Instant(self.period.end))?;
        triple.end()
    }
}

// Hand-written: each variant is the JSON value its family writes.
impl Serialize for AggregateValue {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            AggregateValue::Number(number) => number.serialize(serializer),
            AggregateValue::Count(count) => serializer.serialize_i64(*count),
            AggregateValue::Text(text) => serializer.serialize_str(text),
            AggregateValue::Boolean(flag) => serializer.serialize_bool(*flag),
            AggregateValue::Instant(instant) => Instant(*instant).serialize(serializer),
        }
    }
}

/// An instant spelled with exactly the sub-second precision it carries, which
/// keeps the milliseconds of a client's `timeAt` in the period a triple names.
struct Instant(DateTime<Utc>);

// Hand-written: the spelling is the lexicon's, not chrono's.
impl Serialize for Instant {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&instant_text(self.0))
    }
}

#[cfg(test)]
mod tests;
