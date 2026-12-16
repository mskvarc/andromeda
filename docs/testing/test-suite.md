# Test suite

`tools/andromeda-test-suite` holds the black-box tests of the Andromeda NGSI-LD context broker, written against the `ngsi-ld` client crate. Each test runs in a process of its own, beside every other test. It works in the shared default tenant unless it names a private one, and a namespace drawn per test keeps it apart from the rest. The `interoperability` and `pgbouncer` tests are the exceptions, and run one at a time.

The crate is a member of the root Cargo workspace but not one of its default members, so `cargo test`, `cargo check` and `cargo clippy` without `--workspace` skip it. It needs a running stack, so the CI unit-test steps leave it out. The CI clippy step does lint it with the rest of the workspace, so a suite test that doesn't compile fails `pr-ok`, even though no tree runs on a pull request. Its only Andromeda dependency is `andromeda-postgresql-seaquery`, and it reaches the broker only over the network.

The HTTP/3 tests talk to the broker through `reqwest`'s `http3` feature, which compiles only under `--cfg reqwest_unstable`. The root `.cargo/config.toml` sets that flag in `build.rustflags` for the whole workspace, because feature unification gives the suite's `reqwest` to every build that includes the suite, whether it starts from the repository root or from the runner. A `RUSTFLAGS` environment variable replaces those flags, so a build that sets it and includes the suite has to pass `--cfg reqwest_unstable` as well. A QUIC handshake that offers an application protocol other than `h3` needs a QUIC client of its own, and the suite builds that directly on `quinn`.

## Trees and stacks

| Test target | Tree | Stack |
|---|---|---|
| `etsi` | The ETSI NGSI-LD conformance suite, one test per ETSI case | `stacks/base` |
| `ngsi_ld_<area>` | Behaviour the specification mandates or leaves to the implementation | `stacks/base` |
| `annex_c` | The worked examples of annex C | `stacks/base` |
| `andromeda_<area>` | Andromeda's extensions, limits and configurations | `stacks/andromeda` |
| `distributed_<area>` | Distributed operations and federation across brokers | `stacks/multi` |
| `pgbouncer_<area>` | A broker serving every request through a transaction-pooling PgBouncer | `stacks/pgbouncer` |
| `interoperability` | The ETSI interoperability suites (`IOP_TP`), which run Create Entity, Retrieve Entity and Query Entities across registrations of every mode, each in a default-context and a user-context variant | `stacks/interoperability` |
| `upgrade`, of `andromeda-upgrade-tests`, and `upgrade_<area>` | The upgrade rehearsals [Upgrade tests](upgrade-tests.md) describes, which need a database server and no broker, and the suite's tests of a broker upgraded from a release on its database | `stacks/upgrade` |

The `ngsi_ld`, `andromeda`, `distributed` and `pgbouncer` trees build one test target per area (`ngsi_ld_entity`, `andromeda_snapshot`, `distributed_query` and so on), so a change to one area only compiles that area. `--test 'ngsi_ld_*'` selects a whole tree.

Every stack lives under `tools/andromeda-test-suite/stacks`. It runs the brokers, their databases, and a `runner` service that the tests run in. No service publishes a port on the host. The tests reach the brokers by their network names, and the brokers reach back to the notification receivers and context sources that each test serves from its own process. The runner reads its configuration from the stack's `runner.env` (`ANDROMEDA_TEST_SUITE__*`), which also raises `RUST_MIN_STACK` to 32 MiB for the longest request sequences of an unoptimised build.

Each notification receiver and context source listens on a port the kernel picks, and a port one releases can go to another test's server at once. A context source therefore lives as long as every registration that names it, or the broker forwards whatever matches that registration to whichever test's server holds the port next. The etsi context source tests, which register endpoints they never stub, name paths under one source per test process that is never dropped. A source in the shared default tenant also receives other tests' requests through its own registration. A registration whose entity information names a type but no id matches every request that names an entity id and no type (ETSI GS CIM 009 v1.9.1 clause 5.12), so every wait for a forwarded request names the request it expects.

Every broker in every stack runs over a PostgreSQL server of its own. Replicas aren't supported, so no two brokers share a server, a database or a tenant database, and no test writes through one broker to read through another. The services the stacks share are defined once in `stacks/templates/docker-compose.yaml`, and each stack extends them. They are a PostgreSQL server, a broker with the stacks' shared timings (a one-second expiry sweep and a two-second revalidation of hosted contexts), and the runner. Every stack still runs on its own.

`stacks/base` is one broker plus three Mosquitto brokers (anonymous, password and large-message), whose configurations live in `stacks/mosquitto`.

`stacks/upgrade` is a PostgreSQL server for the rehearsals, a hub broker for each upgrade test of the suite, each over a server of its own, a signaller and the runner. The upgrade rehearsals create a database of their own for each test on the rehearsals' server, through the administrative login `stacks/upgrade/runner.env` names, and run no broker. The suite's `upgrade_<area>` tests run against the hubs, which the stack describes below.

`stacks/multi` has six broker identities, `broker-a` to `broker-f`. A test registers brokers with one another, so each identity a topology names is a broker of its own, and a setting goes on an identity whose tests it doesn't affect. `broker-e` runs temporal Linked Entity retrieval and the language-ranges level of `q_target_languages`. `broker-f` runs the same level with forwarding bounds of 5 distinct entities, 15 source rows and 3 attribute instances, keeps at most two forwarded requests of one operation in flight, and captures Snapshots two entities per page.

### The andromeda stack

`stacks/andromeda` is a front broker on the broker's defaults with every extension but `q_target_languages` enabled and a fresh query walking by cursor, plus the brokers below. Settings that conflict neither with the front broker's nor with each other share a broker. A broker gets a service of its own only for a process-wide mode, or for a setting that would change what another broker's tests assert. Each compose service says which conflict it exists for.

| Service | Role | Settings |
|---|---|---|
| `broker` | `FRONT`, `FRONT_MANAGEMENT` | every extension but `q_target_languages` enabled, a fresh query walking by cursor, small delete-by-query and grouping bounds, 100,000 geometry positions, an 8 MiB page limit; `FRONT_MANAGEMENT` addresses its management listener |
| `broker-conformance` | `CONFORMANCE` | conformance mode, with five extension flags still set to show that the mode overrides them |
| `broker-not-recorded` | `NOT_RECORDED` | Core writes not recorded, no advertised URL, forwarded fields believed only from a range the runner is never in, every other setting at its default |
| `broker-tls` | `TLS`, `TLS_MANAGEMENT`, `TLS_PLAINTEXT`, `TLS_MANAGEMENT_PLAINTEXT` | TLS and HTTP/3 on the API listener, TLS on the management listener, optional client certificates, with the identities in `stacks/andromeda/tls`; the two plaintext roles address its TLS ports without TLS |
| `broker-mutual` | `MUTUAL` | TLS with a TLS 1.3 floor and client certificates required, presenting `mutual.crt` from the `mutual-identity` volume, which a test overwrites with a broken certificate |
| `broker-rotating` | `ROTATING` | TLS presenting `rotating.crt` or `rotated.crt` from the `rotating-identity` volume, which a test swaps between the two |
| `broker-durable` | `DURABLE` | durable notification delivery, at most three Snapshots and two posted queries per tenant, a two-second wait for a preparing Snapshot, tenant management enabled, a 50 percent write reserve, so two writes that advance a tenant's change clock hold connections at once; `runner.env` names its PostgreSQL server at `SERVERS__DURABLE`, where a quota test holds a Snapshot's rows, `a_csr_exp_9001` reads its private tenant's context source change clock, `a_csr_cre_9010` to `a_csr_cre_9016`, `a_csr_upd_9001` to `a_csr_upd_9005`, `a_csr_del_9001` and `a_csr_del_9002` hold theirs and count the sessions of their tenant's database waiting on a lock, `a_ten_prv_9001` to `a_ten_prv_9033` count the databases bearing their tenant's name and read its registry row, `a_att_upd_9001` and `a_ntf_dlv_9016` put a trigger refusing every insert on a relation of their private tenant's database, and `a_qry_ent_9008`, `a_qry_pag_9103`, `a_ent_ret_9043`, `a_ent_cre_9071`, `a_tmp_ret_9075`, `a_tmp_qry_9100`, `a_csr_cre_9009`, `a_csr_qry_9101`, `a_sub_upd_9017`, `a_sub_qry_9089`, `a_dsc_typ_9001`, `a_dsc_att_9002`, `a_ctx_srv_9007`, `a_snp_qry_9174` and `a_map_ret_9002` end the sessions of their private tenant's database |
| `broker-single-tenant` | `SINGLE_TENANT` | multi-tenancy disabled, no management listener, a 4 KiB request body limit, durable delivery with a 5 KiB limit on HTTP notification bodies and four attempts within a second, two for a server error, no remote `@context` fetching; `runner.env` names its PostgreSQL server at `SERVERS__SINGLE_TENANT`, where the retry tests read the delivery queue of its default tenant |
| `broker-edge` | `EDGE`, `EDGE_HTTPS` | every forwarded field believed, cursor pagination available but not the default, the language-ranges level of `q_target_languages`, `federation.query.aggregation` set to `instances` |
| `broker-prefixed` | `PREFIXED` | an apiRoot under `/broker` on an origin nothing serves, cursor pagination disabled, the language-tags level of `q_target_languages`, tenant management enabled |
| `broker-observed` | `OBSERVED` | Prometheus metrics on the management port, at `METRICS__OBSERVED`; only the `observability/metrics` tests use it, so nothing else moves the series they read |
| `broker-waker` | `WAKER` | four tenants loaded at once, the default tenant among them, a five-second `min_wake_interval` and a one-second `woken_lifetime` |
| `broker-backlog` | `BACKLOG` | two tenants loaded at once, the default tenant among them, a one-second `min_wake_interval` and a five-second `woken_lifetime`, metrics served, its PostgreSQL server reached through `database-proxy`; only `a_obs_wbk_9001` uses it, since it reads the broker's metrics whole and delays every answer of the server while it reads them |
| `broker-roomy` | `ROOMY` | 41 tenants loaded at once, a five-second `min_wake_interval` and a five-second `woken_lifetime`, two connections per tenant, metrics served; only `a_obs_wbk_9002` uses it |
| `broker-overloaded` | `OVERLOADED` | the backlog broker's places and wake timings, metrics served; only `a_obs_wbk_9003` uses it, since it reads the broker's metrics whole |
| `broker-oversized` | `OVERSIZED` | metrics served, `request_limits.max_body` 1800 KiB, `notifications.delivery.max_mqtt_packet` 2 MiB and `notifications.delivery.max_http_body` 1900 KiB; only the three `a_obs_nsz` tests use it, one for each label of the oversized-notification counter (`mqtt-server-announced`, `max-mqtt-packet` and `max-http-body`), so each label moves only with what its own test sends |
| `broker-timed` | `TIMED` | a two-second `server.request_head_timeout` and a six-second `server.idle_timeout`; only the `transport/connection` tests use it, since an idle bound this short would close pooled connections under any other test just as it reuses them |
| `broker-platform-pool` | `PLATFORM_POOL`, `PLATFORM_POOL_MANAGEMENT` | a platform pool of two connections (`database.platform_max_connections`); `runner.env` names its PostgreSQL server at `SERVERS__PLATFORM_POOL`. Only `a_obs_rdy_9003` uses it. It locks the tenant registry there and loads fresh tenants until both connections wait on the lock, which every tenant load of another test would wait on too |
| `broker-outage` | `OUTAGE`, `OUTAGE_MANAGEMENT` | reaches its PostgreSQL server through `database-proxy`; only `a_obs_rdy_9004` uses it, since it cuts the proxy and every other test on the broker would lose its database |
| `broker-deadline` | `DEADLINE` | a two-second `request_limits.timeout`, every wait the configuration bounds below it held under two seconds with a 1.9-second `database.acquire_timeout`, its PostgreSQL server reached through `database-proxy`; only `a_cmn_err_9009` uses it, since it delays every answer of the server until a request runs past its deadline |
| `broker-restarted` | `RESTARTED` | the waker broker's places and wake timings; only `a_ntf_trg_9018` uses it, since it stops the broker with SIGTERM and starts it again |
| `broker-crashed` | `CRASHED` | durable notification delivery, a five-second notification request timeout, a ten-second delivery lease, six-second history and side-effect leases and a one-second `database.acquire_timeout`, the shortest leases the configuration allows; `runner.env` names its PostgreSQL server at `SERVERS__CRASHED`, where `a_ntf_dlv_9015` reads the delivery queue. Only that test uses it, since it kills the broker with SIGKILL and starts it again |
| `broker-crashed-live` | `CRASHED_LIVE` | live notification delivery, six-second history and side-effect leases and a one-second `database.acquire_timeout`; `runner.env` names its PostgreSQL server at `SERVERS__CRASHED_LIVE`, where `a_bat_upd_0017` holds the application of queued history and the replay of a side-effect job with triggers waiting on an advisory lock, and reads both queues. Only that test uses it, since it kills the broker with SIGKILL and starts it again |
| `broker-replayed` | `REPLAYED` | live notification delivery, a six-second side-effect lease, a one-second `database.acquire_timeout`, metrics served; `runner.env` names its PostgreSQL server at `SERVERS__REPLAYED`, where `a_bat_upd_0018` holds the claim of a side-effect job past its lease with a trigger waiting on an advisory lock. Only that test uses it, since the trigger holds every job claim of its default tenant |
| `broker-retiring` | `RETIRING` | a provisional tenant retired once untouched for 31 seconds, one more than the request deadline, a tenant unloaded after two idle seconds, a one-second woken lifetime and a residency sweep every second; `runner.env` names its PostgreSQL server at `SERVERS__RETIRING`, where `a_ten_ret_9001` reads its tenant's registry row and marks the tenant's database invalid. Only that test uses it, since a tenant unloaded that soon would be loaded again between the requests of any other test |
| `signaller` | `SIGNALLER` | sends `broker-restarted` SIGTERM, and `broker-crashed` and `broker-crashed-live` SIGKILL, and starts each again, as the pgbouncer stack's signaller does for `broker-dormant-live` |
| `database-proxy` | `DATABASE_PROXY` | Toxiproxy carrying `broker-outage`'s connections to `postgres-outage` (proxy `outage`, port 5432), `broker-backlog`'s to `postgres-backlog` (proxy `backlog`, port 5433) and `broker-deadline`'s to `postgres-deadline` (proxy `deadline`, port 5434), configured by `stacks/andromeda/database-proxy.json`. `DATABASE_PROXY` addresses its control API, where a test cuts a proxy (every connection closed and new ones refused) and restores it, or delays every answer of its server and ends the delay |
| `mosquitto-capped` | `CAPPED_MQTT_HOST` | an anonymous Mosquitto broker announcing a 1 MiB Maximum Packet Size, below `broker-oversized`'s `max_mqtt_packet`, configured by `stacks/mosquitto/capped.conf`; only the `a_obs_nsz` tests publish to it |
| `terminator` | `TERMINATOR`, `TERMINATOR_PLAINTEXT` | nginx terminating TLS 1.2 and 1.3 on port 8443 in front of `broker-edge`, setting `Forwarded` and `X-Forwarded-Proto` in place of whatever the client sent, and redirecting plaintext on port 8080 to its TLS listener; configured by `stacks/andromeda/nginx.conf` |

The TLS clients connect to `broker-tls` as `localhost`, the name its certificate carries (`CONNECT_TO__LOCALHOST`). `broker-mutual`, `broker-rotating` and `terminator` carry certificates for their service names, all issued by `tls/ca.crt`. `tls/stranger.crt` is a self-signed client certificate that no broker trusts.

A broker reloads its identity when the files it reads change, but the repository is mounted read-only. The identities that tests rewrite therefore live in the `mutual-identity` and `rotating-identity` volumes. The one-shot `identity-seed` service copies the stack's certificates into them on every `up`, the brokers mount them read-only, and the runner mounts them at the directories `runner.env` lists under `IDENTITY_DIRS`.

### The pgbouncer stack

`stacks/pgbouncer` is by far the heaviest stack. It runs fifteen brokers, each over a PostgreSQL server of its own, and the scale tests bring up a hundred tenant databases on a server. The image sizes a server's buffers and work memory from the memory it may use, and every server is sized for 2 GB. A server under a scale test may use 4 GB, because its backends and page cache reach about 3 GB, and is told through `TS_TUNE_MEMORY` to size itself for 2 GB all the same. Every other server is limited to 2 GB. Without these limits, each of the fifteen would size itself for the whole host, and together they would outgrow it. Even so, the stack needs a host with a lot of memory, and its tests run one at a time, because running more than one drives the host out of memory and the brokers die.

All but two of the brokers serve their requests through a PgBouncer in transaction mode in front of their PostgreSQL server, as `[database.pooler]` configures it. Provisioning, migration and maintenance still go to the server directly. Every broker owns its PostgreSQL server and, when it's pooled, its pooler, so a test that pauses, saturates or kills a pool, or counts a server's backends, only ever sees its own broker's. Every broker allows two minutes per request, and the servers under the scale tests accept 300 connections.

The poolers' configuration lives in `stacks/pgbouncer/pgbouncer`. Each pooler's file routes every database to its server under one shared login, so each tenant database gets a pool of its own on first use. The file then includes either `settings.ini` (8 server connections per database, 2 in reserve, servers kept 30 seconds when idle, 64 prepared statements) or `settings-tight.ini` (2, 1, 5 seconds and 32).

| Service | Role | Used by | Settings |
|---|---|---|---|
| `broker` | `FRONT` | `pgbouncer_tenancy`, `pgbouncer_semantics` | live delivery, 32 resident tenants |
| `broker-dormant` | `DORMANT` | `pgbouncer_dormant` | 32 resident tenants evicted after two idle minutes, durable delivery with ten attempts, residency sweep every 5 seconds, an evicted tenant woken for due work after 3 seconds |
| `broker-dormant-live` | `DORMANT_LIVE` | `pgbouncer_dormant` | live delivery with an evaluation queue of two changes and one lane, 3 resident tenants evicted after two idle minutes, residency sweep every 5 seconds |
| `broker-resilience` | `RESILIENCE` | `pgbouncer_resilience` | 128 resident tenants |
| `broker-pooled-durable` | `POOLED_DURABLE` | `pgbouncer_dormant`, `pgbouncer_semantics` | tight pooler, durable delivery, automatic maintenance and automatic repacks with the responsive profile, 128 resident tenants |
| `broker-direct` | `DIRECT` | `pgbouncer_dormant` | no pooler, 4 connections per tenant, 32 resident tenants |
| `broker-provisioning`, `broker-thrash`, `broker-zipf`, `broker-concurrency` | `PROVISIONING`, `THRASH`, `ZIPF`, `CONCURRENCY` | one `pgbouncer_scale` test each | 32 resident tenants |
| `broker-wide` | `WIDE` | `p_scl_bkd_0001` | tight pooler, 1,000 resident tenants; a resident tenant's background work returns to its database within 30 seconds, so only a server closed 5 seconds after its last transaction goes away between those rounds |
| `broker-crowded` | `CROWDED` | `p_scl_res_0003` | 1,000 resident tenants |
| `broker-burst-pooled`, `broker-burst-direct` | `BURST_POOLED`, `BURST_DIRECT` | `p_scl_bkd_0003` | tight pooler; no pooler |
| `broker-first-write` | `FIRST_WRITE` | `p_ten_prv_0002` | tight pooler, 2 connections per tenant, 32 resident tenants; a server the wake reconciliation pass opened on a new tenant's database is still idle when the tenant's runtime borrows one |

The `signaller` service stops and restarts `broker-dormant-live` for the two tests that stop a broker, `p_dor_ntf_0006` and `p_dor_ntf_0007`. It sends the broker SIGTERM and starts it again. For each request, busybox `nc` runs `stacks/templates/signaller/handle`, which drives the container runtime through the socket the service mounts and signals only the brokers its stack lists in `SIGNALLED`. The runner reaches the signaller at `ANDROMEDA_TEST_SUITE__SIGNALLER`, and the test starts the broker again before it ends. `broker-dormant-live` is used only by `p_dor_ntf_0005`, `p_dor_ntf_0006` and `p_dor_ntf_0007`.

Every broker except the front one serves metrics and the tenant-management extension. Besides the brokers, `runner.env` names three things for each role. These are the broker's PostgreSQL server (`SERVERS__<ROLE>`, reached with the server's administrative login), its pooler's admin console (`POOLING__POOLERS__<ROLE>`, database `pgbouncer`) and its metrics (`METRICS__<ROLE>`). It also sets the size of the scale tests, `POOLING__SCALE_TENANTS` tenants (three times the cache of 32) with load runs of `POOLING__LOAD_SECONDS`.

A test only looks at PostgreSQL and the pooler for what an operator would see there too. That means the console's pools and clients and its `PAUSE`, `RESUME`, `RECONNECT` and `KILL` of one database, sessions through the pooler that hold a database's pool, and the client backends in `pg_stat_activity`. Tests learn a tenant's database from `databaseName` in the tenant's usage, and its Entities from `entityCount`. Only one test touches Andromeda's own tables. `p_sem_mnt_0002` seeds a maintenance breach by reading `tenants` and writing to `postgresql_maintenance_targets` in the platform database. Every control command names one of the test's own tenant databases, so the resilience tests share nothing, and the scale tests each use brokers that no other test uses, with servers of their own under them. The nextest profiles give the `pgbouncer_*` binaries ten minutes per test, because a dormant test may wait 150 seconds for its tenant to be evicted and then wait out a retry interval that grew in the meantime.

### The interoperability stack

`stacks/interoperability` is five brokers, each over a database server of its own, plus the same `runner` service. The brokers reach one another, and the runner reaches each of them, by the service names `broker-1` to `broker-5`, so a registration `endpoint` and a hosted `@context` resolve the same way for both. The cases call the brokers b1 to b5, as the ETSI documentation does, and `stacks/interoperability/runner.env` maps them to the roles of the configuration.

| Case name | Service | Broker role | Peer role |
|---|---|---|---|
| b1 | `broker-1` | `FRONT` | `A` |
| b2 | `broker-2` | `B` | `B` |
| b3 | `broker-3` | `C` | `C` |
| b4 | `broker-4` | `D` | `D` |
| b5 | `broker-5` | `E` | `E` |

Registrations are global to a broker, so each case keeps to an entity type and entity identifiers in its own namespace, and every registration it creates names that type. A type of its own only isolates a case for inclusive and auxiliary registrations, though. An exclusive registration conflicts with every exclusive or redirect registration on the same broker that matches its entity id and any of its Attributes, whatever the entity type (ETSI GS CIM 009 v1.9.1 clauses 4.3.6.3 and 5.9.2.4). A redirect registration of `location` for every entity of one case's type matches the entity id of another case's exclusive registration of `location`. The Attribute names don't separate them either, since `location` is a core term and the default-context variant expands every other name under the same vocabulary. That's why the nextest profile `suite`, which `suite-verdict` inherits, puts the `interoperability` binary in a test group of one thread. The user-context variant stores a vocabulary on b1, and the other brokers resolve it by the URL b1 serves it at.

### The upgrade stack

The hub starts as `hub-release`, the broker of the release `ANDROMEDA_RELEASE_IMAGE` names (`ghcr.io/mskvarc/andromeda:1.0.0` unless set), over `postgres-hub`. A test places what it needs on the release, then asks the signaller to upgrade the hub (`BrokerProcess::upgrade`). The signaller stops `hub-release`, waiting out its grace period, and starts `hub`, the broker image of the working tree, over the same server. Both answer to the name `hub` and advertise the same origin, so the runner reaches the hub at one address (`BROKERS__FRONT`) before and after, and what the release placed at a context source names the host the upgraded broker serves. `hub` sits under the `upgraded` profile, so `up` never starts it. Its container has to exist for the signaller to start, so it is created before the stack comes up. `run-suite.sh` does that, and by hand it is `docker compose -f tools/andromeda-test-suite/stacks/upgrade/docker-compose.yaml --profile upgraded create hub names-hub types-hub values-hub geometry-hub`. The signaller runs `stacks/upgrade/signaller/handle` for each request, as the pgbouncer stack's signaller does.

An upgrade can't be undone within a stack, so each `upgrade_<area>` binary holds one test, which runs the whole scenario before and after the upgrade, and upgrades a hub of its own. The binaries run at once, and a hub two of them shared would be upgraded by whichever asked first, while the other may still be placing what it needs on the release. `upgrade_subscription` upgrades `hub`. `upgrade_query_names` upgrades `names-hub`, which starts as `names-hub-release` over `postgres-names-hub` and answers at `BROKERS__NAMES_HUB`. `upgrade_type_names` upgrades `types-hub`, which starts as `types-hub-release` over `postgres-types-hub` and answers at `BROKERS__TYPES_HUB`. `upgrade_typed_values` upgrades `values-hub`, which starts as `values-hub-release` over `postgres-values-hub` and answers at `BROKERS__VALUES_HUB`. `upgrade_geometry_strings` upgrades `geometry-hub`, which starts as `geometry-hub-release` over `postgres-geometry-hub` and answers at `BROKERS__GEOMETRY_HUB`. The signaller upgrades the hub a request names (`/upgrade-front`, `/upgrade-names-hub`, `/upgrade-types-hub`, `/upgrade-values-hub` or `/upgrade-geometry-hub`). A new upgrade binary gets a hub of its own in the stack, a role in `runner.env` and a case in the signaller. `a_upg_rcv_0001` waits for the upgraded hub's background pass, which runs a minute after the hub opens its tenant, so `runner.env` sets the delivery deadline to three minutes.

## Test groups

The nextest profiles `suite` and `suite-verdict` live in the root `.config/nextest.toml`. `suite-verdict` inherits `suite` and adds the JUnit report, so every group and override is written once. There are three groups.

- `interoperability` runs one test at a time, for the reason above.
- `pgbouncer` runs one test at a time too. Its stack is fifteen brokers over fifteen PostgreSQL servers, and one test at a time is what a host that holds the whole stack can still serve.
- `private-tenants` runs four tests at a time. It holds the `ngsi_ld`, `andromeda`, `distributed`, `etsi` and `annex_c` tests that work in a tenant of their own. Each of them makes the broker create a database and run the migrations in it, and the broker keeps 16 tenant runtimes resident. Started all at once, those provisionings queue on the database server for longer than the broker's admission deadline, and the broker answers 503 to the requests still waiting.

The `private-tenants` group lists its tests by id, in one override per tree. A new test that provisions a private tenant, through `private_tenant` or a client `with_tenant` that its namespace names, has to be added to its tree's override. `tools/andromeda-test-suite/check-private-tenants.sh` compares the lists with the tests. A test counts as private when its file declares a test and calls `broker::private_tenant(` or carries a `/// Tenant: private` line; a helper module that provisions tenants for other files' tests declares none and isn't listed. The script fails with `path:line` for a private test the group leaves out and for a listed test that isn't private. Run it after adding or moving a test, since it isn't part of the integration workflow.

The tests at one of the broker's size bounds run alone, with no other test beside them: the entity value and geometry position budgets, the request body limit, tens of thousands of instances or names, Linked Entity chains of a thousand Relationships and more, federated queries over thousands of Entities, and tens of tenants loaded at once, and the `ngsi_ld` tests of a 20 `MiB` notification, a large Entity's deletion, a federated query over thousands of Entities, a large mixed Snapshot or every page of a temporal capture, and the `distributed` tests that send 64 queries at once over the Entities or histories of four domains or capture thousands of Entities across brokers. Each keeps a broker and its database server busy for seconds of CPU per request, and on a GitHub-hosted runner of two CPUs a test running beside it holds its requests past the broker's 30-second request deadline. One override per tree lists them by id with `threads-required = "num-test-threads"`; a new test at a size bound is added to it. A private-tenant test among them stays in `private-tenants` too. The `ngsi_ld` tests that bound a broker's answer or its notifications by wall-clock time run alone for the same reason, in an override of their own. The `ngsi_ld` tests that keep more writes in flight in a private tenant than the tenant's pool holds connections run alone in another override: the listings of a thousand `ImplicitlyCreated` or Cached @contexts and the Snapshot-scoped Subscriptions created at once over two tenants. Every write such a test sends queues on the pool. A test bringing a tenant up beside it runs `CREATE DATABASE`, whose copy of the template goes through the one write-ahead log every commit on the server flushes. On a slow disk every commit then waits seconds for that copy, a queued write outlasts the pool's five-second acquire timeout, and the broker answers it 503. A new test of that shape is added to the override.

A test that works in a tenant of its own brings it up on every broker it uses through `broker::private_tenant`, or `broker::provisioned_tenant` for a tenant named otherwise, never with a registration or a first write of its own. A broker bringing many tenants up at once answers the request that brings one up with 503, and only the helper sends it again until the delivery deadline. The one exception is a test whose subject is the creating request that names a new tenant, such as the `tenancy` tests of implicit creation, retirement and provisioning, which sends that request itself. A request of those that may bring the tenant up goes through `paced_resend::resent_while_paced`, which sends it again after the delay a 503's `Retry-After` names, until the delivery deadline, and hands back every other answer as it is.

The metrics test `a_obs_met_9001` gets ten minutes in both profiles, which share the override. It scrapes `broker-observed` again six minutes after its write, past the broker's five-minute idle timeout for gauges and counters. The wake backlog tests `a_obs_wbk_9001` to `a_obs_wbk_9003`, the restart test `a_ntf_trg_9018` and the clone tests `a_snp_cln_9170` and `a_snp_cln_9171` get five minutes. The wake backlog tests bring up forty tenants on a broker that keeps four loaded and then watch its wakes for up to a minute, the restart test brings up 41 tenants on such a broker and then stops and starts it, the clone tests first build a Snapshot of 40,000 Entities, and on two CPUs each takes two minutes or more.

## Running

Run every command from the repository root. The stacks run `andromeda:local`, `andromeda-postgresql:local` and `andromeda-test-suite-runner:local`, and build each one from the working tree when it's missing. `--build` rebuilds the broker and database images before the stack starts, so the run tests the code on disk, uncommitted changes included.

```sh
docker compose -f tools/andromeda-test-suite/stacks/andromeda/docker-compose.yaml up -d --wait --build
```

The runner image is the `toolchain` stage of `stacks/runner/Dockerfile` and holds the pinned toolchain and cargo-nextest. Every stack's `runner` service uses the same image. CI builds the Dockerfile's `suite` stage instead, which adds the test binaries of the suite and of the upgrade rehearsals, compiled without debug information, as the nextest archive `/andromeda-test-suite.tar.zst`. A run in that image compiles nothing. The service sits under the `runner` profile, so the first `run` builds it, or you can build it yourself with `docker compose -f tools/andromeda-test-suite/stacks/base/docker-compose.yaml --profile runner build runner`. The runner mounts the repository read-only at `/andromeda` and builds into the `test-suite-target` volume mounted at `/target` (its `CARGO_TARGET_DIR`), outside the checkout so a clone without a `target` directory needs no mountpoint in the read-only mount, while the `test-suite-cargo-registry` volume keeps dependencies between runs.

A stack runs a different broker, database or runner image, such as a release, when `ANDROMEDA_IMAGE`, `ANDROMEDA_POSTGRES_IMAGE` or `ANDROMEDA_TEST_SUITE_RUNNER_IMAGE` names it. Pull the image first. If a named image is missing, it gets built from the working tree under that name. `ANDROMEDA_PULL_POLICY` and `ANDROMEDA_POSTGRES_PULL_POLICY` set the Compose `pull_policy` of the broker and database services, `missing` unless set.

Bring a stack up and run its targets.

```sh
docker compose -f tools/andromeda-test-suite/stacks/base/docker-compose.yaml up -d --wait
docker compose -f tools/andromeda-test-suite/stacks/base/docker-compose.yaml run --rm runner cargo nextest run --tool-config-file runner:/andromeda/tools/andromeda-test-suite/stacks/runner/nextest.toml --profile suite -p andromeda-test-suite --test etsi
docker compose -f tools/andromeda-test-suite/stacks/base/docker-compose.yaml run --rm runner cargo nextest run --tool-config-file runner:/andromeda/tools/andromeda-test-suite/stacks/runner/nextest.toml --profile suite -p andromeda-test-suite --test 'ngsi_ld_*' --test annex_c
```

```sh
docker compose -f tools/andromeda-test-suite/stacks/andromeda/docker-compose.yaml up -d --wait
docker compose -f tools/andromeda-test-suite/stacks/andromeda/docker-compose.yaml run --rm runner cargo nextest run --tool-config-file runner:/andromeda/tools/andromeda-test-suite/stacks/runner/nextest.toml --profile suite -p andromeda-test-suite --test 'andromeda_*'
```

```sh
docker compose -f tools/andromeda-test-suite/stacks/multi/docker-compose.yaml up -d --wait
docker compose -f tools/andromeda-test-suite/stacks/multi/docker-compose.yaml run --rm runner cargo nextest run --tool-config-file runner:/andromeda/tools/andromeda-test-suite/stacks/runner/nextest.toml --profile suite -p andromeda-test-suite --test 'distributed_*'
```

The pgbouncer stack needs a host with a lot of memory to spare, as described above.

```sh
docker compose -f tools/andromeda-test-suite/stacks/pgbouncer/docker-compose.yaml up -d --wait
docker compose -f tools/andromeda-test-suite/stacks/pgbouncer/docker-compose.yaml run --rm runner cargo nextest run --tool-config-file runner:/andromeda/tools/andromeda-test-suite/stacks/runner/nextest.toml --profile suite -p andromeda-test-suite --test 'pgbouncer_*'
```

```sh
docker compose -f tools/andromeda-test-suite/stacks/interoperability/docker-compose.yaml up -d --wait
docker compose -f tools/andromeda-test-suite/stacks/interoperability/docker-compose.yaml run --rm runner cargo nextest run --tool-config-file runner:/andromeda/tools/andromeda-test-suite/stacks/runner/nextest.toml --profile suite -p andromeda-test-suite --test interoperability
```

The upgrade tree runs under its own profile, `upgrade`, since every other profile leaves the rehearsals out. The upgraded hubs' containers are created before the stack comes up.

```sh
docker compose -f tools/andromeda-test-suite/stacks/upgrade/docker-compose.yaml --profile upgraded create hub names-hub types-hub values-hub geometry-hub
docker compose -f tools/andromeda-test-suite/stacks/upgrade/docker-compose.yaml up -d --wait
docker compose -f tools/andromeda-test-suite/stacks/upgrade/docker-compose.yaml run --rm runner cargo nextest run --tool-config-file runner:/andromeda/tools/andromeda-test-suite/stacks/runner/nextest.toml --profile upgrade -p andromeda-upgrade-tests --test upgrade -p andromeda-test-suite --test 'upgrade_*'
```

A run of the upgrade tree upgrades the hubs, so the next run brings the stack down with its databases first, `docker compose -f tools/andromeda-test-suite/stacks/upgrade/docker-compose.yaml --profile upgraded down -v`.

Nextest keeps its store under the workspace root whatever the target directory is, so every command passes the runner's `stacks/runner/nextest.toml`, which moves the store to `/target/nextest` in the `test-suite-target` volume. `--profile suite-verdict` writes a JUnit report to `/target/nextest/suite-verdict/junit.xml` there, and `--profile upgrade-verdict` to `/target/nextest/upgrade-verdict/junit.xml`. A failing test of the suite prints every exchange it had with a broker.

`tools/andromeda-test-suite/run-suite.sh <tree>` does all of this for one tree, and it's what CI runs for every tree except `pgbouncer`, which CI never runs. It takes `ngsi_ld`, `andromeda`, `etsi`, `annex_c`, `distributed`, `pgbouncer`, `interoperability` or `upgrade`. It rebuilds the runner, broker and database images from the working tree, except each one `ANDROMEDA_IMAGE`, `ANDROMEDA_POSTGRES_IMAGE` or `ANDROMEDA_TEST_SUITE_RUNNER_IMAGE` names, which it pulls instead. Then it brings the tree's stack up, creating the upgraded hub's container first for the `upgrade` tree, and runs the tree under `suite-verdict`, or `upgrade-verdict` for the `upgrade` tree, from the archive in a runner image it pulled, with `--archive-file /andromeda-test-suite.tar.zst --workspace-remap /andromeda` and a `binary_id` filterset in place of `--test`, and compiled from the working tree with a runner it built. Then it copies the report to `REPORT_DIR/<tree>.junit.xml` (`target/suite-reports` unless `REPORT_DIR` says otherwise) and takes the stack down with its databases, keeping the `test-suite-target` and `test-suite-cargo-registry` volumes. It exits with the tests' status, or with the status of the report copy when the tests passed, with 1 when a runner image it pulled has no archive, and with 2 when the tree is missing or unknown. To test a release, name its image in `ANDROMEDA_IMAGE`.

Two runs can't share a Docker host at the same time. Each stack has a fixed project name, so two runs of one stack would collide, and every stack uses the same two volumes, so runs of different stacks would too.

The support library's own tests send no request to a broker, but they need the runner's environment and the `broker` service on the network. The notification receivers and context sources they start find the address the brokers reach them at through a route to it. Run them with the base stack up.

```sh
docker compose -f tools/andromeda-test-suite/stacks/base/docker-compose.yaml run --rm runner cargo nextest run --tool-config-file runner:/andromeda/tools/andromeda-test-suite/stacks/runner/nextest.toml --profile suite -p andromeda-test-suite --lib
```

Stop a stack with `docker compose -f tools/andromeda-test-suite/stacks/<stack>/docker-compose.yaml down`. Every stack names the same `test-suite-target` and `test-suite-cargo-registry` volumes, so `down -v` deletes the compiled suite and its dependencies along with the stack's databases. To drop the databases and keep the build, first remove the stack's services with their anonymous volumes using `docker compose -f tools/andromeda-test-suite/stacks/<stack>/docker-compose.yaml rm -s -f -v`, then run `down`.
