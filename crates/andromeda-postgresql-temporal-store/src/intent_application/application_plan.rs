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
//! leave those rows as they were. A source holding an untyped observation
//! beside attribute entries, and no client-supplied `instanceId`, has no
//! statement between the refusal of the observation and the recording, so
//! the recording answers the refusal itself.

use crate::intent_application::{
    Step,
    StepRole,
    intent_source::{EntryReads, IntentSource},
    step_statement::StepStatement,
};
use andromeda_postgresql_stored_values::temporal_intent_reach::TemporalIntentReach;

/// How an application runs its statements.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ApplicationPlan {
    /// The evolutions, the missing streams, the attribute history and the
    /// Scope rows in one statement.
    Fused,
    /// The evolutions, then the recording, which answers the refusal of an
    /// untyped observation.
    RefusingRecording,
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
        } else if source.may_meet(TemporalIntentReach::UntypedObservation)
            && source.may_meet(TemporalIntentReach::AttributeEntry)
            && !source.may_meet(TemporalIntentReach::VerbatimInstance)
        {
            ApplicationPlan::RefusingRecording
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
                StepStatement::Fused,
            )],
            ApplicationPlan::RefusingRecording => vec![
                evolution_step(),
                Step::of(
                    StepRole::RefuseUntyped,
                    Some(TemporalIntentReach::AttributeEntry),
                    EntryReads::Everything,
                    StepStatement::RefusingRecording,
                ),
            ],
            ApplicationPlan::Sequenced => sequenced_steps(),
        }
    }
}

/// The statement writing the Temporal Evolutions of the Entities intents state
/// types for, and the memberships of the types they gained.
const fn evolution_step() -> Step {
    Step::of(
        StepRole::Evolve,
        Some(TemporalIntentReach::TypedIntent),
        EntryReads::IdentitiesAndInstants,
        StepStatement::EvolutionsAndMemberships,
    )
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
///
/// The claims are staked in the live branch alone, where a drain applies
/// several intents of one Entity at once. A Snapshot branch has no queue, so
/// an application there records one commit, which holds one intent for an Entity
/// and the lock on its identity row: the replacement it reads first already
/// sees every instance the branch holds.
fn sequenced_steps() -> Vec<Step> {
    let identities = EntryReads::Identities;
    vec![
        evolution_step(),
        Step::of(
            StepRole::RefuseUntyped,
            Some(TemporalIntentReach::UntypedObservation),
            identities,
            StepStatement::UntypedObservations,
        ),
        Step::of(
            StepRole::Replace,
            Some(TemporalIntentReach::VerbatimInstance),
            identities,
            StepStatement::ReplacedInstances,
        ),
        Step::of(
            StepRole::Write,
            Some(TemporalIntentReach::VerbatimInstance),
            identities,
            StepStatement::ReleasedClaims,
        )
        .in_live_branch(),
        Step::of(StepRole::Claim, Some(TemporalIntentReach::VerbatimInstance), identities, StepStatement::Claims).in_live_branch(),
        Step::of(
            StepRole::Write,
            Some(TemporalIntentReach::AttributeEntry),
            EntryReads::Everything,
            StepStatement::Recording,
        ),
        Step::of(
            StepRole::Write,
            Some(TemporalIntentReach::ScopeEntry),
            EntryReads::Everything,
            StepStatement::ScopeHistory,
        )
        .unless(TemporalIntentReach::AttributeEntry),
    ]
}
