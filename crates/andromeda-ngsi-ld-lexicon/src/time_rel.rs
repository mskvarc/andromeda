//! The temporal relationship a temporal query filters by (ETSI GS CIM 009 clause 4.11).

use strum::{Display, EnumString, VariantNames};

/// Temporal relationship for time-based filtering (clause 4.11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Display, EnumString, VariantNames)]
#[strum(serialize_all = "camelCase")]
pub enum TimeRel {
    /// time < timeAt (exclusive upper bound).
    Before,
    /// time >= timeAt (inclusive lower bound).
    After,
    /// time >= timeAt AND time < endTimeAt (inclusive start, exclusive end).
    Between,
}

#[cfg(test)]
mod tests {
    use crate::time_rel::TimeRel;
    use std::str::FromStr;
    use strum::VariantNames;

    /// Clause 4.11: `beforeRel = "before"`, `afterRel = "after"`,
    /// `betweenRel = "between"`.
    #[test]
    fn each_temporal_relationship_is_spelled_as_the_clause_4_11_token() {
        for (variant, literal) in [(TimeRel::Before, "before"), (TimeRel::After, "after"), (TimeRel::Between, "between")] {
            pretty_assertions::assert_eq!(variant.to_string(), literal);
            pretty_assertions::assert_eq!(TimeRel::from_str(literal), Ok(variant), "{literal}");
        }
        pretty_assertions::assert_eq!(TimeRel::VARIANTS, ["before", "after", "between"]);
        pretty_assertions::assert_eq!(TimeRel::from_str("Before"), Err(strum::ParseError::VariantNotFound));
    }
}
