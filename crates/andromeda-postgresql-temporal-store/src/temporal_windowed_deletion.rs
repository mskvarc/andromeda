//! Windowed temporal history deletion (the `temporal_delete_by_query`
//! extension).
//!
//! The streams the request scopes are resolved first, from
//! `temporal_attribute_streams` joined to `attribute_names` (the entity keys,
//! the attribute `drop`/`keep`, and the `datasetId` filter), and the `DELETE`
//! over `attribute_history` binds them as values, with the time window applied
//! directly on the history row's axis column: on a converted chunk TimescaleDB
//! narrows the compressed batches a statement decompresses only by bound values
//! on the segmenting stream key and the axis column's min/max summary, and a
//! subquery would have it decompress every batch of the chunk. The window bounds
//! are half-open and lower-inclusive, matching the temporal query's stage-1
//! semantics exactly (`Before` -> `< to`, `After` -> `>= from`, `Between` ->
//! `>= from AND < to`), so a delete removes exactly the instances a query over
//! the same window would return.
//!
//! Like [`crate::temporal_entity_deletion`], the hypertable carries no foreign
//! key back to the catalogue, so the sequence is stated here inside one
//! transaction: lock the entities, resolve the streams, release the claims of
//! the instances in the window, delete the instances, optionally remove the
//! now-empty streams (only for an unbounded `deleteAll`, the clause 5.6.13
//! equivalent), and prune the shapes no instance left in a stream carries.
//! A window that cuts through a compressed batch has that batch decompressed,
//! in proportion to what the request removes, so the transaction lifts the
//! decompression limit for itself.

use crate::{
    claim_release::release_removed_claims,
    decompression_allowance::allow_confined_decompression,
    error::TemporalStoreError,
    repo::TemporalRepository,
    stored_catalog_error::StoredCatalogError,
    stream_census::counted_stream_removal,
    stream_shape_pruning::prune_stream_shapes,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_query::temporal::{
    history_delete::{AttributeDeleteScope, TemporalHistoryDeleteScope},
    window::TemporalWindow,
};
use andromeda_postgresql_branch::schema_iden;
use andromeda_postgresql_pool::idle_checkout::{begin_idle, read_idle};
use andromeda_postgresql_query::{dataset_predicate::dataset_condition, history_source::axis::axis_window};
use andromeda_postgresql_schema::{
    current::Entities,
    temporal::{AttributeHistory, TemporalAttributeStreams},
};
use andromeda_postgresql_seaquery::{
    aggregate::count_all,
    branch::qualified,
    pg_array::{is_any_of, is_none_of},
    statement::Statement,
    transaction::TransactionStart,
};
use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, resolved_names::ResolvedNames};
use andromeda_postgresql_temporal_query::alias::{Ah, S, Te};
use iri_rs::IriBuf;
use sea_query::{Condition, DeleteStatement, DynIden, Expr, ExprTrait, Iden, LockType, Order, Query, SelectStatement};
use sqlx::{PgConnection, Row};

/// The count of history instances the window and scope select.
#[derive(Iden, Clone, Copy)]
#[iden = "matched"]
struct Matched;

impl TemporalRepository {
    /// Count the history instances a windowed delete-by-query would remove.
    ///
    /// The same predicate the delete runs, under `COUNT`, so the bound check
    /// sees exactly what the delete would remove.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalStoreError::Database`] when the count statement fails
    /// and [`TemporalStoreError::StoredCatalog`] when the returned count is
    /// outside the unsigned range a row count occupies.
    pub async fn count_windowed_history(
        &self,
        target: &ContextTarget,
        entity_ids: &[Identifier],
        scope: &TemporalHistoryDeleteScope,
    ) -> Result<u64, TemporalStoreError> {
        if entity_ids.is_empty() {
            return Ok(0);
        }
        let schema = &schema_iden(target);
        let attributes = &self.scoped_attributes(scope).await?;
        let matched = read_idle(&self.pool, |mut connection| async move {
            let stream_keys = matching_stream_keys(&mut connection, schema.as_ref(), entity_ids, scope, attributes).await?;
            if stream_keys.is_empty() {
                return Ok(0);
            }
            let row = windowed_count_statement(schema.as_ref(), &stream_keys, &scope.window)
                .to_query()
                .fetch_one(&mut *connection)
                .await?;
            row.try_get::<i64, _>("matched")
        })
        .await?;
        Ok(u64::try_from(matched).map_err(|_| StoredCatalogError::NegativeCount { count: matched })?)
    }

    /// Delete the history instances a windowed delete-by-query selects and
    /// return how many were removed.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalStoreError::Database`] when a statement fails.
    pub async fn delete_windowed_history(
        &self,
        target: &ContextTarget,
        entity_ids: &[Identifier],
        scope: &TemporalHistoryDeleteScope,
    ) -> Result<u64, TemporalStoreError> {
        if entity_ids.is_empty() {
            return Ok(0);
        }
        let mut tx = begin_idle(&self.pool, &TransactionStart::default()).await?;
        let schema = schema_iden(target);

        // Lock the addressed entities so a concurrent temporal write cannot
        // interleave a new instant into the window mid-delete.
        lock_entities_statement(schema.as_ref(), entity_ids).to_query().execute(&mut *tx).await?;

        let attributes = self.scoped_attributes(scope).await?;
        let stream_keys = matching_stream_keys(&mut tx, schema.as_ref(), entity_ids, scope, &attributes).await?;
        if stream_keys.is_empty() {
            tx.rollback().await?;
            return Ok(0);
        }
        allow_confined_decompression(&mut tx).await?;
        release_removed_claims(&mut tx, schema.as_ref(), &stream_keys, |streams| windowed_rows(streams, &scope.window)).await?;
        let removed = windowed_delete_statement(schema.as_ref(), &stream_keys, &scope.window)
            .to_query()
            .execute(&mut *tx)
            .await?
            .rows_affected();

        // Only an unbounded `deleteAll` empties the scoped streams outright; a
        // bounded window removes a slice and the stream still holds instants
        // outside it, so its catalogue row stays (clause 5.6.13 equivalent).
        if scope.empties_streams() {
            counted_stream_removal(schema.as_ref(), empty_stream_cleanup_statement(schema.as_ref(), &stream_keys))
                .map_err(TemporalStoreError::StatementBuild)?
                .to_query()
                .execute(&mut *tx)
                .await?;
        }
        prune_stream_shapes(&mut tx, schema.as_ref(), &stream_keys).await?;
        tx.commit().await?;
        Ok(removed)
    }
}

/// Lock the identity rows of the addressed Entities before any history is
/// removed, in identifier order, the order every transaction writing several
/// Entities locks them in: two that hold a row each and wait for the other's
/// would deadlock.
fn lock_entities_statement(schema: Option<&DynIden>, entity_ids: &[Identifier]) -> SelectStatement {
    Query::select()
        .column(Entities::EntityKey)
        .from(qualified(schema, Entities::Table))
        .and_where(is_any_of(Expr::col(Entities::Id), entity_ids.iter().map(Identifier::to_string)))
        .order_by(Entities::Id, Order::Asc)
        .lock(LockType::Update)
        .to_owned()
}

impl TemporalRepository {
    /// The dictionary keys of the attributes `scope` drops or keeps, read
    /// through the shared dictionary cache: a name never recorded has no key
    /// and so no stream to drop or to spare.
    async fn scoped_attributes(&self, scope: &TemporalHistoryDeleteScope) -> Result<ResolvedNames<AttributeName>, TemporalStoreError> {
        let names: Vec<AttributeName> = match &scope.attributes {
            AttributeDeleteScope::All => return Ok(ResolvedNames::default()),
            AttributeDeleteScope::Drop(iris) | AttributeDeleteScope::Keep(iris) => iris.iter().filter_map(|iri| iri.as_str().parse().ok()).collect(),
        };
        Ok(self.attribute_names.lookup(&names).await?)
    }
}

/// The keys of the streams the request scopes, its attributes resolved to
/// `attributes`.
async fn matching_stream_keys(
    connection: &mut PgConnection,
    schema: Option<&DynIden>,
    entity_ids: &[Identifier],
    scope: &TemporalHistoryDeleteScope,
    attributes: &ResolvedNames<AttributeName>,
) -> Result<Vec<i64>, sqlx::Error> {
    matching_streams_query(schema, entity_ids, scope, attributes)
        .to_query_scalar()
        .fetch_all(connection)
        .await
}

/// The streams the request scopes: those of the addressed entities that carry a
/// targeted attribute, by the dictionary key in `attributes`, and a selected
/// `datasetId`.
fn matching_streams_query(
    schema: Option<&DynIden>,
    entity_ids: &[Identifier],
    scope: &TemporalHistoryDeleteScope,
    attributes: &ResolvedNames<AttributeName>,
) -> SelectStatement {
    let owning_entities = Query::select()
        .column((Te, Entities::EntityKey))
        .from(qualified(schema, Entities::Table).alias(Te))
        .and_where(is_any_of(Expr::col((Te, Entities::Id)), entity_ids.iter().map(Identifier::to_string)))
        .to_owned();

    let mut streams = Query::select();
    streams
        .column((S, TemporalAttributeStreams::StreamKey))
        .from(qualified(schema, TemporalAttributeStreams::Table).alias(S))
        .and_where(Expr::col((S, TemporalAttributeStreams::EntityKey)).in_subquery(owning_entities));

    let attribute = Expr::col((S, TemporalAttributeStreams::AttributeNameKey));
    let keys = |iris: &[IriBuf]| attributes.keys_of(iris.iter().map(IriBuf::as_str)).into_iter().map(AttributeNameKey::get);
    match &scope.attributes {
        AttributeDeleteScope::All => {}
        AttributeDeleteScope::Drop(iris) => {
            streams.and_where(is_any_of(attribute, keys(iris)));
        }
        AttributeDeleteScope::Keep(iris) => {
            streams.and_where(is_none_of(attribute, keys(iris)));
        }
    }

    streams.cond_where(dataset_condition(&Expr::col((S, TemporalAttributeStreams::DatasetKey)), &scope.dataset));

    streams.take()
}

/// The history row under `ah` in one of `stream_keys` and inside the window, as
/// the temporal query bounds it: the history rows the request removes. An
/// unbounded window removes every row of the streams.
fn windowed_rows(stream_keys: &[i64], window: &TemporalWindow) -> Condition {
    Condition::all()
        .add(is_any_of(Expr::col((Ah, AttributeHistory::StreamKey)), stream_keys.iter().copied()))
        .add(axis_window(Ah, window.timeproperty, &window.interval))
}

/// Count the history instances the streams and window select.
///
/// Without a window the count names no column but the stream key, as the
/// delete does, its empty window rendering as a `TRUE` the planner folds
/// away, so it reads each stream of a rowstore chunk through the `createdAt`
/// stream index, which holds every row of a stream, deletions included, and
/// decompresses no batch of a converted chunk that it does not count.
fn windowed_count_statement(schema: Option<&DynIden>, stream_keys: &[i64], window: &TemporalWindow) -> SelectStatement {
    Query::select()
        .expr_as(count_all(), Matched)
        .from(qualified(schema, AttributeHistory::Table).alias(Ah))
        .cond_where(windowed_rows(stream_keys, window))
        .to_owned()
}

/// Delete the history instances the streams and window select.
fn windowed_delete_statement(schema: Option<&DynIden>, stream_keys: &[i64], window: &TemporalWindow) -> DeleteStatement {
    Query::delete()
        .from_table(qualified(schema, AttributeHistory::Table).alias(Ah))
        .cond_where(windowed_rows(stream_keys, window))
        .to_owned()
}

/// Remove the scoped streams left empty by an unbounded `deleteAll`.
///
/// Guarded against any stream that still has a history row so a stream with a
/// surviving instant is never removed, which keeps the cleanup safe even if a
/// concurrent writer slipped a row in before the entity lock was taken. The
/// guard binds the resolved streams inside the probe as well: correlated
/// alone, the planner reads every history row of the relation to hash it.
/// The probe names the stream alone, so a deletion counts as a surviving row,
/// and reads each stream through the `createdAt` stream index, which holds
/// every row of a stream.
fn empty_stream_cleanup_statement(schema: Option<&DynIden>, stream_keys: &[i64]) -> DeleteStatement {
    let surviving_history = Query::select()
        .expr(Expr::val(1))
        .from(qualified(schema, AttributeHistory::Table).alias(Ah))
        .and_where(is_any_of(Expr::col((Ah, AttributeHistory::StreamKey)), stream_keys.iter().copied()))
        .and_where(Expr::col((Ah, AttributeHistory::StreamKey)).equals((TemporalAttributeStreams::Table, TemporalAttributeStreams::StreamKey)))
        .to_owned();
    Query::delete()
        .from_table(qualified(schema, TemporalAttributeStreams::Table))
        .and_where(is_any_of(Expr::col(TemporalAttributeStreams::StreamKey), stream_keys.iter().copied()))
        .and_where(Expr::exists(surviving_history).not())
        .to_owned()
}

#[cfg(test)]
mod tests {
    use crate::temporal_windowed_deletion::{
        empty_stream_cleanup_statement,
        lock_entities_statement,
        matching_streams_query,
        windowed_count_statement,
        windowed_delete_statement,
    };
    use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time::date_time::NgsiLdDateTime, time_prop::TimeProp};
    use andromeda_ngsi_ld_query::{
        dataset_selector::DatasetFilter,
        temporal::{
            history_delete::{AttributeDeleteScope, TemporalHistoryDeleteScope},
            window::{TemporalWindow, TimeInterval},
        },
    };
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, resolved_names::ResolvedNames};
    use chrono::{DateTime, Utc};
    use iri_rs::IriBuf;
    use pretty_assertions::assert_eq;
    use sea_query::PostgresQueryBuilder;

    fn instant(raw: &str) -> DateTime<Utc> {
        raw.parse::<NgsiLdDateTime>().expect("valid instant").get()
    }

    fn ids() -> Vec<Identifier> {
        vec!["urn:ngsi-ld:Vehicle:1".parse().expect("valid URI")]
    }

    /// A commit and the history drain lock their Entities in identifier order,
    /// whatever order a request names them in.
    #[test]
    fn the_addressed_entities_are_locked_in_identifier_order() {
        assert_eq!(
            lock_entities_statement(None, &ids()).to_string(PostgresQueryBuilder),
            r#"SELECT "entity_key" FROM "entities" WHERE "id" = 'urn:ngsi-ld:Vehicle:1' ORDER BY "id" ASC FOR UPDATE"#
        );
    }

    fn iri(value: &str) -> IriBuf {
        IriBuf::new(value.to_string()).expect("valid IRI")
    }

    fn scope(attributes: AttributeDeleteScope, dataset: DatasetFilter, interval: TimeInterval, delete_all: bool) -> TemporalHistoryDeleteScope {
        TemporalHistoryDeleteScope {
            attributes,
            dataset,
            window: TemporalWindow::builder().interval(interval).timeproperty(TimeProp::Observed).build(),
            delete_all,
        }
    }

    fn delete_sql(scope: &TemporalHistoryDeleteScope) -> String {
        windowed_delete_statement(None, &[1, 2], &scope.window).to_string(PostgresQueryBuilder)
    }

    /// The dictionary knows `speed` under key 7.
    fn streams_sql(scope: &TemporalHistoryDeleteScope) -> String {
        let attributes = ResolvedNames::from_pairs([("https://example.com/speed".parse().expect("valid attribute name"), AttributeNameKey::from(7))]);
        matching_streams_query(None, &ids(), scope, &attributes).to_string(PostgresQueryBuilder)
    }

    /// Clause 4.11 defaults the axis to `observedAt`; each time property filters
    /// its own column alone, matching stage 1.
    #[test]
    fn each_time_property_filters_its_own_column() {
        let expected = [
            (TimeProp::Observed, r#""ah"."observed_at" >="#),
            (TimeProp::Created, r#""ah"."created_at" >="#),
            (TimeProp::Modified, r#""ah"."modified_at" >="#),
            (TimeProp::Deleted, r#""ah"."deleted_at" >="#),
        ];
        for (prop, column) in expected {
            let mut scope = scope(
                AttributeDeleteScope::All,
                DatasetFilter::Unfiltered,
                TimeInterval::After(instant("2024-01-01T00:00:00Z")),
                false,
            );
            scope.window = TemporalWindow::builder().interval(scope.window.interval).timeproperty(prop).build();
            let sql = delete_sql(&scope);
            assert!(sql.contains(column), "{prop}: {sql}");
            assert!(!sql.contains("COALESCE"), "{prop}: {sql}");
        }
    }

    /// Window inclusivity matches stage 1: `After` is `>=`, `Before` is `<`,
    /// `Between` is `>=` and `<`.
    #[test]
    fn the_window_bounds_are_half_open_and_lower_inclusive() {
        let after = delete_sql(&scope(
            AttributeDeleteScope::All,
            DatasetFilter::Unfiltered,
            TimeInterval::After(instant("2024-01-01T00:00:00Z")),
            false,
        ));
        assert!(after.contains(">="), "{after}");
        let before = delete_sql(&scope(
            AttributeDeleteScope::All,
            DatasetFilter::Unfiltered,
            TimeInterval::Before(instant("2024-01-01T00:00:00Z")),
            false,
        ));
        assert!(before.contains('<') && !before.contains("<="), "{before}");
        let between = delete_sql(&scope(
            AttributeDeleteScope::All,
            DatasetFilter::Unfiltered,
            TimeInterval::Between {
                from: instant("2024-01-01T00:00:00Z"),
                to: instant("2024-06-01T00:00:00Z"),
            },
            false,
        ));
        assert!(between.contains(">="), "{between}");
        assert!(between.contains('<'), "{between}");
    }

    /// `drop` renders `IN`, `keep` renders `NOT IN`, and neither is absent.
    #[test]
    fn the_attribute_scope_renders_in_not_in_or_nothing() {
        let drop = streams_sql(&scope(
            AttributeDeleteScope::Drop(vec![iri("https://example.com/speed")]),
            DatasetFilter::Unfiltered,
            TimeInterval::Unbounded,
            false,
        ));
        assert!(drop.contains(r#""s"."attribute_name_key" = 7"#), "{drop}");
        let keep = streams_sql(&scope(
            AttributeDeleteScope::Keep(vec![iri("https://example.com/speed")]),
            DatasetFilter::Unfiltered,
            TimeInterval::Unbounded,
            false,
        ));
        assert!(keep.contains(r#""s"."attribute_name_key" <> 7"#), "{keep}");
        let all = streams_sql(&scope(AttributeDeleteScope::All, DatasetFilter::Unfiltered, TimeInterval::Unbounded, false));
        assert!(!all.contains("\"an\".\"name\""), "{all}");
    }

    /// The dataset filter renders the grain key's equality to the empty string,
    /// its membership in the named datasets with or without the empty string,
    /// or nothing.
    #[test]
    fn the_dataset_filter_renders_its_predicate() {
        let default_only = streams_sql(&scope(AttributeDeleteScope::All, DatasetFilter::DefaultOnly, TimeInterval::Unbounded, false));
        assert!(default_only.contains(r#""s"."dataset_key" = ('')"#), "{default_only}");
        let named = streams_sql(&scope(
            AttributeDeleteScope::All,
            DatasetFilter::NamedOnly(vec!["urn:ngsi-ld:Dataset:1".parse().expect("valid URI")]),
            TimeInterval::Unbounded,
            false,
        ));
        assert!(named.contains(r#""s"."dataset_key" = 'urn:ngsi-ld:Dataset:1'"#), "{named}");
        let both = streams_sql(&scope(
            AttributeDeleteScope::All,
            DatasetFilter::DefaultOrNamed(vec!["urn:ngsi-ld:Dataset:1".parse().expect("valid URI")]),
            TimeInterval::Unbounded,
            false,
        ));
        assert!(both.contains(r#""s"."dataset_key" = ANY(ARRAY ['urn:ngsi-ld:Dataset:1',''])"#), "{both}");
        let unfiltered = streams_sql(&scope(AttributeDeleteScope::All, DatasetFilter::Unfiltered, TimeInterval::Unbounded, false));
        assert!(!unfiltered.contains("\"dataset_id\""), "{unfiltered}");
    }

    #[test]
    fn the_delete_binds_the_resolved_streams_as_values_and_returns_nothing() {
        let sql = delete_sql(&scope(
            AttributeDeleteScope::All,
            DatasetFilter::Unfiltered,
            TimeInterval::After(instant("2024-01-01T00:00:00Z")),
            false,
        ));
        assert_eq!(
            sql,
            concat!(
                r#"DELETE FROM "attribute_history" AS "ah" WHERE "ah"."stream_key" = ANY(ARRAY [1,2]) "#,
                r#"AND "ah"."observed_at" >= '2024-01-01 00:00:00.000000 +00:00'"#
            )
        );
    }

    #[test]
    fn the_count_reads_exactly_the_instances_the_delete_removes() {
        let window = scope(
            AttributeDeleteScope::All,
            DatasetFilter::Unfiltered,
            TimeInterval::Before(instant("2024-01-01T00:00:00Z")),
            false,
        )
        .window;
        let predicate = r#"WHERE "ah"."stream_key" = 3 AND "ah"."observed_at" < '2024-01-01 00:00:00.000000 +00:00'"#;
        let count = windowed_count_statement(None, &[3], &window).to_string(PostgresQueryBuilder);
        let delete = windowed_delete_statement(None, &[3], &window).to_string(PostgresQueryBuilder);
        assert_eq!(count, format!(r#"SELECT COUNT(*) AS "matched" FROM "attribute_history" AS "ah" {predicate}"#));
        assert_eq!(delete, format!(r#"DELETE FROM "attribute_history" AS "ah" {predicate}"#));
    }

    /// The delete removes a converted chunk's compressed batches whole only
    /// when every condition names the segmenting `stream_key`, and the count
    /// shares its predicate. The empty window renders as `TRUE`, which names
    /// no column and which the planner folds away.
    #[test]
    fn without_a_window_the_count_and_the_delete_name_the_streams_alone() {
        let window = scope(AttributeDeleteScope::All, DatasetFilter::Unfiltered, TimeInterval::Unbounded, true).window;
        let predicate = r#"WHERE "ah"."stream_key" = ANY(ARRAY [1,2]) AND TRUE"#;
        let count = windowed_count_statement(None, &[1, 2], &window).to_string(PostgresQueryBuilder);
        let delete = windowed_delete_statement(None, &[1, 2], &window).to_string(PostgresQueryBuilder);
        assert_eq!(count, format!(r#"SELECT COUNT(*) AS "matched" FROM "attribute_history" AS "ah" {predicate}"#));
        assert_eq!(delete, format!(r#"DELETE FROM "attribute_history" AS "ah" {predicate}"#));
    }

    #[test]
    fn empty_stream_cleanup_probes_the_surviving_history_of_each_resolved_stream() {
        let sql = empty_stream_cleanup_statement(None, &[4, 5]).to_string(PostgresQueryBuilder);
        assert_eq!(
            sql,
            concat!(
                r#"DELETE FROM "temporal_attribute_streams" WHERE "stream_key" = ANY(ARRAY [4,5]) AND (NOT EXISTS(SELECT 1 FROM "attribute_history" AS "ah""#,
                r#" WHERE "ah"."stream_key" = ANY(ARRAY [4,5]) AND "ah"."stream_key" = "temporal_attribute_streams"."stream_key"))"#
            )
        );
    }
}
