//! Locking the Entity whose history a mutation changes.
//!
//! Every write recording history for an Entity takes the lock of its identity
//! row first and keeps it to its commit. A write that names an instance again
//! (clause 4.5.7) can move it to a `datasetId` the attribute had no stream of,
//! in a stream it inserts. A mutation that reads the streams of the attribute
//! while such a write is under way does not see that stream, and once it holds
//! the lock it finds the instance in none of the streams it read. The lock is
//! therefore taken in a statement of its own, and only a history held locked
//! ([`LockedHistory`]) tells its streams: under read committed, the statement
//! reading them starts after the lock is granted, so it sees every stream an
//! earlier write committed, and no later write changes them before the mutation
//! commits.
//!
//! The lock comes before the claim of an instance too. A write replacing an
//! instance holds it while it waits on the claim, so a mutation that released
//! the claim first would deadlock against the write.

use crate::{error::TemporalStoreError, stored_catalog_error::StoredCatalogError};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_postgresql_schema::{current::Entities, temporal::TemporalAttributeStreams};
use andromeda_postgresql_seaquery::{branch::qualified, statement::Statement};
use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, entity_key::EntityKey};
use sea_query::{DynIden, Expr, ExprTrait, LockType, Query, SelectStatement};
use sqlx::PgConnection;

/// The history of one Entity, whose identity row the transaction holds locked
/// until it ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct LockedHistory {
    /// The key of the identity row.
    key: EntityKey,
}

impl LockedHistory {
    /// Lock the identity row of the Entity `entity_id` names in the branch
    /// `schema` names; `None` when it holds none.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalStoreError::Database`] when the statement fails and
    /// [`TemporalStoreError::StoredCatalog`] when the stored key is outside the
    /// range the database assigns.
    pub(crate) async fn of(
        connection: &mut PgConnection,
        schema: Option<&DynIden>,
        entity_id: &Identifier,
    ) -> Result<Option<LockedHistory>, TemporalStoreError> {
        let stored: Option<i64> = identity_row_lock_statement(schema, entity_id)
            .to_query_scalar()
            .fetch_optional(connection)
            .await?;
        let key = stored.map(EntityKey::try_from).transpose().map_err(StoredCatalogError::EntityKey)?;
        Ok(key.map(|key| LockedHistory { key }))
    }

    /// The key of the Entity.
    pub(crate) const fn key(self) -> EntityKey {
        self.key
    }

    /// The keys of the streams the Entity's attribute keyed `attribute` has, one
    /// for each `datasetId` it holds instances of.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalStoreError::Database`] when the statement fails.
    pub(crate) async fn attribute_streams(
        self,
        connection: &mut PgConnection,
        schema: Option<&DynIden>,
        attribute: AttributeNameKey,
    ) -> Result<Vec<i64>, TemporalStoreError> {
        Ok(attribute_streams_statement(schema, self.key, attribute)
            .to_query_scalar()
            .fetch_all(connection)
            .await?)
    }
}

/// Lock the identity row of the addressed Entity before anything is judged or
/// removed.
fn identity_row_lock_statement(schema: Option<&DynIden>, entity_id: &Identifier) -> SelectStatement {
    Query::select()
        .column(Entities::EntityKey)
        .from(qualified(schema, Entities::Table))
        .and_where(Expr::col(Entities::Id).eq(entity_id.as_str()))
        .lock(LockType::Update)
        .to_owned()
}

/// The streams of one attribute of a locked Entity, whatever `datasetId` they
/// carry: an `instanceId` names one instance across all of them.
fn attribute_streams_statement(schema: Option<&DynIden>, entity_key: EntityKey, attribute: AttributeNameKey) -> SelectStatement {
    Query::select()
        .column(TemporalAttributeStreams::StreamKey)
        .from(qualified(schema, TemporalAttributeStreams::Table))
        .and_where(Expr::col(TemporalAttributeStreams::EntityKey).eq(entity_key.get()))
        .and_where(Expr::col(TemporalAttributeStreams::AttributeNameKey).eq(attribute.get()))
        .to_owned()
}

#[cfg(test)]
mod tests {
    use crate::history_lock::{attribute_streams_statement, identity_row_lock_statement};
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, entity_key::EntityKey};
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, DynIden, IntoIden, PostgresQueryBuilder};

    fn entity() -> Identifier {
        "urn:ngsi-ld:Vehicle:1".parse().expect("a valid identifier")
    }

    fn key() -> EntityKey {
        EntityKey::try_from(7).expect("a positive key")
    }

    /// The identity row is locked by the Entity's own identifier, so the lock
    /// needs no stream of the attribute to be there yet.
    #[test]
    fn a_history_is_locked_by_the_identifier_of_its_entity_alone() {
        assert_eq!(
            identity_row_lock_statement(None, &entity()).to_string(PostgresQueryBuilder),
            r#"SELECT "entity_key" FROM "entities" WHERE "id" = 'urn:ngsi-ld:Vehicle:1' FOR UPDATE"#
        );
    }

    #[test]
    fn the_streams_of_an_attribute_are_read_by_the_key_of_the_locked_entity() {
        assert_eq!(
            attribute_streams_statement(None, key(), AttributeNameKey::from(3)).to_string(PostgresQueryBuilder),
            r#"SELECT "stream_key" FROM "temporal_attribute_streams" WHERE "entity_key" = 7 AND "attribute_name_key" = 3"#
        );
    }

    #[test]
    fn a_snapshot_branch_locks_and_reads_its_own_relations() {
        let schema: DynIden = Alias::new("snap_7").into_iden();
        for sql in [
            identity_row_lock_statement(Some(&schema), &entity()).to_string(PostgresQueryBuilder),
            attribute_streams_statement(Some(&schema), key(), AttributeNameKey::from(3)).to_string(PostgresQueryBuilder),
        ] {
            assert!(sql.contains(r#"FROM "snap_7"."#), "{sql}");
        }
    }
}
