//! Counting the total of a compiled entity query its page does not carry
//! (clause 6.3.13), past the guard of the JSON literals its `q` compares.
//!
//! A count that walks the selection reads the Attributes it compares without
//! their JSON literal readings behind a guard, in the same statement, which
//! answers no total when some guarded Attribute holds a literal. The store
//! then reads which guarded Attributes hold one and walks again keeping the
//! literal readings of those alone, behind the guard of the rest, so an
//! Attribute holding no literal keeps the index-only count. Where every
//! guarded Attribute holds one, or a literal lands in another between the
//! read and that walk, the walk reading every literal counts. Each statement
//! is exact in its own snapshot, and none loops: at most four run.

use crate::{entity::repo::EntityRepository, error::ContextStoreError, store_invariant::StoreInvariant};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_query::entity::compiled::CompiledEntityQuery;
use andromeda_postgresql_context_query::{entity::build_narrowed_count, entity_total::ChosenCount};
use andromeda_postgresql_query::query_names::QueryNames;
use andromeda_postgresql_seaquery::statement_planning::StatementPlanning;
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use sea_query::SelectStatement;
use sqlx::Row;

/// The query whose total is counted: what the store compiled it from and the
/// names it resolved, from which the walk narrowed to the Attributes holding
/// a JSON literal is built.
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
    /// back the total. A count whose guard finds a JSON literal among the
    /// Attributes it reads without one answers no total; the Attributes
    /// holding one are then read, the walk keeping their literal readings
    /// alone counts behind the guard of the rest, and the walk reading every
    /// literal counts when no Attribute is left to guard or that guard finds
    /// a literal too.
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
        let literal = chosen.literal.ok_or(StoreInvariant::UnansweredCount)?;
        let holders = self.literal_holders(&literal.holders).await?;
        if let Some(narrowed) = build_narrowed_count(query.target, query.compiled, query.names, planning, &holders)?
            && let Some(total) = self.count_matches(&narrowed, planning).await?
        {
            return Ok(total);
        }
        self.count_matches(&literal.every_literal, planning)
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
        let rows = self.reads.acquire_planned(planning).await?.fetch(count).await?;
        let total = rows.first().ok_or(sqlx::Error::RowNotFound)?;
        Ok(total.try_get(0)?)
    }

    /// Run the read of the guarded Attributes holding a JSON literal and read
    /// back their keys. It binds no value, so any plan the plan cache chooses
    /// serves it.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when no connection is free within the
    /// acquire deadline, the read fails, or a row's key does not read back.
    async fn literal_holders(&self, holders: &SelectStatement) -> Result<Vec<AttributeNameKey>, ContextStoreError> {
        let rows = self.reads.acquire_planned(StatementPlanning::Cached).await?.fetch(holders).await?;
        Ok(rows
            .iter()
            .map(|row| row.try_get::<i32, _>(0).map(AttributeNameKey::from))
            .collect::<Result<Vec<AttributeNameKey>, sqlx::Error>>()?)
    }
}
