//! The statement each step of an application runs, rendered once per shape.
//!
//! A step's statement depends on the step, the branch it writes and what the
//! staged source says of the intents (queued or bound, how many evolutions
//! the application created, which evolutions the commit established); it
//! holds no value of the intents, which every run supplies. Each shape is
//! built and rendered the first time an application meets it.

use crate::intent_application::{
    catalog_statements::{evolutions_and_memberships_statement, untyped_observations_statement},
    fused_statement::fused_statement,
    history_statements::{claims_statement, released_claims_statement, replaced_instances_statement, scope_history_statement},
    intent_source::{E, Input},
    recording_statement::{history_statement, recording_statement, refusing_recording_statement},
    staged_source::StagedSource,
};
use andromeda_postgresql_seaquery::{
    statement::AnyStatement,
    statement_arguments::StatementArguments,
    statement_shapes::{ShapedStatement, StatementShapes},
    unnest::UnnestAliased,
};
use sea_query::{DynIden, error::Error as SeaQueryError};

/// The statement a step of an application runs.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum StepStatement {
    /// The evolutions, the missing streams, the attribute history and the
    /// Scope rows in one statement.
    Fused,
    /// The evolutions and the memberships of the types they gained.
    EvolutionsAndMemberships,
    /// The observations of an Entity no evolution can carry.
    UntypedObservations,
    /// The history rows the entries' instances replace.
    ReplacedInstances,
    /// The release of the claims of the replaced instances.
    ReleasedClaims,
    /// The claims of the entries' instances.
    Claims,
    /// The attribute entries, with the streams their grains lack.
    Recording,
    /// The attribute entries, with the streams their grains lack, answering
    /// the observations of an Entity no evolution can carry.
    RefusingRecording,
    /// The Scope rows of a source recording no attribute entry.
    ScopeHistory,
    /// The attribute history alone, in relations whose evolutions and
    /// streams the caller wrote.
    History,
}

/// Whether a step's statement can hold its writes back while an intent of
/// the source's Entities is queued, and answer whether one is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum QueueReading {
    /// It can: it builds its own answer around what it writes.
    Guardable,
    /// It cannot, so the queue is read before it runs.
    Unguardable,
}

impl StepStatement {
    /// Whether the statement can carry the queue guard: the statements a
    /// live write's history starts with, the ones recording its attribute
    /// entries.
    pub(crate) const fn queue_reading(self) -> QueueReading {
        match self {
            StepStatement::Fused | StepStatement::Recording | StepStatement::RefusingRecording => QueueReading::Guardable,
            StepStatement::EvolutionsAndMemberships
            | StepStatement::UntypedObservations
            | StepStatement::ReplacedInstances
            | StepStatement::ReleasedClaims
            | StepStatement::Claims
            | StepStatement::ScopeHistory
            | StepStatement::History => QueueReading::Unguardable,
        }
    }

    /// The statement over `source` in the branch `schema` names.
    ///
    /// # Errors
    ///
    /// Returns [`SeaQueryError`] if a projection ever stops matching its
    /// column list, which the fixed shapes make unreachable.
    pub(crate) fn built(self, source: &StagedSource, schema: Option<&DynIden>) -> Result<AnyStatement, SeaQueryError> {
        Ok(match self {
            StepStatement::Fused => fused_statement(source, schema)?.into(),
            StepStatement::EvolutionsAndMemberships => evolutions_and_memberships_statement(source, schema)?.into(),
            StepStatement::UntypedObservations => untyped_observations_statement(source, schema).into(),
            StepStatement::ReplacedInstances => replaced_instances_statement(source, schema).into(),
            StepStatement::ReleasedClaims => released_claims_statement(source, schema).into(),
            StepStatement::Claims => claims_statement(source, schema)?.into(),
            StepStatement::Recording => recording_statement(source, schema)?.into(),
            StepStatement::RefusingRecording => refusing_recording_statement(source, schema)?.into(),
            StepStatement::ScopeHistory => scope_history_statement(source, schema)?.into(),
            StepStatement::History => history_statement(source, schema)?.into(),
        })
    }
}

/// The shape of one step's statement.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct StepShape {
    /// The statement the step runs.
    statement: StepStatement,
    /// The schema of the branch it writes, `None` for the live branch.
    schema: Option<DynIden>,
    /// What the statement reads of its source.
    source: StagedSource,
}

/// The text of every step statement, by shape.
static STEPS: StatementShapes<StepShape> = StatementShapes::new();

/// The statement of `statement` over `source` in the branch `schema` names,
/// run with `arguments`, the values `source` was staged with.
///
/// # Errors
///
/// Returns [`SeaQueryError`] when the statement of a shape met for the first
/// time cannot be built.
pub(crate) fn shaped_step<'a>(
    statement: StepStatement,
    source: StagedSource,
    schema: Option<&DynIden>,
    arguments: StatementArguments<'a>,
) -> Result<ShapedStatement<'a>, SeaQueryError> {
    let shape = StepShape {
        statement,
        schema: schema.cloned(),
        source,
    };
    STEPS.try_shaped(&shape, arguments, positioned_step)
}

/// The statement of `shape`, its entries and bound intents unnested with
/// their positions.
fn positioned_step(shape: &StepShape) -> Result<UnnestAliased<AnyStatement>, SeaQueryError> {
    Ok(positioned(shape.statement.built(&shape.source, shape.schema.as_ref())?))
}

/// `statement` with every entry unnest and the bound intents unnest numbering
/// its rows, which the composite arrays need `WITH ORDINALITY` for.
pub(crate) fn positioned<S>(statement: S) -> UnnestAliased<S> {
    UnnestAliased::new(statement).with_record_ordinality(E).with_record_ordinality(Input)
}
