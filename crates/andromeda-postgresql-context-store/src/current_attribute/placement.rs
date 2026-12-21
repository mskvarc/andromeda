//! Where an update puts the rows it writes or moves among its Entity's rows.
//!
//! An Entity's `ordinal`s strictly increase along its written order, the
//! attributes in order and then each attribute's instances, with gaps
//! allowed, and each stays below 2^30, the ceiling `chk_ca_ordinal_ceiling`
//! holds. A write that keeps the order of the rows it keeps states their
//! ordinals relative to the stored ones, so a deletion moves no row and an
//! insertion moves only the rows after it. A kept row's ordinal is its stored
//! one plus the number of new instances written before it, and a new
//! instance's is the stored ordinal of the kept row before it plus its rank,
//! the number of new instances up to and including it. Both stay strictly
//! increasing, because the stored ordinals do and the number of new instances
//! before a row never falls along the order. Any other write states absolute
//! ordinals, its written positions.

use crate::current_attribute::row_edit::InstanceGrain;
use andromeda_postgresql_attribute_instance::{flatten::FlattenError, name_keys::NameKeys};
use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, dataset_key::DatasetKey};

/// The check constraint that bounds every `current_attributes.ordinal` below
/// 2^30, leaving `integer` room for a stored ordinal plus a shift or a rank.
pub const ORDINAL_CEILING_CONSTRAINT: &str = "chk_ca_ordinal_ceiling";

/// The ordinal a stored row takes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RowOrdinal {
    /// This ordinal: the row's written position among the Entity's instances.
    Absolute(i32),
    /// The row's stored ordinal plus this shift, the number of new instances
    /// written before it.
    Shifted(i32),
}

/// The `ordinal` and `shift` a staging carries for one [`RowOrdinal`],
/// exactly one of them set.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StagedOrdinal {
    /// The absolute ordinal, `None` for a shifted row.
    pub ordinal: Option<i32>,
    /// The shift of the stored ordinal, `None` for an absolute one.
    pub shift: Option<i32>,
}

impl RowOrdinal {
    /// The columns this ordinal stages as.
    #[must_use]
    pub const fn staged(self) -> StagedOrdinal {
        match self {
            RowOrdinal::Absolute(ordinal) => StagedOrdinal {
                ordinal: Some(ordinal),
                shift: None,
            },
            RowOrdinal::Shifted(shift) => StagedOrdinal {
                ordinal: None,
                shift: Some(shift),
            },
        }
    }
}

/// Where an instance a write stores whole lands, the kept row it follows
/// named as `G`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Placement<G> {
    /// At the ordinal of its own: absolute, or its stored one shifted.
    At(RowOrdinal),
    /// A new instance, at the stored ordinal of the kept row `after` plus
    /// `rank`, or at `rank - 1` when no kept row comes before it.
    After {
        /// The kept row just before the instance in written order, `None` at
        /// the very start.
        after: Option<G>,
        /// The number of new instances written up to and including this one,
        /// from 1.
        rank: i32,
    },
}

/// The grain of a kept row as `current_attributes` keys it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeyedGrain<'a> {
    /// `attribute_name_key`.
    pub attribute_name_key: AttributeNameKey,
    /// `dataset_key`.
    pub dataset_key: DatasetKey<'a>,
}

impl<'a> KeyedGrain<'a> {
    /// `grain`, its attribute name resolved through `keys`.
    ///
    /// # Errors
    ///
    /// Returns [`FlattenError::UnresolvedAttribute`] when the name has no key.
    pub fn of(grain: InstanceGrain<'a>, keys: &NameKeys) -> Result<KeyedGrain<'a>, FlattenError> {
        let attribute_name_key = keys
            .attribute(grain.name)
            .ok_or_else(|| FlattenError::UnresolvedAttribute(grain.name.clone()))?;
        Ok(KeyedGrain {
            attribute_name_key,
            dataset_key: DatasetKey::of(grain.dataset_id),
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::current_attribute::{
        placement::{KeyedGrain, RowOrdinal, StagedOrdinal},
        row_edit::InstanceGrain,
    };
    use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
    use andromeda_postgresql_attribute_instance::{flatten::FlattenError, name_keys::NameKeys};
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, dataset_key::DatasetKey, resolved_names::ResolvedNames};

    #[test]
    fn an_absolute_ordinal_stages_the_ordinal_and_a_shifted_one_the_shift() {
        pretty_assertions::assert_eq!(RowOrdinal::Absolute(4).staged(), StagedOrdinal { ordinal: Some(4), shift: None });
        pretty_assertions::assert_eq!(RowOrdinal::Shifted(2).staged(), StagedOrdinal { ordinal: None, shift: Some(2) });
    }

    #[test]
    fn a_grain_is_keyed_by_its_attribute_key_and_its_dataset_key() {
        let level: AttributeName = "https://ex.org/level".parse().expect("a valid attribute name");
        let dataset: Identifier = "urn:ds:1".parse().expect("a valid dataset identifier");
        let keys = NameKeys::new(
            ResolvedNames::from_pairs([(level.clone(), AttributeNameKey::from(3))]),
            ResolvedNames::default(),
        );
        let grain = InstanceGrain {
            name: &level,
            dataset_id: Some(&dataset),
        };
        pretty_assertions::assert_eq!(
            KeyedGrain::of(grain, &keys).expect("the name resolves"),
            KeyedGrain {
                attribute_name_key: AttributeNameKey::from(3),
                dataset_key: DatasetKey::of(Some(&dataset)),
            }
        );
        assert!(matches!(KeyedGrain::of(grain, &NameKeys::default()), Err(FlattenError::UnresolvedAttribute(_))));
    }
}
