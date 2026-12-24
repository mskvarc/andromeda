//! Operator retention: ageing temporal storage out, never NGSI-LD deletion.
//!
//! Retention is a storage decision an operator takes about their own tenant,
//! and the specification knows nothing about it. A chunk dropped here is data
//! leaving storage, not a Temporal Evolution deletion (clause 5.6.16): no
//! tombstone is recorded, no notification is raised, and a temporal query that
//! afterwards finds nothing is answering about storage the operator chose not
//! to keep. Retention is therefore off unless an operator turns it on.
//!
//! The sweep has five parts, in order: attribute history chunks older than the
//! horizon are dropped, and with them the stream buckets of `observedAt` that
//! only their rows grew, the stream shapes no retained instance carries are
//! pruned, the Scope events no instance retained after the horizon is read
//! under are deleted, the streams and Temporal Evolutions whose history left
//! with them are garbage-collected, and the claims of instances that left are
//! released. Each statement runs in a transaction of its own with no statement
//! timeout: it removes however much has aged out, and no request waits on it.
//!
//! Scope history is not dropped by age. Clause 4.18 keeps a Scope valid "from
//! the time it has been set until the time it has been explicitly removed", so
//! the event that set the Scope in force at the cutoff decides which Entities
//! a `scopeQ` selects over any window after it, however old the event is. The
//! sweep deletes only the events superseded at or before the cutoff on both
//! the `recorded_at` and the `observedAt` axis, which keeps per Entity the
//! state in force at the cutoff on each; `createdAt` and `modifiedAt` order
//! every Scope event as `recorded_at` does, and `deletedAt` carries no Scope.
//! An Entity whose attribute history has left storage altogether keeps no
//! instance to read under a Scope, so its Scope events go once all of them lie
//! behind the cutoff.

use crate::{
    error::TemporalStoreError,
    evolution_vacancy::evolution_vacancy_statement,
    repo::TemporalRepository,
    statement_timeout_allowance::allow_unbounded_statements,
    stream_census::counted_stream_removal,
};
use andromeda_postgresql_schema::{
    current::Entities,
    temporal::{AttributeHistory, ScopeHistory, TemporalAttributeStreams, TemporalStreamBuckets},
};
use andromeda_postgresql_seaquery::{
    open_instant::or_end_of_time,
    pg_array::is_any_of,
    statement::Statement,
    timescale::{drop_chunks, oldest_chunk_start},
};
use andromeda_postgresql_stored_form::entity_sides::holds_evolution;
use andromeda_postgresql_temporal_query::alias::{Ah, S};
use chrono::{DateTime, TimeDelta, Utc};
use sea_query::{Condition, DeleteStatement, Expr, ExprTrait, Iden, LockType, Order, Query, SelectStatement};
use thiserror::Error;

/// The `scope_history` alias inside a garbage-collection subquery.
#[derive(Iden, Clone, Copy)]
#[iden = "sh"]
struct Sh;

/// The `scope_history` alias of a later Scope event that supersedes the one
/// the sweep considers.
#[derive(Iden, Clone, Copy)]
#[iden = "sn"]
struct Sn;

/// The attribute history hypertable the sweep drops chunks of.
const ATTRIBUTE_HISTORY: &str = "attribute_history";

/// The axes a Scope event must be superseded on before the sweep deletes it.
const SUPERSEDED_AXES: [ScopeHistory; 2] = [ScopeHistory::RecordedAt, ScopeHistory::ObservedAt];

/// Whether an operator has asked for temporal storage to be aged out.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TemporalRetention {
    /// Nothing is ever dropped. This is what a broker does unless configured.
    #[default]
    Disabled,
    /// Storage older than the horizon is dropped on every sweep.
    Enabled {
        /// How far back storage is kept.
        horizon: TemporalRetentionHorizon,
    },
}

/// How far back an operator keeps temporal storage.
///
/// The horizon is a positive span: a zero or negative one would place the
/// cutoff at or after the present and drop history the broker is still writing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TemporalRetentionHorizon(TimeDelta);

impl TemporalRetentionHorizon {
    /// Accept a configured retention span.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalRetentionHorizonInvalid`] when the span is not positive.
    pub fn new(span: TimeDelta) -> Result<TemporalRetentionHorizon, TemporalRetentionHorizonInvalid> {
        if span > TimeDelta::zero() {
            Ok(TemporalRetentionHorizon(span))
        } else {
            Err(TemporalRetentionHorizonInvalid)
        }
    }

    /// The instant before which storage is dropped.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalRetentionHorizonInvalid`] when subtracting the span
    /// from the given instant leaves the representable range.
    pub fn cutoff(self, now: DateTime<Utc>) -> Result<DateTime<Utc>, TemporalRetentionHorizonInvalid> {
        now.checked_sub_signed(self.0).ok_or(TemporalRetentionHorizonInvalid)
    }

    /// The instant a chunk whose range ends at `range_end` falls behind the
    /// horizon and is dropped, `None` past the representable range.
    pub(crate) fn due_at(self, range_end: DateTime<Utc>) -> Option<DateTime<Utc>> {
        range_end.checked_add_signed(self.0)
    }
}

/// A configured retention span does not name a usable cutoff.
#[derive(Clone, Copy, Debug, Eq, Error, Hash, PartialEq)]
#[error("a temporal retention horizon is a positive span that names an instant in the past")]
pub struct TemporalRetentionHorizonInvalid;

/// What one retention pass did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TemporalRetentionOutcome {
    /// Retention is off, so the pass touched nothing.
    Disabled,
    /// Retention ran against the reported cutoff.
    Swept(TemporalRetentionSweep),
}

/// What one retention sweep removed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TemporalRetentionSweep {
    /// The instant before which storage was dropped.
    pub cutoff: DateTime<Utc>,
    /// Attribute history chunks dropped.
    pub attribute_history_chunks: usize,
    /// Stream buckets deleted because every row that grew them left with a
    /// dropped chunk.
    pub stream_buckets: u64,
    /// Scope events deleted: superseded at or before the cutoff, or of an
    /// Entity whose attribute history has left storage.
    pub scope_events: u64,
    /// Streams garbage-collected because no recorded instance names them.
    pub streams: u64,
    /// Streams whose shape mask lost a combination of family and value shape
    /// no instance of theirs carries any longer, which clause 5.7.4.4 no
    /// longer judges.
    pub narrowed_shape_masks: u64,
    /// Temporal Evolutions given up because nothing hangs off them any longer.
    pub vacated_evolutions: u64,
    /// Claims released because the history holds no row of the instance any
    /// longer.
    pub released_claims: u64,
}

impl TemporalRepository {
    /// Run one operator retention pass.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalStoreError::Validation`] when the configured horizon
    /// names no usable cutoff and [`TemporalStoreError::Database`] when a
    /// statement fails.
    pub async fn sweep_retention(&self, retention: TemporalRetention, now: DateTime<Utc>) -> Result<TemporalRetentionOutcome, TemporalStoreError> {
        let horizon = match retention {
            TemporalRetention::Disabled => return Ok(TemporalRetentionOutcome::Disabled),
            TemporalRetention::Enabled { horizon } => horizon,
        };
        let cutoff = horizon.cutoff(now).map_err(TemporalStoreError::RetentionHorizon)?;
        let attribute_history_chunks = self.drop_chunks(ATTRIBUTE_HISTORY, cutoff).await?;
        let stream_buckets = match departed_stream_buckets(attribute_history_chunks) {
            Some(deletion) => self.delete(&deletion).await?,
            None => 0,
        };
        let streams = self.remove_streams(collect_empty_streams()).await?;
        // A sweep that dropped no chunk removed no instance, so every
        // combination a stream holds is still carried by one.
        let narrowed_shape_masks = if attribute_history_chunks == 0 {
            0
        } else {
            self.prune_retained_stream_shapes().await?
        };
        let scope_events = self.delete(&superseded_scope_events(cutoff)).await? + self.delete(&streamless_scope_events(cutoff)).await?;
        let vacated_evolutions = self.vacate_empty_evolutions().await?;
        // The claims of a vacated Evolution went with it, and a sweep that
        // dropped no chunk removed no instance.
        let released_claims = if attribute_history_chunks == 0 {
            0
        } else {
            self.release_departed_claims().await?
        };
        Ok(TemporalRetentionOutcome::Swept(TemporalRetentionSweep {
            cutoff,
            attribute_history_chunks,
            stream_buckets,
            scope_events,
            streams,
            narrowed_shape_masks,
            vacated_evolutions,
            released_claims,
        }))
    }

    /// Run one sweep delete in a transaction of its own, reporting how many
    /// rows it removed.
    async fn delete(&self, statement: &DeleteStatement) -> Result<u64, TemporalStoreError> {
        let mut transaction = self.pool.begin().await?;
        allow_unbounded_statements(&mut transaction).await?;
        let removed = statement.to_query().execute(&mut *transaction).await?.rows_affected();
        transaction.commit().await?;
        Ok(removed)
    }

    /// Give up every Temporal Evolution no stream and no Scope event hangs off
    /// any longer, in a transaction of its own, reporting how many.
    ///
    /// The candidates are locked first, in a statement of their own, and
    /// read again by the vacancy statement, whose snapshot starts after the
    /// locks are granted: a write that gave one of them a stream while the
    /// candidates were read holds that identity row's lock until it commits,
    /// so its stream is visible to the second read and keeps the Evolution.
    async fn vacate_empty_evolutions(&self) -> Result<u64, TemporalStoreError> {
        let mut transaction = self.pool.begin().await?;
        allow_unbounded_statements(&mut transaction).await?;
        let keys: Vec<i64> = empty_evolutions_lock_statement().to_query_scalar().fetch_all(&mut *transaction).await?;
        if keys.is_empty() {
            transaction.commit().await?;
            return Ok(0);
        }
        let mut still_empty = empty_evolutions();
        still_empty.and_where(is_any_of(Expr::col(Entities::EntityKey), keys));
        let vacated: i64 = evolution_vacancy_statement(None, still_empty)
            .to_query_scalar()
            .fetch_one(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(vacated.unsigned_abs())
    }

    /// Run one sweep's stream removal, counted out of the stream census, in a
    /// transaction of its own, reporting how many streams it removed.
    async fn remove_streams(&self, removal: DeleteStatement) -> Result<u64, TemporalStoreError> {
        let mut transaction = self.pool.begin().await?;
        allow_unbounded_statements(&mut transaction).await?;
        let removed: i64 = counted_stream_removal(None, removal)
            .map_err(TemporalStoreError::StatementBuild)?
            .to_query_scalar()
            .fetch_one(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(removed.unsigned_abs())
    }

    /// Drop one hypertable's chunks that lie entirely before the cutoff.
    async fn drop_chunks(&self, hypertable: &str, cutoff: DateTime<Utc>) -> Result<usize, TemporalStoreError> {
        let mut transaction = self.pool.begin().await?;
        allow_unbounded_statements(&mut transaction).await?;
        let statement = Query::select().expr(drop_chunks(hypertable, Expr::val(cutoff))).to_owned();
        let dropped = statement.to_query().fetch_all(&mut *transaction).await?.len();
        transaction.commit().await?;
        Ok(dropped)
    }
}

// `drop_chunks` removes whole chunks whose range ends before the cutoff, so the
// oldest surviving attribute row can be older than the cutoff by up to one
// chunk interval. That is the intended behaviour: retention ages attribute
// storage out at chunk granularity and never rewrites a chunk to trim rows out
// of it.

/// Delete the stream buckets whose every growing row left with one of the
/// `dropped_chunks` chunks the sweep dropped: those whose `recorded_through`
/// lies at or before the start of the oldest chunk the history keeps, and
/// every one when it keeps none. `None` when the sweep dropped no chunk, which
/// removed no row a bucket summarises.
///
/// A bucket's `recorded_through` ends the step of the write clock holding its
/// latest growing row, so each of its rows was recorded before that start,
/// where no kept chunk reaches. A bucket some of whose rows remain stays: a
/// box too large still holds every geometry of its bucket.
fn departed_stream_buckets(dropped_chunks: usize) -> Option<DeleteStatement> {
    (dropped_chunks > 0).then(|| {
        Query::delete()
            .from_table(TemporalStreamBuckets::Table)
            .and_where(Expr::col(TemporalStreamBuckets::RecordedThrough).lte(or_end_of_time(oldest_chunk_start(ATTRIBUTE_HISTORY))))
            .to_owned()
    })
}

/// Garbage-collect stream catalogue rows no history row names.
///
/// A stream is created in the same transaction as the first history row that
/// names it, so a stream with no history is a stream whose history has left
/// storage rather than one a concurrent write has not filled in yet.
fn collect_empty_streams() -> DeleteStatement {
    let no_history = Query::select()
        .expr(Expr::val(1))
        .from_as(AttributeHistory::Table, Ah)
        .and_where(Expr::col((Ah, AttributeHistory::StreamKey)).equals((TemporalAttributeStreams::Table, TemporalAttributeStreams::StreamKey)))
        .to_owned();
    Query::delete()
        .from_table(TemporalAttributeStreams::Table)
        .and_where(Expr::exists(no_history).not())
        .to_owned()
}

/// Delete the Scope events superseded at or before `cutoff` on every judged
/// axis: a later event of the same Entity falls at or before the cutoff on
/// `recorded_at`, and on `observed_at` unless the event has none.
///
/// The event a cutoff falls inside the validity of is the newest at or before
/// it, so no later event supersedes it there and it stays, together with every
/// row of its state, which shares its instant.
fn superseded_scope_events(cutoff: DateTime<Utc>) -> DeleteStatement {
    let mut statement = Query::delete();
    statement
        .from_table(ScopeHistory::Table)
        .and_where(Expr::col((ScopeHistory::Table, ScopeHistory::RecordedAt)).lte(cutoff));
    for axis in SUPERSEDED_AXES {
        let later = Query::select()
            .expr(Expr::val(1))
            .from_as(ScopeHistory::Table, Sn)
            .and_where(Expr::col((Sn, ScopeHistory::EntityKey)).equals((ScopeHistory::Table, ScopeHistory::EntityKey)))
            .and_where(Expr::col((Sn, axis)).gt(Expr::col((ScopeHistory::Table, axis))))
            .and_where(Expr::col((Sn, axis)).lte(cutoff))
            .to_owned();
        statement.cond_where(Condition::any().add(Expr::col((ScopeHistory::Table, axis)).is_null()).add(Expr::exists(later)));
    }
    statement
}

/// Delete the Scope events of a temporal entity no stream is left of, once
/// every one of them was recorded before `cutoff`.
///
/// A temporal query selects an Entity only by its attribute instances in the
/// window (clause 5.7.4.4 step S1), so with the Entity's attribute history
/// gone its Scope history selects nothing; an Entity whose Scope changed
/// after the cutoff keeps it until that change is behind the horizon as well.
fn streamless_scope_events(cutoff: DateTime<Utc>) -> DeleteStatement {
    let stream = Query::select()
        .expr(Expr::val(1))
        .from_as(TemporalAttributeStreams::Table, S)
        .and_where(Expr::col((S, TemporalAttributeStreams::EntityKey)).equals((ScopeHistory::Table, ScopeHistory::EntityKey)))
        .to_owned();
    let recent = Query::select()
        .expr(Expr::val(1))
        .from_as(ScopeHistory::Table, Sn)
        .and_where(Expr::col((Sn, ScopeHistory::EntityKey)).equals((ScopeHistory::Table, ScopeHistory::EntityKey)))
        .and_where(Expr::col((Sn, ScopeHistory::RecordedAt)).gte(cutoff))
        .to_owned();
    Query::delete()
        .from_table(ScopeHistory::Table)
        .and_where(Expr::exists(stream).not())
        .and_where(Expr::exists(recent).not())
        .to_owned()
}

/// The keys of the identity rows holding a Temporal Evolution that nothing
/// hangs off: no stream and no Scope event names them.
fn empty_evolutions() -> SelectStatement {
    let no_stream = Query::select()
        .expr(Expr::val(1))
        .from_as(TemporalAttributeStreams::Table, S)
        .and_where(Expr::col((S, TemporalAttributeStreams::EntityKey)).equals((Entities::Table, Entities::EntityKey)))
        .to_owned();
    let no_scope = Query::select()
        .expr(Expr::val(1))
        .from_as(ScopeHistory::Table, Sh)
        .and_where(Expr::col((Sh, ScopeHistory::EntityKey)).equals((Entities::Table, Entities::EntityKey)))
        .to_owned();
    Query::select()
        .column(Entities::EntityKey)
        .from(Entities::Table)
        .and_where(holds_evolution(Entities::Table))
        .and_where(Expr::exists(no_stream).not())
        .and_where(Expr::exists(no_scope).not())
        .to_owned()
}

/// [`empty_evolutions`], locked for update in identifier order, the order every
/// transaction writing several Entities locks them in: two that hold a row each
/// and wait for the other's would deadlock.
fn empty_evolutions_lock_statement() -> SelectStatement {
    empty_evolutions().order_by(Entities::Id, Order::Asc).lock(LockType::Update).take()
}

#[cfg(test)]
mod tests {
    use crate::retention_sweep::{
        TemporalRetention,
        TemporalRetentionHorizon,
        TemporalRetentionHorizonInvalid,
        collect_empty_streams,
        departed_stream_buckets,
        empty_evolutions,
        empty_evolutions_lock_statement,
        streamless_scope_events,
        superseded_scope_events,
    };
    use andromeda_ngsi_ld_lexicon::time::{date_time::NgsiLdDateTime, rendering::instant_text};
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, timescale::drop_chunks};
    use chrono::{DateTime, TimeDelta, Utc};
    use pretty_assertions::assert_eq;
    use sea_query::{Expr, PostgresQueryBuilder, Query};

    /// Every row that grew a bucket was recorded before the bucket's
    /// `recorded_through`, so a bucket at or before the start of the oldest
    /// kept chunk summarises only rows of dropped chunks, and with no chunk
    /// kept every bucket does.
    #[test]
    fn retention_deletes_the_buckets_recorded_before_the_oldest_remaining_chunk() {
        let statement = departed_stream_buckets(1).expect("a sweep that dropped a chunk deletes buckets");
        assert_statement_snapshot!(
            "retention-sweep-retention-deletes-the-buckets-recorded-before-the-oldest-remaining-chunk",
            statement
        );
    }

    #[test]
    fn retention_that_dropped_no_chunk_deletes_no_bucket() {
        assert!(departed_stream_buckets(0).is_none());
    }

    /// The fixed instant the cutoff cases are measured from.
    fn now() -> Result<DateTime<Utc>, String> {
        "2026-08-11T12:00:00Z"
            .parse::<NgsiLdDateTime>()
            .map(NgsiLdDateTime::get)
            .map_err(|error| error.to_string())
    }

    #[test]
    fn retention_is_off_unless_an_operator_turns_it_on() {
        assert_eq!(TemporalRetention::default(), TemporalRetention::Disabled);
    }

    #[test]
    fn a_non_positive_horizon_is_refused() {
        assert_eq!(TemporalRetentionHorizon::new(TimeDelta::zero()), Err(TemporalRetentionHorizonInvalid));
        assert_eq!(TemporalRetentionHorizon::new(TimeDelta::days(-1)), Err(TemporalRetentionHorizonInvalid));
    }

    #[test]
    fn a_positive_horizon_names_a_cutoff_that_far_back() {
        let cutoff = TemporalRetentionHorizon::new(TimeDelta::days(30))
            .map_err(|error| error.to_string())
            .and_then(|horizon| now().and_then(|now| horizon.cutoff(now).map_err(|error| error.to_string())));
        assert_eq!(cutoff.map(instant_text), now().map(|now| instant_text(now - TimeDelta::days(30))));
    }

    #[test]
    fn attribute_history_is_aged_out_on_the_operational_write_clock() {
        let sql = Query::select()
            .expr(drop_chunks("attribute_history", Expr::val("2026-01-01T00:00:00Z")))
            .to_owned()
            .to_string(PostgresQueryBuilder);
        assert!(sql.contains("drop_chunks('attribute_history', older_than => "), "{sql}");
        assert!(sql.contains("::timestamptz"), "{sql}");
        assert!(!sql.contains("observed_at"), "{sql}");
    }

    /// Clause 4.18: the Scope in force at the cutoff decides every `scopeQ`
    /// over a window after it, so an event goes only when a later one of its
    /// Entity falls at or before the cutoff on the write clock and on
    /// `observedAt` alike; the newest event at or before the cutoff on either
    /// axis stays.
    #[test]
    fn retention_keeps_the_scope_state_in_force_at_the_cutoff_on_every_axis() {
        let cutoff = now().expect("a fixed instant");
        let sql = superseded_scope_events(cutoff).to_string(PostgresQueryBuilder);
        assert!(
            sql.starts_with(r#"DELETE FROM "scope_history" WHERE "scope_history"."recorded_at" <= '2026-08-11 12:00:00.000000 +00:00'"#),
            "{sql}"
        );
        for axis in ["recorded_at", "observed_at"] {
            assert!(
                sql.contains(&format!(
                    r#"EXISTS(SELECT 1 FROM "scope_history" AS "sn" WHERE "sn"."entity_key" = "scope_history"."entity_key" AND "sn"."{axis}" > "scope_history"."{axis}" AND "sn"."{axis}" <= '2026-08-11 12:00:00.000000 +00:00')"#
                )),
                "{axis}: {sql}"
            );
        }
        assert!(sql.contains(r#"("scope_history"."observed_at" IS NULL OR EXISTS("#), "{sql}");
        assert!(!sql.contains("drop_chunks"), "{sql}");
    }

    /// Clause 5.7.4.4 step S1: an Entity with no attribute instance is
    /// selected by no temporal query, so an Entity left with no stream loses
    /// its Scope events once all of them are behind the cutoff.
    #[test]
    fn an_entity_whose_streams_are_all_gone_loses_its_scope_rows_too() {
        let cutoff = now().expect("a fixed instant");
        let sql = streamless_scope_events(cutoff).to_string(PostgresQueryBuilder);
        assert!(
            sql.contains(r#"NOT EXISTS(SELECT 1 FROM "temporal_attribute_streams" AS "s" WHERE "s"."entity_key" = "scope_history"."entity_key")"#),
            "{sql}"
        );
        assert!(
            sql.contains(r#"NOT EXISTS(SELECT 1 FROM "scope_history" AS "sn" WHERE "sn"."entity_key" = "scope_history"."entity_key" AND "sn"."recorded_at" >= '2026-08-11 12:00:00.000000 +00:00')"#),
            "{sql}"
        );
    }

    #[test]
    fn garbage_collection_removes_only_catalogue_rows_nothing_names() {
        let streams = collect_empty_streams().to_string(PostgresQueryBuilder);
        assert!(
            streams.contains(r#"NOT EXISTS(SELECT 1 FROM "attribute_history" AS "ah" WHERE "ah"."stream_key" = "temporal_attribute_streams"."stream_key")"#),
            "{streams}"
        );
        let entities = empty_evolutions().to_string(PostgresQueryBuilder);
        assert!(
            entities.starts_with(r#"SELECT "entity_key" FROM "entities" WHERE "entities"."evolution_created_at" IS NOT NULL"#),
            "only an identity row holding a Temporal Evolution is a candidate: {entities}"
        );
        assert!(entities.contains(r#""s"."entity_key" = "entities"."entity_key""#), "{entities}");
        assert!(entities.contains(r#""sh"."entity_key" = "entities"."entity_key""#), "{entities}");
        assert_eq!(entities.matches("NOT EXISTS").count(), 2, "{entities}");
    }

    /// A commit writing several Entities locks them in identifier order, and the
    /// sweep waits for the same rows.
    #[test]
    fn empty_evolutions_are_locked_in_identifier_order() {
        let sql = empty_evolutions_lock_statement().to_string(PostgresQueryBuilder);
        assert!(sql.starts_with(&empty_evolutions().to_string(PostgresQueryBuilder)), "{sql}");
        assert!(sql.ends_with(r#" ORDER BY "id" ASC FOR UPDATE"#), "{sql}");
    }

    #[test]
    fn no_garbage_collection_statement_records_an_ngsi_ld_deletion() {
        let cutoff = now().expect("a fixed instant");
        for sql in [
            collect_empty_streams().to_string(PostgresQueryBuilder),
            empty_evolutions().to_string(PostgresQueryBuilder),
            superseded_scope_events(cutoff).to_string(PostgresQueryBuilder),
            streamless_scope_events(cutoff).to_string(PostgresQueryBuilder),
        ] {
            assert!(!sql.contains("INSERT"), "{sql}");
            assert!(!sql.contains("deleted_at"), "{sql}");
        }
    }
}
