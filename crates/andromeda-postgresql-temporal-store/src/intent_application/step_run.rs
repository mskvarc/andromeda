//! Running one statement of an application, and reading what it answers.

use crate::{
    error::TemporalStoreError,
    instance_claim_race::claim_write_failure,
    intent_application::{
        Step,
        StepRole,
        intent_source::IntentSource,
        replaced_rows::remove_replaced,
        staged_source::{QueueCheck, StagedSource},
        step_statement::{QueueReading, shaped_step},
    },
    stored_catalog_error::StoredCatalogError,
    stream_census::GainedType,
    stream_shape_pruning::prune_stream_shapes,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_postgresql_seaquery::statement_arguments::StatementArguments;
use andromeda_temporal::temporal_not_found_reason::TemporalNotFoundReason;
use sea_query::DynIden;
use sqlx::{PgConnection, Row, postgres::PgRow};

/// What the evolution step of an application wrote.
#[derive(Debug, Default)]
pub(super) struct Evolutions {
    /// The keys of the Temporal Evolutions it created.
    pub(super) created: Vec<i64>,
    /// The types the Temporal Evolutions that existed gained.
    pub(super) gained: Vec<GainedType>,
}

impl Evolutions {
    /// The evolutions the rows of the evolution statement return, each an
    /// entity key, whether the statement created it and the types it gained,
    /// from the column `answer` names on. A guarded statement's row of NULLs
    /// names none.
    fn of(rows: &[PgRow], answer: AnswerColumns) -> Result<Evolutions, sqlx::Error> {
        let first = answer.first();
        let mut evolutions = Evolutions::default();
        for row in rows {
            let Some(entity_key) = row.try_get::<Option<i64>, _>(first)? else {
                continue;
            };
            if row.try_get(first + 1)? {
                evolutions.created.push(entity_key);
            }
            let gained: Vec<i32> = row.try_get(first + 2)?;
            evolutions.gained.extend(gained.into_iter().map(|type_key| GainedType { entity_key, type_key }));
        }
        Ok(evolutions)
    }
}

/// Where a statement's own answer starts among the columns it returns.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AnswerColumns {
    /// At the first column.
    Leading,
    /// After the column saying whether the guard held.
    AfterGuard,
}

impl AnswerColumns {
    /// The index of the answer's first column.
    const fn first(self) -> usize {
        match self {
            AnswerColumns::Leading => 0,
            AnswerColumns::AfterGuard => 1,
        }
    }
}

/// What one statement of an application did.
pub(super) enum StepAnswer {
    /// It ran; an [`StepRole::Evolve`] step answers what it wrote.
    Ran(Option<Evolutions>),
    /// It wrote nothing: an intent of the source's Entities is queued.
    Queued,
}

/// Run one step over `source` in the branch `schema` names, `created` the keys
/// of the evolutions the application created, its statement guarded as
/// `check` says where it can carry the guard, and return what an
/// [`StepRole::Evolve`] step wrote.
pub(super) async fn run(
    connection: &mut PgConnection,
    source: &IntentSource<'_>,
    schema: Option<&DynIden>,
    created: &[i64],
    Step { role, reads, statement, .. }: Step,
    check: QueueCheck,
) -> Result<StepAnswer, TemporalStoreError> {
    let check = match statement.queue_reading() {
        QueueReading::Guardable => check,
        QueueReading::Unguardable => QueueCheck::Unchecked,
    };
    let mut arguments = StatementArguments::default();
    let staged = StagedSource::new(source, reads, created, check, &mut arguments);
    let answer = match staged.guard() {
        Some(_) => AnswerColumns::AfterGuard,
        None => AnswerColumns::Leading,
    };
    let query = shaped_step(statement, staged, schema, arguments)
        .map_err(TemporalStoreError::StatementBuild)?
        .into_query();
    match role {
        StepRole::Write => match answer {
            AnswerColumns::Leading => {
                query.execute(&mut *connection).await?;
            }
            AnswerColumns::AfterGuard => {
                let rows = query.fetch_all(&mut *connection).await?;
                if guard_state(&rows, answer)? == GuardState::Held {
                    return Ok(StepAnswer::Queued);
                }
            }
        },
        StepRole::Evolve => {
            let rows = query.fetch_all(&mut *connection).await?;
            if guard_state(&rows, answer)? == GuardState::Held {
                return Ok(StepAnswer::Queued);
            }
            return Ok(StepAnswer::Ran(Some(Evolutions::of(&rows, answer)?)));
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
            let rows = query.fetch_all(&mut *connection).await?;
            if guard_state(&rows, answer)? == GuardState::Held {
                return Ok(StepAnswer::Queued);
            }
            if let Some(entity) = first_refused(&rows, answer)? {
                return Err(TemporalStoreError::NotFound(TemporalNotFoundReason::UntypedEvolution { entity }));
            }
        }
    }
    Ok(StepAnswer::Ran(None))
}

/// Whether a guarded statement's guard held, read from the first column of
/// the row it always returns.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum GuardState {
    /// An intent of the source's Entities is queued, and the statement wrote
    /// nothing.
    Held,
    /// None is, or the statement was not guarded.
    Clear,
}

/// The state of the guard of the statement that returned `rows`, its answer
/// starting where `answer` says.
fn guard_state(rows: &[PgRow], answer: AnswerColumns) -> Result<GuardState, sqlx::Error> {
    match (answer, rows.first()) {
        (AnswerColumns::AfterGuard, Some(row)) if row.try_get::<bool, _>(0)? => Ok(GuardState::Held),
        (AnswerColumns::AfterGuard, Some(_) | None) | (AnswerColumns::Leading, _) => Ok(GuardState::Clear),
    }
}

/// The Entity of the refused intent with the lowest key among `rows`, each an
/// intent key and an Entity from the column `answer` names on; `None` when no
/// intent is refused.
fn first_refused(rows: &[PgRow], answer: AnswerColumns) -> Result<Option<Identifier>, TemporalStoreError> {
    let first = answer.first();
    let mut refused: Option<(i64, String)> = None;
    for row in rows {
        let Some(intent_key) = row.try_get::<Option<i64>, _>(first)? else {
            continue;
        };
        if refused.as_ref().is_none_or(|(lowest, _)| intent_key < *lowest) {
            refused = Some((intent_key, row.try_get(first + 1)?));
        }
    }
    refused
        .map(|(_, entity_id)| {
            entity_id
                .parse::<Identifier>()
                .map_err(|error| TemporalStoreError::from(StoredCatalogError::EntityId(error)))
        })
        .transpose()
}
