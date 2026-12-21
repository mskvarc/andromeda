//! Native PostgreSQL atomic context commits.

/// Applying a commit's writes to current state.
mod current_state;
/// Beginning a commit's transaction beside the read its writes are computed
/// from.
mod early_begin;

use crate::{
    attempt_failure::AttemptFailure,
    behind_queue,
    commit_continuation::CommitContinuation,
    commit_refusal::database,
    committer::{
        current_state::EntityMutations,
        early_begin::{CommitOpening, PostgresPreparedCommit},
    },
    consequences::{
        ConsequenceWrite,
        notification_events,
        numbering::{NumberedConsequences, number_consequences},
        side_effects,
    },
    contention_retry::rerun_while_contended,
    deferred_history,
    evolution_establishment,
    history,
    history_mode::{CommitResponse, HistoryPlacement, TemporalHistoryCommitMode},
    job_settlement::settle,
    ordinal_rerun::rerun_with_absolute_ordinals,
    registration_fence_check::{commit_start, fence_standing},
    write_isolation::IsolatedSubmission,
};
use andromeda_configuration::schema::temporal::core_write_history::CoreWriteHistory;
use andromeda_context_commit::{
    atomic_write::AtomicWrite,
    commit_consequence_publisher::CommitConsequencePublisher,
    commit_preparation::{PreparationFuture, PreparedCommit},
    commit_replay::CommitReplay,
    committer::{CommitFuture, ContextCommitter, consequences_land, validate_submission},
    error::CommitError,
    registration_fence::{FenceStanding, RegistrationFence},
    write_outcome::WriteOutcome,
    write_record::WriteRecord,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, entity_type_name::EntityTypeName, time::system_instant::SystemInstant};
use andromeda_postgresql_context_store::current_attribute::row_edit::Ordinals;
use andromeda_postgresql_name_dictionary::name_lookup::NameLookup;
use andromeda_postgresql_pool::{idle_begin::IdleBegins, idle_checkout::begin_idle};
use andromeda_postgresql_seaquery::{
    statement_planning::StatementPlanning,
    transaction::{Isolation, TransactionStart},
};
use andromeda_registration::registration_census::RegistrationCensus;
use sqlx::PgPool;
use std::sync::Arc;

/// Atomic context committer backed by one tenant's PostgreSQL database.
pub struct PostgresAtomicCommitter {
    /// Tenant pool whose connection owns the complete transaction.
    pool: PgPool,
    /// How every commit's transaction begins: its statements reach their rows
    /// by key or through `UNNEST` of bound arrays, so each is planned once per
    /// connection, and the settings travel in the `BEGIN` message.
    start: TransactionStart,
    /// Whether a commit records its temporal history inline or queues it.
    history_mode: TemporalHistoryCommitMode,
    /// Whether Core writes add to the Temporal Evolution they change.
    core_write_history: CoreWriteHistory,
    /// Dictionary the attribute name keys of the entity rows are minted
    /// through.
    attribute_names: Arc<dyn NameLookup<AttributeName>>,
    /// Dictionary the entity rows' type keys are minted through.
    entity_type_names: Arc<dyn NameLookup<EntityTypeName>>,
    /// Edge notification woken when a commit writes notification events or side effects.
    consequence_publisher: Arc<dyn CommitConsequencePublisher>,
    /// How many registrations the tenant holds, which a commit chosen while it
    /// held none is checked against.
    census: RegistrationCensus,
    /// The transactions begun beside the reads their commits' writes are
    /// computed from.
    early_begins: IdleBegins,
}

impl PostgresAtomicCommitter {
    /// Construct the native PostgreSQL commit implementation for one tenant.
    pub fn new(
        pool: &PgPool,
        history_mode: TemporalHistoryCommitMode,
        core_write_history: CoreWriteHistory,
        attribute_names: Arc<dyn NameLookup<AttributeName>>,
        entity_type_names: Arc<dyn NameLookup<EntityTypeName>>,
        consequence_publisher: Arc<dyn CommitConsequencePublisher>,
        census: RegistrationCensus,
    ) -> PostgresAtomicCommitter {
        PostgresAtomicCommitter {
            pool: pool.clone(),
            start: StatementPlanning::GenericSerial.transaction_at(Isolation::ReadCommitted),
            history_mode,
            core_write_history,
            attribute_names,
            entity_type_names,
            consequence_publisher,
            census,
            early_begins: IdleBegins::of_pool(pool),
        }
    }
}

impl PostgresAtomicCommitter {
    /// Commit every write under the write identity `continuation` carries,
    /// numbering every temporal, notification and side-effect consequence from
    /// its base.
    ///
    /// Every durable consequence of this commit (every landed entity's
    /// temporal history entries, its notification events, and its side-effect
    /// job) shares the one write identity and ingestion instant carried by
    /// the record, and draws its ordinals from the one running counter that
    /// starts at the base, in the order [`number_consequences`] gives them.
    /// `commit` and `commit_enqueued` mint a fresh record and start that
    /// counter at zero; `commit_replayed` reuses a durably stored record and resumes
    /// the counter at its stored `base_ordinal`, so a replay's consequences
    /// belong to the write that deferred them and follow the ones that write
    /// already committed.
    ///
    /// One call is one transaction. A transaction the datastore rolls back as
    /// a deadlock or serialization victim ends in
    /// [`CommitError::TransactionContended`] having left nothing behind, which
    /// is what lets [`rerun_while_contended`] run the identical call again
    /// under the same record and base. A write whose own content was refused
    /// ends the attempt in [`AttemptFailure::Refused`], having left nothing
    /// behind either, which is what lets `commit` set that write aside and run
    /// the rest under the same record and base. One the ordinal ceiling refused
    /// ends in [`AttemptFailure::OrdinalsExhausted`], and
    /// [`rerun_with_absolute_ordinals`] runs it again with `ordinals` absolute.
    ///
    /// A replay also removes the job it settles in that one transaction, as
    /// the transaction's first statement and under the job's lease (see
    /// [`settle`]): a replay whose lease had already lapsed ends in
    /// [`CommitError::ReplayLeaseLost`] before it wrote anything, and one that
    /// held it keeps the job row-locked until it commits, however long the
    /// replay runs.
    ///
    /// `response` says whether the client waits for the consequences, which
    /// decides where a live-branch commit's history is placed. Under a fence
    /// of `opening` that a registration written since claims part of `writes`,
    /// the commit ends in [`CommitError::RegistrationsChanged`] having written
    /// nothing. The attempt runs in the transaction `opening` began beside the
    /// read the writes were computed from, where it began one; otherwise it
    /// begins its own.
    async fn commit_under(
        &self,
        target: &ContextTarget,
        continuation: CommitContinuation,
        writes: &[AtomicWrite],
        response: CommitResponse,
        ordinals: Ordinals,
        opening: &CommitOpening<'_>,
    ) -> Result<Vec<WriteOutcome>, AttemptFailure> {
        let fence = opening.fence();
        let record = continuation.record();
        let base = continuation.base();
        let settles = continuation.settles();
        if writes.is_empty() && settles.is_none() {
            return Ok(Vec::new());
        }
        validate_submission(writes)?;
        let mut tx = match opening.take_begun() {
            Some(tx) => tx,
            None => begin_idle(&self.pool, &commit_start(&self.start, fence))
                .await
                .map_err(|error| database(&error))?,
        };
        if fence_standing(&mut tx, fence, &self.census, writes, self.attribute_names.as_ref()).await? == FenceStanding::Overtaken {
            return Err(AttemptFailure::Failed(CommitError::RegistrationsChanged));
        }
        // Every fallible phase below borrows this owned transaction. SQLx
        // rolls it back when an early `?` drops it, so no entity mutation
        // can survive a failed history, notification or side-effect write,
        // and a settled job is restored with its lease.
        if let Some(lease) = settles {
            settle(&mut tx, lease).await?;
        }
        if writes.is_empty() {
            tx.commit().await.map_err(|error| database(&error))?;
            return Ok(Vec::new());
        }
        let placement = self.history_mode.placement(target, response);
        let establishing = evolution_establishment::establishing(placement.inline_recording(), writes, self.core_write_history);
        let EntityMutations { outcomes, established } = self
            .apply_entities(&mut tx, target, writes, record.recorded_at(), &establishing, ordinals)
            .await?;
        let landed: Vec<&AtomicWrite> = writes
            .iter()
            .zip(&outcomes)
            .filter(|(_, outcome)| consequences_land(outcome))
            .map(|(write, _)| write)
            .collect();
        let NumberedConsequences {
            intents,
            events,
            events_base,
            job_base,
        } = number_consequences(&landed, &record, base, self.core_write_history)?;
        let queued = match placement {
            HistoryPlacement::Inline(recorder) => {
                let established = evolution_establishment::confirm(&mut tx, target, &intents, established).await?;
                history::apply(recorder, &mut tx, target, &record, &intents, &established).await?;
                ConsequenceWrite::Nothing
            }
            HistoryPlacement::Queued { recorder, .. } => {
                evolution_establishment::confirm(&mut tx, target, &[], established).await?;
                deferred_history::apply(&mut tx, recorder, &record, &intents).await?
            }
            HistoryPlacement::BehindQueued { recorder, .. } => behind_queue::apply(&mut tx, recorder, &record, intents, established).await?,
        };
        let notifications = notification_events::apply(
            &mut tx,
            target,
            events,
            continuation,
            events_base,
            self.entity_type_names.as_ref(),
            self.attribute_names.as_ref(),
        )
        .await?;
        let side_effects = side_effects::apply(
            &mut tx,
            target,
            &landed,
            &record,
            job_base,
            self.entity_type_names.as_ref(),
            self.attribute_names.as_ref(),
        )
        .await?;

        tx.commit().await.map_err(|error| database(&error))?;
        tracing::debug!(write_id = %record.write_id(), writes = writes.len(), "atomic context write committed");
        if queued == ConsequenceWrite::Written
            && let HistoryPlacement::Queued { publisher, .. } | HistoryPlacement::BehindQueued { publisher, .. } = placement
        {
            publisher.intents_available();
        }
        // Wake the consequence drains only for the commit that enqueued their
        // work, so an idle tenant's widened fallback stays quiet.
        if notifications == ConsequenceWrite::Written {
            self.consequence_publisher.notifications_available();
        }
        if side_effects == ConsequenceWrite::Written {
            self.consequence_publisher.side_effects_available();
        }
        Ok(outcomes)
    }

    /// Commit `writes` under a write identity freshly minted at `accepted_at`,
    /// answered as `response`, opened as `opening` says.
    ///
    /// Every refused write is set aside and the rest run again, one attempt per
    /// refusal, so a successful commit costs one transaction and each refused
    /// entity costs its chunk one more.
    async fn commit_fresh(
        &self,
        target: &ContextTarget,
        accepted_at: SystemInstant,
        writes: Vec<AtomicWrite>,
        response: CommitResponse,
        opening: &CommitOpening<'_>,
    ) -> Result<Vec<WriteOutcome>, CommitError> {
        let record = WriteRecord::mint(accepted_at.get());
        let mut submission = IsolatedSubmission::new(writes);
        loop {
            let attempt = rerun_with_absolute_ordinals(|ordinals| {
                let writes = submission.writes();
                rerun_while_contended(move || self.commit_under(target, CommitContinuation::Fresh(record), writes, response, ordinals, opening))
            });
            match attempt.await {
                Ok(landed) => return submission.outcomes(landed),
                Err(AttemptFailure::Refused(refused)) => submission.set_aside(&refused.entity_id, refused.refusal)?,
                Err(failed @ (AttemptFailure::OrdinalsExhausted | AttemptFailure::Failed(_))) => return Err(failed.into_commit_error()),
            }
        }
    }
}

impl ContextCommitter for PostgresAtomicCommitter {
    fn commit(&self, target: &ContextTarget, accepted_at: SystemInstant, writes: Vec<AtomicWrite>, fence: RegistrationFence) -> CommitFuture<'_> {
        let target = target.clone();
        Box::pin(async move {
            self.commit_fresh(&target, accepted_at, writes, CommitResponse::Synchronous, &CommitOpening::under(fence))
                .await
        })
    }

    fn prepare(&self, target: &ContextTarget, fence: RegistrationFence) -> PreparationFuture<'_> {
        let target = target.clone(); // clone: the preparation outlives the borrowed target.
        Box::pin(async move {
            let opening = self.open_early(fence).await;
            let prepared: Box<dyn PreparedCommit<'_> + '_> = Box::new(PostgresPreparedCommit {
                committer: self,
                target,
                opening,
            });
            prepared
        })
    }

    fn commit_enqueued(&self, accepted_at: SystemInstant, writes: Vec<AtomicWrite>, fence: RegistrationFence) -> CommitFuture<'_> {
        Box::pin(async move {
            self.commit_fresh(
                &ContextTarget::Live,
                accepted_at,
                writes,
                CommitResponse::RespondAsync,
                &CommitOpening::under(fence),
            )
            .await
        })
    }

    fn commit_replayed(&self, target: &ContextTarget, replay: CommitReplay, writes: Vec<AtomicWrite>) -> CommitFuture<'_> {
        let target = target.clone();
        Box::pin(async move {
            let opening = CommitOpening::under(RegistrationFence::Unfenced);
            let (target, writes, opening) = (&target, writes.as_slice(), &opening);
            rerun_with_absolute_ordinals(|ordinals| {
                rerun_while_contended(move || {
                    self.commit_under(
                        target,
                        CommitContinuation::Replay(replay),
                        writes,
                        CommitResponse::Synchronous,
                        ordinals,
                        opening,
                    )
                })
            })
            .await
            .map_err(AttemptFailure::into_commit_error)
        })
    }
}
