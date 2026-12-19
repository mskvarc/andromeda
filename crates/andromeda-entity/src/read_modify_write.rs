//! Turning a read plus a computation into an optimistic write.
//!
//! Every entity mutation that is a function of the entity's current state
//! (merge, replace, all five attribute-level operations, the clause 5.6.21 purge
//! and the clause 4.22 sweep) reads the state outside the writing
//! transaction. The write it produces is therefore only meaningful against the
//! state it was computed from, so it states that state's clause 4.8
//! `modifiedAt` and the store refuses it if the entity has moved on.
//!
//! Without that, a concurrent writer's change is silently overwritten: two
//! requests that read the same payload and append different attributes each
//! write the whole entity back, and the second erases the first while both of
//! their history rows land. The Entity API and the Temporal Evolution then
//! disagree permanently, because nothing sweeps the difference away.

use crate::{
    EntityService,
    contended_attempt::ContendedAttempt,
    entity_invariant::EntityInvariant,
    entity_snapshot::EntitySnapshot,
    error::EntityError,
    write_target::WriteTarget,
};
use andromeda_context_commit::{
    atomic_write::AtomicWrite,
    attempt_instant::AttemptInstant,
    precondition::{AfterAttempt, Precondition, after_attempt},
    registration_fence::RegistrationFence,
    store_instant::StoreInstant,
    write_outcome::{WriteOutcome, single},
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time::system_instant::SystemInstant};
use std::ops::ControlFlow;

/// What one attempt of a computed write asked the store to do.
#[derive(Clone, Copy)]
enum ComputedWrite {
    /// The attempt produced a write to store.
    Stored,
    /// The attempt changed nothing, so nothing is stored.
    Nothing,
}

impl ComputedWrite {
    /// What an attempt that produced `write` asked of the store.
    const fn of(write: Option<&AtomicWrite>) -> ComputedWrite {
        match write {
            Some(_) => ComputedWrite::Stored,
            None => ComputedWrite::Nothing,
        }
    }
}

/// What a computed write produced besides the write, and when it landed.
pub(crate) struct ComputedLanding<T> {
    /// What the computation of the attempt that landed produced.
    pub(crate) value: T,
    /// The store instant of the commit that changed the entity, `None` when
    /// the computation changed nothing and nothing was stored.
    pub(crate) committed_at: Option<StoreInstant>,
}

impl EntityService {
    /// Commit one entity's read-modify-write, re-reading whatever a concurrent
    /// writer superseded.
    ///
    /// `build` turns the entity as read (its state and its clause 4.8 system
    /// attributes) into the write that supersedes it, or `None` when the state
    /// needs no write at all, settling its system times at the instant it is
    /// handed, which the commit records the write's history and the entity's
    /// `modifiedAt` at. It runs once per attempt, each attempt at an
    /// instant read after the state it computes from, so it must not consume
    /// anything it needs again. The store refuses an attempt stamped before an
    /// instant the entity holds, which only a clock that stepped back
    /// produces, and the next attempt is stamped after that instant (clause
    /// 4.8).
    ///
    /// Returns `None` when the entity does not exist or when `build` declined to
    /// produce a write.
    ///
    /// Requests that target the same entity take the same broker-side guard, so
    /// the compare-and-set only ever loses to a writer this process does not
    /// own, another broker instance, or a batch chunk holding the guard for a
    /// set of identifiers. Those losses are absorbed by re-reading behind the
    /// write backoff, which separates writers that collided rather than
    /// restarting them together.
    ///
    /// Every attempt commits only while the registrations stand as `fence`
    /// says the write's forwarding chose them (clause 4.3.6.3).
    ///
    /// # Errors
    ///
    /// Propagates whatever `build` or the coordinator returns, and reports
    /// [`EntityError::Contention`] once the attempt budget is spent.
    pub(crate) async fn commit_read_modify_write<B>(
        &self,
        target: &ContextTarget,
        id: &Identifier,
        fence: RegistrationFence,
        mut build: B,
    ) -> Result<Option<WriteOutcome>, EntityError>
    where
        B: FnMut(&EntitySnapshot, SystemInstant) -> Result<Option<AtomicWrite>, EntityError>,
    {
        let _id_guard = self.id_locks.lock(target, id).await;

        let mut instant = AttemptInstant::default();
        let mut run = self.contended_run();
        let settled = loop {
            let outcome = async {
                // The commit's transaction depends on nothing the read answers,
                // so it is made ready beside it.
                let (snapshot, prepared) = futures::join!(self.snapshots.get_snapshot(target, id), self.writes.prepare(target, fence));
                let Some(snapshot) = snapshot? else {
                    return Ok(None);
                };
                let now = instant.next();
                let Some(mut write) = build(&snapshot, now)? else {
                    return Ok(None);
                };
                write.precondition = Precondition::UnchangedSince(snapshot.version);

                let committed = prepared.commit(now, vec![write]).await.map_err(EntityError::from)?;
                let outcome = single(committed).map_err(EntityError::from)?;
                match after_attempt(&outcome) {
                    AfterAttempt::Settled => Ok(Some(outcome)),
                    AfterAttempt::Vanished => Ok(None),
                    // The next attempt re-reads the state the write is computed
                    // from.
                    AfterAttempt::Reread => Err(ContendedAttempt::Lost),
                    AfterAttempt::Restamp(latest) => {
                        instant.refused(latest);
                        Err(ContendedAttempt::Lost)
                    }
                }
            }
            .await;
            if let ControlFlow::Break(settled) = run.settle(outcome, ContendedAttempt::retried).await {
                break settled;
            }
        };
        settled.map_err(|failure| failure.into_entity_error(id))
    }

    /// Commit a read-modify-write and hand back whatever its computation
    /// produced besides the write, with the store instant of the commit that
    /// landed it.
    ///
    /// The notification a mutation raises is a function of the same merge that
    /// produced the write, which attributes it dropped, what the entity looked
    /// like before it, what it looks like after, and that merge runs again on
    /// every attempt. Reading those values off the attempt that actually landed
    /// is what keeps the notification describing the change the store accepted
    /// rather than one an earlier attempt computed and lost.
    ///
    /// `build` returns no write when the computation changed nothing (clause
    /// 5.4: an empty Fragment is a JSON Merge Patch that returns its target
    /// unchanged), and then nothing is stored: the entity's `modifiedAt` stays
    /// as it was. The value `build` produced is still handed back. Every
    /// attempt commits under `fence`, as
    /// [`commit_read_modify_write`](EntityService::commit_read_modify_write)
    /// commits.
    ///
    /// # Errors
    ///
    /// Reports [`EntityError::NotFound`] when the entity is absent or outside
    /// the type selector of `entity`, and otherwise propagates whatever `build` or the coordinator returns.
    pub(crate) async fn commit_computed_write<B, T>(
        &self,
        target: &ContextTarget,
        entity: WriteTarget<'_>,
        fence: RegistrationFence,
        mut build: B,
    ) -> Result<ComputedLanding<T>, EntityError>
    where
        B: FnMut(&EntitySnapshot, SystemInstant) -> Result<(Option<AtomicWrite>, T), EntityError>,
    {
        let id = entity.id;
        let mut produced: Option<(T, ComputedWrite)> = None;
        let landed = self
            .commit_read_modify_write(target, id, fence, |read, now| {
                // Clauses 5.6.2.4 to 5.6.19.4: an entity outside the request's
                // type selector is not the target, whatever the attempt read.
                entity.admits(&read.state)?;
                let (write, value) = build(read, now)?;
                produced = Some((value, ComputedWrite::of(write.as_ref())));
                Ok(write)
            })
            .await?;

        match (landed, produced) {
            (Some(outcome), Some((value, ComputedWrite::Stored | ComputedWrite::Nothing))) => Ok(ComputedLanding {
                value,
                committed_at: outcome.changed_at(),
            }),
            (None, Some((value, ComputedWrite::Nothing))) => Ok(ComputedLanding { value, committed_at: None }),
            (None, Some((_, ComputedWrite::Stored)) | None) => Err(EntityError::not_found(id)),
            (Some(_), None) => Err(EntityInvariant::ReadModifyWriteWithoutResult {
                entity: id.clone(), // clone: the error owns the entity it names.
            }
            .into()),
        }
    }
}
