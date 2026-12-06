//! One pass of the wake loop: the tenants their wake schedule holds due, then,
//! in what those leave of the pass budget, the tenants behind the server's
//! extension versions.
//!
//! Scheduled wakes are claimed first and always fit, so catching up never
//! delays a tenant whose work has fallen due, and the two together never load
//! more than `max_wakes_per_pass` tenants. A catch-up load is not due work: it
//! takes only a free cache slot and never unloads another tenant to make room,
//! so it cannot push out a tenant a request is using. A pass that finds no free
//! slot does not read the tenants behind, and a read that found none rests the
//! next for a while.
//!
//! The pass wakes every tenant it claimed at once, so a band of wakes falling
//! due together is probed and built side by side rather than one build after
//! another. Their builds share the build bound with request cold builds. Each
//! wake takes its place in the cache before it builds: a free one, or one it
//! makes by unloading a runtime, decided one wake at a time, and the place is
//! counted as taken until the runtime is cached, the tenant is found cached by
//! a request or the build fails. Wakes building side by side therefore never
//! count one free place twice nor unload the same runtime, and never leave
//! more runtimes cached than one after another would. The catch-up loads run
//! one after another once every wake has ended.
//!
//! The budget is also capped by the room the cache has for woken tenants, the
//! places under the cap left once every runtime a wake may unload goes: a
//! tenant claimed past that room would be probed and then deferred, so it is
//! left unclaimed with its due instant, and is claimed in turn once room opens.
//! A pass that finds every place taken while wakes are due first asks the
//! woken runtimes whether their work has run, and those that have give up
//! their places. A pass that still finds no room claims and probes nothing and
//! sleeps until a place frees.
//!
//! A pass that claims its whole budget may leave due tenants unclaimed, so the
//! next pass runs at once and a backlog is worked off as fast as tenants are
//! built and room opens. Any other pass leaves nothing due, and the next runs
//! at the earliest wake the schedule holds.
//!
//! Every pass reports the wakes it leaves overdue: those deferred because a
//! request took the room the pass counted on, and those it left unclaimed that
//! were already due when the pass before it ran. A wake that fell due since is
//! claimed in turn by the next pass, which runs at once.
//!
//! Before it claims, a pass renews the wakes the tenants this broker keeps
//! loaded hold, once half a `min_wake_interval` has passed since the last
//! renewal. The waker sleeps no later than the earliest wake, so a pass runs by
//! the time a hold would lapse, and a loaded tenant is neither claimed for
//! nothing nor counted overdue.

use crate::{
    catch_up::{CatchUpCandidates, CatchUpError},
    database::TenantDatabase,
    registered_tenant::RegisteredTenant,
    runtime::{
        TenantRuntimeManager,
        catch_up_rest::CatchUpFinding,
        wake_room::{RoomOpening, WakeRoom},
    },
    state_factory::TenantStateFactory,
    status::TenantStatus,
    tenant_existence::TenantExistence,
    tenant_ref::TenantRef,
    wake_backlog::OverdueWakes,
    wake_schedule::WakeScheduleError,
};
use andromeda_ngsi_ld_lexicon::tenant::TenantName;
use andromeda_telemetry::tenancy::record_wake;
use futures::future::join_all;
use std::{
    num::NonZeroUsize,
    time::{Instant, SystemTime},
};
use thiserror::Error;

/// Why a wake pass stopped before it was done.
#[derive(Debug, Error)]
pub enum WakePassError {
    /// The due tenants could not be claimed.
    #[error(transparent)]
    Schedule(#[from] WakeScheduleError),
    /// The tenants behind the server's extension versions could not be read.
    #[error(transparent)]
    CatchUp(#[from] CatchUpError),
}

/// How many tenants one wake pass took up, and when the next is to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WakePassReport {
    /// Tenants claimed from the wake schedule and woken.
    pub scheduled: usize,
    /// Tenants loaded to bring their extensions up to date.
    pub caught_up: usize,
    /// The wakes overdue as the pass ended, `None` when every due wake was
    /// served.
    pub overdue: Option<OverdueWakes>,
    /// When the next pass is to run.
    pub next: NextWakePass,
}

/// When the next wake pass is to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NextWakePass {
    /// At once: the pass claimed its whole budget, so more tenants may be due.
    Immediately,
    /// At the earliest wake the schedule holds.
    At(SystemTime),
    /// When a wake is recorded: the schedule holds none.
    WhenRecorded,
    /// When a request lets go of a loaded tenant: no tenant may be loaded, and
    /// no woken lifetime ends to make room.
    WhenRoomOpens,
}

/// Whether a pass claimed as many due wakes as its budget allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BudgetUse {
    /// It claimed its whole budget, or had none for want of room, so more
    /// wakes may be due.
    Spent,
    /// It claimed fewer, so it claimed every wake that was due.
    LeftOver,
}

/// What a pass that found every place taken came to.
enum FullCache {
    /// Woken runtimes whose work has run gave up this many places, which the
    /// pass fills.
    Made(NonZeroUsize),
    /// No place could be made, or no wake was due to take one: the pass ends
    /// with this report.
    Waiting(WakePassReport),
}

/// What one catch-up candidate came to.
enum CatchUpAttempt {
    /// A load was attempted, whether or not it succeeded, and spends budget.
    Attempted,
    /// The tenant is resident, or not an active established tenant; no budget
    /// is spent on it.
    Skipped,
    /// The cache has no free slot, so the pass loads nothing more.
    CacheFull,
}

impl<D: TenantDatabase, F: TenantStateFactory> TenantRuntimeManager<D, F> {
    /// Renew the wakes the loaded tenants hold when due, wake the tenants due
    /// at `now`, as many as the cache has room for and all at once, leasing
    /// each claim to `lease_until`, then spend what is left of the pass budget
    /// on the tenants `catch_up` lists whose wake falls after both
    /// `lease_until` and one retry interval from `now`. A tenant whose
    /// build failed holds a retry wake no further out than that, so it is left
    /// to the wake rather than taking the head of every catch-up.
    ///
    /// # Errors
    ///
    /// Returns [`WakePassError::Schedule`] when the claim fails, before any
    /// tenant is loaded, or when the overdue or the earliest wake cannot be
    /// read after them, and [`WakePassError::CatchUp`] when the catch-up read
    /// fails, after the scheduled wakes ran and the overdue ones were reported.
    pub async fn run_wake_pass(&self, catch_up: &dyn CatchUpCandidates, now: SystemTime, lease_until: SystemTime) -> Result<WakePassReport, WakePassError> {
        self.alarm.begin_pass();
        self.renew_holds(now).await;
        let passed_over_before = self.pass_cutoffs.begin(now);
        let places = match self.wake_room() {
            WakeRoom::Free(places) => places,
            WakeRoom::Full(_) => match self.make_room_for_due_wakes(now, passed_over_before).await? {
                FullCache::Made(places) => places,
                FullCache::Waiting(report) => return Ok(report),
            },
        };
        let budget = self.waker.max_wakes_per_pass().min(places.get());
        let due = self.schedule.claim_due(now, lease_until, budget).await?;
        join_all(due.iter().map(|tenant| self.wake(tenant))).await;
        let budget_use = if due.len() == budget { BudgetUse::Spent } else { BudgetUse::LeftOver };
        let overdue = self.overdue_after_pass(now, passed_over_before, budget_use).await?;
        self.overdue_report.publish(now, overdue);
        let caught_up = self.catch_up_pass(catch_up, now, lease_until, budget.saturating_sub(due.len())).await?;
        let next = match budget_use {
            BudgetUse::Spent => NextWakePass::Immediately,
            BudgetUse::LeftOver => match self.alarm.sleep_until(self.schedule.earliest_wake().await?) {
                Some(at) => NextWakePass::At(at),
                None => NextWakePass::WhenRecorded,
            },
        };
        Ok(WakePassReport {
            scheduled: due.len(),
            caught_up,
            overdue,
            next,
        })
    }

    /// The part of a pass at `now` that found every place taken.
    ///
    /// With no wake due, nothing would use a place, so no woken runtime is
    /// asked and the waker sleeps until the earliest wake as after any pass
    /// that served every due wake. With wakes due, the woken runtimes whose
    /// work has run give up their places; if none does, the pass claims and
    /// probes nothing, so no tenant is probed only to be deferred, every due
    /// wake keeps its instant and the one due longest is claimed first once a
    /// place frees.
    async fn make_room_for_due_wakes(&self, now: SystemTime, passed_over_before: SystemTime) -> Result<FullCache, WakePassError> {
        // Every wake due now, passed over or not, decides whether a place is
        // worth making.
        let due = self.overdue_after_pass(now, now, BudgetUse::Spent).await?;
        if due.is_none() {
            self.overdue_report.publish(now, None);
            let next = match self.alarm.sleep_until(self.schedule.earliest_wake().await?) {
                Some(at) => NextWakePass::At(at),
                None => NextWakePass::WhenRecorded,
            };
            return Ok(FullCache::Waiting(WakePassReport {
                scheduled: 0,
                caught_up: 0,
                overdue: None,
                next,
            }));
        }
        self.release_drained_woken(self.waker.max_wakes_per_pass()).await;
        let opening = match self.wake_room() {
            WakeRoom::Free(places) => return Ok(FullCache::Made(places)),
            WakeRoom::Full(opening) => opening,
        };
        let overdue = if passed_over_before < now {
            self.overdue_after_pass(now, passed_over_before, BudgetUse::Spent).await?
        } else {
            due
        };
        self.overdue_report.publish(now, overdue);
        Ok(FullCache::Waiting(WakePassReport {
            scheduled: 0,
            caught_up: 0,
            overdue,
            next: self.sleep_for_room(now, opening),
        }))
    }

    /// Sleep until `opening`, counted from `now`, or until a place frees.
    ///
    /// A place freed between the room read and the sleep rang no waker, so the
    /// room is read again after the sleep is set and a freed place rings the
    /// alarm, which the waker then answers at once.
    fn sleep_for_room(&self, now: SystemTime, opening: RoomOpening) -> NextWakePass {
        let next = match self.alarm.sleep_for_room(opening.at(now)) {
            Some(at) => NextWakePass::At(at),
            None => NextWakePass::WhenRoomOpens,
        };
        match self.wake_room() {
            WakeRoom::Free(_) => self.alarm.room_opened(),
            WakeRoom::Full(_) => {}
        }
        next
    }

    /// The wakes overdue after a pass that ran at `now`: those this process
    /// deferred, and, when the pass claimed its whole budget, the wakes due
    /// since before `passed_over_before` it left unclaimed. A pass that claimed
    /// less than its budget claimed every wake due at `now`.
    async fn overdue_after_pass(&self, now: SystemTime, passed_over_before: SystemTime, claimed: BudgetUse) -> Result<Option<OverdueWakes>, WakeScheduleError> {
        let unclaimed = match claimed {
            BudgetUse::Spent => self.schedule.overdue(passed_over_before).await?,
            BudgetUse::LeftOver => None,
        };
        Ok(self.backlog.pending_at(now).into_iter().chain(unclaimed).reduce(OverdueWakes::and))
    }

    /// Spend `budget`, what the scheduled wakes of a pass at `now` left, on the
    /// tenants behind the server's extension versions whose wake falls after
    /// both `lease_until` and one retry interval from `now`, returning how many
    /// loads were attempted.
    ///
    /// A catch-up load takes only a free slot, so with none the tenants are
    /// not read; nor are they while a read that found none behind rests the
    /// next.
    ///
    /// # Errors
    ///
    /// Returns [`CatchUpError`] when the read fails.
    async fn catch_up_pass(&self, catch_up: &dyn CatchUpCandidates, now: SystemTime, lease_until: SystemTime, budget: usize) -> Result<usize, CatchUpError> {
        let read_at = Instant::now();
        if budget == 0 || self.places_taken() >= self.config.residency.max_resident.get() || self.catch_up_rest.rests_at(read_at) {
            return Ok(0);
        }
        let candidates = catch_up.lagging_tenants(lease_until.max(self.waker.retry_wake(now))).await?;
        let finding = if candidates.is_empty() {
            CatchUpFinding::NoneBehind
        } else {
            CatchUpFinding::Behind
        };
        self.catch_up_rest.read(read_at, finding);
        Ok(self.catch_up(candidates, budget).await)
    }

    /// Load `candidates` in order until `budget` loads were attempted or the
    /// cache has no free slot, returning how many were attempted.
    async fn catch_up(&self, candidates: Vec<TenantName>, budget: usize) -> usize {
        let mut attempted = 0;
        for tenant in candidates {
            if attempted == budget {
                break;
            }
            match self.load_to_catch_up(&tenant).await {
                CatchUpAttempt::Attempted => attempted += 1,
                CatchUpAttempt::Skipped => {}
                CatchUpAttempt::CacheFull => break,
            }
        }
        attempted
    }

    /// Load one lagging tenant without probing it first: its open runs the
    /// extension update and records the versions it leaves, which is the work
    /// it was chosen for.
    async fn load_to_catch_up(&self, tenant: &TenantName) -> CatchUpAttempt {
        let tenant_ref = TenantRef::Named(tenant.clone());
        if self.runtimes.contains_key(&tenant_ref) {
            return CatchUpAttempt::Skipped;
        }
        let Some(place) = self.take_free_place().await else {
            return CatchUpAttempt::CacheFull;
        };
        let database = match self.database.registered_tenant(tenant).await {
            Ok(Some(RegisteredTenant::Established(record))) => match record.status {
                TenantStatus::Active => record.database,
                TenantStatus::Suspended => return CatchUpAttempt::Skipped,
            },
            Ok(Some(RegisteredTenant::Provisional { .. }) | None) | Err(_) => return CatchUpAttempt::Skipped,
        };
        record_wake(self.build_woken(&tenant_ref, database, TenantExistence::Established, tenant, place).await);
        CatchUpAttempt::Attempted
    }
}
