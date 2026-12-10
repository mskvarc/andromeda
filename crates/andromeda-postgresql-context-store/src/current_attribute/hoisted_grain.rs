//! Which `current_attributes` row holds the instance `entity_location` hoists,
//! and where that row holds its written geometry.
//!
//! The default `location` instance, the one carrying no `datasetId`, is held
//! in its row and hoisted into the location row, where every `location`
//! geo-query and distance ordering reads it (clause 4.5.16.1). Its row is
//! marked `is_hoisted`, which keeps it out of the instance geometry indexes no
//! `location` reader probes, and holds its written geometry in
//! `hoisted_geometry`, which no index names, and nothing in the indexed
//! geometry columns, so a move rewrites the marked row heap-only. The mark
//! follows from the grain alone, so a row is written with it and keeps it for
//! life. The instance hoisted when every instance carries a `datasetId` is not
//! marked: which one that is depends on the others, so its row keeps its
//! geometry in `value_geometry` and stays in the instance indexes, where the
//! `datasetId` arm reads it.

use crate::current_attribute::staging::HoistedKept;
use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_vocabulary::expanded::properties::LOCATION;
use andromeda_postgresql_attribute_instance::name_keys::NameKeys;
use andromeda_postgresql_schema::current::CurrentAttributes;
use andromeda_postgresql_seaquery::fenced_relation::FencedRelation;
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use sea_query::{CaseStatement, Expr, SimpleExpr};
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

/// The two columns a row may hold its written geometry in, at most one of
/// them set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HeldGeometry<T> {
    /// `value_geometry`, which the instance geometry indexes name.
    pub(crate) indexed: Option<T>,
    /// `hoisted_geometry`, which no index names.
    pub(crate) hoisted: Option<T>,
}

impl Hoisting {
    /// The value `is_hoisted` stores.
    pub(crate) const fn stored(self) -> bool {
        match self {
            Hoisting::Hoisted => true,
            Hoisting::RowOnly => false,
        }
    }

    /// Where the row holds the written geometry `geometry`: the hoisted row in
    /// its unindexed column and nothing in the indexed one, every other row
    /// the reverse.
    pub(crate) const fn held<T>(self, geometry: Option<T>) -> HeldGeometry<T> {
        match self {
            Hoisting::Hoisted => HeldGeometry {
                indexed: None,
                hoisted: geometry,
            },
            Hoisting::RowOnly => HeldGeometry {
                indexed: geometry,
                hoisted: None,
            },
        }
    }
}

/// What one write does to the written geometry of the hoisted row it stages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoistedGeometry {
    /// The stored hoisted row keeps the geometry it holds: the write replaces
    /// the state that row was written from, leaves the geometry as it was,
    /// and that state held it as a `GeoJSON` geometry object (clause 4.7.1),
    /// which the row holds as written. No EWKB is staged for it.
    Kept,
    /// The hoisted row takes the geometry the write stages.
    Written,
}

/// The `hoisted_geometry` the stored row a fenced staged row reaches takes:
/// its own where the staged row keeps it, the staged one otherwise:
/// `CASE WHEN <staged>.hoisted_kept THEN current_attributes.hoisted_geometry ELSE <staged>.hoisted_geometry END`.
pub(crate) fn rewritten_hoisted_geometry(staged: &FencedRelation) -> SimpleExpr {
    CaseStatement::new()
        .case(
            staged.column(HoistedKept),
            Expr::col((CurrentAttributes::Table, CurrentAttributes::HoistedGeometry)),
        )
        .finally(staged.column(CurrentAttributes::HoistedGeometry))
        .into()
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
    use crate::current_attribute::hoisted_grain::{HeldGeometry, HoistedGrain, Hoisting};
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

    /// The hoisted row keeps its geometry out of every index, so a move
    /// rewrites it heap-only; every other row holds its own where the
    /// instance geometry indexes read it.
    #[test]
    fn the_hoisted_row_holds_its_written_geometry_in_the_unindexed_column() {
        assert_eq!(
            Hoisting::Hoisted.held(Some([1_u8])),
            HeldGeometry {
                indexed: None,
                hoisted: Some([1_u8])
            }
        );
        assert_eq!(
            Hoisting::RowOnly.held(Some([1_u8])),
            HeldGeometry {
                indexed: Some([1_u8]),
                hoisted: None
            }
        );
    }
}
