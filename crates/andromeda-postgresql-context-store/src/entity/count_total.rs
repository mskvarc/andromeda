//! Counting the total of a compiled entity query its page does not carry
//! (clause 6.3.13), past the guard of the readings of `value_object` its `q`
//! compares.
//!
//! A count that walks the selection reads the Attributes it compares without
//! the readings of `value_object` their guard covers, behind that guard, in
//! the same statement, which answers no total when some guarded Attribute
//! holds what its probe asks for. The store then reads which guarded
//! Attributes hold an Object value, and whether a JSON literal is among them,
//! and walks again behind what the guard still covers, so an Attribute
//! holding Object values and no literal keeps its literal readings out and an
//! Attribute holding neither keeps the count its first walk had. Where nothing
//! is left to guard, or a value lands in a guarded Attribute between the read
//! and that walk, the walk reading every value counts. Each statement is
//! exact in its own snapshot, and none loops, so at most four run.

use crate::{entity::repo::EntityRepository, error::ContextStoreError, store_invariant::StoreInvariant};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_query::entity::compiled::CompiledEntityQuery;
use andromeda_postgresql_context_query::{entity::build_narrowed_count, entity_total::ChosenCount};
use andromeda_postgresql_pool::pool_share::PoolLane;
use andromeda_postgresql_query::{
    q_predicate::value_object_guard::{HeldObjects, Holder},
    query_names::QueryNames,
};
use andromeda_postgresql_seaquery::statement_planning::StatementPlanning;
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use sea_query::SelectStatement;
use sqlx::{Row, postgres::PgRow};

/// The query whose total is counted: what the store compiled it from and the
/// names it resolved, from which the walk behind what its guard still covers
/// is built.
pub(super) struct CountedQuery<'a> {
    /// The branch the query reads.
    pub(super) target: &'a ContextTarget,
    /// The query.
    pub(super) compiled: &'a CompiledEntityQuery,
    /// The dictionary keys the query reads.
    pub(super) names: &'a QueryNames,
}

impl EntityRepository {
    /// Run the count `chosen` names for `query` as `planning` asks and read
    /// back the total. A count whose guard trips answers no total; the
    /// guarded Attributes holding what their probe asks for are then read,
    /// the walk behind what the guard still covers counts, and the walk
    /// reading every value counts when nothing is left to guard or that guard
    /// trips too.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when no connection is free within the
    /// acquire deadline, a statement fails or returns no row, the transaction
    /// it runs in cannot begin, the narrowed walk cannot be rendered, or a
    /// count answers no total and no walk answers one in its place.
    pub(super) async fn count_total(&self, query: &CountedQuery<'_>, chosen: ChosenCount, planning: StatementPlanning) -> Result<i64, ContextStoreError> {
        if let Some(total) = self.count_matches(&chosen.count, planning).await? {
            return Ok(total);
        }
        let tripped = chosen.tripped.ok_or(StoreInvariant::UnansweredCount)?;
        let holders = self.guard_holders(&tripped.holders).await?;
        if let Some(narrowed) = build_narrowed_count(query.target, query.compiled, query.names, planning, &holders)?
            && let Some(total) = self.count_matches(&narrowed, planning).await?
        {
            return Ok(total);
        }
        self.count_matches(&tripped.every_reading, planning)
            .await?
            .ok_or_else(|| ContextStoreError::from(StoreInvariant::UnansweredCount))
    }

    /// Run a `COUNT` statement as `planning` asks, on a connection of the
    /// read share, and read back its one value, `None` where it answers no
    /// total.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when no connection is free within the
    /// acquire deadline, the statement fails or returns no row, or the
    /// transaction it runs in cannot begin.
    async fn count_matches(&self, count: &SelectStatement, planning: StatementPlanning) -> Result<Option<i64>, ContextStoreError> {
        let rows = self.reads.acquire_planned(PoolLane::Reads, planning).await?.fetch(count).await?;
        let total = rows.first().ok_or(sqlx::Error::RowNotFound)?;
        Ok(total.try_get(0)?)
    }

    /// Run the read of the guarded Attributes holding what their probe asks
    /// for and read back each one's key and whether it holds a JSON literal.
    /// It binds no value, so any plan the plan cache chooses serves it.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when no connection is free within the
    /// acquire deadline, the read fails, or a row does not read back.
    async fn guard_holders(&self, holders: &SelectStatement) -> Result<Vec<Holder>, ContextStoreError> {
        let rows = self
            .reads
            .acquire_planned(PoolLane::Reads, StatementPlanning::Cached)
            .await?
            .fetch(holders)
            .await?;
        Ok(rows.iter().map(holder).collect::<Result<Vec<Holder>, sqlx::Error>>()?)
    }
}

/// One row of the read of the guard's holders, which holds the Attribute's
/// key and whether a current instance of it holds a JSON literal.
///
/// # Errors
///
/// Returns [`sqlx::Error`] when a column does not decode.
fn holder(row: &PgRow) -> Result<Holder, sqlx::Error> {
    let holds = if row.try_get::<bool, _>(1)? {
        HeldObjects::WithLiteral
    } else {
        HeldObjects::WithoutLiteral
    };
    Ok(Holder {
        attribute: AttributeNameKey::from(row.try_get::<i32, _>(0)?),
        holds,
    })
}
