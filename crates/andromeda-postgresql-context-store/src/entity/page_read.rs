//! Reading one page of a compiled entity query together with the rows of the
//! heads it keeps (clauses 5.7.2 and 5.5.9).
//!
//! The page is read through its window and the head past it, whose presence
//! says whether the collection continues; that head's rows are never read.
//! A settled page, whose rows are the page however many they number and whose
//! rows each carry its total when one is asked for, reads its heads and rows
//! in one statement, one snapshot over one round trip ([`FusedPage`]). Every
//! other page reads its heads first: a page narrowed to the horizon of its
//! nearest matches is read again over the whole selection unless its last
//! head lies within it, and a total that a gated page's rows may leave null,
//! or that a page never carries, is counted by a statement of its own, which
//! may depend on the step that answered the page. The rows of the heads such
//! a page keeps are read after them.
//!
//! A page cut from a prefix of an in-memory index's candidates may continue
//! past the prefix's last one. When it comes back short of its window and the
//! head past it, it is answered by its heads alone, whichever way it is read:
//! its one statement reads a head's rows only once it knows it read them all,
//! so a short page costs what its heads cost and hands its connection back
//! before the service that narrowed it reads on.
//!
//! A total the rows of a settled page carry is read off its first row. An
//! empty page carries none and counts it once its statement has ended, so a
//! page never holds two connections at once.

use crate::{
    current_attribute::read::{RowSelection, RowStatement},
    entity::{
        built_page::BuiltPage,
        compiled_query::{page_head, row_total},
        count_total::CountedQuery,
        fused_page::{FusedPage, ReadPositions},
        repo::EntityRepository,
        streamed_entities::KeptRows,
    },
    error::ContextStoreError,
    result_columns::ContractReader,
    store_invariant::StoreInvariant,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity::port::{page_heads::PageHeads, retrieved_entity::RetrievedEntity, stored_entry::StoredEntry};
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    entity::compiled::CompiledEntityQuery,
    geo::read_through::ReadThrough,
    page_window::PageWindow,
    projection::{instance_system_times::InstanceSystemTimes, returned_attributes::ReturnedAttributes},
};
use andromeda_postgresql_context_query::{
    entity::{EntityQuery, PageAnswer},
    entity_total::{CarryingRows, EntityTotal, TotalCount},
};
use andromeda_postgresql_pool::{pool_share::PoolLane, row_stream::RowStream};
use andromeda_postgresql_seaquery::statement_planning::StatementPlanning;
use futures::{
    StreamExt,
    TryStreamExt,
    stream::{self, BoxStream},
};
use sqlx::postgres::PgRow;

/// What the read of a page came to.
pub enum StoredPage {
    /// The page, with the Entities of the heads it keeps.
    Settled(ReadPage),
    /// The heads of a page cut from a prefix of an in-memory index's
    /// candidates that came back short of its window and the head past it
    /// ([`ReadThrough::leaves_short`]). None of its rows was read.
    Short(PageHeads),
}

/// A page read with the rows of the heads it keeps.
pub struct ReadPage {
    /// How many heads the read took, the head past the page included when
    /// there is one: one more than the page's limit when the collection
    /// continues past the page.
    pub heads_read: u32,
    /// The clause 6.3.13 total, present when the query asked for it.
    pub total_count: Option<i64>,
    /// The Entities of the heads the page keeps, one at a time in the order
    /// the page presents them.
    pub entries: BoxStream<'static, Result<StoredEntry<RetrievedEntity>, ContextStoreError>>,
}

/// The total of a page read in one statement with its rows.
enum RowsTotal {
    /// The query asked for none.
    Omitted,
    /// Every row of the page carries it; this counts it for a page with no
    /// row. Boxed, as only an empty page reads it.
    OnEveryRow(Box<TotalCount>),
}

impl RowsTotal {
    /// Whether the page's rows carry the total.
    const fn carried(&self) -> CountPolicy {
        match self {
            RowsTotal::Omitted => CountPolicy::Omit,
            RowsTotal::OnEveryRow(_) => CountPolicy::Emit,
        }
    }
}

/// How a page is read.
enum PageStatements {
    /// Its heads and the rows of the heads it keeps in one statement.
    Fused(RowsTotal),
    /// Its heads first, its total read as this says, then the rows of the
    /// heads it keeps. Boxed, as a settled page carries none of it.
    HeadsThenRows(Box<EntityTotal>),
}

impl PageStatements {
    /// How a page whose statement answers `answer` and whose total is read as
    /// `total` is read: in one statement when its rows are the page and its
    /// total, if asked for, is on every row; heads first otherwise.
    fn of(answer: PageAnswer, total: EntityTotal) -> PageStatements {
        match (answer, total) {
            (PageAnswer::Final, EntityTotal::Omitted) => PageStatements::Fused(RowsTotal::Omitted),
            (
                PageAnswer::Final,
                EntityTotal::OnPageRows {
                    uncounted,
                    carrying: CarryingRows::Every,
                },
            ) => PageStatements::Fused(RowsTotal::OnEveryRow(Box::new(uncounted))),
            (
                PageAnswer::Final,
                total @ (EntityTotal::OnPageRows {
                    carrying: CarryingRows::AnsweringBranch,
                    ..
                }
                | EntityTotal::Counted(_)),
            )
            | (PageAnswer::FinalWithinHorizon { .. }, total) => PageStatements::HeadsThenRows(Box::new(total)),
        }
    }
}

/// A settled page's statement, and how its total is read.
struct SettledRead {
    /// The statement reading the heads and the rows of those the page keeps.
    statement: RowStatement,
    /// How PostgreSQL may plan and run `statement`.
    planning: StatementPlanning,
    /// The page's total.
    total: RowsTotal,
    /// How PostgreSQL may plan the count of an empty page's total.
    total_planning: StatementPlanning,
    /// How far the statement reads through the page's matches.
    read_through: ReadThrough,
}

impl EntityRepository {
    /// Read the page `window` selects of the Entities `compiled` matches in
    /// the branch `target` names, counted as `count` asks, with the Entities
    /// of the heads it keeps, each holding the rows the query's `attrs` or
    /// clause 4.21 projection can return, each instance's own system times
    /// read as `instance_times` asks.
    ///
    /// The heads are read through `window` and the head past it; that head's
    /// rows are never read. The Entities come in the order the page presents
    /// them, and the read holds its connection until its last row has been
    /// read; a stream dropped before that closes the connection. A page cut
    /// from a prefix of an in-memory index's candidates that came back short
    /// is answered by its heads, in the order it presents them, and holds no
    /// connection.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when the page cannot be built or its
    /// heads or its total cannot be read; the stream ends with the failure of
    /// the read or of an assembly.
    pub async fn query_page(
        &self,
        target: &ContextTarget,
        compiled: &CompiledEntityQuery,
        window: &PageWindow,
        count: CountPolicy,
        instance_times: InstanceSystemTimes,
    ) -> Result<StoredPage, ContextStoreError> {
        let read_window = window.with_lookahead();
        let BuiltPage { names, built } = self.built_page(target, compiled, &read_window, count).await?;
        match PageStatements::of(built.answer, built.total) {
            PageStatements::Fused(total) => {
                let returned = ReturnedAttributes::of(&compiled.projection, &compiled.selection.attrs);
                let page = FusedPage {
                    heads: built.select,
                    order: &built.order,
                    read_order: built.read_order,
                    total: total.carried(),
                    limit: window.limit,
                    read_through: built.read_through,
                };
                let read = SettledRead {
                    statement: page.statement(target, &RowSelection::of(&returned, &names.attributes), instance_times),
                    planning: built.planning,
                    total,
                    total_planning: built.total_planning,
                    read_through: built.read_through,
                };
                let counted = CountedQuery {
                    target,
                    compiled,
                    names: &names,
                };
                self.settled_page(read, window, &counted).await
            }
            PageStatements::HeadsThenRows(total) => {
                let page = BuiltPage {
                    names,
                    built: EntityQuery { total: *total, ..built },
                };
                let heads = self.heads_of(target, compiled, &read_window, count, page).await?;
                let heads_read = heads_read(heads.heads.len())?;
                if heads.read_through.leaves_short(heads_read, &read_window) {
                    return Ok(StoredPage::Short(heads));
                }
                let (kept, _) = window.settle(heads.heads);
                let entries = self.stream_entities_of_heads(target, compiled, &kept, instance_times).await?;
                Ok(StoredPage::Settled(ReadPage {
                    heads_read,
                    total_count: heads.total_count,
                    entries: entries.boxed(),
                }))
            }
        }
    }

    /// Run `read`'s statement for the page `window` selects, read how many
    /// heads it read and the total off its first row, and hand its Entities
    /// over from that row on, or its heads when the page came back short. The
    /// total of a page with no row is counted as the total of `query` once
    /// the statement has ended.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when no connection is free within the
    /// acquire deadline, the statement fails before its first row, the first
    /// row does not carry what every row carries, the count fails, or a head
    /// of a short page cannot be read.
    async fn settled_page(&self, read: SettledRead, window: &PageWindow, query: &CountedQuery<'_>) -> Result<StoredPage, ContextStoreError> {
        let SettledRead {
            statement,
            planning,
            total,
            total_planning,
            read_through,
        } = read;
        // clone: the statement is what runs, while the row statement stays to read its result by
        let mut rows = self.reads.acquire_planned(PoolLane::Reads, planning).await?.stream(statement.select().clone());
        let first = rows.try_next().await?;
        let heads_read = match &first {
            Some(row) => heads_read_on(row)?,
            None => 0,
        };
        let total_count = match total {
            RowsTotal::Omitted => None,
            RowsTotal::OnEveryRow(uncounted) => Some(match &first {
                Some(row) => row_total(row)?.ok_or(StoreInvariant::UncarriedTotal)?,
                None => self.count_total(query, uncounted.for_step(None), total_planning).await?,
            }),
        };
        let rows: RowStream = Box::pin(stream::iter(first.map(Ok)).chain(rows));
        if read_through.leaves_short(heads_read, &window.with_lookahead()) {
            // The statement reads no row of a short page's heads, so each head is one row.
            let rows: Vec<PgRow> = rows.try_collect().await?;
            return Ok(StoredPage::Short(PageHeads {
                heads: rows.iter().map(page_head).collect::<Result<_, _>>()?,
                total_count,
                read_through,
            }));
        }
        let entries = self.entities_of_rows(rows, statement, KeptRows::Through(i64::from(window.limit)));
        Ok(StoredPage::Settled(ReadPage {
            heads_read,
            total_count,
            entries: entries.boxed(),
        }))
    }
}

/// How many heads a page statement read, as `row`, any of its rows, says.
///
/// # Errors
///
/// Returns [`ContextStoreError`] when the row does not carry the count where
/// its reader reads it, or carries one no page window holds.
fn heads_read_on(row: &PgRow) -> Result<u32, ContextStoreError> {
    heads_read(
        ContractReader::<ReadPositions>::for_one_result()
            .cells(row)
            .map_err(StoreInvariant::from)?
            .read_heads()?,
    )
}

/// `heads` heads read, counted as a page window counts them.
///
/// # Errors
///
/// Returns [`ContextStoreError`] when no page window holds that many.
fn heads_read(heads: impl TryInto<u32>) -> Result<u32, ContextStoreError> {
    heads.try_into().map_err(|_| ContextStoreError::from(StoreInvariant::HeadCount))
}

#[cfg(test)]
mod tests {
    use crate::entity::page_read::{PageStatements, RowsTotal};
    use andromeda_postgresql_context_query::{
        entity::PageAnswer,
        entity_total::{CarryingRows, EntityTotal, TotalCount},
    };
    use sea_query::Query;

    fn count() -> TotalCount {
        TotalCount {
            count: Query::select().take(),
            walked: None,
            tripped: None,
        }
    }

    fn on_rows(carrying: CarryingRows) -> EntityTotal {
        EntityTotal::OnPageRows { uncounted: count(), carrying }
    }

    /// A page whose rows are the page reads them with its heads, uncounted or
    /// carrying its total on every row.
    #[test]
    fn a_settled_page_reads_its_heads_and_rows_in_one_statement() {
        assert!(matches!(
            PageStatements::of(PageAnswer::Final, EntityTotal::Omitted),
            PageStatements::Fused(RowsTotal::Omitted)
        ));
        assert!(matches!(
            PageStatements::of(PageAnswer::Final, on_rows(CarryingRows::Every)),
            PageStatements::Fused(RowsTotal::OnEveryRow(_))
        ));
    }

    /// A page narrowed to the horizon of its nearest matches is read again
    /// unless its last head lies within it, which its heads must say first.
    #[test]
    fn a_page_within_a_horizon_reads_heads_then_rows() {
        for total in [EntityTotal::Omitted, on_rows(CarryingRows::Every)] {
            assert!(matches!(
                PageStatements::of(PageAnswer::FinalWithinHorizon { rows: 101 }, total),
                PageStatements::HeadsThenRows(_)
            ));
        }
    }

    /// Clause 6.3.13: a total a gated branch may leave null, or a total
    /// counted on its own, is counted by a statement the page's heads may
    /// choose, which runs before any row is read.
    #[test]
    fn a_page_whose_total_its_heads_choose_the_count_of_reads_heads_then_rows() {
        for total in [on_rows(CarryingRows::AnsweringBranch), EntityTotal::Counted(count())] {
            assert!(matches!(PageStatements::of(PageAnswer::Final, total), PageStatements::HeadsThenRows(_)));
        }
    }
}
