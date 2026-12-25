//! The statements over the `entity_maps` control record: create, read, touch
//! the expiry, delete, and sweep. Everything here names a map by its URI; the
//! surrogate `entity_map_key` is issued by the database and resolved in-statement.

use crate::{entity_map::request_record::RequestRecord, store_fault::persistence_error};
use andromeda_entity_map::{error::EntityMapError, store::EntityMapMutation};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::entity_map::EntityMap;
use andromeda_postgresql_pool::idle_checkout::read_idle;
use andromeda_postgresql_schema::entity_map::EntityMaps;
use andromeda_postgresql_seaquery::{clock::now, statement::Statement};
use chrono::{DateTime, Utc};
use sea_query::{Expr, ExprTrait, Query, QueryStatementBuilder, SelectStatement, SimpleExpr};
use sqlx::{PgConnection, PgPool, Row};

/// The control record of a live map, as read back from `entity_maps`.
pub(crate) struct MapControlRecord {
    /// The map's expiry.
    pub(crate) expires_at: DateTime<Utc>,
    /// The columns recording the creating request, all unset when none was recorded.
    pub(crate) request: RequestRecord,
}

/// The `SELECT` resolving a map's URI to the surrogate the child tables carry.
fn entity_map_key_lookup(id: SimpleExpr) -> SelectStatement {
    let mut lookup = Query::select();
    lookup
        .column((EntityMaps::Table, EntityMaps::EntityMapKey))
        .from(EntityMaps::Table)
        .and_where(Expr::col((EntityMaps::Table, EntityMaps::Id)).eq(id));
    lookup
}

/// `(SELECT entity_maps.entity_map_key FROM entity_maps WHERE entity_maps.id = <id>)`.
pub(crate) fn entity_map_key_of(id: SimpleExpr) -> SimpleExpr {
    SimpleExpr::SubQuery(None, Box::new(entity_map_key_lookup(id).into_sub_query_statement()))
}

/// The same lookup restricted to a map that is still live at the database
/// clock: an expired map resolves to NULL, so a statement keyed on it matches
/// nothing rather than reaching into a map clause 5.5.14 says yields no
/// inference.
pub(crate) fn live_entity_map_key_of(id: SimpleExpr) -> SimpleExpr {
    let mut lookup = entity_map_key_lookup(id);
    lookup.and_where(live());
    SimpleExpr::SubQuery(None, Box::new(lookup.into_sub_query_statement()))
}

/// The predicate selecting maps that are still live at the database clock.
fn live() -> SimpleExpr {
    Expr::col((EntityMaps::Table, EntityMaps::ExpiresAt)).gt(now())
}

/// Map a rows-affected count to the policy-level outcome.
const fn mutation_outcome(rows_affected: u64) -> EntityMapMutation {
    match rows_affected {
        0 => EntityMapMutation::Missing,
        1.. => EntityMapMutation::Applied,
    }
}

/// Remove any previous map with the same identifier; the children go with it
/// through the cascading foreign keys.
pub(crate) async fn delete_map_row(connection: &mut PgConnection, id: &Identifier) -> Result<EntityMapMutation, EntityMapError> {
    let result = Query::delete()
        .from_table(EntityMaps::Table)
        .and_where(Expr::col(EntityMaps::Id).eq(id.as_str()))
        .to_owned()
        .to_query()
        .execute(connection)
        .await
        .map_err(|error| persistence_error::<EntityMapError>(error))?;
    Ok(mutation_outcome(result.rows_affected()))
}

/// Write the control record: identifier, expiry and the creating request's
/// operation and digests.
pub(crate) async fn insert_map_row(connection: &mut PgConnection, map: &EntityMap) -> Result<(), EntityMapError> {
    let request = RequestRecord::of(map.request_fingerprint.as_ref());
    let mut insert = Query::insert();
    insert
        .into_table(EntityMaps::Table)
        .columns([
            EntityMaps::Id,
            EntityMaps::ExpiresAt,
            EntityMaps::RequestKind,
            EntityMaps::QueryDigest,
            EntityMaps::InputsDigest,
            EntityMaps::WindowDigest,
        ])
        .values([
            Expr::val(map.id.as_str()),
            Expr::val(map.expires_at),
            Expr::val(request.kind),
            Expr::val(request.query_digest),
            Expr::val(request.inputs_digest),
            Expr::val(request.window_digest),
        ])
        .map_err(|error| persistence_error::<EntityMapError>(error))?;
    insert
        .to_query()
        .execute(connection)
        .await
        .map_err(|error| persistence_error::<EntityMapError>(error))?;
    Ok(())
}

/// The control record of a live map, or `None` when the map is absent or expired.
pub(crate) async fn read_live_control(pool: &PgPool, id: &Identifier) -> Result<Option<MapControlRecord>, EntityMapError> {
    let select = &Query::select()
        .column((EntityMaps::Table, EntityMaps::ExpiresAt))
        .column((EntityMaps::Table, EntityMaps::RequestKind))
        .column((EntityMaps::Table, EntityMaps::QueryDigest))
        .column((EntityMaps::Table, EntityMaps::InputsDigest))
        .column((EntityMaps::Table, EntityMaps::WindowDigest))
        .from(EntityMaps::Table)
        .and_where(Expr::col((EntityMaps::Table, EntityMaps::Id)).eq(id.as_str()))
        .and_where(live())
        .to_owned();
    let row = read_idle(pool, |mut connection| async move { select.to_query().fetch_optional(&mut *connection).await })
        .await
        .map_err(|error| persistence_error::<EntityMapError>(error))?;
    row.map(|row| {
        Ok(MapControlRecord {
            expires_at: row
                .try_get::<DateTime<Utc>, _>("expires_at")
                .map_err(|error| persistence_error::<EntityMapError>(error))?,
            request: RequestRecord {
                kind: row
                    .try_get::<Option<i16>, _>("request_kind")
                    .map_err(|error| persistence_error::<EntityMapError>(error))?,
                query_digest: row
                    .try_get::<Option<Vec<u8>>, _>("query_digest")
                    .map_err(|error| persistence_error::<EntityMapError>(error))?,
                inputs_digest: row
                    .try_get::<Option<Vec<u8>>, _>("inputs_digest")
                    .map_err(|error| persistence_error::<EntityMapError>(error))?,
                window_digest: row
                    .try_get::<Option<Vec<u8>>, _>("window_digest")
                    .map_err(|error| persistence_error::<EntityMapError>(error))?,
            },
        })
    })
    .transpose()
}

/// Move a live map's expiry.
pub(crate) async fn update_expiry(pool: &PgPool, id: &Identifier, expires_at: DateTime<Utc>) -> Result<EntityMapMutation, EntityMapError> {
    let result = Query::update()
        .table(EntityMaps::Table)
        .value(EntityMaps::ExpiresAt, expires_at)
        .and_where(Expr::col((EntityMaps::Table, EntityMaps::Id)).eq(id.as_str()))
        .and_where(live())
        .to_owned()
        .to_query()
        .execute(pool)
        .await
        .map_err(|error| persistence_error::<EntityMapError>(error))?;
    Ok(mutation_outcome(result.rows_affected()))
}

/// Remove a live map.
pub(crate) async fn delete_live(pool: &PgPool, id: &Identifier) -> Result<EntityMapMutation, EntityMapError> {
    let result = Query::delete()
        .from_table(EntityMaps::Table)
        .and_where(Expr::col((EntityMaps::Table, EntityMaps::Id)).eq(id.as_str()))
        .and_where(live())
        .to_owned()
        .to_query()
        .execute(pool)
        .await
        .map_err(|error| persistence_error::<EntityMapError>(error))?;
    Ok(mutation_outcome(result.rows_affected()))
}

/// Remove every map due at or before `cutoff`.
pub(crate) async fn delete_expired(pool: &PgPool, cutoff: DateTime<Utc>) -> Result<u64, EntityMapError> {
    let result = Query::delete()
        .from_table(EntityMaps::Table)
        .and_where(Expr::col((EntityMaps::Table, EntityMaps::ExpiresAt)).lte(cutoff))
        .to_owned()
        .to_query()
        .execute(pool)
        .await
        .map_err(|error| persistence_error::<EntityMapError>(error))?;
    Ok(result.rows_affected())
}

#[cfg(test)]
mod tests {
    use crate::entity_map::lifecycle::{entity_map_key_of, mutation_outcome};
    use andromeda_entity_map::store::EntityMapMutation;
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, Expr, ExprTrait, PostgresQueryBuilder, Query};

    #[test]
    fn the_key_lookup_is_a_qualified_scalar_subquery_on_the_unique_identifier() {
        let (sql, _) = Query::select()
            .expr(Expr::col(Alias::new("entity_id")))
            .from(Alias::new("entity_map_entries"))
            .and_where(Expr::col(Alias::new("entity_map_key")).eq(entity_map_key_of(Expr::val("urn:ngsi-ld:EntityMap:1"))))
            .build(PostgresQueryBuilder);
        assert!(
            sql.contains(r#"(SELECT "entity_maps"."entity_map_key" FROM "entity_maps" WHERE "entity_maps"."id" = $1)"#),
            "{sql}"
        );
    }

    #[test]
    fn affected_row_counts_map_to_mutation_outcomes() {
        assert_eq!(mutation_outcome(0), EntityMapMutation::Missing);
        assert_eq!(mutation_outcome(1), EntityMapMutation::Applied);
    }
}
