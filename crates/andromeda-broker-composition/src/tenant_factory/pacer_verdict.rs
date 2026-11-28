//! What one read of a tenant's obligations decides for its timers, and how
//! long the decision stands.

use crate::tenant_factory::obligation_source::{DueObligations, Obligation};
use andromeda_tenancy::pending_work::PendingWork;
use std::{sync::Arc, time::SystemTime};
use tokio::time::Instant;

/// Whether a timer tick does its work or rests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PassAdmission {
    /// Run the pass.
    Sweep,
    /// Skip this pass without touching the database; nothing it serves is due
    /// before `until`.
    Rest {
        /// When the pass's obligation falls due, or the tenant's next
        /// obligation read is taken, whichever is sooner.
        until: Instant,
    },
}

/// Whether anything the tenant owes is due now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Owed {
    /// Some obligation is due now.
    DueNow,
    /// Nothing the tenant owes is due now.
    NothingDue,
    /// The obligations could not be read.
    Unread,
}

/// What the last obligation read decided, for every timer of the tenant.
///
/// Each read carries the sequence number it finished under. A tick that was
/// waiting when a read finished shares that read's verdict, whatever it is,
/// when the read saw every change the tick knew of.
#[derive(Debug, Clone)]
pub(super) enum Verdict {
    /// No read yet.
    Unread,
    /// The read failed: the ticks waiting for it sweep, and the next tick
    /// reads again.
    Failed {
        /// The sequence number of the read.
        read: u64,
        /// How many changes the tenant had seen when the read was taken.
        seen_changes: u64,
    },
    /// The read answered when each obligation falls due.
    Read {
        /// The sequence number of the read.
        read: u64,
        /// How many changes the tenant had seen when the read was taken; a
        /// later change voids the verdict.
        seen_changes: u64,
        /// When each obligation falls due, as the read took it.
        due: ReadObligations,
        /// When the tenant next reads its obligations, whatever is due.
        until: Instant,
    },
}

/// When each obligation falls due, as one read took it: the wall-clock
/// instants it read, placed on the monotonic clock at the moment of the read,
/// so every tick it decides measures the same due instant.
#[derive(Debug, Clone)]
pub(super) struct ReadObligations {
    /// When each obligation falls due, shared with every tick it decides.
    obligations: Arc<DueObligations>,
    /// The monotonic instant of the read.
    read_at: Instant,
    /// The wall-clock instant of the read.
    read_at_wall: SystemTime,
}

impl ReadObligations {
    /// The obligations a read taken at `read_at`, wall-clock `read_at_wall`,
    /// found.
    pub(super) fn new(obligations: DueObligations, read_at: Instant, read_at_wall: SystemTime) -> ReadObligations {
        ReadObligations {
            obligations: Arc::new(obligations),
            read_at,
            read_at_wall,
        }
    }

    /// The monotonic instant `due`, a wall-clock instant this read found, falls
    /// at; the read's own instant for one already past.
    fn instant_of(&self, due: SystemTime) -> Instant {
        self.read_at + due.duration_since(self.read_at_wall).unwrap_or_default()
    }

    /// When `obligation` falls due on the monotonic clock, `None` when nothing
    /// of it is outstanding.
    fn due(&self, obligation: Obligation) -> Option<Instant> {
        self.obligations.due(obligation).map(|due| self.instant_of(due))
    }

    /// When the earliest obligation falls due on the monotonic clock, `None`
    /// when nothing is outstanding.
    fn earliest(&self) -> Option<Instant> {
        self.obligations.earliest().map(|due| self.instant_of(due))
    }

    /// The earliest obligation as the wake schedule records it: the
    /// wall-clock instant the read found.
    fn pending_work(&self) -> PendingWork {
        self.obligations.earliest().map_or(PendingWork::None, PendingWork::DueAt)
    }
}

/// What the verdict in force tells a tick.
#[derive(Debug, Clone)]
pub(super) enum Standing {
    /// The read answered; it stands until `until`.
    Read {
        /// When each obligation falls due.
        due: ReadObligations,
        /// When the tenant next reads its obligations.
        until: Instant,
    },
    /// The read failed.
    Failed,
}

impl Verdict {
    /// The standing this verdict gives a tick that arrived at `now`, after
    /// `changes` changes and `reads_finished` finished reads: a verdict still
    /// in force, or one a read that saw the tick's changes and finished after
    /// the tick arrived produced. `None` when the tick has to read.
    pub(super) fn standing_for(&self, now: Instant, changes: u64, reads_finished: u64) -> Option<Standing> {
        let awaited = |read: u64, seen_changes: u64| read > reads_finished && seen_changes >= changes;
        match self {
            Verdict::Read {
                read,
                seen_changes,
                due,
                until,
            } if awaited(*read, *seen_changes) || (*seen_changes == changes && now < *until) => Some(Standing::Read {
                due: due.clone(),
                until: *until,
            }),
            Verdict::Failed { read, seen_changes } if awaited(*read, *seen_changes) => Some(Standing::Failed),
            Verdict::Unread | Verdict::Failed { .. } | Verdict::Read { .. } => None,
        }
    }
}

impl Standing {
    /// Whether a tick of a pass serving `obligation` runs.
    ///
    /// A failed read sweeps: the pass itself is the authority on what is due,
    /// so an unreadable obligation never delays one.
    pub(super) fn admission(&self, obligation: Obligation) -> PassAdmission {
        match self {
            Standing::Failed => PassAdmission::Sweep,
            Standing::Read { due, until } => match due.due(obligation) {
                Some(at) if at <= Instant::now() => PassAdmission::Sweep,
                Some(at) => PassAdmission::Rest { until: (*until).min(at) },
                None => PassAdmission::Rest { until: *until },
            },
        }
    }

    /// What the tenant owes next, `None` when the read failed.
    pub(super) fn pending_work(&self) -> Option<PendingWork> {
        match self {
            Standing::Failed => None,
            Standing::Read { due, .. } => Some(due.pending_work()),
        }
    }

    /// Whether anything the tenant owes is due now.
    pub(super) fn owed(&self) -> Owed {
        match self {
            Standing::Failed => Owed::Unread,
            Standing::Read { due, .. } => match due.earliest() {
                Some(at) if at <= Instant::now() => Owed::DueNow,
                Some(_) | None => Owed::NothingDue,
            },
        }
    }
}
