//! A page of a compiled entity query built for its read: the names its
//! statements read by, and what is read before its statement is rendered.
//!
//! The census counts of the attributes the page weighs its index by and the
//! reach of an ordering nearest an `orderFrom` reference first are each read
//! once, before the page statement, and the built page is then read either
//! heads first or with its rows in one statement.

use crate::{entity::repo::EntityRepository, error::ContextStoreError};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_query::{count_policy::CountPolicy, entity::compiled::CompiledEntityQuery, page_window::PageWindow};
use andromeda_postgresql_branch::schema_iden;
use andromeda_postgresql_context_query::{
    entity::{self as entity_sql, EntityQuery},
    filter_reads::counted_attributes,
    horizon_read::{FARTHEST_COLUMN, MATCHED_COLUMN, horizon_read},
};
use andromeda_postgresql_pool::pool_share::PoolLane;
use andromeda_postgresql_query::{
    attribute_carriers::{AttributeCarriers, CountedInstances, carriers_query},
    ordering::ordering_reach::OrderingReach,
    query_names::QueryNames,
};
use andromeda_postgresql_schema::census::AttributeCensus;
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use sea_query::Iden;
use sqlx::{Row, postgres::PgRow};

/// A page of a compiled query built for its read.
pub(super) struct BuiltPage {
    /// The dictionary keys the page's statements read, with the census
    /// counts the page weighed its index by.
    pub(super) names: QueryNames,
    /// The page's statements.
    pub(super) built: EntityQuery,
}

impl EntityRepository {
    /// The page of `compiled` over `window`, its total as `count` asks,
    /// built for its read in the branch `target` names: its collations
    /// provisioned, its names resolved, and the census counts and the reach
    /// of its ordering read where it reads them.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when a collation cannot be provisioned,
    /// a name cannot be resolved, the census or the nearest matches cannot be
    /// read, or the statement cannot be rendered from the compiled query.
    pub(super) async fn built_page(
        &self,
        target: &ContextTarget,
        compiled: &CompiledEntityQuery,
        window: &PageWindow,
        count: CountPolicy,
    ) -> Result<BuiltPage, ContextStoreError> {
        self.ensure_collations(&compiled.ordering).await?;
        let names = self.resolve_names(compiled).await?;
        let names = self.with_census_counts(target, compiled, window, count, names).await?;
        let reach = self.ordering_reach(target, compiled, window, count, &names).await?;
        let built = entity_sql::build_query(target, compiled, window, count, &names, reach)?;
        Ok(BuiltPage { names, built })
    }

    /// How much of its selection the page of `compiled` over `window`, its
    /// total as `count` asks, sorts: within the horizon a read of its nearest
    /// matches found, in the branch `target` names, when the page is ordered
    /// nearest an `orderFrom` reference first and the read kept as many
    /// matches as the window needs; the whole selection otherwise.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when the read cannot be rendered, no
    /// connection is free within the acquire deadline, or the read fails or
    /// returns no row.
    async fn ordering_reach(
        &self,
        target: &ContextTarget,
        compiled: &CompiledEntityQuery,
        window: &PageWindow,
        count: CountPolicy,
        names: &QueryNames,
    ) -> Result<OrderingReach, ContextStoreError> {
        let Some(read) = horizon_read(target, compiled, window, count, names)? else {
            return Ok(OrderingReach::Whole);
        };
        let rows = self.reads.acquire_planned(PoolLane::Reads, read.planning).await?.fetch(&read.select).await?;
        let row = rows.first().ok_or(sqlx::Error::RowNotFound)?;
        let matched: i64 = row.try_get(MATCHED_COLUMN)?;
        let farthest: Option<f64> = row.try_get(FARTHEST_COLUMN)?;
        Ok(OrderingReach::read(read.need, matched, farthest))
    }

    /// `names` with the census counts of the attributes the page of
    /// `compiled` over `window`, its total as `count` asks, reads them for
    /// ([`counted_attributes`]), read from the branch `target` names: the
    /// keyed conjuncts of `q` when two or more of them contend for the page's
    /// index, and the attributes `attrs` names beside a keyed term or on a
    /// geo page. Left without counts when the page reads none.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when no connection is free within the
    /// acquire deadline or the census read fails.
    async fn with_census_counts(
        &self,
        target: &ContextTarget,
        compiled: &CompiledEntityQuery,
        window: &PageWindow,
        count: CountPolicy,
        mut names: QueryNames,
    ) -> Result<QueryNames, ContextStoreError> {
        let keys = counted_attributes(compiled, &names, window, count);
        if keys.is_empty() {
            return Ok(names);
        }
        let rows = self.fetch_on(PoolLane::Reads, &carriers_query(schema_iden(target).as_ref(), &keys)).await?;
        let counted = rows.iter().map(census_count).collect::<Result<Vec<_>, sqlx::Error>>()?;
        // A ledger summing below zero counts nothing, so its attribute is left
        // uncounted rather than read as having no instance.
        let covered: Vec<AttributeNameKey> = keys
            .iter()
            .copied()
            .filter(|key| !counted.iter().any(|(counted_key, instances)| counted_key == key && instances.is_none()))
            .collect();
        let counts = counted.into_iter().filter_map(|(key, instances)| instances.map(|count| (key, count)));
        names.carriers = AttributeCarriers::new(&covered, counts);
        Ok(names)
    }
}

/// One row of the census read: an attribute and the instances counted of it,
/// `None` for a ledger summing below zero, which counts nothing.
///
/// # Errors
///
/// Returns [`sqlx::Error`] when the row lacks either column.
fn census_count(row: &PgRow) -> Result<(AttributeNameKey, Option<u64>), sqlx::Error> {
    let attribute: i32 = row.try_get(Iden::to_string(&AttributeCensus::AttributeNameKey).as_str())?;
    let instances: i64 = row.try_get(Iden::to_string(&CountedInstances).as_str())?;
    Ok((AttributeNameKey::from(attribute), u64::try_from(instances).ok()))
}
