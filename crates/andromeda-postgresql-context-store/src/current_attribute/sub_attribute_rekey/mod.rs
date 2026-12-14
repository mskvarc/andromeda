//! Writing again the sub-attribute equality keys of the rows a migration
//! listed in `sub_attribute_rekeys`.
//!
//! An equality key is a hash only the broker computes, so a change to what a
//! sub-attribute value is keyed as is a migration that lists the rows it
//! affects, and a pass the broker runs when it opens the tenant, before it
//! serves it. The pass visits the live branch and every Snapshot branch, and
//! takes each branch's list in batches, each in a transaction of its own: the
//! listed rows are locked, their trees read, every structured value decoded
//! through the structured value codec and keyed as a write keys the value it
//! flattens, their keys written and the batch removed from the list. A row a write
//! replaced since the migration holds keys this code computed, and keying it
//! again gives the same keys; a listed row a write deleted is only removed
//! from the list. A pass cut short leaves the rest of the list to the next
//! open.

/// The grain of a listed row.
mod listed_grain;
/// The progress the pass reports.
mod progress;

use crate::{
    current_attribute::sub_attribute_rekey::{
        listed_grain::{GrainColumns, ListedGrain, grain_columns, grain_tuples},
        progress::{BranchProgress, report_progress},
    },
    error::ContextStoreError,
    lockstep_migration::survey::snapshot_branches_of,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    entity_type_name::EntityTypeName,
    identifier::IdentifierParseError,
    reference::NgsiLdReference,
};
use andromeda_persistence_failure::persistence_failure::PersistenceFailure;
use andromeda_postgresql_attribute_instance::{
    name_keys::{HeldKeys, KeyNames},
    stored_members::StoredInstanceError,
    sub_attribute::{SubAttributeElement, SubAttributeRecord},
    sub_attribute_keys::{SubAttributeKeyError, stored_tree_keys},
};
use andromeda_postgresql_branch::BranchSchema;
use andromeda_postgresql_name_dictionary::name_lookup::{NameLookup, NameLookupError};
use andromeda_postgresql_schema::{current::CurrentAttributes, sub_attribute_rekeys::SubAttributeRekeys};
use andromeda_postgresql_seaquery::{
    cast::cast,
    pg_array::nullable_array,
    pg_type::PostgresType,
    statement::Statement,
    unnest::{UnnestAliased, UnnestColumn, unnest_call},
};
use andromeda_postgresql_stored_values::entity_key::EntityKeyOutOfRange;
use sea_query::{DeleteStatement, Expr, ExprTrait, Iden, IntoIden, LockBehavior, LockType, Order, Query, SelectStatement, TableRef, UpdateStatement};
use sqlx::{PgConnection, PgPool};
use thiserror::Error;

/// The most listed rows one transaction re-keys.
const BATCH: u64 = 500;

/// How many batches the pass takes between two progress reports.
const BATCHES_PER_REPORT: usize = 20;

/// A listed row whose keys cannot be written again.
#[derive(Debug, Error)]
pub enum SubAttributeRekeyError {
    /// An element of the row's sub-attribute tree does not read back.
    #[error("a listed sub-attribute element does not read back: {0}")]
    Element(#[from] StoredInstanceError),
    /// The keys of the row's sub-attribute tree cannot be computed.
    #[error("the keys of a listed sub-attribute tree cannot be computed: {0}")]
    Keys(#[from] SubAttributeKeyError),
    /// The names of the attribute and `valueType` keys the tree holds cannot
    /// be read.
    #[error("the names a listed sub-attribute tree holds cannot be read: {0}")]
    Names(#[from] NameLookupError),
    /// A listed row's Entity key is outside the range the database assigns.
    #[error("a listed row's entity key does not read back: {0}")]
    EntityKey(#[from] EntityKeyOutOfRange),
    /// A listed row's `datasetId` grain key is no identifier.
    #[error("a listed row's datasetId does not read back: {0}")]
    DatasetId(#[from] IdentifierParseError),
}

impl SubAttributeRekeyError {
    /// How the failure is classed: a tree that does not read back or key is
    /// undecodable, and a dictionary read fails as the read does.
    #[must_use]
    pub fn failure_class(&self) -> PersistenceFailure {
        match self {
            SubAttributeRekeyError::Element(_)
            | SubAttributeRekeyError::Keys(_)
            | SubAttributeRekeyError::EntityKey(_)
            | SubAttributeRekeyError::DatasetId(_) => PersistenceFailure::Undecodable,
            SubAttributeRekeyError::Names(error) => error.failure_class(),
        }
    }
}

/// One listed row as it stands, locked.
#[derive(Debug, sqlx::FromRow)]
struct HeldTree {
    /// The row's grain.
    #[sqlx(flatten)]
    grain: GrainColumns,
    /// The row's sub-attribute tree, NULL when it holds none.
    sub_attributes: Option<Vec<SubAttributeRecord>>,
}

/// The `UNNEST` alias the written keys are expanded under.
#[derive(Iden, Clone, Copy)]
#[iden = "f"]
struct Rekeyed;

/// The dictionaries naming the keys a listed tree holds.
#[derive(Clone, Copy)]
pub struct TreeNames<'a> {
    /// Names the attribute keys of the elements.
    pub attribute_names: &'a dyn NameLookup<AttributeName>,
    /// Names the `valueType` keys of the elements.
    pub entity_type_names: &'a dyn NameLookup<EntityTypeName>,
}

/// Write again the equality keys of every row each branch lists, returning
/// how many listed rows were taken off the lists. `names` names the attribute
/// and `valueType` keys the trees hold.
///
/// Every [`BATCHES_PER_REPORT`] batches of a branch, and when a branch's list
/// is empty, the pass reports how many rows of that branch it has taken.
///
/// # Errors
///
/// Returns [`ContextStoreError::Database`] when a statement fails, and
/// [`ContextStoreError::SubAttributeRekey`] when a listed tree does not read
/// back or its keys cannot be computed.
pub async fn rekey_listed_sub_attributes(pool: &PgPool, names: TreeNames<'_>) -> Result<usize, ContextStoreError> {
    let snapshots = snapshot_branches_of(&mut *pool.acquire().await?).await?;
    let mut rekeyed = 0;
    for target in [ContextTarget::Live].into_iter().chain(snapshots.into_iter().map(ContextTarget::Snapshot)) {
        let branch = BranchSchema::of(&target);
        let mut taken_here = 0;
        for batch in 1.. {
            let mut transaction = pool.begin().await?;
            let taken = rekey_batch(&mut transaction, &branch, names).await?;
            transaction.commit().await?;
            taken_here += taken;
            if taken == 0 {
                if taken_here > 0 {
                    report_progress(&target, taken_here, BranchProgress::Done);
                }
                break;
            }
            if batch % BATCHES_PER_REPORT == 0 {
                report_progress(&target, taken_here, BranchProgress::Running);
            }
        }
        rekeyed += taken_here;
    }
    Ok(rekeyed)
}

/// Re-key one batch of the rows `branch` lists, in the caller's transaction,
/// returning how many listed rows it took off the list.
async fn rekey_batch(connection: &mut PgConnection, branch: &BranchSchema, names: TreeNames<'_>) -> Result<usize, ContextStoreError> {
    let listed = listed_statement(branch)
        .to_query_as::<GrainColumns>()
        .fetch_all(&mut *connection)
        .await?
        .into_iter()
        .map(ListedGrain::try_from)
        .collect::<Result<Vec<_>, _>>()?;
    if listed.is_empty() {
        return Ok(0);
    }
    let held: Vec<HeldTree> = held_trees_statement(branch, &listed).to_query_as().fetch_all(&mut *connection).await?;
    let trees = read_trees(held)?;
    let held = held_keys(&trees);
    let attribute_names = names
        .attribute_names
        .names_of_on(&mut *connection, &held.attributes)
        .await
        .map_err(SubAttributeRekeyError::from)?;
    let type_names = names
        .entity_type_names
        .names_of_on(&mut *connection, &held.types)
        .await
        .map_err(SubAttributeRekeyError::from)?;
    let names = KeyNames::from_pairs(attribute_names, type_names.into_iter().map(|(key, name)| (key, NgsiLdReference::from(&name))));
    let keyed = rekeyed(trees, &names)?;
    if !keyed.is_empty() {
        keys_update_statement(branch, keyed).to_query().execute(&mut *connection).await?;
    }
    listed_removal_statement(branch, &listed).to_query().execute(&mut *connection).await?;
    Ok(listed.len())
}

/// Each tree of `held` read back from its stored elements, beside its grain.
fn read_trees(held: Vec<HeldTree>) -> Result<Vec<(ListedGrain, Vec<SubAttributeElement>)>, SubAttributeRekeyError> {
    held.into_iter()
        .map(|tree| {
            let elements = tree
                .sub_attributes
                .unwrap_or_default()
                .into_iter()
                .map(SubAttributeElement::try_from)
                .collect::<Result<Vec<_>, _>>()?;
            Ok((ListedGrain::try_from(tree.grain)?, elements))
        })
        .collect()
}

/// The attribute and type keys the elements of `trees` hold, each once.
fn held_keys(trees: &[(ListedGrain, Vec<SubAttributeElement>)]) -> HeldKeys {
    let mut held = HeldKeys::default();
    for (_, elements) in trees {
        held.collect_elements(elements);
    }
    held.distinct()
}

/// The equality keys of each tree of `trees`, as the array literal
/// `sub_eq_keys` holds, `None` where the tree holds no keyed value; `names`
/// names the attribute and `valueType` keys the trees hold.
fn rekeyed(trees: Vec<(ListedGrain, Vec<SubAttributeElement>)>, names: &KeyNames) -> Result<Vec<(ListedGrain, Option<String>)>, SubAttributeRekeyError> {
    trees
        .into_iter()
        .map(|(grain, elements)| {
            let keys = stored_tree_keys(grain.attribute, &elements, names)?;
            Ok((grain, keys.map(|keys| keys.as_str().to_owned())))
        })
        .collect()
}

/// The first rows `branch` lists, in grain order, locked; a list row another
/// pass holds is left to it.
fn listed_statement(branch: &BranchSchema) -> SelectStatement {
    Query::select()
        .columns([
            SubAttributeRekeys::EntityKey,
            SubAttributeRekeys::AttributeNameKey,
            SubAttributeRekeys::DatasetKey,
        ])
        .from(branch.table(SubAttributeRekeys::Table))
        .order_by(SubAttributeRekeys::EntityKey, Order::Asc)
        .order_by(SubAttributeRekeys::AttributeNameKey, Order::Asc)
        .order_by(SubAttributeRekeys::DatasetKey, Order::Asc)
        .limit(BATCH)
        .lock_with_behavior(LockType::Update, LockBehavior::SkipLocked)
        .to_owned()
}

/// The sub-attribute trees of the listed rows that stand, locked in grain
/// order.
fn held_trees_statement(branch: &BranchSchema, listed: &[ListedGrain]) -> SelectStatement {
    let mut statement = Query::select();
    statement
        .columns(grain_columns())
        .column(CurrentAttributes::SubAttributes)
        .from(branch.table(CurrentAttributes::Table))
        .and_where(Expr::tuple(grain_columns().map(Expr::col)).in_tuples(grain_tuples(listed)));
    for column in grain_columns() {
        statement.order_by(column, Order::Asc);
    }
    statement.lock(LockType::Update).to_owned()
}

/// The columns the written keys are staged in.
fn rekeyed_columns() -> [UnnestColumn; 4] {
    [
        UnnestColumn::new(CurrentAttributes::EntityKey, PostgresType::BigintArray),
        UnnestColumn::new(CurrentAttributes::AttributeNameKey, PostgresType::IntegerArray),
        UnnestColumn::new(CurrentAttributes::DatasetKey, PostgresType::TextArray),
        UnnestColumn::new(CurrentAttributes::SubEqKeys, PostgresType::TextArray),
    ]
}

/// Write each row's keys of `keyed`, as array literals, NULL where its tree
/// holds no keyed value.
fn keys_update_statement(branch: &BranchSchema, keyed: Vec<(ListedGrain, Option<String>)>) -> UnnestAliased<UpdateStatement> {
    let columns = rekeyed_columns();
    let (grains, keys): (Vec<ListedGrain>, Vec<Option<String>>) = keyed.into_iter().unzip();
    let entity_keys: Vec<i64> = grains.iter().map(|grain| grain.entity.get()).collect();
    let attribute_name_keys: Vec<i32> = grains.iter().map(|grain| grain.attribute.get()).collect();
    let dataset_keys: Vec<String> = grains.iter().map(|grain| grain.dataset_key().as_str().to_owned()).collect();
    let source = unnest_call(columns.iter().zip([
        Expr::val(entity_keys),
        Expr::val(attribute_name_keys),
        Expr::val(dataset_keys),
        nullable_array(keys),
    ]));
    let mut statement = Query::update();
    statement
        .table(branch.table(CurrentAttributes::Table))
        .value(
            CurrentAttributes::SubEqKeys,
            cast(Expr::col((Rekeyed, CurrentAttributes::SubEqKeys)), PostgresType::BigintArray),
        )
        .from(TableRef::FunctionCall(source, Rekeyed.into_iden()));
    for column in grain_columns() {
        statement.and_where(Expr::col((CurrentAttributes::Table, column)).equals((Rekeyed, column)));
    }
    UnnestAliased::new(statement.take()).with_columns(Rekeyed, &columns)
}

/// Take the rows of `listed` off the list of `branch`.
fn listed_removal_statement(branch: &BranchSchema, listed: &[ListedGrain]) -> DeleteStatement {
    Query::delete()
        .from_table(branch.table(SubAttributeRekeys::Table))
        .and_where(
            Expr::tuple(
                [
                    SubAttributeRekeys::EntityKey,
                    SubAttributeRekeys::AttributeNameKey,
                    SubAttributeRekeys::DatasetKey,
                ]
                .map(Expr::col),
            )
            .in_tuples(grain_tuples(listed)),
        )
        .to_owned()
}

#[cfg(test)]
mod tests {
    use crate::current_attribute::sub_attribute_rekey::{
        HeldTree,
        held_trees_statement,
        keys_update_statement,
        listed_grain::{GrainColumns, ListedGrain},
        listed_removal_statement,
        listed_statement,
        read_trees,
        rekeyed,
    };
    use andromeda_context_space::{context_target::ContextTarget, snapshot_key::SnapshotKey, snapshot_target::SnapshotTarget};
    use andromeda_json_literal::raw_json::RawJson;
    use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
    use andromeda_postgresql_attribute_instance::{
        name_keys::KeyNames,
        stored_json::StoredJson,
        stored_members::InstanceMembers,
        stored_value::StoredValue,
        sub_attribute::{SubAttributeElement, SubAttributeRecord},
        sub_attribute_keys::stored_tree_keys,
    };
    use andromeda_postgresql_branch::BranchSchema;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::{
        attribute_kind::AttributeKind,
        attribute_name_key::AttributeNameKey,
        dataset_key::DatasetKey,
        entity_key::EntityKey,
    };
    use pretty_assertions::assert_eq;

    fn grain(entity_key: i64, dataset_key: &str) -> ListedGrain {
        ListedGrain {
            entity: EntityKey::try_from(entity_key).expect("a positive key"),
            attribute: AttributeNameKey::from(2),
            dataset_id: DatasetKey::stored(dataset_key).dataset_id().expect("a dataset key"),
        }
    }

    fn columns(entity_key: i64, dataset_key: &str) -> GrainColumns {
        GrainColumns {
            entity: entity_key,
            attribute: 2,
            dataset: dataset_key.to_owned(),
        }
    }

    fn snapshot_branch() -> BranchSchema {
        let key = SnapshotKey::try_from(7).expect("a positive key");
        BranchSchema::of(&ContextTarget::Snapshot(SnapshotTarget::published(
            key,
            "urn:ngsi-ld:Snapshot:rekeyed".parse().expect("a valid URI"),
        )))
    }

    /// A sub-attribute of the attribute keyed 2, named by the key 5, holding
    /// `json` as its stored structured value.
    fn element(json: &str) -> SubAttributeElement {
        SubAttributeElement {
            parent: 0,
            members: InstanceMembers {
                attribute_name_key: AttributeNameKey::from(5),
                dataset_id: None,
                attribute_kind: AttributeKind::Property,
                value: StoredValue::Object(StoredJson::new(RawJson::validated(json.to_owned()).expect("JSON"))),
                value_type_key: None,
                object_type_keys: Vec::new(),
                unit_code: None,
                observed_at: None,
                expires_at: None,
            },
            created_at: None,
            modified_at: None,
        }
    }

    #[test]
    fn the_list_is_read_in_grain_order_leaving_rows_another_pass_holds() {
        assert_statement_snapshot!(
            "sub-attribute-rekey-the-list-is-read-in-grain-order",
            listed_statement(&BranchSchema::of(&ContextTarget::Live))
        );
    }

    #[test]
    fn the_listed_rows_are_locked_and_rekeyed_and_taken_off_the_list_by_grain() {
        let live = BranchSchema::of(&ContextTarget::Live);
        let listed = [grain(11, ""), grain(12, "urn:ngsi-ld:Dataset:a")];
        assert_statement_snapshot!("sub-attribute-rekey-the-listed-trees-are-locked", held_trees_statement(&live, &listed));
        assert_statement_snapshot!(
            "sub-attribute-rekey-the-keys-are-written-by-grain",
            keys_update_statement(
                &live,
                vec![(grain(11, ""), Some("{-3,7}".to_owned())), (grain(12, "urn:ngsi-ld:Dataset:a"), None)]
            )
        );
        assert_statement_snapshot!("sub-attribute-rekey-the-batch-is-taken-off-the-list", listed_removal_statement(&live, &listed));
    }

    /// A Snapshot branch holds its own list and its own rows.
    #[test]
    fn a_snapshot_branch_rekeys_its_own_rows() {
        let branch = snapshot_branch();
        let listed = [grain(11, "")];
        assert_statement_snapshot!("sub-attribute-rekey-a-snapshot-branch-reads-its-own-list", listed_statement(&branch));
        assert_statement_snapshot!(
            "sub-attribute-rekey-a-snapshot-branch-locks-its-own-rows",
            held_trees_statement(&branch, &listed)
        );
        assert_statement_snapshot!(
            "sub-attribute-rekey-a-snapshot-branch-writes-its-own-keys",
            keys_update_statement(&branch, vec![(grain(11, ""), Some("{-3,7}".to_owned()))])
        );
        assert_statement_snapshot!(
            "sub-attribute-rekey-a-snapshot-branch-clears-its-own-list",
            listed_removal_statement(&branch, &listed)
        );
    }

    /// A tree read back from its stored elements is keyed as the write that
    /// stores those elements keys them: a JSON literal by the JSON it holds,
    /// and a row whose tree is gone has no key.
    #[test]
    fn a_stored_tree_is_keyed_as_a_write_keys_it() {
        let literal = || element(r#"{"@value":5,"@type":"@json"}"#);
        let reading = "https://example.org/reading".parse::<AttributeName>().expect("an attribute name");
        let names = KeyNames::from_pairs([(AttributeNameKey::from(5), reading)], []);
        let expected = stored_tree_keys(AttributeNameKey::from(2), &[literal()], &names)
            .expect("the keys compute")
            .map(|keys| keys.as_str().to_owned());
        assert!(expected.is_some(), "a JSON literal holding 5 has the key of the number 5");
        let held = vec![
            HeldTree {
                grain: columns(11, ""),
                sub_attributes: Some(vec![SubAttributeRecord::try_from(literal()).expect("the element encodes")]),
            },
            HeldTree {
                grain: columns(12, ""),
                sub_attributes: None,
            },
        ];
        let keyed = rekeyed(read_trees(held).expect("the trees read back"), &names).expect("the trees key");
        assert_eq!(keyed, vec![(grain(11, ""), expected), (grain(12, ""), None)]);
    }
}
