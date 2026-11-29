//! The one-connection pool a tenant runtime's build and background work reach
//! its database through.
//!
//! A serving pool hands a released connection back through a task that checks
//! its readiness first, so the next statement of a sequence finds no idle
//! connection and, below its size, opens another; through a transaction
//! pooler that is a second server. A pool capped at one connection waits for
//! the released one instead. The build's reads and every background pass of a
//! tenant therefore run on a pool of one, where through a pooler a load that
//! serves no request takes one server and directly one backend. Request
//! serving keeps its own pool, opened only once a request reaches for one.
//!
//! The pool is also what puts the tenant's background work in order. Its
//! passes run side by side, and each statement or transaction waits for the
//! one connection while the one ahead of it holds it, for up to
//! [`BACKGROUND_ACQUIRE_PATIENCE`]: an HTTP send, a backoff sleep or a wait for
//! room in a queue holds no connection, so it holds back no other pass. Only
//! opening the connection is held to the broker's acquire timeout. No
//! background work asks the pool for a connection while it holds the
//! connection itself: a store holding a transaction runs every statement it
//! needs, name lookups included, on that transaction.

use andromeda_postgresql_pool::pool_options::configure_pool_options;
use sqlx::{PgPool, postgres::PgPoolOptions};
use std::time::Duration;
use tokio::time::timeout;
use url::Url;

/// The connections a tenant's background pool opens at most.
pub(crate) const BACKGROUND_POOL_CONNECTIONS: u32 = 1;

/// How long background work waits for the tenant's one background connection.
///
/// Long enough for the transaction ahead of it to end, the longest a pass holds
/// being a history sweep's or a spatial seed's read; a connection held longer
/// fails the waiting work, which its task retries.
pub(crate) const BACKGROUND_ACQUIRE_PATIENCE: Duration = Duration::from_mins(1);

/// The broker's pool tuning, capped at [`BACKGROUND_POOL_CONNECTIONS`], with
/// acquires waiting up to [`BACKGROUND_ACQUIRE_PATIENCE`].
pub(crate) fn background_pool_options() -> PgPoolOptions {
    configure_pool_options(BACKGROUND_POOL_CONNECTIONS, BACKGROUND_ACQUIRE_PATIENCE)
}

/// Open a background pool to the tenant database `url` names, connecting its
/// one connection at once, within `connect_timeout`.
///
/// # Errors
///
/// Returns the driver's error when the connection cannot be opened, and
/// [`sqlx::Error::PoolTimedOut`] when it is not open within `connect_timeout`.
pub(crate) async fn open_background_pool(url: &Url, connect_timeout: Duration) -> Result<PgPool, sqlx::Error> {
    match timeout(connect_timeout, background_pool_options().connect(url.as_str())).await {
        Ok(opened) => opened,
        Err(_elapsed) => Err(sqlx::Error::PoolTimedOut),
    }
}

#[cfg(test)]
mod tests {
    use crate::tenant_factory::background_pool::{BACKGROUND_ACQUIRE_PATIENCE, BACKGROUND_POOL_CONNECTIONS, background_pool_options, open_background_pool};
    use std::time::Duration;
    use tokio::{net::TcpListener, time::Instant};
    use url::Url;

    #[test]
    fn a_background_pool_holds_one_connection_and_waits_for_it_patiently() {
        let options = background_pool_options();
        pretty_assertions::assert_eq!(BACKGROUND_POOL_CONNECTIONS, 1);
        pretty_assertions::assert_eq!(options.get_max_connections(), 1);
        pretty_assertions::assert_eq!(options.get_min_connections(), 0);
        pretty_assertions::assert_eq!(options.get_acquire_timeout(), BACKGROUND_ACQUIRE_PATIENCE);
    }

    /// A server that accepts the connection and never answers holds the open
    /// only for the connect timeout, not for the acquire patience.
    #[tokio::test]
    async fn opening_a_background_pool_gives_up_at_the_connect_timeout() {
        let silent = TcpListener::bind("127.0.0.1:0").await.expect("a local listener");
        let port = silent.local_addr().expect("the listener's address").port();
        let url = Url::parse(&format!("postgres://andromeda@127.0.0.1:{port}/andromeda_tenant_acme")).expect("a valid URL");
        let started = Instant::now();

        let opened = open_background_pool(&url, Duration::from_millis(200)).await;

        assert!(matches!(opened, Err(sqlx::Error::PoolTimedOut)), "{opened:?}");
        assert!(started.elapsed() < Duration::from_secs(5), "the open gave up at its connect timeout");
        drop(silent);
    }
}
