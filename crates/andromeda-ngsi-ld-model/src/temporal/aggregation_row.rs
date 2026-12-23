//! One period of a temporal aggregation of one attribute instance, as a
//! backend reads it, and the typed values the period reports.

use crate::temporal::{StreamExtent, period_bounds::PeriodBounds};
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    attribute_type::AttributeType,
    identifier::Identifier,
    reference::NgsiLdReference,
    time::time_of_day::NgsiLdTime,
};
use andromeda_ngsi_ld_number::JsonNumber;
use andromeda_ngsi_ld_vocabulary::{keyword, ngsi_ld_null::NULL_URI};
use chrono::{DateTime, Utc};

/// Typed minimum or maximum aggregation value (clause 4.5.19).
///
/// The extremum is reported in the family the observations were recorded in,
/// never in the one the backend happened to compute it through: a boolean
/// aggregated as zero and one comes back a boolean, because `true` is what was
/// observed and `1` is only how it was counted.
#[derive(Debug, Clone, PartialEq)]
pub enum AggregationMinMax {
    /// Numeric minimum or maximum, in the exact shape the stored value has.
    Number(JsonNumber),
    /// Lexicographic minimum or maximum.
    String(String),
    /// Boolean minimum or maximum.
    Boolean(bool),
    /// Temporal minimum or maximum.
    DateTime(DateTime<Utc>),
    /// Minimum or maximum time of day.
    Time(NgsiLdTime),
}

/// The arithmetic mean of one aggregation period.
///
/// Table 4.5.19.1-1 defines `avg` over numbers, booleans and array sizes as a
/// number, but Table 4.5.19.1-2 defines it over a `Time` as "the average time
/// inside the period", a time of day rather than a count. Carrying both in one type
/// is what lets the renderer emit each in its own lexical form instead of
/// forcing a time through a numeric member.
#[derive(Debug, Clone, PartialEq)]
pub enum AggregationAverage {
    /// A numeric mean, in the exact shape the stored values have.
    Number(JsonNumber),
    /// The mean time of day.
    Time(NgsiLdTime),
}

/// One rendered group-key value of a grouped aggregation row (`aggrGroupBy`
/// extension).
///
/// A grouped aggregation nests its triples under one map key per grouping term.
/// The shapes are the map keys of the grouping extension: `@none` for a row whose
/// key was absent, `urn:ngsi-ld:null` for an explicit NGSI-LD Null value key,
/// the term of a `VocabProperty` value and the type of the entity, which the
/// request context names, and the rendered value otherwise. The value is carried
/// as text because it is a JSON object key, which is unstructured by
/// construction.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum GroupKeyValue {
    /// The key was absent for this row.
    Absent,
    /// The key was an explicit NGSI-LD Null value.
    Null,
    /// The key was a vocabulary term, by its expanded name, until the request
    /// context names it.
    Term(NgsiLdReference),
    /// The key is the type of the entity, until the types every part of it names
    /// are known and named as the entity's own `type` is.
    EntityType,
    /// The rendered group value used as the nesting map key.
    Value(String),
}

impl GroupKeyValue {
    /// The JSON object key this group value nests its triples under.
    #[must_use]
    pub fn as_map_key(&self) -> &str {
        match self {
            GroupKeyValue::Absent => keyword::NONE,
            GroupKeyValue::Null => NULL_URI.as_str(),
            GroupKeyValue::Term(term) => term.as_str(),
            GroupKeyValue::EntityType => "type",
            GroupKeyValue::Value(value) => value,
        }
    }
}

/// One backend-neutral aggregation bucket for one temporal attribute.
///
/// Clause 4.5.19 gives one aggregate value per attribute, `datasetId` and
/// period, so one of these is one period of one attribute instance and nothing
/// finer.
///
/// The arithmetic aggregates are carried as [`JsonNumber`] rather than as
/// doubles: a backend computes them over an exact decimal column, and widening
/// the result to binary floating point here would report a sum or an extremum
/// that was never observed.
#[derive(Debug, Clone, PartialEq)]
pub struct TemporalAggregationRow {
    /// Expanded attribute IRI.
    pub attribute_name: AttributeName,
    /// NGSI-LD attribute family.
    pub attribute_type: AttributeType,
    /// Multi-attribute discriminator, absent for the default instance.
    pub dataset_id: Option<Identifier>,
    /// The period aggregated. The whole-range period of a query that sets no
    /// opening instant starts at the least recent instant its stream holds,
    /// and that of one that sets no closing instant ends at the most recent.
    pub period: PeriodBounds,
    /// Arithmetic mean, or the mean time of day for a `Time`-valued Property.
    /// This and every aggregate below is `None` when it was not asked for, or
    /// when the method obtains no value over the period: one its data type is
    /// N/A for, or the deviation of a single number.
    pub avg: Option<AggregationAverage>,
    /// Typed minimum.
    pub min: Option<AggregationMinMax>,
    /// Typed maximum.
    pub max: Option<AggregationMinMax>,
    /// Sum.
    pub sum: Option<JsonNumber>,
    /// Sum of squares.
    pub sumsq: Option<JsonNumber>,
    /// Standard deviation.
    pub stddev: Option<JsonNumber>,
    /// Number of observations.
    pub total_count: Option<i64>,
    /// Number of distinct values.
    pub distinct_count: Option<i64>,
    /// The rendered group-key values this row falls under, one per grouping term
    /// in order (`aggrGroupBy` extension). Empty for an ungrouped aggregation.
    pub group_keys: Vec<GroupKeyValue>,
    /// Whether the page the period was read in left periods of its stream
    /// out (clause 6.3.10).
    pub stream_extent: StreamExtent,
}
