//! The brokers of a stack as the test process reaches them, by the role the stack gives each: the key under which
//! the stack names a broker's address (`ANDROMEDA_TEST_SUITE__BROKERS__<ROLE>`) and every other value it names per
//! broker.

use serde::Deserialize;
use strum::IntoStaticStr;

/// A broker of a stack, by the role the stack gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, IntoStaticStr)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "SCREAMING_SNAKE_CASE")]
pub enum BrokerRole {
    /// The broker every test talks to unless it names another: broker A of the multi-broker stacks.
    Front,
    /// The management listener of the front broker, which serves the liveness and readiness probes.
    FrontManagement,
    /// Broker B of the multi-broker stacks.
    B,
    /// Broker C of the multi-broker stacks.
    C,
    /// Broker D of the multi-broker stacks.
    D,
    /// Broker E of the multi-broker stacks; on the multi stack it runs temporal Linked Entity retrieval and reads `q`
    /// target languages as extended ranges.
    E,
    /// Broker F of the multi stack, reading `q` target languages as extended ranges, gathering at most 5 distinct
    /// entities and 15 source rows for one forwarded query, keeping at most two forwarded requests of one operation in
    /// flight, and reading at most 64 KiB of one source's answer.
    F,
    /// The andromeda stack broker in conformance mode.
    Conformance,
    /// The andromeda stack broker that leaves Core writes out of the Temporal Evolution, takes Entities to be split,
    /// keeps every other setting at its default (the extension flags and the geometry position budget included),
    /// advertises no URL of its own and believes forwarded fields only from a proxy range the runner is outside of.
    NotRecorded,
    /// The andromeda stack broker that terminates TLS itself.
    Tls,
    /// The TLS broker's API port addressed in plaintext.
    TlsPlaintext,
    /// The management listener of the TLS broker.
    TlsManagement,
    /// The TLS broker's management port addressed in plaintext.
    TlsManagementPlaintext,
    /// The andromeda stack broker that terminates TLS itself with a TLS 1.3 floor and serves only clients presenting a
    /// certificate of the stack's client authority.
    Mutual,
    /// The andromeda stack broker that terminates TLS itself and whose identity a test rotates.
    Rotating,
    /// The TLS terminator in front of the edge broker.
    Terminator,
    /// The terminator's plaintext listener, which redirects to its TLS listener.
    TerminatorPlaintext,
    /// The andromeda stack broker with multi-tenancy disabled, delivering notifications durably with a 4 KiB request
    /// body limit, a 5 KiB HTTP notification body limit and four attempts, two for a server error.
    SingleTenant,
    /// The andromeda stack broker delivering notifications in durable mode and holding at most three Snapshots per
    /// Tenant.
    Durable,
    /// The andromeda stack broker believing the `Forwarded`, `X-Forwarded-Proto` and `X-Forwarded-Host` fields,
    /// reading `q` target languages as RFC 4647 extended ranges and asking context sources for every instance of an
    /// aggregated temporal query.
    Edge,
    /// The edge broker's authority under `https`.
    EdgeHttps,
    /// The andromeda stack broker configured with a path-prefixed apiRoot and admitting every RFC 5646 tag as a `q`
    /// target language.
    Prefixed,
    /// The andromeda stack broker serving its Prometheus metrics, which only the metrics tests talk to, so a series
    /// it exposes moves only with what those tests do.
    Observed,
    /// The andromeda stack broker keeping four tenants loaded, the default tenant among them, waking a tenant no
    /// earlier than five seconds after it was unloaded and keeping a woken tenant loaded for one second.
    Waker,
    /// The andromeda stack broker keeping four tenants loaded, the default tenant among them, waking a tenant no
    /// earlier than a second after it was unloaded and keeping a woken tenant loaded for five seconds, only the test of
    /// a wake load it cannot serve uses.
    Backlog,
    /// The andromeda stack broker keeping 41 tenants loaded, the default tenant among them, waking a tenant no earlier
    /// than five seconds after it was unloaded and keeping a woken tenant loaded for five seconds, only the test of a
    /// wake load it can serve uses.
    Roomy,
    /// The andromeda stack broker with the backlog broker's places and wake timings, only the test of what its waker
    /// does while no place is free uses.
    Overloaded,
    /// The andromeda stack broker serving its Prometheus metrics, only the test of notifications refused for their
    /// size uses, so the oversized-notification counter moves only with what that test sends.
    Oversized,
    /// The andromeda stack broker giving a request head two seconds and an idle connection six, only the tests of
    /// connections that carry no request use, since the short idle bound would close the pooled connections of any
    /// other test under it.
    Timed,
    /// The andromeda stack broker with a platform pool of two connections, only the test of a saturated platform pool
    /// uses, since it holds every one of them.
    PlatformPool,
    /// The management listener of the broker with a platform pool of two connections.
    PlatformPoolManagement,
    /// The andromeda stack broker reaching its PostgreSQL server through a proxy, only the test of a database that
    /// stops answering uses, since it cuts the proxy.
    Outage,
    /// The management listener of the broker reaching its PostgreSQL server through a proxy.
    OutageManagement,
    /// The andromeda stack broker with a two-second request deadline, reaching its PostgreSQL server through a
    /// proxy, only the test of a request past its deadline uses, since it delays every answer of that server.
    Deadline,
    /// The andromeda stack broker with the waker broker's places and wake timings, only the test of a broker stopped
    /// while it holds a tenant loaded for its due work uses, since it stops the broker and starts it again.
    Restarted,
    /// The andromeda stack broker delivering notifications durably with a five-second notification request timeout, a
    /// ten-second delivery lease and six-second history and side-effect leases, only the test of a broker killed with a
    /// delivery in flight uses, since it kills the broker and starts it again.
    Crashed,
    /// The andromeda stack broker delivering notifications live with six-second history and side-effect leases, only
    /// the test of a broker killed with a batch's history and notifications still queued uses, since it kills the
    /// broker and starts it again.
    CrashedLive,
    /// The andromeda stack broker delivering notifications live with a six-second side-effect lease and serving its
    /// Prometheus metrics, only the test of a side-effect claim held past its lease uses, since it holds every job
    /// claim of its default tenant.
    Replayed,
    /// The andromeda stack broker retiring a provisional tenant untouched for 31 seconds and unloading a tenant idle
    /// for two, swept every second, only the test of a provisional tenant whose database an unfinished drop left
    /// invalid uses, since a tenant unloaded that soon would be loaded again between the requests of any other test.
    Retiring,
    /// The andromeda stack broker forgetting a dictionary name unused for two seconds, serving the default tenant's
    /// requests on one connection and answering two temporal instances per attribute, only the tests of reads that
    /// meet names their dictionaries no longer hold use, since every other test's requests on its default tenant would
    /// queue on that one connection.
    Forgetful,
    /// The andromeda stack broker whose environment names an outbound HTTP proxy that refuses every connection and
    /// whose `@context` downloads refuse loopback addresses, only the tests of downloads past a proxy variable use,
    /// since every other outbound request of the broker goes to that proxy and fails.
    Proxied,
    /// The pgbouncer stack broker keeping at most 32 tenants resident and delivering notifications durably, whose
    /// evicted tenants the dormant tests watch.
    Dormant,
    /// The pgbouncer stack broker keeping at most three tenants resident and delivering notifications live through an
    /// evaluation queue of two changes and one lane, whose evicted tenants must still have been evaluated in full.
    DormantLive,
    /// The pgbouncer stack broker whose pooler the resilience tests pause, reconnect, saturate and kill, one tenant
    /// database at a time.
    Resilience,
    /// The pgbouncer stack broker delivering notifications durably and running maintenance, behind a pooler with two
    /// server connections per database and a small prepared-statement cache.
    PooledDurable,
    /// The pgbouncer stack broker reaching its PostgreSQL server directly, with no pooler.
    Direct,
    /// The pgbouncer stack broker only the provisioning-burst scale test uses.
    Provisioning,
    /// The pgbouncer stack broker only the scale test of a working set larger than its cache uses.
    Thrash,
    /// The pgbouncer stack broker only the scale test of a Zipf working set uses.
    Zipf,
    /// The pgbouncer stack broker keeping every tenant resident, only the idle-cache scale test uses.
    Wide,
    /// The pgbouncer stack broker keeping every tenant resident, only the scale test of a new tenant among hundreds of
    /// resident ones uses.
    Crowded,
    /// The pgbouncer stack broker only the scale test of client concurrency against backends uses.
    Concurrency,
    /// The pooled pgbouncer stack broker of the burst-footprint scale test.
    BurstPooled,
    /// The un-pooled pgbouncer stack broker of the burst-footprint scale test.
    BurstDirect,
    /// The pgbouncer stack broker behind a pooler with two server connections per database, only the test of first
    /// writes into new tenants while the wake reconciliation pass probes them uses.
    FirstWrite,
    /// The upgrade stack hub only the query-name upgrade test places its release data on and upgrades: an upgrade
    /// cannot be undone, so no two upgrade tests share a hub.
    NamesHub,
    /// The upgrade stack hub only the type-name upgrade test places its release data on and upgrades, for the same
    /// reason.
    TypesHub,
    /// The upgrade stack hub only the typed-value upgrade test places its release data on and upgrades, for the same
    /// reason.
    ValuesHub,
    /// The upgrade stack hub only the geometry-string upgrade test places its release data on and upgrades, for the
    /// same reason.
    GeometryHub,
}
