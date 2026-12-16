//! Direct PostgreSQL implementation of durable Context hit accounting.
//!
//! A flush's writer holds a connection of the repository's pool from the
//! moment it is handed out, so the write it runs waits for nothing but its
//! statement.

use crate::{jsonld_context::repo::JsonLdContextRepository, store_fault::persistence_failure};
use andromeda_context_registry::{
    error::ContextRegistryError,
    hit_store::{ContextHitStore, ContextHitStoreFuture, ContextHitWriter, ContextHitWriterFuture},
};
use andromeda_jsonld::hit_counter::HitDelta;
use andromeda_persistence_failure::persistence_failure::PersistenceFailure;
use andromeda_postgresql_schema::jsonld::JsonldContexts;
use andromeda_postgresql_seaquery::{
    clock::now,
    pg_array::text_array,
    pg_type::PostgresType,
    statement::Statement,
    unnest::{UnnestAliased, UnnestColumn, unnest_call},
};
use sea_query::{Expr, ExprTrait, Iden, IntoIden, Query, TableRef, UpdateStatement};
use sqlx::{Postgres, pool::PoolConnection};

/// The alias of the flushed deltas, `delta`.
#[derive(Iden, Clone, Copy)]
#[iden = "delta"]
struct Delta;

/// A flushed delta's columns.
#[derive(Iden, Clone, Copy)]
enum DeltaColumn {
    /// The Context's source URL.
    Url,
    /// The hits to add.
    Count,
}

/// The columns of the unnested deltas, in argument order.
fn delta_columns() -> [UnnestColumn; 2] {
    [
        UnnestColumn::new(DeltaColumn::Url, PostgresType::TextArray),
        UnnestColumn::new(DeltaColumn::Count, PostgresType::BigintArray),
    ]
}

/// The update adding every delta's hits to its Context; its `UNNEST` source
/// still needs the column-list alias [`delta_columns`] names.
fn delta_update(urls: &[&str], counts: Vec<i64>) -> UpdateStatement {
    let [url, count] = &delta_columns();
    let deltas = unnest_call([(url, text_array(urls)), (count, Expr::val(counts))]);
    Query::update()
        .table(JsonldContexts::Table)
        .value(
            JsonldContexts::NumberOfHits,
            Expr::col((JsonldContexts::Table, JsonldContexts::NumberOfHits)).add(Expr::col((Delta, DeltaColumn::Count))),
        )
        .value(JsonldContexts::LastUsage, now())
        .from(TableRef::FunctionCall(deltas, Delta.into_iden()))
        .and_where(Expr::col((JsonldContexts::Table, JsonldContexts::Url)).equals((Delta, DeltaColumn::Url)))
        .to_owned()
}

impl ContextHitStore for JsonLdContextRepository {
    fn hit_writer(&self) -> ContextHitWriterFuture<'_> {
        Box::pin(async move {
            let connection = self
                .pool
                .acquire()
                .await
                .map_err(|error| ContextRegistryError::from(persistence_failure(&error)))?;
            Ok(Box::new(HitWrite { connection }) as Box<dyn ContextHitWriter>)
        })
    }
}

/// The writer of one flush's hit deltas, holding the connection it writes on.
struct HitWrite {
    /// The connection the deltas are written on.
    connection: PoolConnection<Postgres>,
}

impl ContextHitWriter for HitWrite {
    fn flush_hits<'a>(&'a mut self, deltas: &'a [HitDelta]) -> ContextHitStoreFuture<'a> {
        Box::pin(async move {
            if deltas.is_empty() {
                return Ok(());
            }
            let urls: Vec<&str> = deltas.iter().map(|delta| delta.url.as_str()).collect();
            let counts = deltas
                .iter()
                .map(|delta| i64::try_from(delta.count).map_err(|error| ContextRegistryError::from(PersistenceFailure::Unencodable.record(&error))))
                .collect::<Result<Vec<i64>, ContextRegistryError>>()?;
            UnnestAliased::new(delta_update(&urls, counts))
                .with_columns(Delta, &delta_columns())
                .to_query()
                .execute(&mut *self.connection)
                .await
                .map_err(|error| ContextRegistryError::from(persistence_failure(&error)))?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::jsonld_context::hit_store::delta_update;
    use sea_query::PostgresQueryBuilder;

    #[test]
    fn the_hits_of_every_delta_are_added_to_the_context_with_the_same_url_in_one_statement() {
        let (sql, values) = delta_update(&["https://example.com/a"], vec![3]).build(PostgresQueryBuilder);
        assert!(
            sql.starts_with(
                r#"UPDATE "jsonld_contexts" SET "number_of_hits" = "jsonld_contexts"."number_of_hits" + "delta"."count", "last_usage" = NOW() FROM UNNEST("#
            ),
            "{sql}"
        );
        assert!(sql.contains(r#") AS "delta" WHERE "jsonld_contexts"."url" = "delta"."url""#), "{sql}");
        pretty_assertions::assert_eq!(values.0.len(), 2, "the urls and the counts are one bound array each: {sql}");
    }
}
