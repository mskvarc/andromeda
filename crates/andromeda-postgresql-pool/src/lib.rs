//! Shared PostgreSQL connection-pool tuning and driver-error classification.
//!
//! Every pool the broker opens (the main request pool, per-tenant serving
//! pools, and the one-connection migration and maintenance pools) is built from
//! [`configure_pool_options`](crate::pool_options::configure_pool_options) so
//! durability-neutral tuning (idle reclaim, no warm minimum, the acquire
//! deadline) is decided once rather than per call site, and so are the shares
//! of a tenant pool that read requests and the writes queued on one lock may
//! hold beside every other write, how a read runs a statement as its planning
//! asks, on sessions opened with its settings where a deployment keeps them,
//! how a request's read or transaction takes an idle connection without the
//! acquire probe and runs once more on a probed one when the idle one turns out
//! lost, and how a transaction begins beside a wait for another connection
//! without starving that wait. The crate also decides which driver errors are
//! retryable store conditions (saturation, a rolled back transaction, an
//! unreachable store) rather than faults, how a tenant database's URL is
//! derived from a base URL, which base a pending-work probe of a tenant
//! connects over, and how a probe's driver error reaches the wake loop. It is a
//! leaf below the context and temporal stores: it knows `sqlx`, `tokio`, the
//! statement trees both stores build and the tenancy port both stores answer,
//! and no store, so both stores can share it without either depending on the
//! other.

/// The one acquire deadline a holder of a share waits within.
mod acquire_deadline;
/// Handing out a connection that may have to be opened first, away from the
/// runtime's run queue.
mod connection_opening;
/// Where a holder's connection came from, and what a failure on it means.
mod connection_origin;
/// Returning a connection to its pool after its request let go of it.
pub mod connection_release;
/// The base URL every tenant database connection is derived from.
pub mod database_url;
/// A database error the tests can construct without a live driver connection.
#[cfg(any(test, feature = "test-support"))]
pub mod fake_database_error;
/// A transaction begun only on a connection a pool holds idle, for a holder
/// that still waits for another of its connections.
pub mod idle_begin;
/// A request's checkout of a pool, an idle connection taken without the
/// acquire probe.
pub mod idle_checkout;
/// A connection running a read, closed unless the read reached its end.
mod open_read;
/// How a driver error a pending-work probe hit reaches the wake loop.
pub mod pending_work_failure;
/// How a `sqlx` error is classified into the failure a port carries.
pub mod persistence_classification;
/// A connection a read share admitted, or the whole pool lent, for one
/// statement of a planning.
pub mod planned_connection;
/// Connections of a tenant that open with one statement planning's settings
/// in force.
pub mod planned_sessions;
/// The broker's shared pool tuning.
pub mod pool_options;
/// The connections of a tenant pool one class of requests may hold.
pub mod pool_share;
/// Running an exchange once more on a probed connection when its idle one
/// was lost.
mod rerun;
/// The rows of one read statement, handed over as the server sends them.
pub mod row_stream;
/// Whether a driver error is the pool or the pooler at capacity.
pub mod saturation;
/// How a failure met while changing a schema is classified.
pub mod schema_change_classification;
/// Bounded waiting on the locks a schema change takes.
pub mod schema_change_lock;
/// A read of several statements over one snapshot of the database.
pub mod snapshot_read;
/// The SQLSTATE codes the broker tells apart.
pub mod sql_state;
/// Whether a driver error says the store cannot be reached right now.
pub mod store_unavailability;
/// Which base a transient probe of a tenant's database connects over.
pub mod tenant_probe_urls;
/// Whether a driver error is a transaction rolled back under contention.
pub mod transaction_rollback;
/// The rows of one read statement still to be handed over, read out whole
/// to end the read early.
pub mod unread_rows;

#[cfg(test)]
andromeda_architecture_checks::dependency_boundary! {
    allow_workspace_dependencies: [
        "andromeda-configuration",
        "andromeda-ngsi-ld-lexicon",
        "andromeda-persistence-failure", "andromeda-postgresql-seaquery",
        "andromeda-retry",
        "andromeda-tenancy",
    ],
    allow_workspace_dev_dependencies: [],
    allow_production_dependencies: ["sea-query", "sqlx", "tokio"],
}

#[cfg(test)]
andromeda_architecture_checks::forbid_sql!();
