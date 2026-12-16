//! The port every write and read path resolves interned names through.
//!
//! The store crates map expanded attribute IRIs onto the `INTEGER` key the
//! temporal catalogue, the history hypertable and the `current_attributes`
//! rows are written against, and expanded
//! entity type IRIs onto the key the `entity_type_name_keys` arrays carry. The concrete
//! dictionary is [`NameCache`](crate::name_cache::NameCache); this trait is
//! what the stores hold, so none of them depends on another.
//!
//! Resolution in the other direction, from key back to name, is what a read
//! of rows keyed on the dictionary assembles names from.
//!
//! The two operations differ in more than direction. Resolution that may mint
//! runs *inside the caller's transaction*, on the connection that transaction
//! holds: a dictionary row is part of the write that needed it, so it commits
//! and rolls back with that write, and no phase of a commit reaches into the
//! pool for a second connection while holding one. Read-only lookup takes no
//! connection and runs on the dictionary's own pool, where it sees a committed
//! snapshot.

use andromeda_ngsi_ld_lexicon::reference::NgsiLdReferenceError;
use andromeda_persistence_failure::persistence_failure::PersistenceFailure;
use andromeda_postgresql_pool::{persistence_classification::classify, saturation::is_pool_saturated};
use andromeda_postgresql_stored_values::{interned_name::InternedName, resolved_names::ResolvedNames};
use sea_query::error::Error as SeaQueryError;
use sqlx::PgConnection;
use std::{collections::HashMap, fmt::Debug};

/// Why a name resolution did not answer.
#[derive(Debug, thiserror::Error)]
pub enum NameLookupError {
    /// A connection could not be acquired from the dictionary's pool within its
    /// acquire deadline. The pool is at capacity, not broken, so the caller
    /// sheds the request as backpressure it can retry rather than as a fault.
    #[error("name dictionary connection pool saturated")]
    Saturated,
    /// A dictionary statement failed.
    #[error("name dictionary statement failed: {0}")]
    Statement(sqlx::Error),
    /// A dictionary statement could not be assembled, which a column/value arity
    /// mismatch is the only cause of.
    #[error("name dictionary statement could not be built: {0}")]
    StatementBuild(#[source] SeaQueryError),
    /// A stored `attribute_names` row holds text that the grammar of clause
    /// 4.6.2 rejects as an attribute name.
    #[error("a stored attribute_names.name is not a valid attribute name: {0}")]
    StoredAttributeName(#[source] NgsiLdReferenceError),
    /// A stored `entity_type_names` row holds text that the grammar of clause
    /// 4.6.2 rejects as an entity type name.
    #[error("a stored entity_type_names.name is not a valid entity type name: {0}")]
    StoredEntityTypeName(#[source] NgsiLdReferenceError),
}

impl NameLookupError {
    /// The backend-neutral class of this failure, for a port that cannot name
    /// the dictionary's own error.
    #[must_use]
    pub fn failure_class(&self) -> PersistenceFailure {
        match self {
            NameLookupError::Saturated => PersistenceFailure::Saturated,
            NameLookupError::Statement(error) => classify(error),
            NameLookupError::StatementBuild(_) => PersistenceFailure::StatementUnbuildable,
            NameLookupError::StoredAttributeName(_) | NameLookupError::StoredEntityTypeName(_) => PersistenceFailure::Undecodable,
        }
    }
}

// Written by hand because the variant depends on the error's content: a
// pool-acquire timeout is saturation, every other driver failure a statement
// fault, and no derive can route one source type to two variants.
impl From<sqlx::Error> for NameLookupError {
    fn from(error: sqlx::Error) -> NameLookupError {
        if is_pool_saturated(&error) {
            return NameLookupError::Saturated;
        }
        NameLookupError::Statement(error)
    }
}

/// Port for resolving interned names of type `N` to their dictionary keys.
#[async_trait::async_trait]
pub trait NameLookup<N: InternedName>: Send + Sync + Debug {
    /// Resolve names that already exist, without creating any.
    ///
    /// A name the broker has never recorded resolves to nothing. Its predicates
    /// compile to constant `FALSE`, which is correct: no projected, historical
    /// or current row can reference a dictionary entry that does not exist.
    ///
    /// # Errors
    ///
    /// Returns [`NameLookupError::Statement`] when the read fails and one of the
    /// `Stored*` variants when a stored row is unreadable.
    #[must_use = "name lookups must be awaited"]
    async fn lookup(&self, names: &[N]) -> Result<ResolvedNames<N>, NameLookupError>;

    /// Resolve names that already exist in `connection`'s transaction,
    /// without creating any, as [`NameLookup::lookup`] resolves them.
    ///
    /// The caller passes the connection its own open transaction holds, so a
    /// read that needs keys while its transaction keeps a connection never
    /// waits for a second connection of the pool.
    ///
    /// # Errors
    ///
    /// Returns [`NameLookupError::Statement`] when the read fails and one of the
    /// `Stored*` variants when a stored row is unreadable.
    #[must_use = "name lookups must be awaited"]
    async fn lookup_on(&self, connection: &mut PgConnection, names: &[N]) -> Result<ResolvedNames<N>, NameLookupError>;

    /// Resolve every name in `connection`'s transaction, minting the new ones.
    ///
    /// The caller passes the connection its own transaction holds, so the rows
    /// this creates are part of that transaction: they become visible when it
    /// commits and are gone when it rolls back.
    ///
    /// # Errors
    ///
    /// Returns [`NameLookupError::Statement`] when a statement fails and one of
    /// the `Stored*` variants when a stored row is unreadable.
    #[must_use = "name resolution must be awaited"]
    async fn resolve_or_create(&self, connection: &mut PgConnection, names: &[N]) -> Result<HashMap<N, N::Key>, NameLookupError>;

    /// Read dictionary keys back as the names they intern, without creating
    /// any.
    ///
    /// A key no committed dictionary row holds reads back as nothing. A row
    /// keyed on the dictionary is written in the transaction that interned its
    /// names, so every key a committed row holds has a committed name.
    ///
    /// # Errors
    ///
    /// Returns [`NameLookupError::Statement`] when the read fails and one of the
    /// `Stored*` variants when a stored row is unreadable.
    #[must_use = "name lookups must be awaited"]
    async fn names_of(&self, keys: &[N::Key]) -> Result<HashMap<N::Key, N>, NameLookupError>;

    /// Read dictionary keys back as the names this process holds for them,
    /// without a statement, or `None` when it does not hold every one of them,
    /// its check of the tenant schema stamp is due, or it still holds names
    /// of a schema that check found replaced.
    ///
    /// A read holding a connection of the dictionary's pool asks this first:
    /// it costs no connection, and on `None` the read hands its connection
    /// back before it asks [`NameLookup::names_of`], so it never waits for a
    /// second connection of the pool while it holds one.
    fn names_held(&self, keys: &[N::Key]) -> Option<HashMap<N::Key, N>>;

    /// Read dictionary keys back as names in `connection`'s transaction, as
    /// [`NameLookup::names_of`] reads them.
    ///
    /// The caller passes the connection its own open transaction holds, so a
    /// read that needs the names behind the rows it holds never waits for a
    /// second connection of the pool while its transaction keeps one.
    ///
    /// # Errors
    ///
    /// Returns [`NameLookupError::Statement`] when the read fails and one of the
    /// `Stored*` variants when a stored row is unreadable.
    #[must_use = "name lookups must be awaited"]
    async fn names_of_on(&self, connection: &mut PgConnection, keys: &[N::Key]) -> Result<HashMap<N::Key, N>, NameLookupError>;
}

#[cfg(test)]
mod tests {
    use crate::name_lookup::NameLookupError;

    #[test]
    fn a_pool_timeout_becomes_dictionary_saturation() {
        assert!(matches!(NameLookupError::from(sqlx::Error::PoolTimedOut), NameLookupError::Saturated));
    }

    #[test]
    fn other_driver_failures_stay_statement_failures() {
        assert!(matches!(NameLookupError::from(sqlx::Error::RowNotFound), NameLookupError::Statement(_)));
        assert!(matches!(NameLookupError::from(sqlx::Error::PoolClosed), NameLookupError::Statement(_)));
    }
}
