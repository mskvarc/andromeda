//! The Temporal Evolution of one entity as the operations gather it: the
//! instances it took over time, still in the context-independent form, or the
//! aggregates over them (ETSI GS CIM 009 clauses 4.5.7, 4.5.19 and 5.7.4.4).
//!
//! Which of the two a read yields is decided by the `format` of the request,
//! and every holder of the entity's history answers in it, so the histories
//! the holders contributed are put together as that representation puts them
//! together: instances are united, aggregates are never combined.

use crate::temporal::{
    aggregated_entity::AggregatedTemporalEntity,
    temporal_document::{MergeMode, TemporalDocument, held_versions::HeldVersions},
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier, time_prop::TimeProp};
use andromeda_ngsi_ld_query::temporal::{aggregation_period::AggregationPeriod, window::TemporalWindow};
use chrono::{DateTime, Utc};
use indexmap::IndexMap;
use std::num::NonZeroU32;

/// The history of one entity, before it is compacted under a request context.
#[derive(Clone, Debug)]
pub enum TemporalHistory {
    /// The instances of its attributes, in the expanded form.
    Instances(TemporalDocument),
    /// The aggregates over them, which carry the names of the request context
    /// already: an aggregation key is no IRI.
    Aggregates(AggregatedTemporalEntity),
}

impl TemporalHistory {
    /// The entity's identifier, when the history names it.
    #[must_use]
    pub const fn id(&self) -> Option<&Identifier> {
        match self {
            TemporalHistory::Instances(document) => document.id(),
            TemporalHistory::Aggregates(entity) => Some(&entity.id),
        }
    }

    /// Whether the history names a type of its entity, as every representation
    /// of one does (clause 4.5.1).
    #[must_use]
    pub fn names_a_type(&self) -> bool {
        match self {
            TemporalHistory::Instances(document) => !document.types().is_empty(),
            TemporalHistory::Aggregates(entity) => entity.type_.iter().next().is_some(),
        }
    }

    /// Put `other`'s history of the same entity beside this one, as `mode`
    /// says. Histories in different representations cannot be put together, so
    /// the one held stays.
    pub fn merge(&mut self, other: TemporalHistory, mode: MergeMode, timeproperty: TimeProp) {
        match (self, other) {
            (TemporalHistory::Instances(held), TemporalHistory::Instances(received)) => held.merge(received, mode, timeproperty),
            (TemporalHistory::Aggregates(held), TemporalHistory::Aggregates(received)) => held.merge(received, mode),
            (TemporalHistory::Instances(_), TemporalHistory::Aggregates(_)) | (TemporalHistory::Aggregates(_), TemporalHistory::Instances(_)) => {}
        }
    }

    /// The history of each entity `parts` name, in the order they first name it. The
    /// parts of one are of different holders and are joined all at once, so their
    /// order decides nothing about the instances.
    pub fn united_by_entity(parts: Vec<TemporalHistory>, timeproperty: TimeProp) -> impl Iterator<Item = TemporalHistory> {
        let mut gathered: IndexMap<Option<Identifier>, Vec<(TemporalHistory, MergeMode)>> = IndexMap::new();
        for part in parts {
            // clone: the parts of an entity are found by the identifier each keeps
            gathered.entry(part.id().cloned()).or_default().push((part, MergeMode::Inclusive));
        }
        gathered
            .into_values()
            .filter_map(move |parts| TemporalHistory::united(None, parts, &HeldVersions::default(), timeproperty))
    }

    /// The history the part `held` of this broker and the parts `answered`, each of
    /// another holder of the same entity joining as its mode says, make together;
    /// `None` without any. The order of `answered` decides nothing about the
    /// instances, and one that `versions`, held outside the part, stand in place of
    /// joins nothing. Histories in different representations cannot be put together:
    /// the one held stays, and the instances where none is.
    #[must_use]
    pub fn united(
        held: Option<TemporalHistory>,
        answered: Vec<(TemporalHistory, MergeMode)>,
        versions: &HeldVersions,
        timeproperty: TimeProp,
    ) -> Option<TemporalHistory> {
        let mut documents = Vec::new();
        let mut aggregates = Vec::new();
        for (part, mode) in answered {
            match part {
                TemporalHistory::Instances(document) => documents.push((document, mode)),
                TemporalHistory::Aggregates(entity) => aggregates.push((entity, mode)),
            }
        }
        let mut aggregates = aggregates.into_iter();
        match held {
            Some(TemporalHistory::Instances(mut held)) => {
                held.merge_all(documents, versions, timeproperty);
                Some(TemporalHistory::Instances(held))
            }
            Some(TemporalHistory::Aggregates(mut held)) => {
                aggregates.for_each(|(entity, mode)| held.merge(entity, mode));
                Some(TemporalHistory::Aggregates(held))
            }
            None => TemporalDocument::united(documents, versions, timeproperty)
                .map(TemporalHistory::Instances)
                .or_else(|| {
                    let (mut first, _) = aggregates.next()?;
                    aggregates.for_each(|(entity, mode)| first.merge(entity, mode));
                    Some(TemporalHistory::Aggregates(first))
                }),
        }
    }

    /// Keep only what lies in `window`: the instances carrying an instant on
    /// its time property inside its interval (clauses 4.5.7 and 4.11), the
    /// Scope events valid at some instant of it (clause 4.18), or of an
    /// aggregate the periods [`AggregatedTemporalEntity::retain_periods_within`]
    /// keeps of a query for periods of `duration`; an attribute left with nothing
    /// is removed.
    pub fn retain_window(&mut self, window: TemporalWindow, duration: Option<AggregationPeriod>) {
        match self {
            TemporalHistory::Instances(document) => document.retain_within(window),
            TemporalHistory::Aggregates(entity) => entity.retain_periods_within(window.interval, duration),
        }
    }

    /// Keep of the Scope history the events valid at some instant of `window`,
    /// the one in force when it opens being the latest set by then (clause
    /// 4.18). An aggregate names no Scope (clause 4.5.19.0).
    pub fn retain_valid_scope(&mut self, window: TemporalWindow) {
        match self {
            TemporalHistory::Instances(document) => document.retain_valid_scope(window),
            TemporalHistory::Aggregates(_) => {}
        }
    }

    /// Whether any attribute holds an instance, or of an aggregate one that was
    /// aggregated, whatever its methods obtained: whether the time series
    /// include data at all (clauses 5.7.3.4 and 5.7.4.4). The Scope is no
    /// attribute (clause 4.5.6), so its history is none.
    #[must_use]
    pub fn holds_data(&self) -> bool {
        match self {
            TemporalHistory::Instances(document) => document.holds_data(),
            TemporalHistory::Aggregates(entity) => entity.holds_instances(),
        }
    }

    /// Leave out the attributes without an instance, the history being the whole
    /// of what its holder has in the interval. An aggregate without a value is of
    /// instances all the same, and stays.
    pub fn forget_emptied(&mut self) {
        match self {
            TemporalHistory::Instances(document) => document.forget_emptied(),
            TemporalHistory::Aggregates(_) => {}
        }
    }

    /// Keep, for every attribute, the `last_n` instances with the most recent
    /// instant on `timeproperty`. An aggregate has no instance to keep.
    pub fn keep_last(&mut self, timeproperty: TimeProp, last_n: NonZeroU32) {
        match self {
            TemporalHistory::Instances(document) => document.keep_last(timeproperty, last_n),
            TemporalHistory::Aggregates(_) => {}
        }
    }

    /// Keep, for every attribute, as many of the instances with the most recent
    /// instant on `timeproperty` as `room` gives for it. An aggregate has no instance
    /// to keep.
    pub fn keep_most_recent(&mut self, timeproperty: TimeProp, room: impl Fn(&AttributeName) -> usize) {
        match self {
            TemporalHistory::Instances(document) => document.keep_most_recent(timeproperty, room),
            TemporalHistory::Aggregates(_) => {}
        }
    }

    /// Keep only the instances whose instant on `timeproperty` `keep` admits,
    /// or of an aggregate the periods both of whose bounds it admits.
    pub fn retain_instants(&mut self, timeproperty: TimeProp, keep: impl Fn(DateTime<Utc>) -> bool) {
        match self {
            TemporalHistory::Instances(document) => document.retain_instants(timeproperty, keep),
            TemporalHistory::Aggregates(entity) => entity.retain_periods(keep),
        }
    }

    /// The least and most recent instants any instance carries on
    /// `timeproperty`, or of an aggregate the least recent start and the most
    /// recent end of its periods, which clause 6.3.10 reports an aggregated
    /// page by.
    #[must_use]
    pub fn instant_span(&self, timeproperty: TimeProp) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
        match self {
            TemporalHistory::Instances(document) => document.instant_span(timeproperty),
            TemporalHistory::Aggregates(entity) => entity.period_span().map(|span| (span.start, span.end)),
        }
    }

    /// The fewest instances `admit` admits of any attribute stream the
    /// history holds, or `None` when it holds no stream or is an aggregate,
    /// whose periods do not say which instants they aggregate.
    #[must_use]
    pub fn fewest_stream_instances(&self, timeproperty: TimeProp, admit: impl Fn(DateTime<Utc>) -> bool) -> Option<usize> {
        match self {
            TemporalHistory::Instances(document) => document.fewest_stream_instances(timeproperty, admit),
            TemporalHistory::Aggregates(_) => None,
        }
    }

    /// The instances the history holds; an aggregate holds none.
    #[must_use]
    pub const fn instances(&self) -> Option<&TemporalDocument> {
        match self {
            TemporalHistory::Instances(document) => Some(document),
            TemporalHistory::Aggregates(_) => None,
        }
    }

    /// The instances the history holds, owned; an aggregate holds none.
    #[must_use]
    pub fn into_instances(self) -> Option<TemporalDocument> {
        match self {
            TemporalHistory::Instances(document) => Some(document),
            TemporalHistory::Aggregates(_) => None,
        }
    }

    /// How many instances the history holds; an aggregate holds none.
    #[must_use]
    pub fn instance_count(&self) -> usize {
        match self {
            TemporalHistory::Instances(document) => document.instance_count(),
            TemporalHistory::Aggregates(_) => 0,
        }
    }
}
