//! The statements that stage one entity's local and answered history in
//! transaction-scoped temporary copies of the temporal relations.
//!
//! The copies carry the names of the relations they copy, so the aggregation
//! statement reads them unchanged once it is pointed at the temporary schema;
//! every statement that reads the branch therefore names the branch schema,
//! the live one included, because an unqualified name now resolves to the
//! temporary copy. The history is copied from the branch's history source, so
//! the live branch's queued entries are copied beside its recorded rows, under
//! staged streams where they extend a grain no recorded stream holds.

use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time_prop::TimeProp};
use andromeda_ngsi_ld_query::temporal::window::TimeInterval;
use andromeda_postgresql_query::history_source::{
    HistoryBranch,
    HistoryOf,
    attribute_rows::{attribute_rows, stream_rows},
    axis::axis_window,
};
use andromeda_postgresql_schema::{
    current::Entities,
    name_dictionary::AttributeNames,
    temporal::{AttributeHistory, StreamTypeCensus, TemporalAttributeStreams},
};
use andromeda_postgresql_seaquery::{
    branch::qualified,
    pg_array::is_any_of,
    pg_operator::PgBinaryOperator,
    temporary_table::{TemporaryCopy, TemporarySchema},
};
use andromeda_postgresql_stored_form::{entity_sides::holds_evolution, history_entry_values::attribute_value_columns, history_grain::HistoryGrain};
use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, dataset_key::DatasetKey};
use chrono::{DateTime, Utc};
use sea_query::{
    Condition,
    DeleteStatement,
    DynIden,
    Expr,
    ExprTrait,
    Iden,
    InsertStatement,
    IntoIden,
    JoinType,
    Query,
    SelectStatement,
    SimpleExpr,
    TableRef,
    error::Error as SeaQueryError,
};
use uuid::Uuid;

/// The schema the live branch's relations live in, which a statement has to
/// name once the temporary copies shadow the unqualified names.
#[derive(Iden, Clone, Copy)]
#[iden = "public"]
pub(crate) struct LiveSchema;

/// The local rows of the history a staging copies, alias `l`.
#[derive(Iden, Clone, Copy)]
#[iden = "l"]
struct Local;

/// The staged rows a duplicate is looked for among, alias `r`.
#[derive(Iden, Clone, Copy)]
#[iden = "r"]
struct Staged;

/// The staged stream a copied row lands on, alias `ts`.
#[derive(Iden, Clone, Copy)]
#[iden = "ts"]
struct StagedStream;

/// The live branch's streams a queued grain is read from, alias `g`.
#[derive(Iden, Clone, Copy)]
#[iden = "g"]
struct QueuedGrain;

/// The identity row's columns a staged Temporal Evolution carries, in table
/// order.
const ENTITY_COLUMNS: [Entities; 5] = [
    Entities::EntityKey,
    Entities::EvolutionCreatedAt,
    Entities::EvolutionModifiedAt,
    Entities::Id,
    Entities::EvolutionTypeNameKeys,
];

/// The stream catalogue's columns an aggregation reads, in table order; a
/// staged stream leaves its extent empty, since no candidate read reaches the
/// staging.
const STREAM_COLUMNS: [TemporalAttributeStreams; 4] = [
    TemporalAttributeStreams::StreamKey,
    TemporalAttributeStreams::EntityKey,
    TemporalAttributeStreams::AttributeNameKey,
    TemporalAttributeStreams::DatasetKey,
];

/// Which of the entity's local history rows the staging copies.
#[derive(Debug, Clone)]
pub(crate) enum CopiedHistory {
    /// The rows positioned within the window on the Temporal Property: what an
    /// aggregation over the window reads.
    Window {
        /// The Temporal Property the window is measured on.
        timeproperty: TimeProp,
        /// The window.
        interval: TimeInterval,
    },
    /// Every row: a grouping whose keys read the value in effect reads rows
    /// before the window too.
    Whole,
    /// The rows of the attributes a grouping reads the value in effect of, and
    /// of no other.
    Keys {
        /// The dictionary keys of the attributes.
        attributes: Vec<AttributeNameKey>,
        /// The Temporal Property and the instant on it the rows are placed
        /// before; `None` for every row.
        before: Option<(TimeProp, DateTime<Utc>)>,
    },
}

/// The schema the branch's relations are named in: its Snapshot schema, or
/// the live branch's own.
pub(crate) fn branch_schema(snapshot: Option<DynIden>) -> DynIden {
    snapshot.unwrap_or_else(|| LiveSchema.into_iden())
}

/// The temporary schema, as an iden a statement builder qualifies with.
pub(crate) fn temporary_schema() -> DynIden {
    TemporarySchema.into_iden()
}

/// `table` in the temporary schema.
fn temporary(table: impl IntoIden) -> TableRef {
    qualified(Some(&temporary_schema()), table)
}

/// The temporary copies of the shape of the branch's identity rows, stream
/// catalogue, stream census and history: the relations the application of the
/// staged history writes.
pub(crate) fn staging_tables(branch: &DynIden) -> [TemporaryCopy; 4] {
    [
        TemporaryCopy::new(Entities::Table, (branch.clone(), Entities::Table.into_iden())),
        TemporaryCopy::new(TemporalAttributeStreams::Table, (branch.clone(), TemporalAttributeStreams::Table.into_iden())),
        TemporaryCopy::new(StreamTypeCensus::Table, (branch.clone(), StreamTypeCensus::Table.into_iden())),
        TemporaryCopy::new(AttributeHistory::Table, (branch.clone(), AttributeHistory::Table.into_iden())),
    ]
}

/// Copy the entity's identity row from the branch, when it holds a Temporal
/// Evolution.
///
/// # Errors
///
/// Returns [`SeaQueryError`] when the statement cannot be assembled.
pub(crate) fn copy_entity(branch: &DynIden, entity_id: &Identifier) -> Result<InsertStatement, SeaQueryError> {
    let mut select = Query::select();
    select
        .columns(ENTITY_COLUMNS)
        .from(qualified(Some(branch), Entities::Table))
        .and_where(Expr::col(Entities::Id).eq(entity_id.as_str()))
        .and_where(holds_evolution(Entities::Table));
    let mut insert = Query::insert();
    insert.into_table(temporary(Entities::Table)).columns(ENTITY_COLUMNS).select_from(select)?;
    Ok(insert.take())
}

/// Copy the streams of the staged entity from the branch.
///
/// # Errors
///
/// Returns [`SeaQueryError`] when the statement cannot be assembled.
pub(crate) fn copy_streams(branch: &DynIden) -> Result<InsertStatement, SeaQueryError> {
    let mut staged_entities = Query::select();
    staged_entities.column(Entities::EntityKey).from(temporary(Entities::Table));
    let mut select = Query::select();
    select
        .columns(STREAM_COLUMNS)
        .from(qualified(Some(branch), TemporalAttributeStreams::Table))
        .and_where(Expr::col(TemporalAttributeStreams::EntityKey).in_subquery(staged_entities));
    let mut insert = Query::insert();
    insert
        .into_table(temporary(TemporalAttributeStreams::Table))
        .columns(STREAM_COLUMNS)
        .select_from(select)?;
    Ok(insert.take())
}

/// The grains the live branch's queued entries of `entity_id` extend that no
/// recorded stream holds.
pub(crate) fn queued_grains(entity_id: &Identifier) -> SelectStatement {
    Query::select()
        .column((QueuedGrain, HistoryGrain::AttributeNameKey))
        .column((QueuedGrain, HistoryGrain::DatasetKey))
        .from(stream_rows(
            &HistoryBranch::live_in(LiveSchema.into_iden()),
            &HistoryOf::Entity(Expr::val(entity_id.as_str())),
            QueuedGrain,
        ))
        .and_where(Expr::col((QueuedGrain, HistoryGrain::StreamKey)).is_null())
        .to_owned()
}

/// Copy the history rows of `entity_id` the aggregation reads from the
/// branch's history source, each onto the staged stream of its grain.
///
/// `snapshot` names the Snapshot branch, `None` the live one, whose queued
/// entries are copied beside its recorded rows.
///
/// # Errors
///
/// Returns [`SeaQueryError`] when the statement cannot be assembled.
pub(crate) fn copy_history(snapshot: Option<&DynIden>, entity_id: &Identifier, copied: CopiedHistory) -> Result<InsertStatement, SeaQueryError> {
    let of = HistoryOf::Entity(Expr::val(entity_id.as_str()));
    let branch = match snapshot {
        None => HistoryBranch::live_in(LiveSchema.into_iden()),
        Some(schema) => HistoryBranch::recorded_in(schema.clone()),
    };
    let source = attribute_rows(&branch, &of, Local);
    let mut select = Query::select();
    select
        .expr(Expr::col((Local, AttributeHistory::RecordedAt)))
        .expr(Expr::col((Local, AttributeHistory::WriteId)))
        .expr(Expr::col((StagedStream, TemporalAttributeStreams::StreamKey)))
        .expr(Expr::col((Local, AttributeHistory::WriteOrdinal)))
        .exprs(attribute_value_columns().map(|column| Expr::col((Local, column))))
        .from(source)
        .join(
            JoinType::Join,
            temporary(TemporalAttributeStreams::Table).alias(StagedStream),
            Condition::all()
                .add(Expr::col((StagedStream, TemporalAttributeStreams::AttributeNameKey)).equals((Local, HistoryGrain::AttributeNameKey)))
                .add(Expr::col((StagedStream, TemporalAttributeStreams::DatasetKey)).equals((Local, HistoryGrain::DatasetKey))),
        );
    match copied {
        CopiedHistory::Window { timeproperty, interval } => {
            select.cond_where(axis_window(Local, timeproperty, &interval));
        }
        CopiedHistory::Whole => {}
        CopiedHistory::Keys { attributes, before } => {
            select.and_where(is_any_of(
                Expr::col((Local, HistoryGrain::AttributeNameKey)),
                attributes.into_iter().map(AttributeNameKey::get),
            ));
            if let Some((timeproperty, instant)) = before {
                select.cond_where(axis_window(Local, timeproperty, &TimeInterval::Before(instant)));
            }
        }
    }
    let mut insert = Query::insert();
    insert
        .into_table(temporary(AttributeHistory::Table))
        .columns(
            [
                AttributeHistory::RecordedAt,
                AttributeHistory::WriteId,
                AttributeHistory::StreamKey,
                AttributeHistory::WriteOrdinal,
            ]
            .into_iter()
            .chain(attribute_value_columns()),
        )
        .select_from(select)?;
    Ok(insert.take())
}

/// The staged catalogue key of the entity, when the branch holds it.
pub(crate) fn staged_entity_key() -> SelectStatement {
    Query::select().column(Entities::EntityKey).from(temporary(Entities::Table)).to_owned()
}

/// Stage a catalogue row for an entity the branch holds none of.
///
/// # Errors
///
/// Returns [`SeaQueryError`] when the statement cannot be assembled.
pub(crate) fn stage_entity(key: i64, entity_id: &Identifier, type_keys: Vec<i32>, now: DateTime<Utc>) -> Result<InsertStatement, SeaQueryError> {
    let mut insert = Query::insert();
    insert.into_table(temporary(Entities::Table)).columns(ENTITY_COLUMNS).values([
        key.into(),
        now.into(),
        now.into(),
        entity_id.as_str().into(),
        type_keys.into(),
    ])?;
    Ok(insert.take())
}

/// The attribute name and dataset each staged stream is the grain of.
pub(crate) fn staged_streams() -> SelectStatement {
    Query::select()
        .column((AttributeNames::Table, AttributeNames::Name))
        .column((TemporalAttributeStreams::Table, TemporalAttributeStreams::DatasetKey))
        .from(temporary(TemporalAttributeStreams::Table))
        .join(
            JoinType::Join,
            AttributeNames::Table,
            Expr::col((AttributeNames::Table, AttributeNames::AttributeNameKey))
                .equals((TemporalAttributeStreams::Table, TemporalAttributeStreams::AttributeNameKey)),
        )
        .to_owned()
}

/// Stage one stream of the Entity keyed `entity_key` for a grain the branch
/// holds none of.
///
/// # Errors
///
/// Returns [`SeaQueryError`] when the statement cannot be assembled.
pub(crate) fn stage_stream(
    stream_key: i64,
    entity_key: i64,
    attribute_name_key: i32,
    dataset_id: Option<&Identifier>,
) -> Result<InsertStatement, SeaQueryError> {
    let mut insert = Query::insert();
    insert.into_table(temporary(TemporalAttributeStreams::Table)).columns(STREAM_COLUMNS).values([
        stream_key.into(),
        entity_key.into(),
        attribute_name_key.into(),
        DatasetKey::of(dataset_id).as_str().into(),
    ])?;
    Ok(insert.take())
}

/// Remove every row staged under `staged_write` whose instance a local row of
/// the same stream already carries: the same `instanceId` names the same
/// instance (clause 4.5.7), which is counted once.
pub(crate) fn drop_restated_instances(staged_write: Uuid) -> DeleteStatement {
    let local = |column: AttributeHistory| SimpleExpr::from(Expr::col((Local, column)));
    let staged = |column: AttributeHistory| SimpleExpr::from(Expr::col((Staged, column)));
    let mut restated = Query::select();
    restated
        .expr(Expr::val(1))
        .from(temporary(AttributeHistory::Table).alias(Local))
        .and_where(local(AttributeHistory::WriteId).ne(staged_write))
        .and_where(local(AttributeHistory::StreamKey).eq(staged(AttributeHistory::StreamKey)))
        .and_where(local(AttributeHistory::GeneratedInstanceId).not_distinct_from(staged(AttributeHistory::GeneratedInstanceId)))
        .and_where(local(AttributeHistory::VerbatimInstanceId).not_distinct_from(staged(AttributeHistory::VerbatimInstanceId)));
    Query::delete()
        .from_table(temporary(AttributeHistory::Table).alias(Staged))
        .and_where(Expr::col((Staged, AttributeHistory::WriteId)).eq(staged_write))
        .and_where(Expr::exists(restated))
        .to_owned()
}

#[cfg(test)]
mod tests {
    use crate::merged_aggregation::staging_statements::{CopiedHistory, branch_schema, copy_history, queued_grains, staging_tables};
    use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time_prop::TimeProp};
    use andromeda_ngsi_ld_query::temporal::window::TimeInterval;
    use andromeda_postgresql_seaquery::temporary_table::TemporaryCopy;
    use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
    use sea_query::{Alias, IntoIden, PostgresQueryBuilder};

    fn vehicle() -> Identifier {
        "urn:ngsi-ld:Vehicle:1".parse().expect("a valid identifier")
    }

    /// The copies are temporary and dropped with the transaction, and every
    /// branch relation is named schema-qualified, the live one included,
    /// because the copies shadow the unqualified names.
    #[test]
    fn the_staging_tables_are_temporary_and_the_branch_is_qualified() {
        let live = branch_schema(None);
        pretty_assertions::assert_eq!(
            staging_tables(&live)[0],
            TemporaryCopy::new(Alias::new("entities"), (Alias::new("public"), Alias::new("entities")))
        );
        let copy = copy_history(None, &vehicle(), CopiedHistory::Whole)
            .expect("the copy builds")
            .to_string(PostgresQueryBuilder);
        assert!(copy.starts_with(r#"INSERT INTO "pg_temp"."attribute_history""#), "{copy}");
        assert!(copy.contains(r#"FROM "public"."attribute_history" AS "rh""#), "{copy}");
        assert!(copy.contains(r#"JOIN "pg_temp"."temporal_attribute_streams" AS "ts""#), "{copy}");

        let snapshot = branch_schema(Some(Alias::new("snap_7").into_iden()));
        pretty_assertions::assert_eq!(
            staging_tables(&snapshot)[3],
            TemporaryCopy::new(Alias::new("attribute_history"), (Alias::new("snap_7"), Alias::new("attribute_history")))
        );
    }

    /// A copied local row keeps every column the branch's row holds, the typed
    /// members beside its value included.
    #[test]
    fn the_staged_answer_carries_the_typed_metadata_columns() {
        let copy = copy_history(None, &vehicle(), CopiedHistory::Whole)
            .expect("the copy builds")
            .to_string(PostgresQueryBuilder);
        for column in ["value_type_key", "object_type_keys", "expires_at", "sub_attributes"] {
            assert!(copy.contains(&format!(r#""{column}""#)), "{column} missing: {copy}");
        }
        assert!(!copy.contains("metadata"), "{copy}");
    }

    /// An aggregation reads the window alone, so only its rows are copied.
    #[test]
    fn a_windowed_copy_reads_the_window_on_the_temporal_property() {
        let window = CopiedHistory::Window {
            timeproperty: TimeProp::Modified,
            interval: TimeInterval::Before("2030-01-01T00:00:00Z".parse().expect("an instant")),
        };
        let copy = copy_history(None, &vehicle(), window).expect("the copy builds").to_string(PostgresQueryBuilder);
        assert!(copy.contains(r#""l"."modified_at" <"#), "{copy}");
    }

    /// A part the merged entity leaves out is copied the rows of the key
    /// attributes alone, before the window where the response shows them.
    #[test]
    fn a_copy_of_the_keys_reads_their_attributes_alone() {
        let copied = |before| {
            let keys = CopiedHistory::Keys {
                attributes: vec![AttributeNameKey::from(7)],
                before,
            };
            copy_history(None, &vehicle(), keys).expect("the copy builds").to_string(PostgresQueryBuilder)
        };
        let opening = "2030-01-01T00:00:00Z".parse().expect("an instant");
        let (every, before) = (copied(None), copied(Some((TimeProp::Observed, opening))));
        for copy in [&every, &before] {
            assert!(copy.contains(r#""l"."attribute_name_key" = 7"#), "{copy}");
        }
        assert!(before.contains(r#""l"."observed_at" <"#), "{before}");
        assert!(!every.contains(r#""l"."observed_at" <"#), "{every}");
    }

    /// The live branch's queued entries are copied beside its recorded rows,
    /// the recorded relations named in the live schema the temporary copies
    /// shadow, and a Snapshot's copy reads no queue.
    #[test]
    fn the_live_copy_reads_the_queued_entries_of_the_entity() {
        let copy = copy_history(None, &vehicle(), CopiedHistory::Whole)
            .expect("the copy builds")
            .to_string(PostgresQueryBuilder);
        assert!(copy.contains(r#"FROM "temporal_append_entries" AS "pe""#), "{copy}");
        assert!(copy.contains(r#""pe"."entity_id" = 'urn:ngsi-ld:Vehicle:1'"#), "{copy}");
        assert!(copy.contains(r#"FROM "public"."entities" AS "pv""#), "{copy}");
        let snapshot = Alias::new("snap_7").into_iden();
        let copy = copy_history(Some(&snapshot), &vehicle(), CopiedHistory::Whole)
            .expect("the copy builds")
            .to_string(PostgresQueryBuilder);
        assert!(!copy.contains("temporal_append"), "{copy}");
        let grains = queued_grains(&vehicle()).to_string(PostgresQueryBuilder);
        assert!(grains.contains(r#"WHERE "g"."stream_key" IS NULL"#), "{grains}");
        assert!(grains.contains(r#"FROM "public"."temporal_attribute_streams" AS "ps""#), "{grains}");
    }
}
