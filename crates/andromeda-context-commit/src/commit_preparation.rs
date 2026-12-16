//! A commit made ready while the read its writes are computed from runs.
//!
//! A write computed from the Entity's current state reads that state first,
//! and its commit's transaction begins only once the writes are known. The
//! transaction's start depends on nothing the read answers, so an
//! implementation may begin it beside the read: the start then costs the
//! write no wait of its own.

use crate::{
    atomic_write::AtomicWrite,
    committer::{CommitFuture, ContextCommitter},
    registration_fence::RegistrationFence,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::time::system_instant::SystemInstant;
use std::{future::Future, pin::Pin};

/// Owned future returned by [`ContextCommitter::prepare`].
pub type PreparationFuture<'a> = Pin<Box<dyn Future<Output = Box<dyn PreparedCommit<'a> + 'a>> + Send + 'a>>;

/// A commit against one target under one fence, made ready before its writes
/// are known. Dropping it commits nothing.
pub trait PreparedCommit<'a>: Send {
    /// Commit `writes`, accepted at `accepted_at`, against the target and
    /// under the fence the preparation was made for, with the semantics of
    /// [`ContextCommitter::commit`].
    fn commit(self: Box<Self>, accepted_at: SystemInstant, writes: Vec<AtomicWrite>) -> CommitFuture<'a>;
}

/// A preparation that makes nothing ready: its commit is the committer's
/// plain [`ContextCommitter::commit`].
pub struct Unprepared<'a, C: ?Sized> {
    /// The committer the writes go to.
    committer: &'a C,
    /// The branch the writes target.
    target: ContextTarget,
    /// The registrations the writes' forwarding chose.
    fence: RegistrationFence,
}

impl<'a, C: ContextCommitter + ?Sized> Unprepared<'a, C> {
    /// A commit of `committer` against `target` under `fence`, made ready in
    /// no way.
    #[must_use]
    pub const fn new(committer: &'a C, target: ContextTarget, fence: RegistrationFence) -> Unprepared<'a, C> {
        Unprepared { committer, target, fence }
    }
}

impl<'a, C: ContextCommitter + ?Sized> PreparedCommit<'a> for Unprepared<'a, C> {
    fn commit(self: Box<Self>, accepted_at: SystemInstant, writes: Vec<AtomicWrite>) -> CommitFuture<'a> {
        let Unprepared { committer, target, fence } = *self;
        committer.commit(&target, accepted_at, writes, fence)
    }
}
