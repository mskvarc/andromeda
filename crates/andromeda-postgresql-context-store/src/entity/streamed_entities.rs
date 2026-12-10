//! The Entities of a page's heads, read back one at a time in the order of
//! the heads.
//!
//! One statement reads each head again beside its `current_attributes` rows,
//! the heads' keys bound as one array whose positions order the result, so an
//! Entity's version and its rows come from one snapshot and the rows of one
//! Entity arrive together. The rows are grouped as they arrive and each
//! completed group is assembled on its own, so the read holds the rows of one
//! Entity at a time; the dictionaries are asked for the names of each group's
//! keys, which they mostly hold already.
//!
//! An Entity whose rows do not read back is handed over in its place as
//! [`StoredEntry::Unreadable`]; a failure of the read itself ends the stream.

use crate::{
    current_attribute::read::{RowSelection, RowStatement, Rows, row_columns::RowColumn},
    entity::{entity_types::Search, mapper::stored_entity_key, repo::EntityRepository, stored_entities::GatheredEntities, unreadable_entity::stored_entry},
    error::ContextStoreError,
    result_columns::ContractReader,
    store_invariant::StoreInvariant,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity::port::{page_heads::PageHead, retrieved_entity::RetrievedEntity, stored_entry::StoredEntry};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, entity_type_name::EntityTypeName};
use andromeda_ngsi_ld_query::{
    entity::compiled::CompiledEntityQuery,
    projection::{instance_system_times::InstanceSystemTimes, returned_attributes::ReturnedAttributes},
};
use andromeda_postgresql_branch::table_of;
use andromeda_postgresql_context_query::entity_head::{EntityHead, select_head};
use andromeda_postgresql_name_dictionary::name_lookup::NameLookup;
use andromeda_postgresql_pool::{pool_share::PoolLane, row_stream::RowStream};
use andromeda_postgresql_schema::current::{CurrentAttributes, E, Entities, EntitySearch};
use andromeda_postgresql_seaquery::{
    pg_type::PostgresType,
    statement_planning::StatementPlanning,
    unnest::{UnnestAliased, UnnestColumn, unnest_call},
};
use andromeda_postgresql_stored_values::entity_key::EntityKey;
use futures::{
    Stream,
    TryStreamExt,
    stream::{empty, try_unfold},
};
use sea_query::{Expr, ExprTrait, Iden, JoinType, Order, Query, SelectStatement};
use sqlx::postgres::PgRow;
use std::{
    mem::{replace, take},
    sync::Arc,
};

/// The heads' keys a page statement unnests, with their positions.
#[derive(Iden, Clone, Copy)]
#[iden = "k"]
struct PageKeys;

/// A column of [`PageKeys`].
#[derive(Iden, Clone, Copy)]
enum PageKey {
    /// The key of one head.
    #[iden = "key"]
    Key,
    /// The 1-based position of the head in the page.
    #[iden = "position"]
    Position,
}

/// The statement reading the Entities of `keys` in the order of `keys`, each
/// head beside the rows `selection` takes, their instances' own system times
/// selected as `instance_times` asks:
///
/// ```sql
/// SELECT <head>, <row columns>
/// FROM UNNEST($1::bigint[]) WITH ORDINALITY AS k(key, position)
/// JOIN entities e ON e.entity_key = k.key
/// JOIN entity_search s ON s.entity_key = e.entity_key
/// LEFT JOIN current_attributes ca ON ca.entity_key = e.entity_key [AND <selection>]
/// ORDER BY k.position
/// ```
///
/// The order keeps the rows of one Entity together and the Entities in page
/// order; an Entity's own rows come in no order, which assembly puts in
/// written order itself.
fn page_entities_statement(
    target: &ContextTarget,
    keys: &[EntityKey],
    selection: &RowSelection,
    instance_times: InstanceSystemTimes,
) -> (UnnestAliased<SelectStatement>, RowStatement) {
    let key_column = UnnestColumn::new(PageKey::Key, PostgresType::BigintArray);
    let same_entity = Expr::col((Rows, CurrentAttributes::EntityKey)).equals((E, Entities::EntityKey));
    let join = match selection.condition() {
        Some(condition) => same_entity.and(condition),
        None => same_entity,
    };
    let mut select = Query::select();
    select_head(&mut select, E, Search);
    select
        .from_function(
            unnest_call([(&key_column, Expr::val(keys.iter().map(|key| key.get()).collect::<Vec<i64>>()))]),
            PageKeys,
        )
        .join_as(
            JoinType::InnerJoin,
            table_of(target, Entities::Table),
            E,
            Expr::col((E, Entities::EntityKey)).equals((PageKeys, PageKey::Key)),
        )
        .join_as(
            JoinType::InnerJoin,
            table_of(target, EntitySearch::Table),
            Search,
            Expr::col((Search, EntitySearch::EntityKey)).equals((E, Entities::EntityKey)),
        )
        .join_as(JoinType::LeftJoin, table_of(target, CurrentAttributes::Table), Rows, join)
        .order_by((PageKeys, PageKey::Position), Order::Asc);
    let statement = RowStatement::new(select, instance_times);
    // clone: the aliased statement is what runs, while the row statement stays to read its result by.
    let aliased = UnnestAliased::new(statement.select().clone()).with_ordinality(PageKeys, &[key_column], PageKey::Position);
    (aliased, statement)
}

/// How each group of rows is assembled into its Entity.
struct EntityAssembly {
    /// The statement the rows were read by.
    statement: RowStatement,
    /// The attribute-name dictionary.
    attribute_names: Arc<dyn NameLookup<AttributeName>>,
    /// The entity-type-name dictionary.
    entity_type_names: Arc<dyn NameLookup<EntityTypeName>>,
}

impl EntityAssembly {
    /// The Entity `group`, the rows of one head, reads back as, or the
    /// Entity named unreadable, its rows read through the stream's `readers`.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when the rows' columns are not those of
    /// the statement, a head's key or identifier does not read back, or a
    /// dictionary lookup fails.
    async fn entity(&self, group: &[PgRow], readers: &mut StreamReaders) -> Result<StoredEntry<RetrievedEntity>, ContextStoreError> {
        let gathered = GatheredEntities::of_joined(group, &self.statement, &mut readers.heads, &mut readers.attribute_rows)?;
        let assembled = gathered
            .versioned_through(self.attribute_names.as_ref(), self.entity_type_names.as_ref())
            .await?;
        let entity = assembled.into_iter().next().ok_or(StoreInvariant::GroupWithoutHead)?;
        Ok(stored_entry(entity.map(|versioned| versioned.retrieved)))
    }
}

/// The readers of a page statement's result, its columns checked at its first
/// row and every later row read by position, whichever group the row is in.
#[derive(Default)]
struct StreamReaders {
    /// The head columns, which the grouping reads each row's key from.
    heads: ContractReader<EntityHead>,
    /// The `current_attributes` columns.
    attribute_rows: ContractReader<RowColumn>,
}

/// The rows of a page statement being grouped by the Entity they belong to.
struct Grouping {
    /// The rows not yet read.
    rows: RowStream,
    /// The readers of every row of the result.
    readers: StreamReaders,
    /// How each group is assembled.
    assembly: EntityAssembly,
    /// The rows of the Entity being read.
    group: Vec<PgRow>,
    /// The key of the Entity being read.
    key: Option<EntityKey>,
}

impl Grouping {
    /// The next Entity of the page, with what is left of the grouping, or
    /// `None` once every row has been read.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when the read fails or an Entity's rows
    /// cannot be assembled.
    async fn next(mut self) -> Result<Option<(StoredEntry<RetrievedEntity>, Grouping)>, ContextStoreError> {
        while let Some(row) = self.rows.try_next().await? {
            let key = stored_entity_key(self.readers.heads.cells(&row).map_err(StoreInvariant::from)?.entity_key()?)?;
            if self.key.is_some_and(|current| current != key) {
                let group = replace(&mut self.group, vec![row]);
                self.key = Some(key);
                let entity = self.assembly.entity(&group, &mut self.readers).await?;
                return Ok(Some((entity, self)));
            }
            self.key = Some(key);
            self.group.push(row);
        }
        if self.group.is_empty() {
            return Ok(None);
        }
        let group = take(&mut self.group);
        let entity = self.assembly.entity(&group, &mut self.readers).await?;
        Ok(Some((entity, self)))
    }
}

impl EntityRepository {
    /// The Entities `heads` names, which a page of `compiled` read, one at a
    /// time in the order of `heads`, each holding the rows the query's
    /// `attrs` or clause 4.21 projection can return, each instance's own
    /// system times read as `instance_times` asks. An Entity whose rows do
    /// not read back is named unreadable in its place.
    ///
    /// The read holds its connection until its last row has been handed over;
    /// a stream dropped before that closes the connection.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when a name the query returns cannot be
    /// resolved through the dictionaries or no connection is free within the
    /// acquire deadline; the stream ends with the failure of the read or of
    /// an assembly.
    pub async fn stream_entities_of_heads(
        &self,
        target: &ContextTarget,
        compiled: &CompiledEntityQuery,
        heads: &[PageHead],
        instance_times: InstanceSystemTimes,
    ) -> Result<impl Stream<Item = Result<StoredEntry<RetrievedEntity>, ContextStoreError>> + Send + 'static, ContextStoreError> {
        let keys = heads.iter().map(|head| stored_entity_key(head.row.get())).collect::<Result<Vec<_>, _>>()?;
        let names = self.resolve_names(compiled).await?;
        let returned = ReturnedAttributes::of(&compiled.projection, &compiled.selection.attrs);
        let selection = RowSelection::of(&returned, &names.attributes);
        let (aliased, statement) = page_entities_statement(target, &keys, &selection, instance_times);
        let rows: RowStream = if keys.is_empty() {
            Box::pin(empty())
        } else {
            self.reads
                .acquire_planned(PoolLane::Reads, StatementPlanning::GenericSerial)
                .await?
                .stream(aliased)
        };
        let grouping = Grouping {
            rows,
            readers: StreamReaders::default(),
            assembly: EntityAssembly {
                statement,
                attribute_names: Arc::clone(&self.attribute_names),
                entity_type_names: Arc::clone(&self.entity_type_names),
            },
            group: Vec::new(),
            key: None,
        };
        Ok(try_unfold(grouping, Grouping::next))
    }
}

#[cfg(test)]
mod tests {
    use crate::{current_attribute::read::RowSelection, entity::streamed_entities::page_entities_statement};
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_ngsi_ld_query::projection::instance_system_times::InstanceSystemTimes;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::entity_key::EntityKey;

    #[test]
    fn the_rows_of_a_page_stream_in_page_order() {
        let keys = [30, 10, 20].map(|key| EntityKey::try_from(key).expect("a positive key"));
        let (aliased, _) = page_entities_statement(&ContextTarget::Live, &keys, &RowSelection::Every, InstanceSystemTimes::Needed);
        assert_statement_snapshot!("streamed-entities-the-rows-of-a-page-stream-in-page-order", aliased);
    }
}
