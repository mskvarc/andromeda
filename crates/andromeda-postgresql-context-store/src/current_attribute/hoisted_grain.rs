//! Which `current_attributes` row holds the instance `entity_location` hoists.
//!
//! The default `location` instance, the one carrying no `datasetId`, is held
//! in its row and hoisted into the location row, where every `location`
//! geo-query and distance ordering reads it (clause 4.5.16.1). Its row is
//! marked `is_hoisted`, which keeps it out of the instance geometry indexes no
//! `location` reader probes, and holds no geometry of its own: the location
//! row holds it, so a move rewrites the marked row heap-only. The mark follows
//! from the grain alone, so a row is written with it and keeps it for life.
//! The instance hoisted when every instance carries a `datasetId` is not
//! marked: which one that is depends on the others, so its row keeps its
//! geometry and stays in the instance indexes, where the `datasetId` arm reads
//! it.

use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_vocabulary::expanded::properties::LOCATION;
use andromeda_postgresql_attribute_instance::name_keys::NameKeys;
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use std::sync::LazyLock;

/// The core `location` attribute name, as the dictionary interns it.
static LOCATION_NAME: LazyLock<AttributeName> = LazyLock::new(|| AttributeName::from(AttributeIri::from_static(LOCATION)));

/// Whether a row holds the instance the location row hoists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hoisting {
    /// The default `location` instance.
    Hoisted,
    /// Every other instance.
    RowOnly,
}

impl Hoisting {
    /// The value `is_hoisted` stores.
    pub(crate) const fn stored(self) -> bool {
        match self {
            Hoisting::Hoisted => true,
            Hoisting::RowOnly => false,
        }
    }

    /// The geometry column `geometry` as the row stores it: none on the
    /// hoisted row, whose location row holds its geometry.
    pub(crate) fn held<T>(self, geometry: Option<T>) -> Option<T> {
        match self {
            Hoisting::Hoisted => None,
            Hoisting::RowOnly => geometry,
        }
    }
}

/// The grain of the hoisted row among the rows of one write: the default
/// instance of `location`, under the key the write resolved for it.
pub(crate) struct HoistedGrain {
    /// The `attribute_names` key of `location`, `None` when the write
    /// mentions no `location`, so none of its rows is hoisted.
    location: Option<AttributeNameKey>,
}

impl HoistedGrain {
    /// The hoisted grain under the keys `names` resolved.
    pub(crate) fn of(names: &NameKeys) -> HoistedGrain {
        HoistedGrain {
            location: names.attribute(&LOCATION_NAME),
        }
    }

    /// Whether the row of `attribute`'s instance `dataset_id` is hoisted.
    pub(crate) fn hoisting(&self, attribute: AttributeNameKey, dataset_id: Option<&Identifier>) -> Hoisting {
        match dataset_id {
            None if self.location == Some(attribute) => Hoisting::Hoisted,
            None | Some(_) => Hoisting::RowOnly,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::current_attribute::hoisted_grain::{HoistedGrain, Hoisting};
    use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
    use andromeda_ngsi_ld_vocabulary::expanded::properties::{LOCATION, OBSERVATION_SPACE};
    use andromeda_postgresql_attribute_instance::name_keys::NameKeys;
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, resolved_names::ResolvedNames};
    use pretty_assertions::assert_eq;

    fn name(iri: &str) -> AttributeName {
        iri.parse().expect("a valid attribute name")
    }

    /// `location` under key 3 and `observationSpace` under key 4.
    fn names() -> NameKeys {
        NameKeys::new(
            ResolvedNames::from_pairs([
                (name(LOCATION.as_str()), AttributeNameKey::from(3)),
                (name(OBSERVATION_SPACE.as_str()), AttributeNameKey::from(4)),
            ]),
            ResolvedNames::default(),
        )
    }

    fn dataset() -> Identifier {
        "urn:ds:1".parse().expect("a valid dataset identifier")
    }

    #[test]
    fn only_the_default_location_instance_is_hoisted() {
        let grain = HoistedGrain::of(&names());
        assert_eq!(grain.hoisting(AttributeNameKey::from(3), None), Hoisting::Hoisted);
        assert_eq!(grain.hoisting(AttributeNameKey::from(3), Some(&dataset())), Hoisting::RowOnly);
        assert_eq!(grain.hoisting(AttributeNameKey::from(4), None), Hoisting::RowOnly);
    }

    #[test]
    fn a_write_without_location_hoists_no_row() {
        let grain = HoistedGrain::of(&NameKeys::new(
            ResolvedNames::from_pairs([(name(OBSERVATION_SPACE.as_str()), AttributeNameKey::from(3))]),
            ResolvedNames::default(),
        ));
        assert_eq!(grain.hoisting(AttributeNameKey::from(3), None), Hoisting::RowOnly);
    }

    #[test]
    fn a_hoisted_row_stores_true_and_any_other_false() {
        assert_eq!((Hoisting::Hoisted.stored(), Hoisting::RowOnly.stored()), (true, false));
    }

    /// The hoisted row's geometry lives on its location row, so the row holds
    /// none; every other row holds its own.
    #[test]
    fn only_a_row_that_is_not_hoisted_holds_its_geometry() {
        assert_eq!(Hoisting::Hoisted.held(Some([1_u8])), None);
        assert_eq!(Hoisting::RowOnly.held(Some([1_u8])), Some([1_u8]));
    }
}
