//! Connections of a tenant that open with one statement planning's settings in
//! force.
//!
//! The driver sends a statement only once the server has answered the one
//! before it, so a statement whose planning sets how PostgreSQL plans and runs
//! it waits on the opening of its transaction as on an exchange of its own. A
//! session opened with the settings among its startup options carries them
//! until it closes, and a statement planned that way runs on it alone. The
//! options take precedence over the server's, the database's and the role's
//! defaults, as a transaction's own settings do.
//!
//! The sessions are a bounded part of a tenant's read connections, opened
//! beside its pool. A statement takes one only when one is idle, and otherwise
//! sets its planning in a transaction on the pool while another session opens
//! in the background, so neither the bound nor a session's opening makes a
//! statement wait.
//!
//! A transaction-pooling proxy hands a client's statements to whichever
//! server session is free and keeps no such setting, so a deployment behind
//! one opens no planned sessions, and its statements set their planning in a
//! transaction of their own.

use crate::pool_options::configure_pool_options;
use andromeda_postgresql_seaquery::statement_planning::StatementPlanning;
use sqlx::{
    PgPool,
    Postgres,
    pool::PoolConnection,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use std::{
    str::FromStr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use url::Url;

/// A pool of sessions that each open with the settings of one planning.
///
/// Cloning shares the pool.
#[derive(Clone, Debug)]
pub struct PlannedSessions {
    /// The planning whose settings every session opens with.
    planning: StatementPlanning,
    /// The sessions, none opened before a statement needs one.
    pool: PgPool,
    /// Whether a session is being opened in the background, so a burst of
    /// statements finding none idle opens one at a time.
    opening: Arc<AtomicBool>,
}

impl PlannedSessions {
    /// Sessions of the database `database` names for the statements planned
    /// [`StatementPlanning::GenericSerial`], at most `max_connections`
    /// of them, each acquired within `acquire_timeout`.
    ///
    /// Those are the Entity pages and temporal candidate reads that keep one
    /// generic plan per connection, the reads of the history, Scope and
    /// aggregates of a temporal page of several Entities, and the lookups of
    /// the registrations a request may reach. Such a statement binds and
    /// executes in a fraction of a millisecond, so opening a transaction to
    /// set its planning costs about as much as the statement.
    ///
    /// # Errors
    ///
    /// Returns the driver's error when `database` is no connection URL it
    /// reads.
    pub fn generic_serial(database: &Url, max_connections: u32, acquire_timeout: Duration) -> Result<PlannedSessions, sqlx::Error> {
        PlannedSessions::open(database, StatementPlanning::GenericSerial, max_connections, acquire_timeout)
    }

    /// Sessions of the database `database` names for statements planned
    /// `planning`, at most `max_connections` of them, each acquired within
    /// `acquire_timeout`.
    fn open(database: &Url, planning: StatementPlanning, max_connections: u32, acquire_timeout: Duration) -> Result<PlannedSessions, sqlx::Error> {
        let options = planned_options(PgConnectOptions::from_str(database.as_str())?, planning);
        Ok(PlannedSessions::over(
            configure_pool_options(max_connections, acquire_timeout),
            options,
            planning,
        ))
    }

    /// Sessions `pool_options` opens with `options`, for statements planned
    /// `planning`.
    fn over(pool_options: PgPoolOptions, options: PgConnectOptions, planning: StatementPlanning) -> PlannedSessions {
        PlannedSessions {
            planning,
            pool: pool_options.connect_lazy_with(options),
            opening: Arc::new(AtomicBool::new(false)),
        }
    }

    /// An idle session, taken without waiting; `None` when every open one is
    /// in use or the sessions are closed.
    ///
    /// The pool probed the session when it came back, so it is handed out
    /// without the probe an acquire runs, which would cost the statement the
    /// exchange the session saves it. A session lost while it sat idle
    /// therefore fails its statement's first exchange, and the statement runs
    /// again on a probed connection of the share's pool
    /// ([`PlannedConnection::fetch`]).
    ///
    /// [`PlannedConnection::fetch`]: crate::planned_connection::PlannedConnection::fetch
    pub(crate) fn idle(&self) -> Option<PoolConnection<Postgres>> {
        self.pool.try_acquire()
    }

    /// Open one more session in the background when the sessions are below
    /// their bound and none is being opened already. It joins the idle ones
    /// once open, and a failure to open it only leaves statements setting
    /// their planning in a transaction.
    pub(crate) fn open_another(&self) {
        if self.pool.size() >= self.pool.options().get_max_connections() || self.opening.swap(true, Ordering::AcqRel) {
            return;
        }
        let pool = self.pool.clone();
        let opening = Arc::clone(&self.opening);
        tokio::spawn(async move {
            if let Err(error) = pool.acquire().await {
                tracing::debug!(%error, "a planned session could not be opened");
            }
            opening.store(false, Ordering::Release);
        });
    }

    /// Whether a statement planned `planning` runs on these sessions alone.
    #[must_use]
    pub fn serves(&self, planning: StatementPlanning) -> bool {
        self.planning == planning
    }

    /// The sessions' pool.
    #[must_use]
    pub const fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Close every session, waiting for those in use to come back.
    pub async fn close(&self) {
        self.pool.close().await;
    }
}

/// `options` with `planning`'s settings among the startup options every
/// session sends.
fn planned_options(options: PgConnectOptions, planning: StatementPlanning) -> PgConnectOptions {
    options.options(planning.settings().iter().map(|planning| (planning.setting, planning.value)))
}

#[cfg(test)]
mod tests {
    use crate::planned_sessions::{PlannedSessions, planned_options};
    use andromeda_postgresql_seaquery::statement_planning::StatementPlanning;
    use pretty_assertions::assert_eq;
    use sqlx::postgres::PgConnectOptions;
    use std::{str::FromStr, sync::atomic::Ordering, time::Duration};
    use tokio::{task::yield_now, time::timeout};
    use url::Url;

    #[test]
    fn a_session_sends_its_planning_settings_after_the_options_its_url_names() {
        let options = PgConnectOptions::from_str("postgres://andromeda@postgres:5432/tenant?options=-c%20work_mem%3D64MB").expect("a connection URL");
        assert_eq!(
            planned_options(options, StatementPlanning::GenericSerial).get_options(),
            Some("-c work_mem=64MB -c plan_cache_mode=force_generic_plan -c max_parallel_workers_per_gather=0")
        );
    }

    #[tokio::test]
    async fn sessions_serve_only_their_own_planning_and_open_none_before_use() {
        let sessions = PlannedSessions::generic_serial(
            &Url::parse("postgres://andromeda@unreachable.invalid:5432/tenant").expect("a connection URL"),
            3,
            Duration::from_millis(50),
        )
        .expect("a lazily opened pool");
        let served = [
            StatementPlanning::Cached,
            StatementPlanning::BoundValues,
            StatementPlanning::GatedBranches,
            StatementPlanning::GenericSerial,
            StatementPlanning::BoundedStreams,
        ]
        .into_iter()
        .filter(|planning| sessions.serves(*planning))
        .collect::<Vec<_>>();
        assert_eq!(served, vec![StatementPlanning::GenericSerial]);
        assert_eq!(sessions.pool().size(), 0);
        assert_eq!(sessions.pool().options().get_max_connections(), 3);
    }

    #[tokio::test]
    async fn sessions_none_of_which_is_idle_open_one_at_a_time_in_the_background() {
        let sessions = PlannedSessions::generic_serial(
            &Url::parse("postgres://andromeda@127.0.0.1:1/tenant").expect("a connection URL"),
            3,
            Duration::from_millis(50),
        )
        .expect("a lazily opened pool");
        assert!(sessions.idle().is_none());
        sessions.open_another();
        assert!(sessions.opening.load(Ordering::Acquire));
        sessions.open_another();
        timeout(Duration::from_secs(5), async {
            while sessions.opening.load(Ordering::Acquire) {
                yield_now().await;
            }
        })
        .await
        .expect("the failed opening ends");
        assert_eq!(sessions.pool().size(), 0);
    }
}
