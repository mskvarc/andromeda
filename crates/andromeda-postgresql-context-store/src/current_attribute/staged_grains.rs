//! The grains an update moves or removes, and the Entities whose staged rows
//! are every row they keep, staged beside the rows it writes whole.
//!
//! A moved grain travels as its Entity's identifier, its attribute name key,
//! its `datasetId`, and the ordinal it moves to, absolute or as a shift of its
//! stored one, exactly one of the two set. The moved grains are expanded with
//! `UNNEST` under the alias `g`, in the common table expression `grains`; the
//! removed grains travel as key sets ([`StagedRemovals`]), and the Entities
//! whose rows are overwritten as one identifier array.

use crate::current_attribute::{
    placement::StagedOrdinal,
    row_edit::{EditReach, InstanceGrain, RowEdit},
    staged_removals::{RemovalArrays, RemovalSlots, StagedRemovals},
    staging::PlacementColumn,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_postgresql_attribute_instance::{flatten::FlattenError, name_keys::NameKeys};
use andromeda_postgresql_schema::current::{CurrentAttributes, Entities};
use andromeda_postgresql_seaquery::{
    pg_type::PostgresType,
    statement_arguments::StatementArguments,
    statement_slot::Slot,
    unnest::{UnnestAliased, UnnestColumn, unnest_call},
};
use andromeda_postgresql_stored_values::dataset_key::DatasetKey;
use sea_query::{CommonTableExpression, Expr, Iden, Query, SimpleExpr};

/// The grain staging alias, `g`.
///
/// Spelled nowhere else in a statement, so the single `AS "g"` its table
/// source emits is the one [`with_grains_alias`] names the columns of.
#[derive(Iden, Clone, Copy)]
#[iden = "g"]
struct Staged;

/// The common table expression, `grains`, an update reads the grains it moves
/// from.
#[derive(Iden, Clone, Copy)]
#[iden = "grains"]
pub(crate) struct Grains;

/// The grain staging columns,
/// `AS g(id, attribute_name_key, dataset_key, ordinal, shift)`.
fn staged_columns() -> [UnnestColumn; 5] {
    [
        UnnestColumn::new(Entities::Id, PostgresType::TextArray),
        UnnestColumn::new(CurrentAttributes::AttributeNameKey, PostgresType::IntegerArray),
        UnnestColumn::new(CurrentAttributes::DatasetKey, PostgresType::TextArray),
        UnnestColumn::new(CurrentAttributes::Ordinal, PostgresType::IntegerArray),
        UnnestColumn::new(PlacementColumn::Shift, PostgresType::IntegerArray),
    ]
}

/// The slots an update's grains are supplied in.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct GrainSlots {
    /// One slot of the moved grains per grain staging column, in
    /// [`staged_columns`] order.
    moved: [Slot; 5],
    /// The removed grains.
    removed: RemovalSlots,
    /// The identifiers of the Entities whose rows are overwritten.
    overwritten: Slot,
}

impl GrainSlots {
    /// The arrays the slots stand for, as the expressions standing for them
    /// in the statement.
    pub(crate) fn arrays(&self) -> GrainArrays {
        GrainArrays {
            moved: self.moved.map(Slot::expr),
            removed: self.removed.arrays(),
            overwritten: self.overwritten.expr(),
        }
    }
}

/// The arrays an update's grains stage, as the expressions standing for them
/// in the statement.
pub(crate) struct GrainArrays {
    /// One array of the moved grains per grain staging column, in
    /// [`staged_columns`] order.
    pub(crate) moved: [SimpleExpr; 5],
    /// The removed grains, one key set per Entity and attribute.
    pub(crate) removed: RemovalArrays,
    /// The identifiers of the Entities whose rows are overwritten.
    pub(crate) overwritten: SimpleExpr,
}

/// The `grains` CTE over the five moved grain `arrays`:
/// `grains AS (SELECT g.id, g.attribute_name_key, g.dataset_key, g.ordinal, g.shift FROM UNNEST(…) AS g(…))`.
///
/// The statement it joins must be passed through [`with_grains_alias`] to name
/// the source's columns.
pub(crate) fn grains_cte(arrays: [SimpleExpr; 5]) -> CommonTableExpression {
    let columns = staged_columns();
    let source = unnest_call(columns.iter().zip(arrays));
    let select = Query::select()
        .expr_as(Expr::col((Staged, Entities::Id)), Entities::Id)
        .expr_as(Expr::col((Staged, CurrentAttributes::AttributeNameKey)), CurrentAttributes::AttributeNameKey)
        .expr_as(Expr::col((Staged, CurrentAttributes::DatasetKey)), CurrentAttributes::DatasetKey)
        .expr_as(Expr::col((Staged, CurrentAttributes::Ordinal)), CurrentAttributes::Ordinal)
        .expr_as(Expr::col((Staged, PlacementColumn::Shift)), PlacementColumn::Shift)
        .from_function(source, Staged)
        .take();
    CommonTableExpression::new().table_name(Grains).query(select).to_owned()
}

/// `statement`, the grain staging's source named `g(id, …)` after its columns.
pub(crate) fn with_grains_alias<S>(statement: UnnestAliased<S>) -> UnnestAliased<S> {
    statement.with_columns(Staged, &staged_columns())
}

/// The grains of many Entities' edits: the moved ones one vector per staged
/// column, the removed ones as key sets, and the Entities whose staged rows
/// are every row they keep.
#[derive(Debug, Default)]
pub struct StagedGrains<'a> {
    /// The identifier of the Entity each moved grain belongs to.
    entity_ids: Vec<&'a str>,
    /// The `attribute_name_key` of each moved grain.
    attribute_name_keys: Vec<i32>,
    /// The `dataset_key` of each moved grain.
    dataset_keys: Vec<&'a str>,
    /// The absolute ordinal each moved grain takes, NULL for a shifted one.
    ordinals: Vec<Option<i32>>,
    /// The shift of each moved grain's stored ordinal, NULL for an absolute
    /// one.
    shifts: Vec<Option<i32>>,
    /// The removed grains.
    removed: StagedRemovals<'a>,
    /// The Entities whose staged rows are every row they keep.
    overwritten: Vec<&'a str>,
}

impl<'a> StagedGrains<'a> {
    /// Stage the grains `edit` moves or removes of the Entity `entity`.
    ///
    /// # Errors
    ///
    /// Returns [`FlattenError::UnresolvedAttribute`] when a grain's attribute
    /// name has no key in `keys`, and [`FlattenError::TooManyInstances`] when
    /// the removed grains pass what their bounds count.
    pub fn push(&mut self, entity: &'a Identifier, edit: &RowEdit<'a>, keys: &NameKeys) -> Result<(), FlattenError> {
        match edit.reach {
            EditReach::EveryRow => self.overwritten.push(entity.as_str()),
            EditReach::NamedRows => {}
        }
        for moved in &edit.moved {
            let InstanceGrain { name, dataset_id } = moved.grain;
            let key = keys.attribute(name).ok_or_else(|| FlattenError::UnresolvedAttribute(name.clone()))?;
            let StagedOrdinal { ordinal, shift } = moved.ordinal.staged();
            self.entity_ids.push(entity.as_str());
            self.attribute_name_keys.push(key.get());
            self.dataset_keys.push(DatasetKey::of(dataset_id).as_str());
            self.ordinals.push(ordinal);
            self.shifts.push(shift);
        }
        self.removed.push(entity, &edit.removed, keys)
    }

    /// The number of grains staged, moved and removed.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.entity_ids.len() + self.removed.len()
    }

    /// Whether no grain is staged.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.entity_ids.is_empty() && self.removed.is_empty()
    }

    /// Supply the grain columns, the removal key sets and the overwritten
    /// Entities to a run, returning their slots.
    pub(crate) fn into_slots(self, arguments: &mut StatementArguments<'a>) -> GrainSlots {
        GrainSlots {
            moved: [
                arguments.value(self.entity_ids),
                arguments.value(self.attribute_name_keys),
                arguments.value(self.dataset_keys),
                arguments.value(self.ordinals),
                arguments.value(self.shifts),
            ],
            removed: self.removed.into_slots(arguments),
            overwritten: arguments.value(self.overwritten),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::current_attribute::{
        placement::RowOrdinal,
        row_edit::{EditReach, InstanceGrain, MovedInstance, RowEdit},
        staged_grains::{GrainArrays, StagedGrains, grains_cte, with_grains_alias},
    };
    use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
    use andromeda_postgresql_attribute_instance::name_keys::NameKeys;
    use andromeda_postgresql_seaquery::{
        assert_statement_snapshot,
        externally_bound::ExternallyBound,
        statement_arguments::StatementArguments,
        statement_snapshot::SnapshotStatement,
        unnest::UnnestAliased,
    };
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, resolved_names::ResolvedNames};
    use sea_query::{Query, WithClause};

    fn name(raw: &str) -> AttributeName {
        raw.parse().expect("a valid attribute name")
    }

    fn entity() -> Identifier {
        "urn:ngsi-ld:Building:1".parse().expect("a valid identifier")
    }

    /// A moved grain carries the ordinal it moves to, absolute or as a shift
    /// of its stored one, and a removed one is staged among the key sets, not
    /// beside it; an edit that names its rows overwrites nothing.
    #[test]
    fn a_moved_grain_carries_its_ordinal() {
        let (level, pressure) = (name("https://ex.org/level"), name("https://ex.org/pressure"));
        let first: Identifier = "urn:ds:1".parse().expect("a valid dataset identifier");
        let keys = NameKeys::new(
            ResolvedNames::from_pairs([(level.clone(), AttributeNameKey::from(3)), (pressure.clone(), AttributeNameKey::from(4))]),
            ResolvedNames::default(),
        );
        let edit = RowEdit {
            reach: EditReach::NamedRows,
            written: Vec::new(),
            moved: vec![
                MovedInstance {
                    grain: InstanceGrain {
                        name: &level,
                        dataset_id: None,
                    },
                    ordinal: RowOrdinal::Absolute(2),
                },
                MovedInstance {
                    grain: InstanceGrain {
                        name: &pressure,
                        dataset_id: None,
                    },
                    ordinal: RowOrdinal::Shifted(1),
                },
            ],
            removed: vec![InstanceGrain {
                name: &level,
                dataset_id: Some(&first),
            }],
        };
        let id = entity();
        let mut grains = StagedGrains::default();
        grains.push(&id, &edit, &keys).expect("every grain resolves");
        pretty_assertions::assert_eq!(grains.attribute_name_keys, vec![3, 4]);
        pretty_assertions::assert_eq!(grains.dataset_keys, vec!["", ""]);
        pretty_assertions::assert_eq!(grains.ordinals, vec![Some(2), None]);
        pretty_assertions::assert_eq!(grains.shifts, vec![None, Some(1)]);
        pretty_assertions::assert_eq!(grains.removed.len(), 1);
        pretty_assertions::assert_eq!(grains.len(), 3);
        pretty_assertions::assert_eq!(grains.overwritten, Vec::<&str>::new());
    }

    /// An edit of every row stages no grain and names its Entity as
    /// overwritten.
    #[test]
    fn an_edit_of_every_row_names_its_entity_as_overwritten() {
        let edit = RowEdit {
            reach: EditReach::EveryRow,
            written: Vec::new(),
            moved: Vec::new(),
            removed: Vec::new(),
        };
        let id = entity();
        let mut grains = StagedGrains::default();
        grains.push(&id, &edit, &NameKeys::default()).expect("no grain to resolve");
        assert!(grains.is_empty());
        pretty_assertions::assert_eq!(grains.overwritten, vec!["urn:ngsi-ld:Building:1"]);
    }

    /// A moved grain whose name the dictionary did not resolve cannot be
    /// staged.
    #[test]
    fn a_moved_grain_without_a_key_is_refused() {
        let level = name("https://ex.org/level");
        let edit = RowEdit {
            reach: EditReach::NamedRows,
            written: Vec::new(),
            moved: vec![MovedInstance {
                grain: InstanceGrain {
                    name: &level,
                    dataset_id: None,
                },
                ordinal: RowOrdinal::Absolute(0),
            }],
            removed: Vec::new(),
        };
        let id = entity();
        assert!(StagedGrains::default().push(&id, &edit, &NameKeys::default()).is_err());
    }

    #[test]
    fn the_grain_staging_names_one_column_per_array() {
        let mut arguments = StatementArguments::default();
        let GrainArrays { moved, .. } = StagedGrains::default().into_slots(&mut arguments).arrays();
        let mut with_clause = WithClause::new();
        with_clause.cte(grains_cte(moved));
        assert_statement_snapshot!(
            "staged-grains-the-grain-staging-names-one-column-per-array",
            ExternallyBound::new(with_grains_alias(UnnestAliased::new(with_clause.query(Query::select().take()))), arguments)
        );
    }

    /// The overwritten Entities travel beside the grains as one text array.
    #[test]
    fn the_overwritten_entities_travel_as_one_text_array() {
        let edit = RowEdit {
            reach: EditReach::EveryRow,
            written: Vec::new(),
            moved: Vec::new(),
            removed: Vec::new(),
        };
        let id = entity();
        let mut grains = StagedGrains::default();
        grains.push(&id, &edit, &NameKeys::default()).expect("no grain to resolve");
        let mut arguments = StatementArguments::default();
        let overwritten = grains.into_slots(&mut arguments).arrays().overwritten;
        let (sql, values) = ExternallyBound::new(Query::select().expr(overwritten).take(), arguments).snapshot_parts();
        pretty_assertions::assert_eq!(sql, "SELECT $1");
        pretty_assertions::assert_eq!(values, vec![Some(sea_query::Value::from(vec!["urn:ngsi-ld:Building:1".to_owned()]))]);
    }
}
