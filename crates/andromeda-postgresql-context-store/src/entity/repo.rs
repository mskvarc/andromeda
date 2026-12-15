//! The PostgreSQL entity store.
//!
//! Holds the tenant pool, the read requests' share of it, and the two
//! dictionaries every name is stored as a key of: the attribute-name dictionary the `current_attributes` rows are
//! keyed on and the entity-type-name dictionary the `entity_type_name_keys`
//! column and the rows' type keys are keyed on. A pushed-down predicate
//! resolves names to keys through them and a read resolves the keys it reads
//! back to names. Those are properties of this store, not of the policy above
//! it, which is why they live here and not in the port.
//!
//! An Entity's rows are written inside the same transaction as its Entity row,
//! so a committed write is a visible write and a reader that can see the
//! Entity can see its attributes.

use crate::error::ContextStoreError;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, entity_type_name::EntityTypeName};
use andromeda_ngsi_ld_query::ordering::result_ordering::ResultOrdering;
use andromeda_postgresql_collation::provisioned_collations::ProvisionedCollations;
use andromeda_postgresql_name_dictionary::name_lookup::NameLookup;
use andromeda_postgresql_pool::{
    idle_checkout::read_idle,
    pool_share::{PoolLane, PoolShare},
};
use andromeda_postgresql_seaquery::{statement::Statement, statement_shapes::ShapedStatement};
use sea_query::SelectStatement;
use sqlx::{
    Postgres,
    pool::PoolConnection,
    postgres::{PgPool, PgRow},
};
use std::sync::Arc;

/// Repository for persisting and querying NGSI-LD entities.
#[derive(Debug)]
pub struct EntityRepository {
    /// The tenant's connection pool, which writes and the reads a write makes
    /// run on.
    pub(super) pool: PgPool,
    /// The connections of the pool read requests may hold.
    pub(super) reads: PoolShare,
    /// The attribute-name dictionary, shared with the temporal store.
    pub(super) attribute_names: Arc<dyn NameLookup<AttributeName>>,
    /// The entity-type-name dictionary, shared with the temporal store.
    pub(super) entity_type_names: Arc<dyn NameLookup<EntityTypeName>>,
    /// ICU collations already provisioned on this tenant's database.
    pub(super) collations: ProvisionedCollations,
}

impl EntityRepository {
    /// Create a new entity repository backed by the given connection pool,
    /// its read requests drawing on `reads`.
    pub fn new(
        pool: &PgPool,
        reads: PoolShare,
        attribute_names: Arc<dyn NameLookup<AttributeName>>,
        entity_type_names: Arc<dyn NameLookup<EntityTypeName>>,
    ) -> EntityRepository {
        EntityRepository {
            pool: pool.clone(),
            reads,
            attribute_names,
            entity_type_names,
            collations: ProvisionedCollations::of_pool(pool),
        }
    }

    /// Run `statement` on an idle connection of `lane`, and once more on a
    /// probed one when the idle connection was lost.
    ///
    /// The connection is back in the pool when this returns, so the dictionary
    /// reads that assemble the rows never hold a second connection beside it.
    ///
    /// # Errors
    ///
    /// Returns the driver's error when no connection is free within the
    /// acquire deadline or the statement fails.
    pub(super) async fn fetch_on(&self, lane: PoolLane, statement: &SelectStatement) -> Result<Vec<PgRow>, sqlx::Error> {
        let read = |mut connection: PoolConnection<Postgres>| async move { statement.to_query().fetch_all(&mut *connection).await };
        match lane {
            PoolLane::Whole => read_idle(&self.pool, read).await,
            PoolLane::Reads => self.reads.read(read).await,
        }
    }

    /// Run the statement `statement` builds on an idle connection of `lane`,
    /// and once more, built again, on a probed one when the idle connection
    /// was lost.
    ///
    /// # Errors
    ///
    /// Returns the driver's error when no connection is free within the
    /// acquire deadline or the statement fails.
    pub(super) async fn fetch_shaped_on<'a>(&self, lane: PoolLane, statement: impl Fn() -> ShapedStatement<'a> + Sync) -> Result<Vec<PgRow>, sqlx::Error> {
        let statement = &statement;
        let read = |mut connection: PoolConnection<Postgres>| async move { statement().into_query().fetch_all(&mut *connection).await };
        match lane {
            PoolLane::Whole => read_idle(&self.pool, read).await,
            PoolLane::Reads => self.reads.read(read).await,
        }
    }

    /// Provision every ICU collation a clause-4.23 ordering names.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError::Collation`] when a collation cannot be
    /// created on the tenant's database.
    pub(super) async fn ensure_collations(&self, ordering: &ResultOrdering) -> Result<(), ContextStoreError> {
        for collation in ordering.terms.iter().filter_map(|term| term.collation.as_ref()) {
            self.collations.ensure(collation).await?;
        }
        Ok(())
    }
}
