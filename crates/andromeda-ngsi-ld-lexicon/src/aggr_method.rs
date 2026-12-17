//! The aggregation methods a temporal query may request (ETSI GS CIM 009 clause 4.5.19).

use strum::{Display, EnumString, IntoStaticStr, VariantNames};

/// Aggregation methods for temporal queries (clause 4.5.19).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Display, EnumString, IntoStaticStr, VariantNames)]
#[strum(serialize_all = "camelCase")]
pub enum AggrMethod {
    /// Arithmetic mean.
    Avg,
    /// Minimum value.
    Min,
    /// Maximum value.
    Max,
    /// Sum of numeric values.
    Sum,
    /// Sum of squares.
    #[strum(serialize = "sumsq")]
    SumSq,
    /// Standard deviation.
    #[strum(serialize = "stddev")]
    StdDev,
    /// Total count of values.
    TotalCount,
    /// Count of distinct values.
    DistinctCount,
}

#[cfg(test)]
mod tests {
    use crate::aggr_method::AggrMethod;
    use std::str::FromStr;
    use strum::VariantNames;

    /// Clause 4.5.19.1: `aggrMethods = "avg" / "distinctCount" / "max" /
    /// "min" / "stddev" / "sum" / "sumsq" / "totalCount"`.
    #[test]
    fn every_aggregation_method_is_spelled_as_clause_4_5_19_1_lists_it() {
        let table = [
            (AggrMethod::Avg, "avg"),
            (AggrMethod::Min, "min"),
            (AggrMethod::Max, "max"),
            (AggrMethod::Sum, "sum"),
            (AggrMethod::SumSq, "sumsq"),
            (AggrMethod::StdDev, "stddev"),
            (AggrMethod::TotalCount, "totalCount"),
            (AggrMethod::DistinctCount, "distinctCount"),
        ];
        for (variant, literal) in table {
            pretty_assertions::assert_eq!(variant.to_string(), literal);
            pretty_assertions::assert_eq!(AggrMethod::from_str(literal), Ok(variant), "{literal}");
        }
        let mut variants = AggrMethod::VARIANTS.to_vec();
        variants.sort_unstable();
        pretty_assertions::assert_eq!(variants, ["avg", "distinctCount", "max", "min", "stddev", "sum", "sumsq", "totalCount"]);
        for refused in ["median", "Avg", "sumSq"] {
            pretty_assertions::assert_eq!(AggrMethod::from_str(refused), Err(strum::ParseError::VariantNotFound), "{refused}");
        }
    }
}
