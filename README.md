<p>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/city-banner-dark.png">
    <img src="docs/assets/city-banner-light.png" alt="An isometric city whose buildings, sensors and vehicles are joined by data paths" width="100%">
  </picture>
</p>

<p>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/andromeda-logo-horizontal-mono-dark.svg">
    <img src="docs/assets/andromeda-logo-horizontal-mono.svg" alt="Andromeda" width="300">
  </picture>
</p>

**Andromeda** is an [NGSI-LD](#what-is-ngsi-ld) context broker written in Rust. It does what version 1.9.1 of the specification says and tells you why when it refuses a request. The [conformance statement](../../releases/latest) attached to each release goes through every feature and API operation of the standard and names the tests behind each answer. Each change is written together with its history, in one transaction, and PostgreSQL is the only service Andromeda depends on.

It covers the whole API, from batch writes and geo-queries to subscriptions over HTTP and MQTT and queries that span several brokers. It is also fast. Requests are decoded straight into typed values, and the database schema and its indexes are designed around the way NGSI-LD reads and writes data.

The full documentation is at [andromeda.skvarc.com](https://andromeda.skvarc.com).

<p>
  <a href="../../releases/latest"><img alt="release" src="https://img.shields.io/github/v/release/mskvarc/andromeda?label=release&amp;color=1769d5"></a>
  <a href="#releases"><img alt="conformance: ngsi-ld v1.9.1" src="https://img.shields.io/badge/conformance-ngsi--ld_v1.9.1-1769d5"></a>
  <a href="../../actions/workflows/ci.yaml?query=branch%3Amain"><img alt="ci" src="https://img.shields.io/github/actions/workflow/status/mskvarc/andromeda/ci.yaml?branch=main&amp;event=push&amp;label=ci"></a>
  <a href="../../actions/workflows/suite.yaml"><img alt="tests" src="https://img.shields.io/github/actions/workflow/status/mskvarc/andromeda/suite.yaml?label=tests"></a>
  <a href="LICENSE.md"><img alt="licence: eupl-1.2" src="https://img.shields.io/badge/licence-eupl--1.2-1769d5"></a>
</p>

**Start** &nbsp;[What&nbsp;is&nbsp;NGSI-LD](#what-is-ngsi-ld) · [Why&nbsp;Andromeda](#why-andromeda) · [Where&nbsp;it&nbsp;fits](#where-it-fits) · [Try&nbsp;it](#try-it)<br>
**Use** &nbsp;[What&nbsp;you&nbsp;get](#what-you-get) · [Plan&nbsp;a&nbsp;deployment](#plan-a-deployment) · [Releases](#releases)<br>
**Project** &nbsp;[Roadmap](#roadmap) · [Community](#community) · [Licence](#licence)

## What is NGSI-LD

[NGSI-LD](https://ngsi-ld.org/) is an ETSI standard for exchanging information about real things, such as buses, buildings or air quality stations. Each thing is an entity with a type, properties and relationships to other entities, and a shared JSON-LD context defines the terms it uses. A context broker sits between the systems that write entities and the ones that query them or subscribe to their changes, so each side only has to know the standard.

## Why Andromeda

I'd worked with context brokers for years and had a list of things I wanted to do differently. I wanted one that does what the specification says and explains every refusal, keeps its history in step with the current state, and needs nothing beside one PostgreSQL server. I also wanted it to be fast, so I measured allocators, index types and query plans against each other until it was. Andromeda is the result.

## Where it fits

Say a car park counts its free spaces. A navigation app needs that number now, the traffic centre wants to hear when the car park fills up, and a planner wants to see how last month looked. With Andromeda in the middle, the car park writes the number once. The app queries it, the traffic centre subscribes to it, and the planner reads its history, all through the same API.

That is where Andromeda fits, between systems that different people build and that need the same data about real things. Cities have this problem most often, but a port, a campus, a farm or a factory can have it too. If only one application will ever use the data, an ordinary database is simpler.

Andromeda leaves some jobs to the systems around it. Devices that don't speak NGSI-LD need a gateway or an IoT agent that does. NGSI-LD defines no authentication and Andromeda adds none, so access control belongs in a [proxy or API gateway](https://andromeda.skvarc.com/docs/deployment/network/security/) in front of it. Heavy analytics are better served by a database made for them, which a subscription can keep up to date.

## Try it

All you need is Docker with Compose, or Podman. The Compose file starts the broker and its database together. Download it, generate a database password, and start it:

```bash
curl -fsSLO https://github.com/mskvarc/andromeda/releases/latest/download/docker-compose.yaml
echo "POSTGRES_PASSWORD=$(openssl rand -hex 24)" > .env
docker compose up -d --wait
```

The broker listens on `http://localhost:1056`. Andromeda is compatible with [Smart Data Models](https://smartdatamodels.org/). An entity written to a published model, with its published `@context`, works as it is. The example follows the `BikeHireDockingStation` model, and every request names its `@context` in a `Link` header:

```bash
CONTEXT='<https://smart-data-models.github.io/dataModel.Transportation/context.jsonld>; rel="http://www.w3.org/ns/json-ld#context"; type="application/ld+json"'
```

Put three of Ljubljana's BicikeLJ bike-share stations on the map, with the bikes each one has at eight in the morning:

```bash
curl -i http://localhost:1056/ngsi-ld/v1/entityOperations/create \
  -H 'Content-Type: application/json' \
  -H "Link: $CONTEXT" \
  -d '[
      {
          "id": "urn:ngsi-ld:BikeHireDockingStation:presernov-trg",
          "type": "BikeHireDockingStation",
          "name": "Prešernov trg",
          "status": "empty",
          "totalSlotNumber": 20,
          "availableBikeNumber": { "value": 0, "observedAt": "2026-11-06T08:00:00Z" },
          "location": { "type": "Point", "coordinates": [14.50673, 46.05137] }
      },
      {
          "id": "urn:ngsi-ld:BikeHireDockingStation:kongresni-trg",
          "type": "BikeHireDockingStation",
          "name": "Kongresni trg",
          "status": "working",
          "totalSlotNumber": 20,
          "availableBikeNumber": { "value": 7, "observedAt": "2026-11-06T08:00:00Z" },
          "location": { "type": "Point", "coordinates": [14.50445, 46.05042] }
      },
      {
          "id": "urn:ngsi-ld:BikeHireDockingStation:trg-of",
          "type": "BikeHireDockingStation",
          "name": "Trg OF",
          "status": "working",
          "totalSlotNumber": 25,
          "availableBikeNumber": { "value": 12, "observedAt": "2026-11-06T08:00:00Z" },
          "location": { "type": "Point", "coordinates": [14.51026, 46.05732] }
      }
  ]'
```

Where can you get a bike within 400 m of Prešeren Square?

```bash
curl -G http://localhost:1056/ngsi-ld/v1/entities \
  -H "Link: $CONTEXT" \
  --data-urlencode 'type=BikeHireDockingStation' \
  --data-urlencode 'q=availableBikeNumber>0' \
  --data-urlencode 'georel=near;maxDistance==400' \
  --data-urlencode 'geometry=Point' \
  --data-urlencode 'coordinates=[14.50602,46.05137]' \
  --data-urlencode 'options=keyValues' \
  --data-urlencode 'pick=name,availableBikeNumber'
```

```json
[
    {
        "availableBikeNumber": 7,
        "name": "Kongresni trg"
    }
]
```

Prešernov trg is closer, but it is empty, and Trg OF has bikes but is 700 m away, by the railway station. At a quarter past eight, three riders bring bikes back to Prešernov trg:

```bash
curl -X PATCH http://localhost:1056/ngsi-ld/v1/entities/urn:ngsi-ld:BikeHireDockingStation:presernov-trg/attrs \
  -H 'Content-Type: application/json' \
  -H "Link: $CONTEXT" \
  -d '{
      "status": "working",
      "availableBikeNumber": { "value": 3, "observedAt": "2026-11-06T08:15:00Z" }
  }'
```

Every change is kept, so the station's morning is there to read back:

```bash
curl -G http://localhost:1056/ngsi-ld/v1/temporal/entities/urn:ngsi-ld:BikeHireDockingStation:presernov-trg \
  -H "Link: $CONTEXT" \
  --data-urlencode 'attrs=availableBikeNumber' \
  --data-urlencode 'options=temporalValues'
```

```json
{
    "id": "urn:ngsi-ld:BikeHireDockingStation:presernov-trg",
    "type": "BikeHireDockingStation",
    "availableBikeNumber": {
        "type": "Property",
        "values": [
            [0, "2026-11-06T08:00:00Z"],
            [3, "2026-11-06T08:15:00Z"]
        ]
    }
}
```

The [Quickstart](https://andromeda.skvarc.com/docs/getting-started/quickstart/) carries on from here with subscriptions, terms of your own and tenants, and shows every request in Rust and Python too. Its Rust examples use [`ngsi-ld`](https://crates.io/crates/ngsi-ld), a typed data model and client I also publish, which works with any conformant broker.

When you're done, `docker compose down -v` removes the containers and deletes the data.

Station locations are from [OpenStreetMap](https://www.openstreetmap.org/copyright).

## What you get

### The whole API

Andromeda implements every operation of NGSI-LD v1.9.1. Anything beyond the standard is an [extension](https://andromeda.skvarc.com/docs/extensions/). Cursor pagination is there when a client asks for it, and every other extension is off until you turn it on. Read more in the [Guides](https://andromeda.skvarc.com/docs/guides/).

### Strict validation

Many systems read from the same broker, so a mistake it accepts reaches all of them. Andromeda checks what a request means as well as how it is written. When the specification doesn't allow something, the answer is an error that says what is wrong and where.

- Andromeda doesn't guess what you meant or rewrite a request to make it fit.
- Where the specification leaves a choice open, it picks one answer and uses it on every endpoint.
- Numbers are stored exactly, not as floating point, and timestamps keep microsecond precision.

Read more in [Strictness](https://andromeda.skvarc.com/docs/behaviour/strictness/overview/) and [Typed model](https://andromeda.skvarc.com/docs/design/typed-model/).

### State and history in one database

Andromeda stores an entity as typed rows in PostgreSQL, with PostGIS for geometry and TimescaleDB for history. Each attribute value sits in a column of its own type, so filters and sorts can use an index on the value itself.

- History never lags behind the current state, except after a batch whose client asks for a faster answer with `Prefer: respond-async`. That history is recorded in the background.
- A write that changes nothing stores nothing and notifies nobody.
- Each tenant gets a PostgreSQL database of its own, created on its first write.

Andromeda first kept each entity as one JSON document, and [Rows, not documents](https://andromeda.skvarc.com/docs/design/rows-not-documents/) tells why it moved off that design. Read more in [Storage](https://andromeda.skvarc.com/docs/design/storage/).

### Notifications

Notifications go out over HTTP or MQTT, and you choose how they are delivered.

- **Live**, the default, sends each notification once, from memory. No change is skipped while the broker runs, but a crash loses the ones still waiting, and a failed delivery isn't retried.
- **Durable** queues each notification in the database, in the same transaction as the write that raised it. When an endpoint can't be reached, Andromeda keeps trying for about an hour by default. A repeat keeps its `id`, so the receiver can recognise it.

Either way, you can block notifications to loopback, private and reserved addresses. Read more in [Subscriptions and notifications](https://andromeda.skvarc.com/docs/behaviour/subscriptions/).

### One broker or several

The same broker runs in each of the architectures NGSI-LD describes, so you can start with one and connect others later.

- **Centralised.** One broker holds the data and answers every request.
- **Distributed.** Context sources register what they hold, and Andromeda forwards the matching part of each request and merges the answers. It can also be such a source itself, in a data space for example.
- **Federated.** The sources are themselves brokers, run by other teams or cities, so one query reaches all of them.

A source that keeps failing can be given a cooldown, so it doesn't slow down every query. Read more in [Topologies](https://andromeda.skvarc.com/docs/deployment/topologies/overview/).

### Running it

Andromeda is a single program, with no message queue, cache or separate history service to run alongside it.

- During a database outage, requests get a `503` with `Retry-After`, and every write is safe to repeat.
- Prometheus metrics and health probes have a port of their own, and rotated TLS certificates are picked up without a restart.
- Built-in maintenance rebuilds bloated indexes and vacuums tables that autovacuum has fallen behind on, and it only acts while the database is quiet.

Read more in [Deployment](https://andromeda.skvarc.com/docs/deployment/), [Store outages](https://andromeda.skvarc.com/docs/operations/store-outages/) and [Maintenance](https://andromeda.skvarc.com/docs/operations/maintenance/).

### Speed

Andromeda is fast, and speed was one of the reasons I built it. I'm not publishing figures yet, because a figure only means something when anyone can repeat the measurement. A reproducible benchmark suite is on the way. Until then, try it on your own data, and if something is slow, [get in touch](#community). I treat a slow case as a bug. Read more in [Benchmarks](https://andromeda.skvarc.com/docs/benchmarks/).

### Testing

More than 24,000 tests cover Andromeda. Many of them drive a running broker through its API, among them the ETSI NGSI-LD conformance tests, the examples from annex C of the specification, and scenarios with several brokers. Each release attaches a [conformance statement](#releases) that names the tests behind every answer. Rust does part of the work before any test runs, because each value the specification defines has a type that only valid input can build.

Read more in [Project status](https://andromeda.skvarc.com/docs/project-status/).

## Plan a deployment

Ready to run it for real? The [deployment planner](https://andromeda.skvarc.com/docs/deployment/setup/deployment-planner/) asks about your setup, one question at a time, and turns the answers into the files and steps to run it. Next to a checklist of every step, it writes `andromeda.toml` and `andromeda.env`, a Compose file or a `docker run` command, a configuration for nginx, Caddy or Traefik, the SQL for the broker's role, PostgreSQL settings, commands that verify the running setup and a starting list of alerts. It can also check a configuration you already have, without anything leaving your browser.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/deployment-planner-dark.png">
  <img src="docs/assets/deployment-planner-light.png" alt="The deployment planner asking how long temporal history should be kept, with the configuration built so far beside it">
</picture>

## Releases

Each release is a signed broker image and a GitHub release with the files that describe it. The [latest release](../../releases/latest) holds the current ones.

- **Upgrades.** Andromeda follows [Semantic Versioning](https://semver.org). Within a major version, an upgrade keeps every conformant answer, still reads the configuration you wrote for an earlier release and upgrades your databases in place, because a released migration is sealed and never changes. [Versioning](https://andromeda.skvarc.com/docs/project-status/#versioning) lists every promise.
- **Compose file.** Each stable release attaches the `docker-compose.yaml` of [Try it](#try-it), which runs that release's broker and the PostgreSQL image that goes with it.
- **Conformance statement.** Each release attaches its NGSI-LD conformance statement, the ETSI TS 104 187 pro forma with each of its 159 items answered and backed by the suite tests that show it.
- **Signatures and SBOMs.** The broker image carries build provenance, SBOM and VEX attestations, and every file attached to the release is attested, the SPDX and CycloneDX SBOMs of each platform image among them. [Signatures, SBOMs and advisories](https://andromeda.skvarc.com/docs/deployment/setup/broker-image/#signatures-sboms-and-advisories) shows how to check them.
- **Changelog.** The [Changelog](CHANGELOG.md) lists every change, and each release's notes list what changed since the previous stable release.

## Roadmap

The roadmap is the issue tracker, and it's public. Every accepted issue gets a [milestone](../../milestones). The next release's milestone holds what's planned for it, and Backlog holds what's accepted but not scheduled yet. Each issue also carries an `area:` label for the part of the broker it touches, and the [project board](https://github.com/users/mskvarc/projects/2) shows everything in one view.

Missing something you need? Open a [feature request](../../issues/new/choose) and say what you'd use it for. What people build with Andromeda shapes what comes next.

## Community

Andromeda is young, and the people who pick it up early will shape it the most. Whether you run it in a data space, test your own client against it, or are just curious about NGSI-LD, you're welcome here.

- **Discussions.** Come say hello in [discussions](../../discussions), ask a question of any size, or tell me what you're building. A simple "I tried it and it worked" is welcome too.
- **Issues.** Bugs, feature requests and anything slower than it should be go to [issues](../../issues). If the broker refuses something you think the standard allows, or answers differently from what the standard says, a conformance report helps more than anything else. If you don't know which form fits, **Report a problem** and **Suggest an idea** only ask what you can know without reading the code.
- **Email.** [Email me](mailto:andromeda@skvarc.com) if you'd rather keep it private.
- **Changes.** A typo fix can go straight to a pull request, and anything bigger starts as an issue. [Contributing](CONTRIBUTING.md) walks you through the workflow and the rules every change follows.
- **Security.** Found a security problem? Please don't open a public issue. The [Security Policy](SECURITY.md) explains how to report it privately.

Everyone here follows the [Code of Conduct](CODE_OF_CONDUCT.md), so it stays a place people want to come back to.

## Licence

Andromeda is licensed under the [European Union Public Licence v. 1.2](LICENSE.md) (EUPL-1.2). Third-party material it includes, and the licences that cover it, are listed in the [Notice](NOTICE.md).

---

<sub>Built in Slovenia 🇸🇮 on a European standard 🇪🇺</sub>
