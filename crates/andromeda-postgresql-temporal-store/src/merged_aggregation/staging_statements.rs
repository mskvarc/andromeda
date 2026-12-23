//! The transaction-scoped temporary copies of the temporal relations one
//! entity's history is staged in, and the entity and the streams it is staged
//! under.
//!
//! The copies carry the names of the relations they copy, so the aggregation
//! statement reads them unchanged once it is pointed at the temporary schema;
//! every statement that reads the branch therefore names the branch schema,
//! the live one included, because an unqualified name now resolves to the
//! temporary copy. The live branch's queued entries are staged beside its
//! recorded rows, under staged streams where they extend a grain no recorded
//! stream holds.

use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_postgresql_query::history_source::{HistoryBranch, HistoryOf, attribute_rows::stream_rows};
use andromeda_postgresql_schema::{
    current::Entities,
    name_dictionary::AttributeNames,
    temporal::{AttributeHistory, StreamTypeCensus, TemporalAttributeStreams},
};
use andromeda_postgresql_seaquery::{
    branch::qualified,
    temporary_table::{TemporaryCopy, TemporarySchema},
};
use andromeda_postgresql_stored_form::{entity_sides::holds_evolution, history_grain::HistoryGrain};
use andromeda_postgresql_stored_values::dataset_key::DatasetKey;
use chrono::{DateTime, Utc};
use sea_query::{DynIden, Expr, ExprTrait, Iden, InsertStatement, IntoIden, JoinType, Query, SelectStatement, TableRef, error::Error as SeaQueryError};

/// The schema the live branch's relations live in, which a statement has to
/// name once the temporary copies shadow the unqualified names.
#[derive(Iden, Clone, Copy)]
#[iden = "public"]
pub(crate) struct LiveSchema;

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
pub(crate) fn temporary(table: impl IntoIden) -> TableRef {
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

#[cfg(test)]
mod tests {
    use crate::merged_aggregation::staging_statements::{branch_schema, queued_grains, staging_tables};
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, temporary_table::TemporaryCopy};
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, IntoIden};

    /// The copies are of the branch's own relations, the live ones named by
    /// their schema, because the copies shadow the unqualified names.
    #[test]
    fn the_staging_tables_copy_the_relations_of_the_branch() {
        assert_eq!(
            staging_tables(&branch_schema(None))[0],
            TemporaryCopy::new(Alias::new("entities"), (Alias::new("public"), Alias::new("entities")))
        );
        assert_eq!(
            staging_tables(&branch_schema(Some(Alias::new("snap_7").into_iden())))[3],
            TemporaryCopy::new(Alias::new("attribute_history"), (Alias::new("snap_7"), Alias::new("attribute_history")))
        );
    }

    #[test]
    fn a_queued_grain_is_one_no_recorded_stream_holds() {
        let vehicle = "urn:ngsi-ld:Vehicle:1".parse().expect("a valid identifier");
        assert_statement_snapshot!("staging-statements-a-queued-grain-is-one-no-recorded-stream-holds", queued_grains(&vehicle));
    }
}
