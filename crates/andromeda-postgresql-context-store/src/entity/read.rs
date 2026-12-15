//! The statements that read Entities' current state by identifier.
//!
//! An Entity is its head (its `entities` and `entity_search` rows) and its
//! `current_attributes` rows. A read by identifier takes them in one
//! statement: the rows are left-joined to the head, so an Entity without
//! attributes, or without one the read selects, still reads back, and nothing
//! is sorted, since assembly orders the rows by ordinal. A retrieval narrowed
//! by `attrs` or a clause 4.21 projection reads the rows of the Attributes it
//! can return and no other. The version a read-modify-write states its
//! precondition against is the head's key and write count. A retrieval whose
//! response no reader takes the instances' own system times from reads the
//! rows without them; every other read takes them.
//!
//! A read by identifier is a read request's (a retrieval, or the Entities a
//! query page reads by identifier) or a write's (the state a mutation starts
//! from), and runs on the [`PoolLane`] its caller names.

use crate::{
    current_attribute::read::{RowSelection, RowStatement, Rows, SuppliedSelection},
    entity::{
        entity_types::Search,
        mapper::stored_uri,
        repo::EntityRepository,
        stored_entities::{GatheredEntities, VersionedEntity},
        unreadable_entity::every_entity,
    },
    error::ContextStoreError,
    result_columns::ContractReader,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity::{entity_snapshot::EntitySnapshot, port::retrieved_entity::RetrievedEntity};
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::notification::SysAttrsSnapshot;
use andromeda_ngsi_ld_query::projection::{instance_system_times::InstanceSystemTimes, returned_attributes::ReturnedAttributes};
use andromeda_postgresql_branch::table_of;
use andromeda_postgresql_context_query::entity_head::select_head;
use andromeda_postgresql_pool::pool_share::PoolLane;
use andromeda_postgresql_schema::current::{CurrentAttributes, E, Entities, EntitySearch};
use andromeda_postgresql_seaquery::{
    pg_array::is_any_of,
    statement::Statement,
    statement_arguments::StatementArguments,
    statement_shapes::{ShapedStatement, StatementShapes},
    supplied_membership::{SuppliedMembership, is_member_of},
};
use andromeda_postgresql_stored_form::entity_sides::holds_current_state;
use sea_query::{Expr, ExprTrait, JoinType, Query, SelectStatement, SimpleExpr};
use sqlx::{Row, postgres::PgRow};
use std::{collections::HashMap, sync::Arc};

impl EntityRepository {
    /// Retrieve an entity's stored state by identifier.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when the read or a name lookup fails, or
    /// when the stored rows no longer read back as an entity state.
    pub async fn get(&self, target: &ContextTarget, id: &Identifier) -> Result<Option<EntityState>, ContextStoreError> {
        Ok(self
            .get_with_sys_attrs(PoolLane::Whole, target, id, &ReturnedAttributes::Every, InstanceSystemTimes::Needed)
            .await?
            .map(|retrieved| Arc::unwrap_or_clone(retrieved.state)))
    }

    /// Fetch the stored states of several entities, each with its clause 4.8
    /// system attributes, in one statement on `lane`.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when the read or a name lookup fails, or
    /// when the stored rows no longer read back as entity states.
    pub async fn get_batch(
        &self,
        lane: PoolLane,
        target: &ContextTarget,
        ids: &[Identifier],
    ) -> Result<HashMap<Identifier, RetrievedEntity>, ContextStoreError> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let read = EntitiesRead::new(
            target,
            ids.iter().map(Identifier::as_str).collect(),
            &RowSelection::Every,
            InstanceSystemTimes::Needed,
        );
        let retrieved = self.read_joined(lane, &read).await?;
        // clone: the identifier keys the map and stays in the state it names
        Ok(retrieved.into_iter().map(|entity| (entity.state.id().clone(), entity)).collect())
    }

    /// Retrieve an entity's stored state together with the version its row
    /// stands at.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when the read or a name lookup fails, or
    /// when the stored rows no longer read back as an entity state.
    pub async fn get_snapshot(&self, target: &ContextTarget, id: &Identifier) -> Result<Option<EntitySnapshot>, ContextStoreError> {
        let read = EntitiesRead::new(target, vec![id.as_str()], &RowSelection::Every, InstanceSystemTimes::Needed);
        Ok(self.read_versioned(PoolLane::Whole, &read).await?.pop().map(VersionedEntity::into_snapshot))
    }

    /// Retrieve stored states and versions for several entities in one
    /// statement.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when the read or a name lookup fails, or
    /// when the stored rows no longer read back as entity states.
    pub async fn get_snapshot_batch(&self, target: &ContextTarget, ids: &[Identifier]) -> Result<HashMap<Identifier, EntitySnapshot>, ContextStoreError> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let read = EntitiesRead::new(
            target,
            ids.iter().map(Identifier::as_str).collect(),
            &RowSelection::Every,
            InstanceSystemTimes::Needed,
        );
        Ok(self
            .read_versioned(PoolLane::Whole, &read)
            .await?
            .into_iter()
            // clone: the identifier keys the map and stays in the state it names
            .map(|entity| (entity.retrieved.state.id().clone(), entity.into_snapshot()))
            .collect())
    }

    /// Retrieve an entity's stored state together with its clause 4.8 system
    /// attributes, in one statement on `lane`, holding the Attributes
    /// `returned` lets a response hold and no other, each instance with its
    /// own system times unless `instance_times` lets the read leave them out.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when the read or a name lookup fails, or
    /// when the stored rows no longer read back as an entity state.
    pub async fn get_with_sys_attrs(
        &self,
        lane: PoolLane,
        target: &ContextTarget,
        id: &Identifier,
        returned: &ReturnedAttributes<'_>,
        instance_times: InstanceSystemTimes,
    ) -> Result<Option<RetrievedEntity>, ContextStoreError> {
        let selection = self.row_selection(returned).await?;
        Ok(self
            .read_joined(lane, &EntitiesRead::new(target, vec![id.as_str()], &selection, instance_times))
            .await?
            .pop())
    }

    /// The rows holding the Attributes `returned` lets a response hold, its
    /// names resolved through the attribute dictionary. A name that is no
    /// Attribute name is held by no row.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when the name lookup fails.
    async fn row_selection(&self, returned: &ReturnedAttributes<'_>) -> Result<RowSelection, ContextStoreError> {
        let iris = match returned {
            ReturnedAttributes::Every => return Ok(RowSelection::Every),
            ReturnedAttributes::Named(iris) | ReturnedAttributes::AllBut(iris) => iris,
        };
        let names: Vec<AttributeName> = iris.iter().filter_map(|iri| iri.as_str().parse().ok()).collect();
        let attributes = self.attribute_names.lookup(&names).await?;
        Ok(RowSelection::of(returned, &attributes))
    }

    /// Fetch system attributes for multiple entities in one query.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when the system-attribute query fails, or
    /// when a returned identifier is no longer a valid URI.
    pub async fn get_sys_attrs_batch(&self, target: &ContextTarget, ids: &[Identifier]) -> Result<HashMap<Identifier, SysAttrsSnapshot>, ContextStoreError> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let rows = sys_attrs_query(target, ids.iter().map(Identifier::as_str))
            .to_query()
            .fetch_all(&self.pool)
            .await?;
        rows.iter()
            .map(|row| -> Result<(Identifier, SysAttrsSnapshot), ContextStoreError> { Ok((stored_uri(row.try_get("id")?)?, sys_attrs_of(row)?)) })
            .collect()
    }

    /// Run `read` on `lane` and assemble the Entities it read, failing when
    /// one of them does not read back: the caller asked for each of them by
    /// identifier.
    async fn read_joined(&self, lane: PoolLane, read: &EntitiesRead<'_>) -> Result<Vec<RetrievedEntity>, ContextStoreError> {
        let rows = self.fetch_shaped_on(lane, || read.statement()).await?;
        let gathered = GatheredEntities::of_joined(
            &rows,
            read.instance_times,
            &mut ContractReader::for_one_result(),
            &mut ContractReader::for_one_result(),
        )?;
        every_entity(self.assembled(gathered).await?)
    }

    /// [`read_joined`](EntityRepository::read_joined), each Entity with the
    /// version its row stood at.
    async fn read_versioned(&self, lane: PoolLane, read: &EntitiesRead<'_>) -> Result<Vec<VersionedEntity>, ContextStoreError> {
        let rows = self.fetch_shaped_on(lane, || read.statement()).await?;
        let gathered = GatheredEntities::of_joined(
            &rows,
            read.instance_times,
            &mut ContractReader::for_one_result(),
            &mut ContractReader::for_one_result(),
        )?;
        every_entity(self.versioned(gathered).await?)
    }
}

/// Read the `created_at`, `modified_at` and `expires_at` columns of one row as
/// the entity's clause 4.8 system attributes.
fn sys_attrs_of(row: &PgRow) -> Result<SysAttrsSnapshot, ContextStoreError> {
    Ok(SysAttrsSnapshot {
        created_at: row.try_get("created_at")?,
        modified_at: row.try_get("modified_at")?,
        expires_at: row.try_get("expires_at")?,
    })
}

/// A read of Entities by identifier: the heads of the Entities whose
/// identifier equals `ids`, each with the rows `selection` takes, their
/// instances' own system times selected as `instance_times` asks.
struct EntitiesRead<'a> {
    /// The branch read.
    target: &'a ContextTarget,
    /// The identifiers.
    ids: Vec<&'a str>,
    /// The rows of each Entity the read takes.
    selection: &'a RowSelection,
    /// How the read selects the instances' own system times.
    instance_times: InstanceSystemTimes,
}

impl<'a> EntitiesRead<'a> {
    /// The read of the Entities `ids` names in the branch `target` names.
    const fn new(target: &'a ContextTarget, ids: Vec<&'a str>, selection: &'a RowSelection, instance_times: InstanceSystemTimes) -> EntitiesRead<'a> {
        EntitiesRead {
            target,
            ids,
            selection,
            instance_times,
        }
    }

    /// The statement of the read ([`entities_query`]), its identifiers and
    /// attribute keys supplied.
    fn statement(&self) -> ShapedStatement<'a> {
        let mut arguments = StatementArguments::default();
        let shape = EntitiesReadShape {
            target: self.target.clone(),
            ids: arguments.membership(self.ids.clone()),
            selection: self.selection.supplied(&mut arguments),
            instance_times: self.instance_times,
        };
        ENTITY_READS.shaped(&shape, arguments, entities_query)
    }
}

/// The shape of a read of Entities by identifier.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct EntitiesReadShape {
    /// The branch read.
    target: ContextTarget,
    /// The identifiers.
    ids: SuppliedMembership,
    /// The rows of each Entity the read takes.
    selection: SuppliedSelection,
    /// How the read selects the instances' own system times.
    instance_times: InstanceSystemTimes,
}

/// The text of the read of Entities by identifier, by shape.
static ENTITY_READS: StatementShapes<EntitiesReadShape> = StatementShapes::new();

/// The heads of the Entities whose identifier equals the identifiers `shape`
/// supplies, a bound identifier or `ANY` of a bound array, each with the rows
/// its selection takes, their instances' own system times selected as it
/// asks. The selection is a condition of the join, so a head whose rows it
/// takes none of still reads back:
///
/// ```sql
/// SELECT <head>, <row columns>
/// FROM entities e JOIN entity_search s ON s.entity_key = e.entity_key
/// LEFT JOIN current_attributes ca ON ca.entity_key = e.entity_key
///     [AND ca.attribute_name_key = ANY(<keys>) | <> ALL(<keys>)]
/// WHERE e.id = ANY(<ids>) | e.id = <id>
/// ```
fn entities_query(shape: &EntitiesReadShape) -> SelectStatement {
    let same_entity = Expr::col((Rows, CurrentAttributes::EntityKey)).equals((E, Entities::EntityKey));
    let join = match shape.selection.condition() {
        Some(condition) => same_entity.and(condition),
        None => same_entity,
    };
    let mut statement = Query::select();
    select_head(&mut statement, E, Search);
    statement
        .from_as(table_of(&shape.target, Entities::Table), E)
        .join_as(
            JoinType::InnerJoin,
            table_of(&shape.target, EntitySearch::Table),
            Search,
            Expr::col((Search, EntitySearch::EntityKey)).equals((E, Entities::EntityKey)),
        )
        .join_as(JoinType::LeftJoin, table_of(&shape.target, CurrentAttributes::Table), Rows, join)
        .and_where(is_member_of(Expr::col((E, Entities::Id)), shape.ids));
    RowStatement::new(statement, shape.instance_times).into_select()
}

/// The identifier and system attributes of the Entities whose identifier
/// equals `ids`, read from the identity row alone, of those holding a current
/// state.
fn sys_attrs_query<'id>(target: &ContextTarget, ids: impl IntoIterator<Item = &'id str>) -> SelectStatement {
    Query::select()
        .columns([Entities::Id, Entities::CreatedAt, Entities::ModifiedAt, Entities::ExpiresAt].map(|column| (E, column)))
        .from_as(table_of(target, Entities::Table), E)
        .and_where(identified(ids))
        .and_where(holds_current_state(E))
        .take()
}

/// Whether the Entity under `e` is one `ids` names.
fn identified<'id>(ids: impl IntoIterator<Item = &'id str>) -> SimpleExpr {
    is_any_of(Expr::col((E, Entities::Id)), ids.into_iter().map(str::to_owned))
}

#[cfg(test)]
mod tests {
    use crate::{
        current_attribute::read::{RowSelection, row_columns::RowColumn},
        entity::read::{EntitiesRead, sys_attrs_query},
        result_columns::{
            contract_start,
            fixtures::{contract_names, selected_columns, selected_names},
        },
    };
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_ngsi_ld_query::projection::instance_system_times::InstanceSystemTimes;
    use andromeda_postgresql_context_query::entity_head::EntityHead;
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, statement_shapes::ShapedStatement};
    use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
    use pretty_assertions::assert_eq;
    use sea_query::PostgresQueryBuilder;

    /// The retrieve of one Entity's rows `selection` takes, their instances'
    /// own system times selected as `instance_times` asks.
    fn retrieve(selection: &RowSelection, instance_times: InstanceSystemTimes) -> ShapedStatement<'_> {
        EntitiesRead::new(&ContextTarget::Live, vec!["urn:x"], selection, instance_times).statement()
    }

    fn names(keys: &[i32]) -> Vec<AttributeNameKey> {
        keys.iter().copied().map(AttributeNameKey::from).collect()
    }

    /// The retrieve selects the head and then the row's columns, in the
    /// order their readers read them, each of a type its reader decodes,
    /// whether it reads the instances' own system times or selects typed
    /// nulls in their place.
    #[test]
    fn a_retrieve_selects_the_head_then_the_row_contract() {
        for instance_times in [InstanceSystemTimes::Needed, InstanceSystemTimes::Unneeded] {
            let sql = retrieve(&RowSelection::Every, instance_times).inline_text();
            let expected = contract_names::<EntityHead>().chain(contract_names::<RowColumn>()).collect::<Vec<_>>();
            assert_eq!(selected_names(&sql), expected);
            let columns = selected_columns(&sql);
            assert_eq!(contract_start::<EntityHead, _>(&columns), Ok(0));
            assert_eq!(contract_start::<RowColumn, _>(&columns), Ok(EntityHead::ALL.len()));
        }
    }

    /// Assembly orders the rows by ordinal, so the retrieve reads the
    /// Entity's rows by its key and sorts nothing; an Entity without rows is
    /// kept by the left join. The token a read-modify-write states its
    /// precondition against is read from the Entity's own row beside the
    /// state, in the same statement.
    #[test]
    fn a_retrieve_reads_the_head_and_its_rows_unsorted_with_their_system_times() {
        assert_statement_snapshot!(
            "entity-read-a-retrieve-reads-the-head-and-its-rows-unsorted-with-their-system-times",
            retrieve(&RowSelection::Every, InstanceSystemTimes::Needed)
        );
    }

    /// Clause 6.3.11: a retrieval whose response writes no system time
    /// selects a typed null under the name of each of the instance's own
    /// times, and still reads the Entity's own.
    #[test]
    fn a_retrieve_without_system_times_selects_a_typed_null_in_place_of_each() {
        assert_statement_snapshot!(
            "entity-read-a-retrieve-without-system-times-selects-a-typed-null-in-place-of-each",
            retrieve(&RowSelection::Every, InstanceSystemTimes::Unneeded)
        );
    }

    /// Clause 4.21: `attrs=a,b` returns `a` and `b` alone, so only their rows
    /// are joined. The names are a condition of the join, not of the
    /// statement, so the head reads back even when the Entity holds neither.
    #[test]
    fn a_retrieve_narrowed_to_named_attributes_joins_their_rows_alone() {
        assert_statement_snapshot!(
            "entity-read-a-retrieve-narrowed-to-named-attributes-joins-their-rows-alone",
            retrieve(&RowSelection::Named(names(&[4, 7])), InstanceSystemTimes::Needed)
        );
    }

    /// Clause 4.21: `pick=id,type` returns no attribute; the head is still
    /// read, with no row joined to it.
    #[test]
    fn a_retrieve_selecting_no_attribute_keeps_the_head() {
        assert_statement_snapshot!(
            "entity-read-a-retrieve-selecting-no-attribute-keeps-the-head",
            retrieve(&RowSelection::Named(Vec::new()), InstanceSystemTimes::Needed)
        );
    }

    /// Clause 4.21: `omit=a` returns every attribute but `a`.
    #[test]
    fn a_retrieve_omitting_attributes_joins_every_other_row() {
        assert_statement_snapshot!(
            "entity-read-a-retrieve-omitting-attributes-joins-every-other-row",
            retrieve(&RowSelection::AllBut(names(&[4])), InstanceSystemTimes::Needed)
        );
    }

    /// An omission naming no stored attribute is no selection at all.
    #[test]
    fn a_retrieve_omitting_nothing_joins_every_row() {
        assert_eq!(
            retrieve(&RowSelection::AllBut(Vec::new()), InstanceSystemTimes::Needed).inline_text(),
            retrieve(&RowSelection::Every, InstanceSystemTimes::Needed).inline_text()
        );
    }

    /// A batch binds its identifiers as one array, never a marker per
    /// identifier.
    #[test]
    fn a_batch_reads_through_one_array_membership_test() {
        assert_statement_snapshot!(
            "entity-read-a-batch-reads-through-one-array-membership-test",
            EntitiesRead::new(&ContextTarget::Live, vec!["urn:a", "urn:b"], &RowSelection::Every, InstanceSystemTimes::Needed).statement()
        );
    }

    #[test]
    fn system_attributes_read_the_three_lifecycle_instants_from_the_identity_row() {
        assert_eq!(
            sys_attrs_query(&ContextTarget::Live, ["urn:x"]).to_string(PostgresQueryBuilder),
            r#"SELECT "e"."id", "e"."created_at", "e"."modified_at", "e"."expires_at" FROM "entities" AS "e" WHERE "e"."id" = 'urn:x' AND "e"."created_at" IS NOT NULL"#
        );
    }
}
