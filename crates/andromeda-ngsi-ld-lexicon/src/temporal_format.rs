//! The representation a temporal query response takes (ETSI GS CIM 009 clause 6.3.12).

use strum::Display;

/// Response format for temporal queries (clause 6.3.12).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Display)]
#[strum(serialize_all = "camelCase")]
pub enum TemporalFormat {
    /// Default normalized temporal representation.
    #[default]
    Normalized,
    /// Temporal values representation with compact arrays.
    TemporalValues,
    /// Aggregated values representation with statistical summaries.
    AggregatedValues,
    /// Grouped aggregated representation: the aggregated values further keyed by
    /// one or more group values (`aggrGroupBy`). Non-standard; served only when
    /// the temporal aggregation grouping extension is enabled.
    GroupedValues,
}

impl TemporalFormat {
    /// Whether the format applies the clause 4.5.19 aggregation methods.
    ///
    /// Both [`TemporalFormat::AggregatedValues`] and the grouped extension
    /// [`TemporalFormat::GroupedValues`] run the aggregation pipeline; the two
    /// instance-returning formats do not. Centralised so every code path that
    /// asks "is this an aggregation?" agrees, since the grouped format must be
    /// treated as one everywhere the aggregation pipeline branches.
    #[must_use]
    pub const fn is_aggregated(&self) -> bool {
        matches!(self, TemporalFormat::AggregatedValues | TemporalFormat::GroupedValues)
    }

    /// Whether the format nests the aggregated values under group-key values.
    ///
    /// True only for the [`TemporalFormat::GroupedValues`] extension format,
    /// which is the sole point where the aggregation pipeline and the plain
    /// aggregated format diverge.
    #[must_use]
    pub const fn is_grouped(&self) -> bool {
        matches!(self, TemporalFormat::GroupedValues)
    }
}

#[cfg(test)]
mod tests {
    use crate::temporal_format::TemporalFormat;

    /// Clause 6.3.12 spells the first three; `groupedValues` is the token of
    /// the temporal aggregation grouping extension.
    #[test]
    fn every_temporal_format_is_spelled_in_camel_case() {
        for (variant, literal) in [
            (TemporalFormat::Normalized, "normalized"),
            (TemporalFormat::TemporalValues, "temporalValues"),
            (TemporalFormat::AggregatedValues, "aggregatedValues"),
            (TemporalFormat::GroupedValues, "groupedValues"),
        ] {
            pretty_assertions::assert_eq!(variant.to_string(), literal);
        }
    }

    #[test]
    fn only_the_aggregated_and_grouped_formats_aggregate_and_only_the_grouped_one_groups() {
        for (variant, aggregated, grouped) in [
            (TemporalFormat::Normalized, false, false),
            (TemporalFormat::TemporalValues, false, false),
            (TemporalFormat::AggregatedValues, true, false),
            (TemporalFormat::GroupedValues, true, true),
        ] {
            pretty_assertions::assert_eq!((variant.is_aggregated(), variant.is_grouped()), (aggregated, grouped), "{variant}");
        }
    }
}
