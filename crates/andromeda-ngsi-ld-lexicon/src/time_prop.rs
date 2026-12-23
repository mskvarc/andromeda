//! The time property a temporal query filters and orders on (ETSI GS CIM 009 clause 4.8).

use strum::{Display, EnumIter, EnumString, IntoStaticStr, VariantNames};

/// Temporal property to filter on (clause 4.8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Display, EnumIter, EnumString, IntoStaticStr, VariantNames)]
#[strum(serialize_all = "camelCase")]
pub enum TimeProp {
    /// Select by observedAt timestamp (default).
    #[default]
    #[strum(serialize = "observedAt")]
    Observed,
    /// Select by createdAt timestamp.
    #[strum(serialize = "createdAt")]
    Created,
    /// Select by modifiedAt timestamp.
    #[strum(serialize = "modifiedAt")]
    Modified,
    /// Select by deletedAt timestamp.
    #[strum(serialize = "deletedAt")]
    Deleted,
}

impl TimeProp {
    /// Whether `name` is the name of one of the temporal properties, the
    /// system Attributes of clause 4.8, spelled exactly.
    #[must_use]
    pub fn names(name: &str) -> bool {
        TimeProp::VARIANTS.contains(&name)
    }
}

#[cfg(test)]
mod tests {
    use crate::time_prop::TimeProp;
    use std::str::FromStr;
    use strum::VariantNames;

    /// The `timeproperty` tables of clause 6 allow `observedAt`, `createdAt`,
    /// `modifiedAt` and `deletedAt`; `expiresAt` is in no such table.
    #[test]
    fn every_temporal_property_and_nothing_else_is_named() {
        for name in ["observedAt", "createdAt", "modifiedAt", "deletedAt"] {
            assert!(TimeProp::names(name), "{name}");
        }
        for name in ["location", "observedat", "ObservedAt", "id", "", "expiresAt"] {
            assert!(!TimeProp::names(name), "{name}");
        }
    }

    /// Clause 4.11: a temporal query is "applied to the default Temporal
    /// Property observedAt".
    #[test]
    fn an_absent_time_property_defaults_to_observed_at() {
        pretty_assertions::assert_eq!(TimeProp::default(), TimeProp::Observed);
    }

    #[test]
    fn each_time_property_is_spelled_as_its_query_parameter_value() {
        for (variant, literal) in [
            (TimeProp::Observed, "observedAt"),
            (TimeProp::Created, "createdAt"),
            (TimeProp::Modified, "modifiedAt"),
            (TimeProp::Deleted, "deletedAt"),
        ] {
            pretty_assertions::assert_eq!(variant.to_string(), literal);
            pretty_assertions::assert_eq!(TimeProp::from_str(literal), Ok(variant), "{literal}");
        }
        pretty_assertions::assert_eq!(TimeProp::VARIANTS, ["observedAt", "createdAt", "modifiedAt", "deletedAt"]);
        pretty_assertions::assert_eq!(TimeProp::from_str("observedat"), Err(strum::ParseError::VariantNotFound));
    }
}
