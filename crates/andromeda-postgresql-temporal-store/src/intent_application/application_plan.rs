//! Which statements an application runs, and in which order.
//!
//! A source whose intents state types only for Entities whose Temporal
//! Evolution the commit's own entity writes established, that records
//! attribute entries, and that holds no untyped observation, no attribute
//! entry of an intent stating no type and no client-supplied `instanceId`,
//! needs none of the statements between the evolutions and the history. One
//! statement writes its evolutions, its missing streams, its attribute history
//! and its Scope rows.
//!
//! Every other source runs the sequence. A source proposing evolutions has
//! the upsert's conflict action rewrite their identity rows, and PostgreSQL
//! changes a row only once per statement, so a horizon raise beside it would
//! leave those rows as they were.

use crate::intent_application::{
    Step,
    StepRole,
    StepStatement,
    catalog_statements::{evolutions_and_memberships_statement, untyped_observations_statement},
    fused_statement::fused_statement,
    history_statements::{claims_statement, released_claims_statement, replaced_instances_statement, scope_history_statement},
    intent_source::{EntryReads, IntentSource},
    recording_statement::recording_statement,
};
use andromeda_postgresql_stored_values::temporal_intent_reach::TemporalIntentReach;

/// How an application runs its statements.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ApplicationPlan {
    /// The evolutions, the missing streams, the attribute history and the
    /// Scope rows in one statement.
    Fused,
    /// One statement for each step.
    Sequenced,
}

impl ApplicationPlan {
    /// The plan applying `source`.
    pub(crate) fn of(source: &IntentSource<'_>) -> ApplicationPlan {
        let records_evolved_attributes = source.may_meet(TemporalIntentReach::TypedIntent) && source.may_meet(TemporalIntentReach::AttributeEntry);
        let needs_sequence = [
            TemporalIntentReach::UntypedObservation,
            TemporalIntentReach::UntypedAttributeEntry,
            TemporalIntentReach::VerbatimInstance,
        ]
        .into_iter()
        .any(|need| source.may_meet(need));
        if records_evolved_attributes && !needs_sequence && !source.proposes_evolutions() {
            ApplicationPlan::Fused
        } else {
            ApplicationPlan::Sequenced
        }
    }

    /// The statements the plan runs, in order.
    pub(crate) fn steps(self) -> Vec<Step> {
        match self {
            ApplicationPlan::Fused => vec![Step::of(
                StepRole::Evolve,
                Some(TemporalIntentReach::TypedIntent),
                EntryReads::Everything,
                |source, schema| fused_statement(source, schema).map(StepStatement::from),
            )],
            ApplicationPlan::Sequenced => sequenced_steps(),
        }
    }
}

/// The statements applying the intents of a source one step at a time, in the
/// order they run: the Temporal Evolutions before the history that extends
/// them, the refusal of an untyped observation after the evolutions the source
/// itself creates, the instance replacements before the claims and rows that
/// take their place, then the recording of the attribute entries with the
/// streams their grains lack and the Scope rows, which a statement of their own
/// records only for a source recording no attribute entry. Only the recording
/// reads the entries' values. Every statement reading attribute entries after
/// the evolutions are written reads the keys of the ones the application
/// created, which decide the ends of an instance it records.
fn sequenced_steps() -> Vec<Step> {
    let identities = EntryReads::Identities;
    vec![
        Step::of(
            StepRole::Evolve,
            Some(TemporalIntentReach::TypedIntent),
            EntryReads::IdentitiesAndInstants,
            |source, schema| evolutions_and_memberships_statement(source, schema).map(StepStatement::from),
        ),
        Step::of(
            StepRole::RefuseUntyped,
            Some(TemporalIntentReach::UntypedObservation),
            identities,
            |source, schema| Ok(untyped_observations_statement(source, schema).into()),
        ),
        Step::of(StepRole::Replace, Some(TemporalIntentReach::VerbatimInstance), identities, |source, schema| {
            Ok(replaced_instances_statement(source, schema).into())
        }),
        Step::of(StepRole::Write, Some(TemporalIntentReach::VerbatimInstance), identities, |source, schema| {
            Ok(released_claims_statement(source, schema).into())
        }),
        Step::of(StepRole::Claim, Some(TemporalIntentReach::VerbatimInstance), identities, |source, schema| {
            claims_statement(source, schema).map(StepStatement::from)
        }),
        Step::of(
            StepRole::Write,
            Some(TemporalIntentReach::AttributeEntry),
            EntryReads::Everything,
            |source, schema| recording_statement(source, schema).map(StepStatement::from),
        ),
        Step::of(
            StepRole::Write,
            Some(TemporalIntentReach::ScopeEntry),
            EntryReads::Everything,
            |source, schema| scope_history_statement(source, schema).map(StepStatement::from),
        )
        .unless(TemporalIntentReach::AttributeEntry),
    ]
}
