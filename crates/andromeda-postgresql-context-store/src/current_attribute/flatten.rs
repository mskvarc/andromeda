//! Flattening an Entity's attributes into `current_attributes` rows.
//!
//! Each top-level attribute instance is one row, numbered by its written
//! position among the Entity's instances, holding its members and its
//! sub-attribute tree as elements. The state must be the one a write commits
//! (its values in their committed spelling, its top-level instances stamped),
//! since storage keeps nothing else. A row a write stages carries the equality
//! keys of its tree beside the elements, derived from each value as it is
//! flattened.

use crate::current_attribute::row::{CurrentAttributeRow, RowSystemTimes, WrittenTree};
use andromeda_ngsi_ld_entity::{attributes::Attributes, instance::Instance};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_postgresql_attribute_instance::{
    flatten::{FlattenError, members, push_elements},
    name_keys::NameKeys,
    sub_attribute_keys::TreeKeys,
};

/// The rows of an Entity with `attributes`, in written order, each tree held
/// as its elements alone.
///
/// # Errors
///
/// Returns [`FlattenError`] when a name has no key in `keys`, or when the
/// attributes are not the ones a write commits.
pub fn flatten(attributes: &Attributes, keys: &NameKeys) -> Result<Vec<CurrentAttributeRow<RowSystemTimes>>, FlattenError> {
    let mut rows = Vec::with_capacity(attributes.len());
    for (name, instances) in attributes.iter() {
        for (dataset_id, instance) in instances.iter() {
            let ordinal = ordinal(name, rows.len())?;
            let mut elements = Vec::new();
            push_elements(instance.sub_attributes(), 0, keys, &mut elements, &mut |_| Ok(()))?;
            rows.push(row(name, dataset_id, instance, ordinal, keys, elements)?);
        }
    }
    Ok(rows)
}

/// The row a write stages for the top-level instance of `name` with
/// `dataset_id`, placed at `ordinal`, its tree keyed from the values it
/// flattens.
///
/// # Errors
///
/// Returns [`FlattenError`] when a name has no key in `keys`, when the
/// instance is not one a write commits, or when the keys of its tree cannot be
/// computed.
pub(crate) fn flatten_instance<O>(
    name: &AttributeName,
    dataset_id: Option<&Identifier>,
    instance: &Instance,
    ordinal: O,
    keys: &NameKeys,
) -> Result<CurrentAttributeRow<RowSystemTimes, O, WrittenTree>, FlattenError> {
    // clone: the error outlives the borrowed attribute name it reports.
    let attribute = keys.attribute(name).ok_or_else(|| FlattenError::UnresolvedAttribute(name.clone()))?;
    let mut elements = Vec::new();
    let mut tree = TreeKeys::of(attribute);
    push_elements(instance.sub_attributes(), 0, keys, &mut elements, &mut |written| {
        tree.push_written(written).map_err(FlattenError::from)
    })?;
    let tree = WrittenTree {
        elements,
        keys: tree.into_literal(),
    };
    row(name, dataset_id, instance, ordinal, keys, tree)
}

/// The row of the top-level instance of `name` with `dataset_id`, placed at
/// `ordinal`, holding `sub_attributes`.
///
/// # Errors
///
/// Returns [`FlattenError`] when a name has no key in `keys`, or when the
/// instance is not one a write commits.
fn row<O, S>(
    name: &AttributeName,
    dataset_id: Option<&Identifier>,
    instance: &Instance,
    ordinal: O,
    keys: &NameKeys,
    sub_attributes: S,
) -> Result<CurrentAttributeRow<RowSystemTimes, O, S>, FlattenError> {
    let (Some(created_at), Some(modified_at)) = (instance.created_at(), instance.modified_at()) else {
        return Err(FlattenError::Unstamped(name.clone()));
    };
    Ok(CurrentAttributeRow {
        ordinal,
        members: members(name, dataset_id, instance, keys)?,
        system_times: RowSystemTimes {
            created_at: created_at.get(),
            modified_at: modified_at.get(),
        },
        sub_attributes,
    })
}

/// The row ordinal of the instance of `name` at the written `position`.
///
/// # Errors
///
/// Returns [`FlattenError::TooManyInstances`] past the range an ordinal counts.
pub(crate) fn ordinal(name: &AttributeName, position: usize) -> Result<i32, FlattenError> {
    i32::try_from(position).map_err(|_| FlattenError::TooManyInstances(name.clone()))
}
