//! How the inputs of one aggregation group disagree in meaning.

use crate::port::history_reader::RecordedValueKind;
use andromeda_ngsi_ld_lexicon::attribute_type::AttributeType;
use cefact_units::UnitCode;
use derive_more::Display;

/// The facet on which the instances one aggregation group spans disagree, so
/// that a value-sensitive aggregate over them would compare incomparable
/// values, with the two values that disagree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Display)]
pub enum AggregationConflict {
    /// Two different unit codes, which the broker does not convert between.
    #[display("unit codes {first} and {second}, which the broker does not convert between")]
    Units {
        /// One of the unit codes.
        first: UnitCode,
        /// The other one.
        second: UnitCode,
    },
    /// Values carrying a unit code beside values carrying none.
    #[display("values carrying unit code {present} and values carrying no unit at all")]
    UnitAndUnitless {
        /// The unit code some of the values carry.
        present: UnitCode,
    },
    /// Instances written as two different attribute families.
    #[display("instances written as {first} and as {second}, which are different attribute types")]
    Families {
        /// One of the families.
        first: AttributeType,
        /// The other one.
        second: AttributeType,
    },
    /// Values recorded in two shapes with no common ordering or scale.
    #[display("{first} values and {second} values, which have no common ordering or scale")]
    ValueShapes {
        /// One of the shapes.
        first: RecordedValueKind,
        /// The other one.
        second: RecordedValueKind,
    },
}

#[cfg(test)]
mod tests {
    use crate::{aggregation_conflict::AggregationConflict, port::history_reader::RecordedValueKind};
    use andromeda_ngsi_ld_lexicon::attribute_type::AttributeType;
    use cefact_units::UnitCode;

    #[test]
    fn a_conflict_names_the_two_values_that_disagree() {
        for (conflict, named) in [
            (
                AggregationConflict::Units {
                    first: UnitCode::Kgm,
                    second: UnitCode::Grm,
                },
                "unit codes KGM and GRM, which the broker does not convert between",
            ),
            (
                AggregationConflict::UnitAndUnitless { present: UnitCode::Kgm },
                "values carrying unit code KGM and values carrying no unit at all",
            ),
            (
                AggregationConflict::Families {
                    first: AttributeType::Property,
                    second: AttributeType::Relationship,
                },
                "instances written as Property and as Relationship, which are different attribute types",
            ),
            (
                AggregationConflict::ValueShapes {
                    first: RecordedValueKind::Number,
                    second: RecordedValueKind::DateTime,
                },
                "number values and date-time values, which have no common ordering or scale",
            ),
        ] {
            pretty_assertions::assert_eq!(conflict.to_string(), named);
        }
    }
}
