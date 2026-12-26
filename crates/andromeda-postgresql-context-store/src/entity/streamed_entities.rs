//! The Entities of a page's heads, read back in the order of the heads and
//! handed over one at a time.
//!
//! One statement reads each head again beside its `current_attributes` rows,
//! the heads' keys bound as one array whose positions order the result, so an
//! Entity's version and its rows come from one snapshot and the rows of one
//! Entity arrive together. The rows are gathered as they arrive into batches
//! of whole Entities, each held to a number of bytes, and a batch is assembled
//! on its own, so the read holds one batch and its Entities at a time, however
//! large the page. A page within one batch has ended its read before its first
//! Entity is handed over.
//!
//! The dictionaries are asked once for the names of a batch's keys, which
//! they mostly hold in memory already. A batch whose names they do not hold,
//! or whose names arrive while their check of the schema stamp is due, ends
//! the read first: the rest of the page is read into memory and the
//! connection goes back to its pool before the dictionaries read through it,
//! so the read never waits for its own connection.
//!
//! The rows of a settled page read in one statement with its heads are
//! batched the same way, the head past the page passed over by the position
//! the statement numbers it with ([`KeptRows::Through`]).
//!
//! An Entity whose rows do not read back is handed over in its place as
//! [`StoredEntry::Unreadable`]; a failure of the read itself ends the stream.

use crate::{
    current_attribute::read::{RowSelection, RowStatement, Rows, row_columns::RowColumn},
    entity::{
        entity_types::Search,
        fused_page::ReadPositions,
        mapper::stored_entity_key,
        repo::EntityRepository,
        row_batch::{RowBatch, row_bytes},
        stored_entities::GatheredEntities,
        unreadable_entity::stored_entry,
    },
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
use andromeda_postgresql_attribute_instance::name_resolution::names_releasing;
use andromeda_postgresql_branch::table_of;
use andromeda_postgresql_context_query::entity_head::{EntityHead, select_head};
use andromeda_postgresql_name_dictionary::name_lookup::NameLookup;
use andromeda_postgresql_pool::{pool_share::PoolLane, row_stream::RowStream, unread_rows::UnreadRows};
use andromeda_postgresql_schema::current::{CurrentAttributes, E, Entities, EntitySearch};
use andromeda_postgresql_seaquery::{
    pg_type::PostgresType,
    statement_planning::StatementPlanning,
    unnest::{UnnestAliased, UnnestColumn, unnest_call},
};
use andromeda_postgresql_stored_values::entity_key::EntityKey;
use futures::{
    Stream,
    stream::{empty, try_unfold},
};
use sea_query::{Expr, ExprTrait, Iden, JoinType, Order, Query, SelectStatement};
use sqlx::postgres::PgRow;
use std::{collections::VecDeque, sync::Arc};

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

/// How each batch of rows is assembled into its Entities.
struct EntityAssembly {
    /// The statement the rows were read by.
    statement: RowStatement,
    /// The attribute-name dictionary.
    attribute_names: Arc<dyn NameLookup<AttributeName>>,
    /// The entity-type-name dictionary.
    entity_type_names: Arc<dyn NameLookup<EntityTypeName>>,
}

impl EntityAssembly {
    /// The Entities `batch`, the rows of whole Entities, reads back as, in the
    /// order of their heads, one that does not read back named unreadable in
    /// its place, the rows read through the stream's `readers`. When the
    /// dictionaries' memory does not name every key of the batch, the `rest`
    /// of the page is read out before they read through their pool.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when the rows' columns are not those of
    /// the statement, a head's key or identifier does not read back, the rest
    /// of the read fails, a dictionary lookup fails, or the rows assemble into
    /// another number of Entities than they are of.
    async fn entities(
        &self,
        batch: &RowBatch<PgRow>,
        readers: &mut StreamReaders,
        rest: &mut UnreadRows,
    ) -> Result<VecDeque<StoredEntry<RetrievedEntity>>, ContextStoreError> {
        let gathered = GatheredEntities::of_joined(batch.rows(), self.statement.instance_times(), &mut readers.heads, &mut readers.attribute_rows)?;
        let names = names_releasing::<ContextStoreError, _>(
            &gathered.held_keys(),
            self.attribute_names.as_ref(),
            self.entity_type_names.as_ref(),
            rest.release(),
        )
        .await?;
        let entities: VecDeque<_> = gathered
            .assemble(&names)
            .into_iter()
            .map(|entity| stored_entry(entity.map(|versioned| versioned.retrieved)))
            .collect();
        if entities.len() == batch.entities() {
            Ok(entities)
        } else {
            Err(StoreInvariant::BatchEntities.into())
        }
    }
}

/// The readers of a page statement's result, its columns checked at its first
/// row and every later row read by position, whichever batch the row is in.
struct StreamReaders {
    /// The head columns, which the batching reads each row's key from.
    heads: ContractReader<EntityHead>,
    /// The `current_attributes` columns.
    attribute_rows: ContractReader<RowColumn>,
    /// The positions a statement that reads the heads past the page too
    /// numbers its heads by.
    positions: ContractReader<ReadPositions>,
}

impl StreamReaders {
    /// The readers of one page statement's result, which the batching that
    /// owns the result holds.
    const fn for_one_result() -> StreamReaders {
        StreamReaders {
            heads: ContractReader::for_one_result(),
            attribute_rows: ContractReader::for_one_result(),
            positions: ContractReader::for_one_result(),
        }
    }
}

/// Which rows of a page statement's result hold the Entities the page keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeptRows {
    /// Every row: the statement read the heads the page keeps alone.
    Every,
    /// The rows of the heads numbered at most this, from 1
    /// ([`ReadPositions::Position`]); the statement also read the head past
    /// the page, which arrives as one row without the Entity's rows.
    Through(i64),
}

impl KeptRows {
    /// Whether the page keeps the head numbered `position`.
    const fn keeps(self, position: i64) -> bool {
        match self {
            KeptRows::Every => true,
            KeptRows::Through(last) => position <= last,
        }
    }
}

/// The rows of a page statement being gathered into batches of whole Entities.
struct Batching {
    /// The rows not yet read.
    rows: UnreadRows,
    /// Which of the rows the page keeps.
    kept: KeptRows,
    /// The readers of every row of the result.
    readers: StreamReaders,
    /// How each batch is assembled.
    assembly: EntityAssembly,
    /// The Entities of the last batch not yet handed over.
    assembled: VecDeque<StoredEntry<RetrievedEntity>>,
    /// The first row of the next batch, read to tell where the last one ends.
    ahead: Option<(EntityKey, PgRow)>,
}

impl Batching {
    /// Whether the page keeps the Entity `row` belongs to.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when the row does not carry its head's
    /// position where its reader reads it.
    fn keeps(&mut self, row: &PgRow) -> Result<bool, ContextStoreError> {
        Ok(match self.kept {
            KeptRows::Every => true,
            KeptRows::Through(_) => self
                .kept
                .keeps(self.readers.positions.cells(row).map_err(StoreInvariant::from)?.read_position()?),
        })
    }

    /// The next row of an Entity the page keeps with the Entity's key, or
    /// `None` once every row has been read.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when the read fails or the row does not
    /// carry its head's key or position where its reader reads it.
    async fn next_row(&mut self) -> Result<Option<(EntityKey, PgRow)>, ContextStoreError> {
        while let Some(row) = self.rows.next().await? {
            if self.keeps(&row)? {
                let key = stored_entity_key(self.readers.heads.cells(&row).map_err(StoreInvariant::from)?.entity_key()?)?;
                return Ok(Some((key, row)));
            }
        }
        Ok(None)
    }

    /// The next batch of rows, without a row once every row has been read.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] as [`Batching::next_row`] does, or when a
    /// value of a row cannot be reached.
    async fn next_batch(&mut self) -> Result<RowBatch<PgRow>, ContextStoreError> {
        let mut batch = RowBatch::new();
        if let Some((key, row)) = self.ahead.take() {
            let bytes = row_bytes(&row)?;
            batch.push(key, row, bytes);
        }
        while let Some((key, row)) = self.next_row().await? {
            if !batch.admits(key) {
                self.ahead = Some((key, row));
                break;
            }
            let bytes = row_bytes(&row)?;
            batch.push(key, row, bytes);
        }
        Ok(batch)
    }

    /// The next Entity of the page, with what is left of the page, or `None`
    /// once every Entity has been handed over.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when the read fails or a batch cannot be
    /// assembled.
    async fn next(mut self) -> Result<Option<(StoredEntry<RetrievedEntity>, Batching)>, ContextStoreError> {
        if self.assembled.is_empty() {
            let batch = self.next_batch().await?;
            if batch.entities() == 0 {
                return Ok(None);
            }
            self.assembled = self.assembly.entities(&batch, &mut self.readers, &mut self.rows).await?;
        }
        Ok(self.assembled.pop_front().map(|entity| (entity, self)))
    }
}

impl EntityRepository {
    /// The Entities `heads` names, which a page of `compiled` read, one at a
    /// time in the order of `heads`, each holding the rows the query's
    /// `attrs` or clause 4.21 projection can return, each instance's own
    /// system times read as `instance_times` asks. An Entity whose rows do
    /// not read back is named unreadable in its place.
    ///
    /// The read holds its connection until its last row has been read, which
    /// for a page within one batch is before its first Entity is handed over;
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
        Ok(self.entities_of_rows(rows, statement, KeptRows::Every))
    }

    /// The Entities `rows`, a result of `statement` that reads each head
    /// beside its rows, the rows of one head after another, holds, one at a
    /// time in the order of the heads, each head the page does not keep as
    /// `kept` says passed over. An Entity whose rows do not read back is
    /// named unreadable in its place.
    ///
    /// The stream ends with the failure of the read or of an assembly.
    pub(crate) fn entities_of_rows(
        &self,
        rows: RowStream,
        statement: RowStatement,
        kept: KeptRows,
    ) -> impl Stream<Item = Result<StoredEntry<RetrievedEntity>, ContextStoreError>> + Send + 'static {
        let batching = Batching {
            rows: UnreadRows::Arriving(rows),
            kept,
            readers: StreamReaders::for_one_result(),
            assembly: EntityAssembly {
                statement,
                attribute_names: Arc::clone(&self.attribute_names),
                entity_type_names: Arc::clone(&self.entity_type_names),
            },
            assembled: VecDeque::new(),
            ahead: None,
        };
        try_unfold(batching, Batching::next)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        current_attribute::read::RowSelection,
        entity::streamed_entities::{KeptRows, page_entities_statement},
    };
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_ngsi_ld_query::projection::instance_system_times::InstanceSystemTimes;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::entity_key::EntityKey;

    /// A page of two read in one statement read a third head, which arrives
    /// as one row without the Entity's rows: the stream passes it over
    /// wherever it arrives, as the last head of a page read ascending or the
    /// first of one read descending and presented ascending.
    #[test]
    fn a_fused_stream_passes_over_the_lookahead_head_it_reads_without_rows() {
        let kept = KeptRows::Through(2);
        assert!(kept.keeps(1));
        assert!(kept.keeps(2));
        assert!(!kept.keeps(3));
        assert!([1, 2, 3, i64::MAX].into_iter().all(|position| KeptRows::Every.keeps(position)));
    }

    #[test]
    fn the_rows_of_a_page_stream_in_page_order() {
        let keys = [30, 10, 20].map(|key| EntityKey::try_from(key).expect("a positive key"));
        let (aliased, _) = page_entities_statement(&ContextTarget::Live, &keys, &RowSelection::Every, InstanceSystemTimes::Needed);
        assert_statement_snapshot!("streamed-entities-the-rows-of-a-page-stream-in-page-order", aliased);
    }
}
