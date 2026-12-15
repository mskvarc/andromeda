//! Applying temporal append intents to a branch's history in SQL.
//!
//! An intent's entries are already in the shape of the history rows they
//! become (`temporal_entry`), so an application is a short sequence of
//! statements that read the intents where they are: the claimed rows of the
//! queue for the drain, the commit's own intents bound as one array for a
//! commit that records natively. The statements write the Temporal Evolutions,
//! the instance replacements and claims, then in one statement the streams the
//! entries lack, the history rows, the activity horizons they reach, the
//! stream extents, shape masks and buckets of `observedAt` covering their
//! geometries and values, and the Scope rows. Only that statement reads the
//! entries' values. A commit whose entity writes established every evolution
//! its intents state types for writes the evolutions, the streams and the
//! attribute history in one statement. Nothing is read back into the broker
//! beyond the keys of the evolutions the application created, which the
//! statements after them are sent, the types the existing evolutions gained,
//! whose streams the stream census counts next, and the rows a replacement
//! removes. The drain runs the statements in the transaction that also removes
//! the intents, so a reader sees each entry queued or recorded, never both.

/// Which statements an application runs, and in which order.
mod application_plan;
/// The evolutions an application establishes first, and the refusal of an
/// observation no evolution can carry.
mod catalog_statements;
/// Which ends of an instance an application records.
mod deletion_judgement;
/// A Temporal Evolution the commit's own entity write established.
pub mod established_evolution;
/// The rows the application reads the established evolutions as.
mod established_rows;
/// The Temporal Evolutions an application writes, and their type memberships.
mod evolution_upsert;
/// The evolutions, the missing streams and the attribute history in one
/// statement.
mod fused_statement;
/// The instance claims and the Scope rows an application records.
mod history_statements;
/// The intents an application reads, and their entries.
pub mod intent_source;
/// The entries an application records, and the history rows they become.
mod recorded_entries;
/// The statement recording the attribute entries of an application.
mod recording_statement;
/// Removing the history rows an application's entries replace.
mod replaced_rows;
/// Which Scope entries an application records.
mod scope_judgement;
/// Growing the extent and the shape mask of streams in one update.
mod stream_growth;
/// The streams the recording inserts for the grains that hold none.
mod stream_insertion;

use crate::{
    error::TemporalStoreError,
    instance_claim_race::claim_write_failure,
    intent_application::{
        application_plan::ApplicationPlan,
        intent_source::{E, EntryReads, Input, IntentSource, StagedSource},
        recording_statement::history_statement,
        replaced_rows::remove_replaced,
    },
    stored_catalog_error::StoredCatalogError,
    stream_census::{GainedType, gained_types_census},
    stream_shape_pruning::prune_stream_shapes,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_postgresql_branch::schema_iden;
use andromeda_postgresql_seaquery::{
    external_arguments::{ExternalArguments, ExternallyBound},
    statement::Statement,
    unnest::UnnestAliased,
};
use andromeda_postgresql_stored_values::temporal_intent_reach::TemporalIntentReach;
use andromeda_temporal::temporal_not_found_reason::TemporalNotFoundReason;
use derive_more::From;
use sea_query::{DeleteStatement, DynIden, InsertStatement, SelectStatement, UpdateStatement, WithQuery, error::Error as SeaQueryError};
use sqlx::{
    PgConnection,
    Postgres,
    Row,
    postgres::{PgArguments, PgRow},
    query::Query,
};

/// What the evolution step of an application wrote.
#[derive(Debug, Default)]
struct Evolutions {
    /// The keys of the Temporal Evolutions it created.
    created: Vec<i64>,
    /// The types the Temporal Evolutions that existed gained.
    gained: Vec<GainedType>,
}

impl Evolutions {
    /// The evolutions the rows of the evolution statement return, each an
    /// entity key, whether the statement created it and the types it gained.
    fn of(rows: &[PgRow]) -> Result<Evolutions, sqlx::Error> {
        let mut evolutions = Evolutions::default();
        for row in rows {
            let entity_key: i64 = row.try_get(0)?;
            if row.try_get(1)? {
                evolutions.created.push(entity_key);
            }
            let gained: Vec<i32> = row.try_get(2)?;
            evolutions.gained.extend(gained.into_iter().map(|type_key| GainedType { entity_key, type_key }));
        }
        Ok(evolutions)
    }
}

/// What the application does with one statement's outcome.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StepRole {
    /// Run it.
    Write,
    /// Run it, keep the keys of the Temporal Evolutions it returns as
    /// created and count the types it returns as gained into the stream
    /// census.
    Evolve,
    /// Run it and refuse the application when it returns a row.
    RefuseUntyped,
    /// Run it and report a claim a concurrent writer took first as contention.
    Claim,
    /// Read the attribute history rows the entries replace, then remove
    /// exactly those rows and prune their streams' shapes.
    Replace,
}

/// A statement of the application, of whichever kind.
#[derive(Debug, From)]
enum StepStatement {
    /// A read.
    Select(SelectStatement),
    /// An insert.
    Insert(InsertStatement),
    /// A delete.
    Delete(DeleteStatement),
    /// An update.
    Update(UpdateStatement),
    /// A `WITH` query.
    With(WithQuery),
}

impl StepStatement {
    /// The driver query running the statement, its entries and bound intents
    /// unnested with their positions and `external` the arguments the staged
    /// source placed in it.
    fn into_query(self, external: ExternalArguments<'_>) -> Query<'static, Postgres, PgArguments> {
        match self {
            StepStatement::Select(statement) => ExternallyBound::new(positioned(statement), external).into_query(),
            StepStatement::Insert(statement) => ExternallyBound::new(positioned(statement), external).into_query(),
            StepStatement::Delete(statement) => ExternallyBound::new(positioned(statement), external).into_query(),
            StepStatement::Update(statement) => ExternallyBound::new(positioned(statement), external).into_query(),
            StepStatement::With(statement) => ExternallyBound::new(positioned(statement), external).into_query(),
        }
    }
}

/// `statement` with every entry unnest and the bound intents unnest numbering
/// its rows, which the composite arrays need `WITH ORDINALITY` for.
fn positioned<S>(statement: S) -> UnnestAliased<S> {
    UnnestAliased::new(statement).with_record_ordinality(E).with_record_ordinality(Input)
}

/// Builds the statement of one step over a staged source in the branch whose
/// schema is given.
type StepBuilder = fn(&StagedSource<'_>, Option<&DynIden>) -> Result<StepStatement, SeaQueryError>;

/// One statement of the application, before it is built.
struct Step {
    /// What its outcome means.
    role: StepRole,
    /// What the source has to hold for it to change anything; `None` when it
    /// runs for every source.
    need: Option<TemporalIntentReach>,
    /// What of the entries it reads.
    reads: EntryReads,
    /// What the source must not hold for it to run, because another statement
    /// writes what it writes when the source holds that; `None` when nothing
    /// stops it.
    unless: Option<TemporalIntentReach>,
    /// The statement it runs.
    build: StepBuilder,
}

impl Step {
    /// `build` in `role`, reading `reads` of the entries and changing
    /// something only where the source meets `need`.
    const fn of(role: StepRole, need: Option<TemporalIntentReach>, reads: EntryReads, build: StepBuilder) -> Step {
        Step {
            role,
            need,
            reads,
            unless: None,
            build,
        }
    }

    /// The same step, skipped for a source that meets `reach`.
    const fn unless(mut self, reach: TemporalIntentReach) -> Step {
        self.unless = Some(reach);
        self
    }

    /// Whether the step runs for `source`.
    fn runs_for(&self, source: &IntentSource<'_>) -> bool {
        self.need.is_none_or(|need| source.may_meet(need)) && self.unless.is_none_or(|reach| !source.may_meet(reach))
    }
}

/// Apply the intents of `source` to the history of `target`, in the caller's
/// transaction, which holds the identity row of every Entity the source
/// records history for. The statements read whether an Entity holds a
/// Temporal Evolution before they extend it, and the row lock keeps a clause
/// 5.6.16 deletion from giving the Evolution up in between.
///
/// A statement no intent of the source reaches is not run, and each
/// statement of a bound source is sent only the fields of the entries it
/// reads. An intent that
/// observes an Entity with no Temporal Evolution and states no type to create
/// one refuses the whole application: clause 4.5.1 makes at least one type
/// part of an Entity, and nothing may invent one.
///
/// Every step reads the intents through `UNNEST` of one bound array, so the
/// caller begins its transaction planned as `StatementPlanning::GenericSerial`
/// sets out, and each step is planned once per connection.
///
/// # Errors
///
/// Returns [`TemporalStoreError::NotFound`] naming the Entity of the first such
/// intent, [`TemporalStoreError::InstanceClaimRace`] when a concurrent writer
/// claimed an `instanceId` the source stakes, [`TemporalStoreError::StatementBuild`]
/// when a statement cannot be built, and [`TemporalStoreError::Database`] when
/// one fails.
pub async fn apply_intents_in_tx(connection: &mut PgConnection, source: &IntentSource<'_>, target: &ContextTarget) -> Result<(), TemporalStoreError> {
    let schema = schema_iden(target);
    let mut created = Vec::new();
    for step in ApplicationPlan::of(source).steps() {
        if step.runs_for(source)
            && let Some(evolutions) = run(connection, source, schema.as_ref(), &created, step).await?
        {
            count_gained_types(connection, schema.as_ref(), &evolutions.gained).await?;
            created = evolutions.created;
        }
    }
    Ok(())
}

/// Count every stream of the evolutions in `gained` into the stream census of
/// the branch `schema` names, under the type each gained.
async fn count_gained_types(connection: &mut PgConnection, schema: Option<&DynIden>, gained: &[GainedType]) -> Result<(), TemporalStoreError> {
    if gained.is_empty() {
        return Ok(());
    }
    gained_types_census(schema, gained)
        .map_err(TemporalStoreError::StatementBuild)?
        .to_query()
        .execute(connection)
        .await?;
    Ok(())
}

/// Record the attribute history of `source` alone in the relations of
/// `schema`, whose evolutions and streams the caller has written, so the
/// application creates none. The relations of `schema` are the transaction's
/// temporary copies, which every transaction plans anew, so the statement
/// runs under the planning the transaction already has.
///
/// # Errors
///
/// Returns [`TemporalStoreError::StatementBuild`] when the statement cannot be
/// built and [`TemporalStoreError::Database`] when it fails.
pub(crate) async fn record_history_in_tx(connection: &mut PgConnection, source: &IntentSource<'_>, schema: &DynIden) -> Result<(), TemporalStoreError> {
    let step = Step::of(
        StepRole::Write,
        Some(TemporalIntentReach::AttributeEntry),
        EntryReads::Everything,
        |source, schema| history_statement(source, schema).map(StepStatement::from),
    );
    run(connection, source, Some(schema), &[], step).await?;
    Ok(())
}

/// Run one step over `source` in the branch `schema` names, `created` the keys
/// of the evolutions the application created, and return what an
/// [`StepRole::Evolve`] step wrote.
async fn run(
    connection: &mut PgConnection,
    source: &IntentSource<'_>,
    schema: Option<&DynIden>,
    created: &[i64],
    Step { role, reads, build, .. }: Step,
) -> Result<Option<Evolutions>, TemporalStoreError> {
    let staged = StagedSource::new(source, reads, created);
    let statement = build(&staged, schema).map_err(TemporalStoreError::StatementBuild)?;
    let query = statement.into_query(staged.into_external());
    match role {
        StepRole::Write => {
            query.execute(&mut *connection).await?;
        }
        StepRole::Evolve => {
            let rows = query.fetch_all(&mut *connection).await?;
            return Ok(Some(Evolutions::of(&rows)?));
        }
        StepRole::Claim => {
            query.execute(&mut *connection).await.map_err(claim_write_failure)?;
        }
        StepRole::Replace => {
            let rows = query.fetch_all(&mut *connection).await?;
            let streams = remove_replaced(&mut *connection, schema, &rows).await?;
            prune_stream_shapes(connection, schema, &streams).await?;
        }
        StepRole::RefuseUntyped => {
            if let Some(row) = query.fetch_optional(&mut *connection).await? {
                let entity_id: String = row.try_get(1)?;
                return Err(TemporalStoreError::NotFound(TemporalNotFoundReason::UntypedEvolution {
                    entity: entity_id.parse::<Identifier>().map_err(StoredCatalogError::EntityId)?,
                }));
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests;
