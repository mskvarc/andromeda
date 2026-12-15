//! The grains an update removes, staged as one key set per Entity and
//! attribute.
//!
//! A group is one (Entity, attribute) whose edit removes instances: the
//! Entity's identifier, the attribute name key, and the 1-based bounds
//! `first_key` and `last_key` of the group's dataset keys inside one flat
//! `text[]` every group shares. The groups are expanded with `UNNEST` under
//! the alias `k`, and the deletion reads a group's keys as the slice of the
//! flat array its bounds give, so the removals bind as five values however
//! many grains they hold.
//!
//! Within a group the dataset keys are sorted bytewise, the order of
//! `dataset_key`'s `collate "C"`: `str` ordering on UTF-8 bytes is that order
//! under the UTF-8 server encoding. PostgreSQL sorts the slice before it walks
//! the index across it, so any order deletes the same rows; sorted keys cost
//! that sort one pass.

use crate::current_attribute::row_edit::InstanceGrain;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_postgresql_attribute_instance::{flatten::FlattenError, name_keys::NameKeys};
use andromeda_postgresql_schema::current::{CurrentAttributes, Entities};
use andromeda_postgresql_seaquery::{
    pg_type::PostgresType,
    statement_arguments::StatementArguments,
    statement_slot::Slot,
    unnest::{UnnestAliased, UnnestColumn, unnest_call},
};
use andromeda_postgresql_stored_values::dataset_key::DatasetKey;
use sea_query::{DynIden, Expr, ExprTrait, Iden, IntoIden, JoinType, Query, SelectStatement, SimpleExpr, TableRef};

/// The removal group staging alias, `k`.
///
/// Spelled nowhere else in a statement, so the single `AS "k"` its table
/// source emits is the one [`with_removals_alias`] names the columns of.
#[derive(Iden, Clone, Copy)]
#[iden = "k"]
struct Grouped;

/// A bound of a removal group's dataset keys in the flat key array.
#[derive(Iden, Clone, Copy)]
pub(crate) enum KeyBound {
    /// `first_key`, the 1-based position of the group's first dataset key.
    FirstKey,
    /// `last_key`, the 1-based position of the group's last dataset key.
    LastKey,
}

/// The removal group staging columns,
/// `AS k(id, attribute_name_key, first_key, last_key)`.
fn staged_columns() -> [UnnestColumn; 4] {
    [
        UnnestColumn::new(Entities::Id, PostgresType::TextArray),
        UnnestColumn::new(CurrentAttributes::AttributeNameKey, PostgresType::IntegerArray),
        UnnestColumn::new(KeyBound::FirstKey, PostgresType::IntegerArray),
        UnnestColumn::new(KeyBound::LastKey, PostgresType::IntegerArray),
    ]
}

/// The slots an update's removals are supplied in.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct RemovalSlots {
    /// One slot per group staging column, in [`staged_columns`] order.
    groups: [Slot; 4],
    /// The dataset keys of every group.
    keys: Slot,
}

impl RemovalSlots {
    /// The arrays the slots stand for, as the expressions standing for them
    /// in the statement.
    pub(crate) fn arrays(&self) -> RemovalArrays {
        RemovalArrays {
            groups: self.groups.map(Slot::expr),
            keys: self.keys.expr(),
        }
    }
}

/// The arrays an update's removals stage, as the expressions standing for
/// them in the statement.
pub(crate) struct RemovalArrays {
    /// One array per group staging column, in [`staged_columns`] order.
    pub(crate) groups: [SimpleExpr; 4],
    /// The dataset keys of every group, each group's between its bounds.
    pub(crate) keys: SimpleExpr,
}

/// The removal groups of every Entity `anchor` holds, each beside its
/// Entity's key:
/// `SELECT anchor.entity_key, k.attribute_name_key, k.first_key, k.last_key
/// FROM anchor JOIN UNNEST(<groups>) AS k ON k.id = anchor.id`.
///
/// The statement it stands in must be passed through [`with_removals_alias`]
/// to name the source's columns.
pub(crate) fn removal_groups(anchor: &DynIden, groups: [SimpleExpr; 4]) -> SelectStatement {
    let columns = staged_columns();
    let source = TableRef::FunctionCall(unnest_call(columns.iter().zip(groups)), Grouped.into_iden());
    Query::select()
        .expr(Expr::col((anchor.clone(), Entities::EntityKey)))
        .expr(Expr::col((Grouped, CurrentAttributes::AttributeNameKey)))
        .expr(Expr::col((Grouped, KeyBound::FirstKey)))
        .expr(Expr::col((Grouped, KeyBound::LastKey)))
        .from(anchor.clone())
        .join(
            JoinType::Join,
            source,
            Expr::col((Grouped, Entities::Id)).equals((anchor.clone(), Entities::Id)),
        )
        .take()
}

/// `statement`, the removal group staging's source named `k(id, …)` after its
/// columns.
pub(crate) fn with_removals_alias<S>(statement: UnnestAliased<S>) -> UnnestAliased<S> {
    statement.with_columns(Grouped, &staged_columns())
}

/// The removal groups of many Entities' edits, one vector per staged column,
/// and the flat array of their dataset keys.
#[derive(Debug, Default)]
pub struct StagedRemovals<'a> {
    /// The identifier of the Entity each group belongs to.
    entity_ids: Vec<&'a str>,
    /// The `attribute_name_key` of each group.
    attribute_name_keys: Vec<i32>,
    /// The 1-based position of each group's first key in `dataset_keys`.
    first_keys: Vec<i32>,
    /// The 1-based position of each group's last key in `dataset_keys`.
    last_keys: Vec<i32>,
    /// The `dataset_key` of every removed grain, group after group, each
    /// group's sorted bytewise.
    dataset_keys: Vec<&'a str>,
}

impl<'a> StagedRemovals<'a> {
    /// Stage the grains `removed` of the Entity `entity`, one group per
    /// attribute.
    ///
    /// # Errors
    ///
    /// Returns [`FlattenError::UnresolvedAttribute`] when a grain's attribute
    /// name has no key in `keys`, and [`FlattenError::TooManyInstances`] when
    /// a bound passes what an `integer` holds.
    pub fn push(&mut self, entity: &'a Identifier, removed: &[InstanceGrain<'a>], keys: &NameKeys) -> Result<(), FlattenError> {
        let mut grains = removed
            .iter()
            .map(|grain| {
                let key = keys
                    .attribute(grain.name)
                    .ok_or_else(|| FlattenError::UnresolvedAttribute(grain.name.clone()))?;
                Ok((key.get(), DatasetKey::of(grain.dataset_id).as_str(), grain.name))
            })
            .collect::<Result<Vec<_>, FlattenError>>()?;
        grains.sort_unstable_by_key(|&(attribute, dataset, _)| (attribute, dataset));
        for group in grains.chunk_by(|(left, ..), (right, ..)| left == right) {
            let [(attribute, _, name), ..] = group else {
                continue;
            };
            let first = key_position(self.dataset_keys.len() + 1, name)?;
            self.dataset_keys.extend(group.iter().map(|&(_, dataset, _)| dataset));
            let last = key_position(self.dataset_keys.len(), name)?;
            self.entity_ids.push(entity.as_str());
            self.attribute_name_keys.push(*attribute);
            self.first_keys.push(first);
            self.last_keys.push(last);
        }
        Ok(())
    }

    /// The number of grains staged.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.dataset_keys.len()
    }

    /// Whether no grain is staged.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.dataset_keys.is_empty()
    }

    /// Supply the group columns and the key array to a run, returning their
    /// slots.
    pub(crate) fn into_slots(self, arguments: &mut StatementArguments<'a>) -> RemovalSlots {
        RemovalSlots {
            groups: [
                arguments.value(self.entity_ids),
                arguments.value(self.attribute_name_keys),
                arguments.value(self.first_keys),
                arguments.value(self.last_keys),
            ],
            keys: arguments.value(self.dataset_keys),
        }
    }
}

/// The 1-based `position` of a key in the flat key array, as the `integer` a
/// bound is staged as.
fn key_position(position: usize, name: &AttributeName) -> Result<i32, FlattenError> {
    i32::try_from(position).map_err(|_| FlattenError::TooManyInstances(name.clone()))
}

#[cfg(test)]
mod tests {
    use crate::{
        current_attribute::{
            row_edit::InstanceGrain,
            staged_removals::{RemovalArrays, StagedRemovals, removal_groups, with_removals_alias},
        },
        statement_text::text_of,
    };
    use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
    use andromeda_postgresql_attribute_instance::name_keys::NameKeys;
    use andromeda_postgresql_seaquery::{statement_arguments::StatementArguments, unnest::UnnestAliased};
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, resolved_names::ResolvedNames};
    use sea_query::{Alias, IntoIden};

    fn name(raw: &str) -> AttributeName {
        raw.parse().expect("a valid attribute name")
    }

    fn identifier(raw: &str) -> Identifier {
        raw.parse().expect("a valid identifier")
    }

    /// The keys of `level` (3) and `pressure` (4).
    fn keys(level: &AttributeName, pressure: &AttributeName) -> NameKeys {
        NameKeys::new(
            ResolvedNames::from_pairs([(level.clone(), AttributeNameKey::from(3)), (pressure.clone(), AttributeNameKey::from(4))]),
            ResolvedNames::default(),
        )
    }

    fn grain<'a>(name: &'a AttributeName, dataset_id: Option<&'a Identifier>) -> InstanceGrain<'a> {
        InstanceGrain { name, dataset_id }
    }

    #[test]
    fn removed_grains_form_one_group_per_entity_and_attribute() {
        let (level, pressure) = (name("https://ex.org/level"), name("https://ex.org/pressure"));
        let (first, second) = (identifier("urn:ds:1"), identifier("urn:ds:2"));
        let entity = identifier("urn:ngsi-ld:Building:1");
        let mut removals = StagedRemovals::default();
        removals
            .push(
                &entity,
                &[grain(&level, Some(&second)), grain(&level, Some(&first)), grain(&pressure, None)],
                &keys(&level, &pressure),
            )
            .expect("every grain resolves");
        pretty_assertions::assert_eq!(removals.entity_ids, vec!["urn:ngsi-ld:Building:1"; 2]);
        pretty_assertions::assert_eq!(removals.attribute_name_keys, vec![3, 4]);
        pretty_assertions::assert_eq!(removals.first_keys, vec![1, 3]);
        pretty_assertions::assert_eq!(removals.last_keys, vec![2, 3]);
        pretty_assertions::assert_eq!(removals.dataset_keys, vec!["urn:ds:1", "urn:ds:2", ""]);
    }

    /// `dataset_key` is `collate "C"`: upper case sorts before lower case and
    /// a multi-byte character after every ASCII one.
    #[test]
    fn a_groups_keys_are_sorted_bytewise() {
        let (level, pressure) = (name("https://ex.org/level"), name("https://ex.org/pressure"));
        let datasets = ["urn:ds:b", "urn:ds:B", "urn:ds:é", "urn:ds:z"].map(identifier);
        let entity = identifier("urn:ngsi-ld:Building:1");
        let removed = datasets.iter().map(|dataset| grain(&level, Some(dataset))).collect::<Vec<_>>();
        let mut removals = StagedRemovals::default();
        removals.push(&entity, &removed, &keys(&level, &pressure)).expect("every grain resolves");
        pretty_assertions::assert_eq!(removals.dataset_keys, vec!["urn:ds:B", "urn:ds:b", "urn:ds:z", "urn:ds:é"]);
        pretty_assertions::assert_eq!((removals.first_keys, removals.last_keys), (vec![1], vec![4]));
    }

    #[test]
    fn two_entities_removing_grains_of_one_attribute_get_a_group_each() {
        let (level, pressure) = (name("https://ex.org/level"), name("https://ex.org/pressure"));
        let (first, second) = (identifier("urn:ds:1"), identifier("urn:ds:2"));
        let (one, two) = (identifier("urn:ngsi-ld:Building:1"), identifier("urn:ngsi-ld:Building:2"));
        let names = keys(&level, &pressure);
        let mut removals = StagedRemovals::default();
        removals
            .push(&one, &[grain(&level, Some(&first)), grain(&level, Some(&second))], &names)
            .expect("every grain resolves");
        removals.push(&two, &[grain(&level, Some(&first))], &names).expect("every grain resolves");
        pretty_assertions::assert_eq!(removals.entity_ids, vec!["urn:ngsi-ld:Building:1", "urn:ngsi-ld:Building:2"]);
        pretty_assertions::assert_eq!(removals.attribute_name_keys, vec![3, 3]);
        pretty_assertions::assert_eq!(removals.first_keys, vec![1, 3]);
        pretty_assertions::assert_eq!(removals.last_keys, vec![2, 3]);
        pretty_assertions::assert_eq!(removals.dataset_keys, vec!["urn:ds:1", "urn:ds:2", "urn:ds:1"]);
    }

    #[test]
    fn an_edit_removing_nothing_stages_no_group() {
        let entity = identifier("urn:ngsi-ld:Building:1");
        let mut removals = StagedRemovals::default();
        removals.push(&entity, &[], &NameKeys::default()).expect("no grain to resolve");
        assert!(removals.is_empty());
        pretty_assertions::assert_eq!(
            (
                removals.entity_ids,
                removals.attribute_name_keys,
                removals.first_keys,
                removals.last_keys,
                removals.dataset_keys
            ),
            (Vec::<&str>::new(), Vec::<i32>::new(), Vec::<i32>::new(), Vec::<i32>::new(), Vec::<&str>::new())
        );
    }

    /// A grain whose name the dictionary did not resolve cannot be staged.
    #[test]
    fn a_removed_grain_without_a_key_is_refused() {
        let level = name("https://ex.org/level");
        let entity = identifier("urn:ngsi-ld:Building:1");
        assert!(StagedRemovals::default().push(&entity, &[grain(&level, None)], &NameKeys::default()).is_err());
    }

    #[test]
    fn the_group_staging_names_one_column_per_array() {
        let RemovalArrays { groups, .. } = StagedRemovals::default().into_slots(&mut StatementArguments::default()).arrays();
        let select = removal_groups(&Alias::new("ents").into_iden(), groups);
        let sql = text_of(&with_removals_alias(UnnestAliased::new(select)));
        assert!(
            sql.contains(r#"JOIN UNNEST($1::text[], $2::integer[], $3::integer[], $4::integer[]) AS k(id, attribute_name_key, first_key, last_key) ON "k"."id" = "ents"."id""#),
            "{sql}"
        );
    }
}
