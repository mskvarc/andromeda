//! Where the index stands against the store, and which queries it has served.

use crate::port::spatial_snapshot::ChangeHorizon;
use std::mem;

/// Where the index stands against the store.
#[derive(Clone, Debug, Default)]
pub(super) enum Standing {
    /// No geo query has asked this runtime's index to narrow, and nothing has
    /// been read. No background pass reads the store for it.
    #[default]
    Unasked,
    /// A geo query has asked, and no rebuild has seeded the index yet. It
    /// narrows no query, and nothing is caught up.
    Unseeded,
    /// The index holds every change below the horizon. A query takes in the
    /// changes above it itself, when they are few enough.
    Current(ChangeHorizon),
    /// The index holds every change below the horizon, and more changes are
    /// waiting above it than a query takes in. No query narrows or writes the
    /// index until the background catch-up has taken them in.
    Behind(ChangeHorizon),
}

/// What the next periodic rebuild does with a seeded index.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum NextRefresh {
    /// Rebuild the index from the store.
    #[default]
    Rebuild,
    /// Skip once: the seed has just read every location, so a rebuild beside
    /// it would repeat that read.
    SkipOnce,
}

/// Where the index stands, and which queries a catch-up has served.
#[derive(Debug, Default)]
pub(super) struct WatermarkState {
    /// Where the index stands against the store.
    pub(super) standing: Standing,
    /// What the next periodic rebuild does. Only the first seed makes it skip.
    next_refresh: NextRefresh,
    /// The arrival count at the start of the newest completed catch-up's read.
    /// Every query that arrived at or below it has been served.
    pub(super) served_through: u64,
}

impl WatermarkState {
    /// Record a catch-up whose read started at arrival `round` and was taken
    /// at `horizon`.
    pub(super) fn caught_up(&mut self, horizon: ChangeHorizon, round: u64) {
        self.standing = Standing::Current(horizon);
        self.served_through = self.served_through.max(round);
    }

    /// Record that more changes wait above the horizon than a query takes in.
    pub(super) fn fell_behind(&mut self) {
        self.standing = match mem::take(&mut self.standing) {
            Standing::Current(horizon) | Standing::Behind(horizon) => Standing::Behind(horizon),
            Standing::Unasked => Standing::Unasked,
            Standing::Unseeded => Standing::Unseeded,
        };
    }

    /// Record the first rebuild, whose read started at arrival `round` and was
    /// taken at `horizon`, and make the next periodic rebuild skip. A seeded
    /// index keeps its horizon, which a rebuild never moves. A rebuild seeds
    /// an index no geo query asked for too.
    pub(super) fn seeded(&mut self, horizon: ChangeHorizon, round: u64) {
        match self.standing {
            Standing::Unasked | Standing::Unseeded => {
                self.caught_up(horizon, round);
                self.next_refresh = NextRefresh::SkipOnce;
            }
            Standing::Current(_) | Standing::Behind(_) => {}
        }
    }

    /// What the periodic rebuild does now, and the rebuild after it.
    pub(super) fn take_next_refresh(&mut self) -> NextRefresh {
        mem::take(&mut self.next_refresh)
    }
}
