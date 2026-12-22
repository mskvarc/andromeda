# Code map

This page is a map of Andromeda's source code. It shows the layers, follows a write and a read through them, and says where to look when you want to change something. The rules the code has to follow, and the tests that enforce them, are in [Architecture rules](architecture.md). [Schema](../database/schema.md) describes how the data is stored.

## The big picture

Andromeda is one process and one PostgreSQL server. The process answers the NGSI-LD API over HTTP, sends notifications over HTTP and MQTT, and forwards requests to other brokers. Everything it has to remember is in PostgreSQL, with PostGIS for geometry and TimescaleDB for history. Its in-memory caches and indexes can always be rebuilt from there. The one thing a crash can lose is a notification still waiting in memory, and durable delivery closes that gap.

The code is a Cargo workspace of about 90 small crates in four layers, with one crate on top that connects them. An arrow means "depends on".

```mermaid
flowchart TD
    wiring["<b>Wiring</b><br>andromeda-broker-composition"]
    transport["<b>Transport</b><br>andromeda-http-*"]
    persistence["<b>Persistence</b><br>andromeda-postgresql-*"]
    services["<b>Domain services</b><br>andromeda-entity, andromeda-temporal,<br>andromeda-subscription, andromeda-federation, ..."]
    model["<b>NGSI-LD model</b><br>andromeda-ngsi-ld-*"]
    wiring --> transport
    wiring --> persistence
    wiring --> services
    transport --> services
    persistence --> services
    services --> model
```

- **NGSI-LD model** holds the specification's values and resources as Rust types, along with its query languages. It does no I/O.
- **Domain services** make the broker's decisions. When a service needs storage, it defines a trait for what it needs, called a port, and never names a database.
- **Persistence** implements those ports on PostgreSQL.
- **Transport** turns an HTTP request into a call on a service, and the result into a response.
- **Wiring** builds the concrete broker from the configuration. It is the only crate that sees every layer.

Persistence depends on the services because the services own the ports. No HTTP crate depends on a PostgreSQL crate, so a handler can't reach the database except through a service.

A few small crates sit beside the layers and serve any of them, such as `andromeda-configuration`, `andromeda-jsonld`, `andromeda-http-headers`, `andromeda-retry` and `andromeda-telemetry`.

## Where things are

| Directory | Contents |
|---|---|
| `src/` | The `andromeda` binary, which is only the command line |
| `crates/` | Every library crate |
| `migrations/` | The database schema, as SQL migrations the broker applies itself |
| `tools/` | The SQL tooling, the black-box test suite and the upgrade tests |
| `docker/` | The images and the Compose file |
| `docs/` | Contributor and reference documentation |

Most features have a crate in each layer. The names below leave out the `andromeda-` prefix.

| Feature | Transport | Services | Persistence |
|---|---|---|---|
| Entities | `http-entity` | `entity` | `postgresql-context-store` |
| History | `http-temporal` | `temporal` | `postgresql-temporal-store` |
| Subscriptions | `http-subscription` | `subscription`, `subscription-forwarding` | `postgresql-context-store` |
| Notifications | `http-notification-receiver` | `notification`, `delivery` | `postgresql-context-store` |
| Registrations | `http-registration` | `registration`, `federation` | `postgresql-context-store` |
| JSON-LD contexts | `http-context-registry` | `context-registry` | `postgresql-context-store` |
| Snapshots | `http-snapshot` | `snapshot` | `postgresql-context-store` |
| Entity maps | `http-entity-map` | `entity-map` | `postgresql-context-store` |
| Tenants | `http-tenancy` | `tenancy` | `postgresql-context-store` |

Some work belongs to no single feature.

| Looking for | Crate |
|---|---|
| Startup and shutdown | `broker-composition`, from `broker.rs` |
| Listeners and TLS | `http-server`, `http3-server`, `server-tls` |
| The route list | `http-api` |
| Middleware and its order | `http-stack` |
| Reading requests, building responses | `http-extraction`, `http-response` |
| Names, identifiers and dates | `ngsi-ld-lexicon` |
| The entity type | `ngsi-ld-entity` |
| `q`, geo-queries and the other query languages | `ngsi-ld-query` |
| Resolving an `@context` | `jsonld` |
| Applying an `@context` to a request or a response | `ngsi-ld-expansion`, `ngsi-ld-compaction` |
| Writing a response body | `ngsi-ld-render` |
| The transaction behind every entity write | `postgresql-atomic-write` |
| Query languages as SQL | `postgresql-query` |
| Following relationships to linked entities | `linked-retrieval` |
| Which error a client gets | `failure-classification` |
| Address checks on outgoing HTTP | `outbound-http` |
| Configuration keys and defaults | `configuration` |

## What happens on a write

Take `POST /ngsi-ld/v1/entities`.

1. **Middleware.** `http-stack` applies the deadline, the size limits and the rest of the HTTP policy.
2. **Reading.** `http-extraction` finds the tenant and decodes the body straight into typed values. No generic JSON tree is built.
3. **Validation.** The `@context` is resolved and the entity is expanded under it, so names become full IRIs. An entity the specification doesn't allow is refused here, before anything is stored or forwarded.
4. **Forwarding.** `federation` looks for registrations that cover the entity and sends each source its part. What the sources don't take over stays with this broker.
5. **Deciding.** `entity` works out the new state, the history rows it produces and the notifications it owes, and puts them in one `AtomicWrite`.
6. **Committing.** `postgresql-atomic-write` implements the `ContextCommitter` port. It commits all of that in one transaction, so either everything is stored or nothing is.
7. **Notifying.** With live delivery, the default, the committed change goes to an in-memory queue that a background worker evaluates and sends. With durable delivery, the notifications are already in the database from step 6, and a worker sends them from there.

An update takes the same path, except that it first reads the current state. If another write got in between, the commit is refused and the update is computed again from the newer state.

A batch sent with `Prefer: respond-async` can be answered sooner. Its transaction queues the history instead of recording it, and a worker records it afterwards. Temporal queries read the queue too, so they never miss it.

## What happens on a read

Take `GET /ngsi-ld/v1/entities?type=Bus&q=speed>50`.

1. **Reading.** The parameters become typed values, and `q` is parsed, checked and compiled once by `ngsi-ld-query`.
2. **Forwarding.** If registrations match, `federation` asks those sources for their part.
3. **Querying.** `entity` asks its port for a page of entities. `postgresql-query` writes the compiled filter as SQL, `postgresql-context-query` builds the statement around it, and `postgresql-context-store` runs it. For some geo-queries, an in-memory index from `spatial-index` narrows the candidates first, and PostgreSQL still checks each one.
4. **Merging.** Answers from other sources are combined with the local ones.
5. **Rendering.** Names are compacted to the terms of the request's `@context`, and `ngsi-ld-render` writes the body. A page that needs no merging is written one entity at a time, as it arrives from the database.
