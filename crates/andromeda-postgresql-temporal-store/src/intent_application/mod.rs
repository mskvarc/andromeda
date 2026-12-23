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
/// Holding a commit's history back while an intent of its Entities is
/// queued, inside the statement that records it.
mod queue_guard;
/// The entries an application records, and the history rows they become.
mod recorded_entries;
/// The statement recording the attribute entries of an application.
mod recording_statement;
/// Removing the history rows an application's entries replace.
mod replaced_rows;
/// Which Scope entries an application records.
mod scope_judgement;
/// The intents of a source staged for the statements of one step.
pub mod staged_source;
/// Running one statement of an application, and reading what it answers.
mod step_run;
/// The statement each step runs, rendered once per shape.
mod step_statement;
/// Growing the extent and the shape mask of streams in one update.
mod stream_growth;
/// The streams the recording inserts for the grains that hold none.
mod stream_insertion;

use crate::{
    error::TemporalStoreError,
    intent_application::{
        application_plan::ApplicationPlan,
        intent_source::{EntryReads, IntentSource},
        staged_source::QueueCheck,
        step_run::{StepAnswer, run},
        step_statement::{QueueReading, StepStatement},
    },
    stream_census::{GainedType, gained_types_census},
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_postgresql_branch::schema_iden;
use andromeda_postgresql_seaquery::statement::Statement;
use andromeda_postgresql_stored_values::temporal_intent_reach::TemporalIntentReach;
use sea_query::DynIden;
use sqlx::PgConnection;

/// What an application held back while an intent of its Entities is queued
/// did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GuardedApplication {
    /// It recorded the source: no intent of its Entities was queued.
    Recorded,
    /// It recorded nothing: an intent of one of its Entities is queued.
    Queued,
    /// It recorded nothing: it runs no statement that can read the queue
    /// first, so the caller reads it before applying the source.
    Unguardable,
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

/// The branches a step runs in.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StepBranches {
    /// Every branch.
    Every,
    /// The live branch alone.
    Live,
}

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
    /// The branches it runs in.
    branches: StepBranches,
    /// The statement it runs.
    statement: StepStatement,
}

impl Step {
    /// `statement` in `role`, reading `reads` of the entries and changing
    /// something only where the source meets `need`.
    const fn of(role: StepRole, need: Option<TemporalIntentReach>, reads: EntryReads, statement: StepStatement) -> Step {
        Step {
            role,
            need,
            reads,
            unless: None,
            branches: StepBranches::Every,
            statement,
        }
    }

    /// The same step, skipped for a source that meets `reach`.
    const fn unless(mut self, reach: TemporalIntentReach) -> Step {
        self.unless = Some(reach);
        self
    }

    /// The same step, skipped in a Snapshot branch.
    const fn in_live_branch(mut self) -> Step {
        self.branches = StepBranches::Live;
        self
    }

    /// Whether the step runs for `source` in the branch of `target`.
    fn runs_for(&self, source: &IntentSource<'_>, target: &ContextTarget) -> bool {
        let in_branch = match (self.branches, target) {
            (StepBranches::Every, ContextTarget::Live | ContextTarget::Snapshot(_)) | (StepBranches::Live, ContextTarget::Live) => true,
            (StepBranches::Live, ContextTarget::Snapshot(_)) => false,
        };
        in_branch && self.need.is_none_or(|need| source.may_meet(need)) && self.unless.is_none_or(|reach| !source.may_meet(reach))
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
    let steps = ApplicationPlan::of(source)
        .steps()
        .into_iter()
        .filter(|step| step.runs_for(source, target))
        .collect();
    apply_steps(connection, source, target, steps, QueueCheck::Unchecked).await?;
    Ok(())
}

/// Apply the intents of the bound `source` to the history of the live branch
/// as [`apply_intents_in_tx`] does, unless an intent of one of their Entities
/// is queued, which the first statement reads itself ([`GuardedApplication`]).
///
/// The caller holds the identity row of every Entity the source records
/// history for, so once the first statement found none queued no writer
/// queues one before the caller commits, and the statements after it read
/// the queue no more.
///
/// # Errors
///
/// As [`apply_intents_in_tx`].
pub async fn apply_intents_unless_queued(connection: &mut PgConnection, source: &IntentSource<'_>) -> Result<GuardedApplication, TemporalStoreError> {
    let steps: Vec<Step> = ApplicationPlan::of(source)
        .steps()
        .into_iter()
        .filter(|step| step.runs_for(source, &ContextTarget::Live))
        .collect();
    if steps.first().is_none_or(|step| step.statement.queue_reading() == QueueReading::Unguardable) {
        return Ok(GuardedApplication::Unguardable);
    }
    apply_steps(connection, source, &ContextTarget::Live, steps, QueueCheck::Guarded).await
}

/// Run `steps` over `source` in the branch of `target`, the first checked as
/// `first` says and every later one unchecked, counting the streams of the
/// types each evolution gained into the census after the statement that gave
/// them.
async fn apply_steps(
    connection: &mut PgConnection,
    source: &IntentSource<'_>,
    target: &ContextTarget,
    steps: Vec<Step>,
    first: QueueCheck,
) -> Result<GuardedApplication, TemporalStoreError> {
    let schema = schema_iden(target);
    let mut created = Vec::new();
    let mut check = first;
    for step in steps {
        match run(connection, source, schema.as_ref(), &created, step, check).await? {
            StepAnswer::Queued => return Ok(GuardedApplication::Queued),
            StepAnswer::Ran(Some(evolutions)) => {
                count_gained_types(connection, schema.as_ref(), &evolutions.gained).await?;
                created = evolutions.created;
            }
            StepAnswer::Ran(None) => {}
        }
        check = QueueCheck::Unchecked;
    }
    Ok(GuardedApplication::Recorded)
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
        StepStatement::History,
    );
    run(connection, source, Some(schema), &[], step, QueueCheck::Unchecked).await?;
    Ok(())
}

/// Record the Scope events of `source` alone in the relations of `schema`, as
/// [`record_history_in_tx`] records its attribute history.
///
/// # Errors
///
/// As [`record_history_in_tx`].
pub(crate) async fn record_scope_in_tx(connection: &mut PgConnection, source: &IntentSource<'_>, schema: &DynIden) -> Result<(), TemporalStoreError> {
    let step = Step::of(
        StepRole::Write,
        Some(TemporalIntentReach::ScopeEntry),
        EntryReads::Everything,
        StepStatement::ScopeHistory,
    );
    run(connection, source, Some(schema), &[], step, QueueCheck::Unchecked).await?;
    Ok(())
}

#[cfg(test)]
mod tests;
