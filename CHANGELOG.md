# Changelog

## [1.1.1](https://github.com/mskvarc/andromeda/compare/v1.1.0...v1.1.1) - 2026-12-08

### Highlights

**Reads and queries are much faster.** Entity pages are compacted with far fewer copies and conversions of each value, and keyed pages, pages over a Linked Entity hop and the store's geo pages keep one plan per database connection when the broker reaches PostgreSQL without a pooler. Compared with 1.1.0 on one machine, over a tenant of 20,000 Entities with the broker limited to 4 CPUs and 64 clients, this release retrieves a single Entity 2.4 times as fast, serves a page of 100 Entities 1.5 times as fast, a page selected by `q` 3.6 times, a geo-query page 2.2 times, and applies partial updates 1.5 times as fast. For a single client, a page whose `q` follows a Linked Entity hop to all 20,000 Entities answers in 3.2 ms instead of 5.6 ms and its count in 9.2 ms instead of 33 ms, and beside 50,000 located Entities of another type a geo-query on a GeoProperty other than `location` answers its page in 1.9 ms instead of 9.6 ms and its count in 7.8 ms instead of 18 ms.

**Geo-queries agree with the database.** For Query Entities the in-memory spatial index now only narrows the candidates and the database decides every relation, so an answer no longer depends on whether the index has loaded. `overlaps` against a line keeps a line that shares a segment of it and turns back across it, in Query Entities and in Subscriptions. Under the default `watermark` consistency a tenant's index is read only when its first geo-query asks for it, so a tenant that serves none reads no locations and holds no index. A temporal geo-query with a time window on `observedAt` narrows each stream by the 15-minute boxes its positions fall in during that window.

**A user `@context` reads as JSON-LD defines it.** A term that a `@context` defines for a core term, with its own type mapping, language, direction or container, now means what JSON-LD expansion gives it in every request body, instead of being read as the core member whatever its definition. Reads under a `@context` that aliases `@type` or defines its own terms for GeoJSON members or Relationship objects, and queries posted with a `@context` carrying `@base`, now answer where they failed with `500`. `@base` is admitted and changes nothing, since every NGSI-LD identifier is absolute. Under a `@context` with a default `@language`, the value objects compaction writes for `unitCode`, `scope` and geometry strings are read like the plain strings.

**JSON literals keep their shape and their type.** A JSON literal reads back the same whichever way the broker compacts the Entity, so under a `@context` that sends the Entity through the JSON-LD processor a one-element array no longer turns into its element and an empty array no longer fails. A literal holding a number, a string or a boolean keeps its JSON type in the Temporal Evolution, and aggregation reads the JSON it holds. `q` compares a JSON literal by the JSON it holds, so `level==5` matches the literal `5` in Query Entities, temporal queries and Subscriptions.

**Notifications and tenants.** A tenant that was loaded when a broker stopped or failed is loaded again for its due work within `tenancy.residency.min_wake_interval` of the next start, instead of waiting for the reconciliation sweep to reach it. After a broker was killed, the periodic notifications of the tenants it held resumed 28 s after the restart, where 1.1.0 sent none in the 4.5 minutes measured. An endpoint that never answers holds back far fewer of the durable notifications of the other Subscriptions of its tenant, so in the case measured half of them arrived within 19 ms instead of 900 ms, though about one in six still waited for its attempt to time out. A change can no longer lose its notification while a Subscription's `geoQ` is updated or deleted. A provisional tenant whose database drop was cut short is now retired.

**Federation and outbound requests.** A forwarded read always asks its Context Sources for system attributes, so conflicting instances from several sources are decided by the later `modifiedAt`, and the system attributes are left out of the answer unless the client asked for them. Every outbound HTTP request, from notifications and forwarded requests to `@context` downloads, now carries `User-Agent: andromeda/1.1.1`, and a `User-Agent` named in `receiverInfo` or `contextSourceInfo` replaces it.

**Temporal deletions use an index.** Deleting an Attribute's or an Entity's Temporal Evolution, a temporal delete-by-query without a time window, and modifying or deleting an Attribute instance read the history rows they touch through an index instead of scanning a whole history chunk. Over 160,000 history rows they answer in 1.3 ms, 2.3 ms and 1.5 ms for the first three, where 1.1.0 took 7.6 ms, 32 ms and 11 ms.

### Upgrade notes

The [upgrade guide](https://andromeda.skvarc.com/docs/operations/upgrades/) has the steps and names every setting mentioned here.

- **Back up every database first, because the upgrade is one-way.** Once 1.1.1 has migrated a tenant, 1.1.0 refuses to open it, since it doesn't know the new migrations, and a 1.1.0 broker doesn't start at all once the default tenant has been migrated.
- **Each tenant takes longer to open once.** The first time a tenant opens under 1.1.1, the broker runs ten schema migrations and writes again the equality keys of the sub-attributes that hold a JSON literal, and only then serves the tenant's requests. Upgrading tenants 1.1.0 had built, on a 16-CPU host under load, this took about 0.6 s for a tenant of 10,000 Entities, 3.5 s for 100,000 Entities with 1 million history rows, and 38 s for 1 million Entities with 10.5 million history rows. Each Snapshot adds about the cost of its own data again, and history the columnstore already holds makes the step that summarises temporal geometries about 60 % slower. Plan the first request to a large tenant accordingly. While the keys are written again, the broker logs `sub_attribute_rekey_progress` every 10,000 rows, `sub_attribute_rekey_branch_done` when a branch is done and `sub_attribute_keys_rekeyed` with the total.
- **The database grows a little.** The 1-million-Entity tenant above grew from 9.04 GB to 9.20 GB. The typed value indexes now carry each row's Entity key, so they no longer merge equal values into one entry. A new table holds one row for every 15 minutes of `observedAt` in which a stream recorded a geometry, about 115 MB for seven days of 1,535 vehicles, and the retention sweep removes old rows with their history.
- **The broker may open more database connections.** Each loaded tenant holds one more connection for its background work and, reached without a pooler, up to the new `database.planned_sessions_percent` (50 by default) of its read connections as sessions for the pages that keep one plan per connection. With default settings one broker may open up to 198 connections to PostgreSQL, where 1.1.0 needed about 150. The published database image now allows 250 connections rather than 200, which leaves room beside them for other clients. On a server of your own, make sure `max_connections`, less any slots kept from the broker's role, covers them, or the broker logs `database_connection_capacity_exceeded` at startup. Behind `database.pooler` no such sessions are opened, and the pooler sees one more client for each loaded tenant.
- **Some requests are now refused with `400`.** A value holding a member JSON-LD expansion would drop is refused, so nothing is stored with a member missing. That covers a key the `@context` maps to `null`, a key spelled as a JSON-LD keyword such as `@base` or `@vocab`, a language-map entry holding no string, a value object whose `@language` is `@none`, a `null` inside the value of a partial update or merge, and `[null]` as a Property value. So is an `objectList` entry written as `{"id": ...}`, a scoped `@context` reached through a relative reference in a stored `@context`, and a member under a term redefining a core term whose definition that member can't take, whose detail names the core member. A body whose members under such terms would read to more than four times its length is refused too, and so is a registration geometry holding `@value`, `@graph` or `@list`.
- **Some requests are now admitted.** A geometry written with `@type` or an alias of it, a relative `@base`, and `@type` defined with only `@protected` in a user `@context` are now read.
- **History keeps the form it was recorded in.** No migration rewrites history, so a scalar JSON literal recorded as a plain value before the upgrade still reads back as one, and only instances written afterwards keep the literal.
- **Some metrics change.** `andromeda_postgresql_pool_connections` and `andromeda_postgresql_pool_idle_connections` include each tenant's background connection, `andromeda_tenant_overdue_wakes` counts a wake only once a pass has passed it over, and `andromeda_subscription_candidates` gains `stage="placed"`.
- **The database image moves to TimescaleDB 2.32.2, allows 250 connections and runs PostgreSQL under an init.** A health probe the container runtime kills at its timeout no longer makes PostgreSQL restart every backend. The image sizes `work_mem` for the connections it allows, so in a 2 GB container each connection gets 1.9 MB where it got 2.4 MB, and `TS_TUNE_MAX_CONNS` or `-c max_connections` sets another count. The broker updates each tenant's extension when it opens the tenant, and the image keeps the libraries of the versions earlier releases shipped.

### Changes

#### 🐛 Bug Fixes

- **postgresql:** allow 250 connections by default
- send a user-agent on every outbound request ([#1198](https://github.com/mskvarc/andromeda/issues/1198))
- **tenancy:** count wake room under the cache cap ([#1183](https://github.com/mskvarc/andromeda/issues/1183))
- **http:** hold the decode permit until the blocking job ends
- **jsonld:** bound what the processor reads for held members ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **jsonld:** key held members by their canonical text ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **jsonld:** screen a held member under its defined term ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **jsonld:** class a json graph container by expansion step 13.12 ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **temporal:** strip a held attribute by the term it is written under ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **jsonld:** infer a property from any held value member ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **jsonld:** read a held linked entity by the concise rules ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **jsonld:** read a notified entity holding any member through the processor ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **jsonld:** refuse a null in an attribute fragment where it stands
- **jsonld:** hash a defined term by its text ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **jsonld:** read a held map value the core term reads ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **jsonld:** name the core member a held value is refused at ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **jsonld:** read held members in rounds bounded by depth ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **jsonld:** read held terms and key terms across the merged readers ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **jsonld:** class a json term by the containers it reads ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **jsonld:** read an expanded reference by one iri rule ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **jsonld:** lift held output members out of the expansion ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **jsonld:** infer a concise family without judging a held value ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **postgresql:** re-key sub-attribute equality keys once
- **postgresql:** key a typed sub-attribute object without failing the write
- **query:** read a JSON literal by the JSON it holds in q
- **jsonld:** refuse a language the processor drops from a value
- **jsonld:** refuse an empty map value expansion drops
- **jsonld:** refuse a key its context maps to null in a value
- **jsonld:** hold a value-object null in the keyword spelling
- **jsonld:** read a value-object null under a json term as data
- **temporal:** read a scope written as value objects as scopes
- **jsonld:** read a language map holding the null as a language map
- **jsonld:** read core strings in every form
- **jsonld:** refuse keys expansion drops from a value
- **jsonld:** read aliases of core terms as defined in every body ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **temporal:** keep a scalar JSON literal typed in the history ([#1179](https://github.com/mskvarc/andromeda/issues/1179))
- **jsonld:** read aliases of core terms as defined ([#1176](https://github.com/mskvarc/andromeda/issues/1176), [#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **compaction:** keep JSON literal arrays whole ([#1152](https://github.com/mskvarc/andromeda/issues/1152), [#1174](https://github.com/mskvarc/andromeda/issues/1174), [#1175](https://github.com/mskvarc/andromeda/issues/1175), [#1176](https://github.com/mskvarc/andromeda/issues/1176))
- **jsonld:** read user contexts with no base IRI ([#1151](https://github.com/mskvarc/andromeda/issues/1151))
- **registration:** read geometries as entities do ([#1168](https://github.com/mskvarc/andromeda/issues/1168))
- **jsonld:** read keyword spellings as one key ([#1150](https://github.com/mskvarc/andromeda/issues/1150))
- **jsonld:** read aliased geometry and objectList ([#1150](https://github.com/mskvarc/andromeda/issues/1150))
- **subscription:** file a geoQ under the cache lock ([#1141](https://github.com/mskvarc/andromeda/issues/1141))
- **postgresql:** run the server under an init ([#1075](https://github.com/mskvarc/andromeda/issues/1075))
- **tenancy:** drop invalid provisional databases ([#1074](https://github.com/mskvarc/andromeda/issues/1074))
- **temporal:** name the setting a TooManyResults refusal is bounded by
- **tenancy:** hold a wake for every loaded tenant ([#1065](https://github.com/mskvarc/andromeda/issues/1065))
- **query:** read a hop inward only when an index answers its inner term
- **tenancy:** take the teardown slot before choosing a wake's victim ([#1051](https://github.com/mskvarc/andromeda/issues/1051))
- **jsonld:** name a context's terms in quotes ([#1052](https://github.com/mskvarc/andromeda/issues/1052))
- **notifications:** claim a commit's deliveries beside a slow attempt ([#1050](https://github.com/mskvarc/andromeda/issues/1050))
- **query:** keep lines sharing a segment in geo overlaps ([#1049](https://github.com/mskvarc/andromeda/issues/1049))
- **federation:** compare conflicting instances by modifiedAt ([#783](https://github.com/mskvarc/andromeda/issues/783))

#### ⚡ Performance

- **query:** walk small types of a named geo page ([#1188](https://github.com/mskvarc/andromeda/issues/1188))
- **query:** plan named geo counts with values ([#1187](https://github.com/mskvarc/andromeda/issues/1187))
- **query:** plan lone hop pages generically ([#1190](https://github.com/mskvarc/andromeda/issues/1190))
- **query:** read pattern hops through their index ([#1189](https://github.com/mskvarc/andromeda/issues/1189))
- **query:** probe linked entity hops by key and read them inward for lists and totals ([#191](https://github.com/mskvarc/andromeda/issues/191))
- **federation:** plan the registration lookups alike on every connection ([#335](https://github.com/mskvarc/andromeda/issues/335))
- **query:** leave out the value object arms of attributes that hold no object value ([#1186](https://github.com/mskvarc/andromeda/issues/1186))
- **query:** keep only the json literal arms of attributes that hold one ([#1185](https://github.com/mskvarc/andromeda/issues/1185))
- **query:** bind structured equality probes as json text ([#1181](https://github.com/mskvarc/andromeda/issues/1181))
- **query:** count literal-free attributes without their JSON literal readings ([#1180](https://github.com/mskvarc/andromeda/issues/1180))
- **http:** weigh held members by their cost bound ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **jsonld:** read held members on the blocking pool ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **jsonld:** read wide expanded objects in linear time ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **model:** keep holding a member off the read loops ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **model:** hold redefined members in one word ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **query:** bind the JSON literal probes as JSON text
- **jsonld:** classify each key once when screening
- **entity:** skip instance times no reader needs ([#1158](https://github.com/mskvarc/andromeda/issues/1158))
- **entity:** read compacted names checked once ([#1166](https://github.com/mskvarc/andromeda/issues/1166))
- **compaction:** hold objects as ordered vectors ([#1164](https://github.com/mskvarc/andromeda/issues/1164))
- **compaction:** write self-compacting values ([#1163](https://github.com/mskvarc/andromeda/issues/1163))
- **entity:** read stored identifiers typed ([#1165](https://github.com/mskvarc/andromeda/issues/1165))
- **model:** hash read maps with foldhash ([#1162](https://github.com/mskvarc/andromeda/issues/1162))
- **store:** hold a read's rows by place ([#1161](https://github.com/mskvarc/andromeda/issues/1161))
- **entity:** hold a lone instance without a map ([#1160](https://github.com/mskvarc/andromeda/issues/1160))
- **number:** read short numbers from their digits ([#1159](https://github.com/mskvarc/andromeda/issues/1159))
- **store:** hash a read's rows with foldhash ([#1157](https://github.com/mskvarc/andromeda/issues/1157))
- **response:** copy a fitting fragment in place ([#1156](https://github.com/mskvarc/andromeda/issues/1156))
- **logging:** filter stdout by level alone ([#1155](https://github.com/mskvarc/andromeda/issues/1155))
- **query:** lead keyed pages past a term's keys ([#1064](https://github.com/mskvarc/andromeda/issues/1064))
- **compaction:** read typed members without text ([#1099](https://github.com/mskvarc/andromeda/issues/1099))
- **representation:** collect children once ([#1105](https://github.com/mskvarc/andromeda/issues/1105))
- **query:** walk members past a term's candidates ([#1147](https://github.com/mskvarc/andromeda/issues/1147))
- **entity:** decode stored values without text ([#1106](https://github.com/mskvarc/andromeda/issues/1106))
- **temporal:** keep a static stream's exact box ([#1140](https://github.com/mskvarc/andromeda/issues/1140))
- **query:** walk a covered pick page untested ([#1096](https://github.com/mskvarc/andromeda/issues/1096))
- **compaction:** remember terms across a page ([#1095](https://github.com/mskvarc/andromeda/issues/1095))
- **store:** read a page's rows by position ([#1094](https://github.com/mskvarc/andromeda/issues/1094))
- **query:** skip rows outside the near reach ([#1136](https://github.com/mskvarc/andromeda/issues/1136))
- **query:** exclude what disjoint cannot match ([#1134](https://github.com/mskvarc/andromeda/issues/1134))
- **entity:** continue a geo page from the index ([#1133](https://github.com/mskvarc/andromeda/issues/1133))
- **query:** cover a reference with reach boxes ([#1132](https://github.com/mskvarc/andromeda/issues/1132))
- **query:** read distance order nearest first ([#1136](https://github.com/mskvarc/andromeda/issues/1136))
- **entity:** keep hoisted location out of indexes ([#1135](https://github.com/mskvarc/andromeda/issues/1135))
- **temporal:** bound bucket reads by Evolutions ([#1140](https://github.com/mskvarc/andromeda/issues/1140))
- **subscription:** reload the index off the lock ([#1144](https://github.com/mskvarc/andromeda/issues/1144))
- **federation:** preselect geo registrations ([#1145](https://github.com/mskvarc/andromeda/issues/1145))
- **subscription:** route geoQ matches by place ([#1143](https://github.com/mskvarc/andromeda/issues/1143))
- **geometry:** index a geometry's arcs once ([#1142](https://github.com/mskvarc/andromeda/issues/1142))
- **temporal:** vacuum buckets in proportion ([#1146](https://github.com/mskvarc/andromeda/issues/1146))
- **temporal:** leave unchanged buckets unlocked ([#1139](https://github.com/mskvarc/andromeda/issues/1139))
- **entity:** seed the index on its first geo query ([#1138](https://github.com/mskvarc/andromeda/issues/1138))
- **entity:** keep only envelopes in index entries ([#1137](https://github.com/mskvarc/andromeda/issues/1137))
- **query:** plan the store's geo page once ([#1081](https://github.com/mskvarc/andromeda/issues/1081))
- **query:** read index catch-up in one statement ([#1080](https://github.com/mskvarc/andromeda/issues/1080))
- **temporal:** read geo candidates from buckets ([#1079](https://github.com/mskvarc/andromeda/issues/1079))
- **query:** read a geo page's ids from the R-tree ([#1078](https://github.com/mskvarc/andromeda/issues/1078))
- **query:** walk a geo page's typed box hits ([#1077](https://github.com/mskvarc/andromeda/issues/1077))
- **query:** walk an ordered keyed page by value ([#1057](https://github.com/mskvarc/andromeda/issues/1057))
- **temporal:** probe shape masks by stream alone ([#1062](https://github.com/mskvarc/andromeda/issues/1062))
- **temporal:** read removed streams through the createdAt index ([#1060](https://github.com/mskvarc/andromeda/issues/1060))
- **storage:** ping each pool checkout once ([#974](https://github.com/mskvarc/andromeda/issues/974))
- read a context's term tables once ([#978](https://github.com/mskvarc/andromeda/issues/978))
- admit a request body in one walk ([#211](https://github.com/mskvarc/andromeda/issues/211))
- skip expiry writes when nothing is due ([#984](https://github.com/mskvarc/andromeda/issues/984))
- read no registration in tenants holding none ([#975](https://github.com/mskvarc/andromeda/issues/975))
- **tenancy:** close the pool of every wake reading no build takes ([#1051](https://github.com/mskvarc/andromeda/issues/1051))
- **tenancy:** report a tenant's background connection in its pool gauges ([#1051](https://github.com/mskvarc/andromeda/issues/1051))
- **tenancy:** count a wake overdue only once a pass passed it over ([#1051](https://github.com/mskvarc/andromeda/issues/1051))
- **tenancy:** run a tenant's background work on one connection of its own ([#1051](https://github.com/mskvarc/andromeda/issues/1051))
- **jsonld:** let a second engine handle read the durable context cache through its own store ([#1051](https://github.com/mskvarc/andromeda/issues/1051))
- **tenancy:** wake the tenants of a pass side by side ([#1051](https://github.com/mskvarc/andromeda/issues/1051))
- **entity:** seed a watermark spatial index when a geo query first needs it ([#1051](https://github.com/mskvarc/andromeda/issues/1051))
- **tenancy:** load a woken tenant over one connection ([#1051](https://github.com/mskvarc/andromeda/issues/1051))
- **subscription:** project a geo Subscription's reference once ([#179](https://github.com/mskvarc/andromeda/issues/179))
- **tenancy:** count a periodic sweep as no write ([#1051](https://github.com/mskvarc/andromeda/issues/1051))
- **tenancy:** rest the catch-up read while no tenant is behind or no slot is free ([#1051](https://github.com/mskvarc/andromeda/issues/1051))
- **tenancy:** read the catch-up candidates without scanning every database ([#1051](https://github.com/mskvarc/andromeda/issues/1051))
- **tenancy:** pace each background timer by its own obligation ([#1051](https://github.com/mskvarc/andromeda/issues/1051))
- **tenancy:** probe a dormant tenant over one connection ([#1051](https://github.com/mskvarc/andromeda/issues/1051))
- **tenancy:** check a tenant database only when its standing changed ([#1051](https://github.com/mskvarc/andromeda/issues/1051))
- drop quadratic scans and avoidable copies ([#179](https://github.com/mskvarc/andromeda/issues/179))
- **query:** share gate counts and candidate reads ([#1056](https://github.com/mskvarc/andromeda/issues/1056))
- **query:** render each value-free reading once ([#1056](https://github.com/mskvarc/andromeda/issues/1056))
- **query:** bind each distinct value once ([#1056](https://github.com/mskvarc/andromeda/issues/1056))
- **query:** count each leading read once ([#1063](https://github.com/mskvarc/andromeda/issues/1063))
- **storage:** skip planning round trips ([#1055](https://github.com/mskvarc/andromeda/issues/1055))
- **temporal:** probe stream shapes by index ([#973](https://github.com/mskvarc/andromeda/issues/973))
- **query:** page several types stream by stream ([#1058](https://github.com/mskvarc/andromeda/issues/1058))
- **query:** read type totals from the census ([#166](https://github.com/mskvarc/andromeda/issues/166))
- **query:** plan a keyed page once per connection when its reads allow ([#1053](https://github.com/mskvarc/andromeda/issues/1053))
- **query:** count keyed entries before walking ([#1048](https://github.com/mskvarc/andromeda/issues/1048))

<details>
<summary>Internal changes (70)</summary>

#### 🔧 Refactor

- **postgresql:** tidy the v1.1.1 migrations
- **suite:** read every inline context through one helper
- **http:** import the reader a held-member test decodes with
- **suite:** read under a context through one helper ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **postgresql:** type the grain of a listed re-key row
- **postgresql:** bind json text through one helper
- **jsonld:** tidy the core term alias leftovers ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **query:** widen page bounds without unwrap_or ([#87](https://github.com/mskvarc/andromeda/issues/87))
- **temporal:** build temporal query parameters through a builder ([#48](https://github.com/mskvarc/andromeda/issues/48))
- **http:** resolve every binding's tenant state through one trait ([#41](https://github.com/mskvarc/andromeda/issues/41))
- import test modules from the crate root ([#46](https://github.com/mskvarc/andromeda/issues/46))
- **vocabulary:** name the core context URL by its one constant ([#47](https://github.com/mskvarc/andromeda/issues/47))
- **jsonld:** gate the context stand-ins behind test-support ([#43](https://github.com/mskvarc/andromeda/issues/43))
- **lexicon:** ask TimeProp whether a name is a system attribute ([#35](https://github.com/mskvarc/andromeda/issues/35))
- **http:** name the drain deadline's key in its error ([#32](https://github.com/mskvarc/andromeda/issues/32))

#### 📚 Documentation

- **config:** say held-member bodies weigh their reading against the blocking threshold ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **postgresql:** state what listing the rows to re-key costs
- **http:** show the response context source in renderer examples ([#31](https://github.com/mskvarc/andromeda/issues/31))

#### 📦 Dependencies

- pin squawk 2.75.0
- bump mosquitto and pgbouncer images
- bump timescaledb to 2.32.2
- bump sccache and cargo-auditable
- refresh rust and distroless digests
- build the images from rust 1.100.1
- bump rust-toolchain

#### 👷 CI

- bump cargo-deny and shellcheck
- bump the github-actions-minor group across 2 directories with 2 updates

#### 🧪 Tests

- **postgresql:** rehearse upgrades from v1.1.0
- send non-ascii header bytes through from_bytes ([#1198](https://github.com/mskvarc/andromeda/issues/1198))
- **postgresql:** avoid the grep -q pipefail race
- **suite:** count 9672 past its page so it reaches the literal guard ([#1180](https://github.com/mskvarc/andromeda/issues/1180))
- **jsonld:** pin the cost of reading wide objects
- **suite:** delete the entity map an expiry update test creates ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **jsonld:** compare previous and linked members in the alias differential ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **suite:** read a geometry string in the entity representations alone
- **suite:** read a deleted attribute's null as its normalized value
- **suite:** refuse an `@index` keyword beside a geometry type
- **suite:** write a concise location holding `@none` as text
- **suite:** give a source alias of values its list container ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **suite:** drop the stored-form note from a write test
- **suite:** read a sub-attribute literal through its equality keys
- **postgresql:** re-key a literal under a value type
- **suite:** pin redefined members through typed requests ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **suite:** expect the core prefix and defaults in alias reads ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **jsonld:** compare core term aliases at every entry point ([#1177](https://github.com/mskvarc/andromeda/issues/1177))
- **query:** read JSON literals in sub-attributes, under a valueType and on the keyed path
- **suite:** read a typeless json array as a JsonProperty ([#1154](https://github.com/mskvarc/andromeda/issues/1154))
- **suite:** pin the json shapes a JsonProperty admits ([#1153](https://github.com/mskvarc/andromeda/issues/1153))
- **suite:** read a protected type context back as written ([#1174](https://github.com/mskvarc/andromeda/issues/1174))
- **suite:** pin JSON literals under set terms ([#1178](https://github.com/mskvarc/andromeda/issues/1178))
- **suite:** delay the backlog broker's server while overdue wakes are read
- **query:** group the pick case's private tenant ([#1096](https://github.com/mskvarc/andromeda/issues/1096))
- **model:** pin entity read and write allocations ([#1098](https://github.com/mskvarc/andromeda/issues/1098))
- **query:** start geo cursor walks with a cursor ([#1076](https://github.com/mskvarc/andromeda/issues/1076))
- **tenancy:** read a loaded tenant's hold between renewals
- lay out delivery snapshots as formatted now
- **temporal:** pin the unbounded delete-by-query to the createdAt index ([#1061](https://github.com/mskvarc/andromeda/issues/1061))
- **suite:** read each request kind after the tenant's idle sessions ended ([#1067](https://github.com/mskvarc/andromeda/issues/1067))
- **suite:** count each tenant's background connection in p_scl_bkd_0002
- **suite:** read a type-only copy source in a private tenant
- **suite:** read whole-tenant listings in private tenants
- **upgrade:** read the receiver obligation by itself ([#1051](https://github.com/mskvarc/andromeda/issues/1051))
- **etsi:** hold a retrieval stub's token match to its own source
- **temporal:** pin a Scope replaced inside the window exactly once ([#51](https://github.com/mskvarc/andromeda/issues/51))
- pin a stored-state compaction failure on a read as internal ([#61](https://github.com/mskvarc/andromeda/issues/61))
- **federation:** check the problem body of a relayed 501 ([#292](https://github.com/mskvarc/andromeda/issues/292))

#### 🧹 Chores

- update dependencies
- **postgresql:** log the progress of the sub-attribute re-key
- replace yanked pin-project-lite
- update dependencies

</details>

## [1.1.0](https://github.com/mskvarc/andromeda/compare/v1.0.0...v1.1.0) - 2026-11-27

### Highlights

**Queries and Subscriptions give the same answer.** Every operation that takes a query, from Query Entities and temporal queries to Delete by query, Entity Maps, Snapshots, Subscriptions and registration discovery, now reads `q`, `scopeQ`, `geoQ`, `csf` and the language filter through one engine, in the database and in memory alike. Dozens of places where 1.0.0 read the same query two ways now follow ETSI GS CIM 009 v1.9.1, among them trailing paths into structured values and GeoJSON members, URI spellings, year-zero instants, `near` across the antimeridian and the instances a temporal query selects through. A cursor walk is one walk however its query is spelled, and a paged query sent by POST now carries its page links. [One filter, one meaning](https://andromeda.skvarc.com/blog/one-filter-one-meaning/) tells how every filter got one meaning and which tests keep it.

**Distributed operation follows the specification much more closely.** A request forwarded to a Context Source carries the client's whole query, with its `datasetId`, its language filter and the join a `q` over Linked Entities needs, and reaches only the sources registered for what it asks. A query split across sources applies `attrs`, `pick` and `omit` to the merged Entity. A Subscription's copies at Context Sources are recorded before they are sent, placed again when a placement was cut off, narrowed to what each registration covers and kept in step as registrations change, and a notification relayed from a source carries only what its registration covers. A follow-up under an Entity Map is held to every input of the request that created the map, and a forwarding loop is recognised whatever comments its `Via` header holds.

**Snapshots capture what the specification describes.** A capture split across Context Sources applies `q`, `geoQ` and `scopeQ` to the merged Entities, a query that fails keeps nothing it staged, and the execution details name the Context Sources that failed and report each failure as the API would. Temporal captures stay within the federated query limits and refuse an answer a source cut short.

**Notification delivery rides out outages.** A notification whose endpoint can't be reached, or answers that it is overloaded or unavailable, is retried for about an hour by default, and one that meets any other server error for a little over a minute. A `Retry-After` the endpoint sends is honoured. Throttling always sends the newest change, and a Subscription held by a failing endpoint resumes with the earliest change it owes. Leases and retries run on the database's clock, a Subscription's MQTT server going down no longer holds the broker not ready, and a `receiverInfo` entry can no longer set a header the broker writes itself.

**Large tenants answer faster.** A `q` whose conjuncts an index can answer is now keyed by the rarest of them, so on a tenant of 100,000 Entities two measured queries went from 41 ms to 3.4 ms and from 219 ms to 2.5 ms. A periodic notification reads only the Entities it selects, 2 statements per tick instead of 401 in the case measured, and matching a change against 10,000 Subscriptions takes a third of the time it did. Geo-queries no longer wait for the spatial index, which is seeded beside a tenant's first requests and rebuilt partition by partition while writes carry on. A new tenant's database is copied from a migrated template in about 50 ms of server time, where migrating an empty one took about 300 ms.

**The API holds to the specification at its edges.** An Entity past its `expiresAt` is no longer served while it waits for the expiry sweep. A `@context` that isn't valid JSON-LD is refused rather than cached, and a reloaded or deleted `@context` takes effect at once. Data-integrity seals are checked when they are written and stored typed, and refusals describe what is wrong in the API's own terms.

**The image tells you what it contains.** It carries its own dependency tree and the licences of the crates it ships, and each release attests SPDX and CycloneDX SBOMs and an OpenVEX document to every platform image and attaches them to the GitHub release. Readiness now pings the database over a connection of its own, logs are plain text when standard output isn't a terminal, every background task runs under supervision, and two tenant names can no longer map to one database.

### Upgrade notes

The [upgrade guide](https://andromeda.skvarc.com/docs/operations/upgrades/) has the steps and names every setting mentioned here.

- **Back up every database, then upgrade the broker before TimescaleDB.** A bug in 1.0.0 makes the first request to each tenant fail with `500` after any TimescaleDB upgrade, whether through a newer PostgreSQL image or on a server of your own. Release 1.1.0 fixes it and runs on the image 1.0.0 shipped with, so move the broker first.
- **Health probes moved.** `/ngsi-ld/v1/health`, `/ngsi-ld/v1/ready` and `/ngsi-ld/v1/live` are gone. Probe `/readyz` and `/livez` on the management plane instead. The image's own health check needs no change.
- **Andromeda's own endpoints moved to `/ngsi-ld/andromeda/v1`.** This covers the version, tenant management and the receiver brokers notify each other at, so clients of tenant management and anything reading the version change their paths.
- **Federations see a burst of Subscription updates.** The first time each tenant opens, the broker moves every Subscription it placed at a Context Source to the new receiver path, updating or placing again each one in the background.
- **Extension tokens carry a revision.** Every extension is now experimental and advertises its token with a revision, such as `cursorPagination/0.1`. A 1.0.0 broker and a 1.1.0 broker don't recognise each other's extensions, so upgrade every broker of a federation together, and update any client that looks for a token. The broker logs a warning at startup for each extension that is on, and while HTTP/3 is on.
- **Some stored data is removed or rewritten.** Every Entity Map is removed, and a request naming one is answered as for an expired map. Cursors issued before the upgrade are refused, so a client starts its walk again. Top-level `ngsildproof` attributes, and seals no write would accept, are removed. A stored scope query holding the bare `/#` beside other Scopes is rewritten to the expression it meant.
- **Tenants that stored an `ngsildproof` take longer to open once.** The upgrade reads their whole current state and history, the columnstore and every Snapshot included, before they serve. Other tenants aren't affected.
- **Subscriptions may be notified differently.** They now select what Query Entities selects, so some are notified where they weren't and others no longer are. An entity Subscription's `csf` chooses the Context Sources it reaches and no longer filters what it notifies.
- **Prefixed names and IRIs in queries.** In `q`, `csf` and `orderBy`, a prefixed name or an IRI is written as it is or as a JSON string, as in `ex:temperature>20` or `"ex:temperature">20`. At the start of a hop's braces an unquoted colon ends the hop's type list, so `sensor{ex:humidity}` reads `ex` as an entity type, where 1.0.0 read a prefixed attribute, and a prefixed attribute there is written `sensor{"ex:humidity"}`. An IRI holding a dot is always written as a JSON string. The upgrade quotes such names in every stored Subscription `q` and `csf` and in the queries Snapshots were captured by, so each keeps the meaning 1.0.0 gave it.
- **Some requests are now refused.** A `@context` that isn't valid JSON-LD, the NGSI-LD Null as an Entity type, `location`, `observationSpace` or `operationSpace` as anything but a GeoProperty, and `id`, `type` or `scope` in `notification.attributes` are refused with `400`. So is a write whose attribute names, `valueType`, `objectType` or `vocab` the `@context` expands to no IRI, and Entities 1.0.0 stored with such a value still read back as written. The changes below list the rest.
- **A Snapshot that can't take a migration keeps its tenant from opening.** Every Snapshot now takes each migration together with the live data, and the error names the Snapshot that failed. Snapshots are no longer quarantined.
- **Some settings changed.** A notification whose endpoint can't be reached, or answers `429`, `502`, `503` or `504`, is retried for about an hour by default rather than five times. Any other server error gets the new `notifications.delivery.max_server_error_attempts`, 5 by default, so a configuration that raised `notifications.delivery.max_attempts` raises it too. With file logging on and no directory set, a Linux service outside a user session, a container among them, writes its log files to `/var/log/andromeda`. A retry delay above a day, a tenant database prefix longer than 44 bytes and a federation source alias outside the HTTP token characters now stop the broker from starting. A request body limit raised above 256 MiB needs the new storage quota for posted queries raised with it.
- **A template database appears on the PostgreSQL server.** The broker copies it for every new tenant and builds it again whenever it is missing, and `pg_dumpall` leaves it out.
- **PostgreSQL 18.7 is optional.** If you move to the image that ships it, read its [release notes](https://www.postgresql.org/docs/18/release-18-7.html), which ask you to reindex indexes that bugs it fixes may have corrupted. Andromeda's GIN indexes fall under two of them, and so do the TOAST indexes of history chunks, which automatic maintenance rebuilds with `REINDEX TABLE CONCURRENTLY`. A query that fails with `missing chunk number` is fixed by a `REINDEX` of the table it names. If you take incremental backups, take a new full backup after the move. The newer image also runs no TimescaleDB background workers, which the broker doesn't need.

### Changes

#### 🚀 Features

- attach the spdx sboms as release assets
- **extensions:** mark every extension experimental
- honour retry-after on durable http notification delivery
- list the image's crates and attest vex
- type ngsildproof seals and their data integrity proof ([#65](https://github.com/mskvarc/andromeda/issues/65))

#### 🐛 Bug Fixes

- **query:** read unquoted names outside a hop ([#1045](https://github.com/mskvarc/andromeda/issues/1045))
- **query:** quote names after a bare last type
- **query:** split orderBy outside quoted names ([#1034](https://github.com/mskvarc/andromeda/issues/1034), [#1035](https://github.com/mskvarc/andromeda/issues/1035), [#1037](https://github.com/mskvarc/andromeda/issues/1037))
- **notification:** probe the earliest held change ([#1040](https://github.com/mskvarc/andromeda/issues/1040))
- **entities:** hold written names to clause 4.6.2 ([#1036](https://github.com/mskvarc/andromeda/issues/1036), [#1038](https://github.com/mskvarc/andromeda/issues/1038), [#1039](https://github.com/mskvarc/andromeda/issues/1039))
- **notification:** order deliveries by change ([#1040](https://github.com/mskvarc/andromeda/issues/1040))
- **tenancy:** register chunk-skipping columns once ([#1041](https://github.com/mskvarc/andromeda/issues/1041))
- **query:** quote names outside the q grammar ([#1034](https://github.com/mskvarc/andromeda/issues/1034), [#1035](https://github.com/mskvarc/andromeda/issues/1035), [#1037](https://github.com/mskvarc/andromeda/issues/1037))
- **temporal:** narrow split instances before lastn ([#916](https://github.com/mskvarc/andromeda/issues/916))
- **health:** answer the health command over a local socket in every management mode
- **registration:** rewrite only the string instants of stored time intervals ([#953](https://github.com/mskvarc/andromeda/issues/953))
- **registration:** return discovered registrations as stored under lang ([#1027](https://github.com/mskvarc/andromeda/issues/1027))
- **registration:** refuse lang on registration retrieval ([#1026](https://github.com/mskvarc/andromeda/issues/1026))
- **snapshot:** rewrite the bare /# beside other scopes in stored snapshot queries ([#872](https://github.com/mskvarc/andromeda/issues/872))
- **registration:** stop projecting registrations by pick and omit ([#1025](https://github.com/mskvarc/andromeda/issues/1025))
- **registration:** refuse attrs beside pick or omit in discovery ([#873](https://github.com/mskvarc/andromeda/issues/873))
- **query:** read a bare pattern to the end of its query term ([#1024](https://github.com/mskvarc/andromeda/issues/1024))
- **query:** accept the bare /# only as the whole scope query ([#872](https://github.com/mskvarc/andromeda/issues/872))
- drop a throttled delivery only for a newer one
- retry server errors briefly and defer a withheld retry
- ship the licences of the broker's crates in the image
- ship the notice in the broker image
- attest an sbom of each platform image
- retry failing notifications for about an hour
- refuse id, type and scope in notification.attributes ([#844](https://github.com/mskvarc/andromeda/issues/844))
- refuse a downloaded `@context` that is not valid json-ld before caching it ([#1012](https://github.com/mskvarc/andromeda/issues/1012))
- refuse a reload whose download is not valid json-ld ([#1008](https://github.com/mskvarc/andromeda/issues/1008))
- refuse a `@context` that is not valid json-ld ([#968](https://github.com/mskvarc/andromeda/issues/968))
- apply attrs, pick and omit to the merged entity of a split query ([#1015](https://github.com/mskvarc/andromeda/issues/1015))
- filter split snapshot temporal queries after merging ([#1014](https://github.com/mskvarc/andromeda/issues/1014))
- filter split Snapshot queries after merging ([#842](https://github.com/mskvarc/andromeda/issues/842))
- **snapshot:** prepare what a pass claimed ([#999](https://github.com/mskvarc/andromeda/issues/999))
- word refusal details in api terms ([#971](https://github.com/mskvarc/andromeda/issues/971))
- **registration:** refuse non-http endpoints ([#970](https://github.com/mskvarc/andromeda/issues/970))
- **subscription:** redirect copies to new receiver ([#1000](https://github.com/mskvarc/andromeda/issues/1000))
- measure modules whose name ends in build in the architecture gates ([#989](https://github.com/mskvarc/andromeda/issues/989))
- log plain text on stdout when it is not a terminal ([#990](https://github.com/mskvarc/andromeda/issues/990))
- leave jemalloc background threads off on apple targets ([#991](https://github.com/mskvarc/andromeda/issues/991))
- spell a forwarded subscription filter in the context of its copy and keep unreadable stored members ([#1001](https://github.com/mskvarc/andromeda/issues/1001))
- forward a subscription q with the member spelling the client wrote ([#1001](https://github.com/mskvarc/andromeda/issues/1001))
- compact the geoproperty of a retrieved subscription ([#1001](https://github.com/mskvarc/andromeda/issues/1001))
- compact each type of a retrieved subscription type selection ([#1001](https://github.com/mskvarc/andromeda/issues/1001))
- refuse drift before extension work and keep long updates alive
- update tenant extensions behind a pooler and for non-owner roles
- **postgresql:** keep the server at 18.6 under timescaledb 2.32.0
- **postgresql:** keep the server at the base image's version
- **postgresql:** connect the health check as the superuser to the initial database ([#988](https://github.com/mskvarc/andromeda/issues/988))
- read near alike in a query and a subscription across the antimeridian and between antipodal corners ([#967](https://github.com/mskvarc/andromeda/issues/967))
- enter a q trailing path only through a property holding one value ([#965](https://github.com/mskvarc/andromeda/issues/965))
- hold a request under an entity map to every input of the one that created it ([#856](https://github.com/mskvarc/andromeda/issues/856))
- forward the client's lang with a query and a retrieval ([#911](https://github.com/mskvarc/andromeda/issues/911))
- place a periodic subscription copy without watched attributes and relay only what the registration covers ([#963](https://github.com/mskvarc/andromeda/issues/963))
- forward the join a q over linked entity attributes is read under ([#962](https://github.com/mskvarc/andromeda/issues/962))
- link no map of a registration read once per block under an entity map ([#961](https://github.com/mskvarc/andromeda/issues/961))
- refuse a posted lang that is no language filter without calling it a query parameter ([#956](https://github.com/mskvarc/andromeda/issues/956))
- delete the entities and watched attributes a registration stops narrowing in a subscription copy ([#959](https://github.com/mskvarc/andromeda/issues/959))
- forward the linked entity retrieval with an entity map creation ([#958](https://github.com/mskvarc/andromeda/issues/958))
- forward an entity map creation with only what each registration covers ([#958](https://github.com/mskvarc/andromeda/issues/958))
- forward every client filter through the batch query binding and read lang as the whole filter ([#957](https://github.com/mskvarc/andromeda/issues/957), [#956](https://github.com/mskvarc/andromeda/issues/956), [#960](https://github.com/mskvarc/andromeda/issues/960))
- match a subscription's dataset ids against context source registrations ([#955](https://github.com/mskvarc/andromeda/issues/955))
- ask a context source only for the datasets its registration lists ([#954](https://github.com/mskvarc/andromeda/issues/954))
- read the bbox and the foreign members of a geoproperty in a q trailing path ([#951](https://github.com/mskvarc/andromeda/issues/951))
- forward a request with a dataset id only to the sources registered ([#950](https://github.com/mskvarc/andromeda/issues/950))
- compare a registration time interval's instants as date times in a csf ([#953](https://github.com/mskvarc/andromeda/issues/953))
- read a declared time value wherever it sits in a registration property ([#948](https://github.com/mskvarc/andromeda/issues/948))
- choose the context sources of an entity subscription by its csf ([#949](https://github.com/mskvarc/andromeda/issues/949), [#843](https://github.com/mskvarc/andromeda/issues/843))
- read the iso 8601 year 0000 ([#946](https://github.com/mskvarc/andromeda/issues/946))
- read a declared time value of a registration property correctly ([#945](https://github.com/mskvarc/andromeda/issues/945))
- read a compound member as a property's value ([#944](https://github.com/mskvarc/andromeda/issues/944), [#947](https://github.com/mskvarc/andromeda/issues/947))
- keep a csf as written and read a registration instant only in the datetime form ([#936](https://github.com/mskvarc/andromeda/issues/936))
- give a deletion of any family no target and read a csf instance member by its core term ([#935](https://github.com/mskvarc/andromeda/issues/935), [#941](https://github.com/mskvarc/andromeda/issues/941), [#943](https://github.com/mskvarc/andromeda/issues/943), [#936](https://github.com/mskvarc/andromeda/issues/936))
- give an instance holding no value no target and bar a node's own members as csf sub-properties ([#942](https://github.com/mskvarc/andromeda/issues/942), [#935](https://github.com/mskvarc/andromeda/issues/935), [#936](https://github.com/mskvarc/andromeda/issues/936), [#941](https://github.com/mskvarc/andromeda/issues/941), [#943](https://github.com/mskvarc/andromeda/issues/943))
- compare coordinates as the store writes them and read registration nodes alike ([#935](https://github.com/mskvarc/andromeda/issues/935), [#936](https://github.com/mskvarc/andromeda/issues/936), [#941](https://github.com/mskvarc/andromeda/issues/941), [#942](https://github.com/mskvarc/andromeda/issues/942))
- read context source properties, arrays and split settlements alike in every execution ([#937](https://github.com/mskvarc/andromeda/issues/937), [#938](https://github.com/mskvarc/andromeda/issues/938), [#939](https://github.com/mskvarc/andromeda/issues/939), [#940](https://github.com/mskvarc/andromeda/issues/940), [#935](https://github.com/mskvarc/andromeda/issues/935), [#936](https://github.com/mskvarc/andromeda/issues/936), [#941](https://github.com/mskvarc/andromeda/issues/941), [#942](https://github.com/mskvarc/andromeda/issues/942), [#943](https://github.com/mskvarc/andromeda/issues/943))
- keep a temporal instance only when q and the geo-query hold with its attribute reduced to it ([#916](https://github.com/mskvarc/andromeda/issues/916), [#881](https://github.com/mskvarc/andromeda/issues/881))
- read a temporal q and geo-query only over the instances inside the window ([#915](https://github.com/mskvarc/andromeda/issues/915))
- order language maps, declared numbers and booleans and non-finite numbers by their target kind ([#919](https://github.com/mskvarc/andromeda/issues/919), [#932](https://github.com/mskvarc/andromeda/issues/932))
- read a geoproperty's geojson members in q as the store writes them ([#924](https://github.com/mskvarc/andromeda/issues/924))
- compare a uri q operand in its normal form with a relationship object and as written elsewhere ([#918](https://github.com/mskvarc/andromeda/issues/918))
- select entities by attrs, pick and omit only through standing instances ([#931](https://github.com/mskvarc/andromeda/issues/931))
- read a context source property's sub-properties by the names its registrant wrote ([#913](https://github.com/mskvarc/andromeda/issues/913))
- match a q pattern against the string field only for a string value ([#912](https://github.com/mskvarc/andromeda/issues/912))
- read a csf existence term over its whole path and a sub-property beside its property's value ([#913](https://github.com/mskvarc/andromeda/issues/913))
- end no q path on an instance member followed by a trailing group, in sql too ([#930](https://github.com/mskvarc/andromeda/issues/930))
- read one type before a colon at the head of a q hop as a type guard ([#923](https://github.com/mskvarc/andromeda/issues/923))
- admit a comma before the fraction of a datetime or time q operand ([#922](https://github.com/mskvarc/andromeda/issues/922))
- read a relationship as unequal to every range in a subscription too ([#914](https://github.com/mskvarc/andromeda/issues/914))
- read a q segment naming a value member as a sub-attribute in a subscription too ([#929](https://github.com/mskvarc/andromeda/issues/929))
- drop entity csf filtering, refuse an empty selector id, run the q corpus on the host ([#926](https://github.com/mskvarc/andromeda/issues/926), [#927](https://github.com/mskvarc/andromeda/issues/927), [#911](https://github.com/mskvarc/andromeda/issues/911), [#843](https://github.com/mskvarc/andromeda/issues/843))
- take an id array in a subscription entity selector ([#917](https://github.com/mskvarc/andromeda/issues/917))
- read every instance member a q path ends on alike in a query and a subscription ([#847](https://github.com/mskvarc/andromeda/issues/847))
- refuse the ngsild-snapshot header on every route outside the core, temporal and subscription apis ([#849](https://github.com/mskvarc/andromeda/issues/849))
- ping the database for readiness over a connection of its own ([#846](https://github.com/mskvarc/andromeda/issues/846))
- escape control characters when writing a q string back out ([#848](https://github.com/mskvarc/andromeda/issues/848))
- name a tenant's database from a sha-256 digest of its name ([#851](https://github.com/mskvarc/andromeda/issues/851))
- refuse a receiverinfo key naming a header the broker writes itself ([#850](https://github.com/mskvarc/andromeda/issues/850))
- keep the broker ready while a subscription's mqtt server is down ([#907](https://github.com/mskvarc/andromeda/issues/907))
- narrow a subscription copy's entity selectors to the registration it is placed through ([#845](https://github.com/mskvarc/andromeda/issues/845))
- admit the link context of delete entity, delete attribute and purge entities before deleting ([#841](https://github.com/mskvarc/andromeda/issues/841))
- stop serving an entity past its expiresat before the expiry sweep deletes it ([#839](https://github.com/mskvarc/andromeda/issues/839))
- read a via hop whose comment holds commas, nesting or non-ascii octets, and drop an unreadable hop alone ([#840](https://github.com/mskvarc/andromeda/issues/840))
- refuse the ngsi-ld null as an entity type in a whole-payload write ([#838](https://github.com/mskvarc/andromeda/issues/838))
- ignore a deletedat a client writes on an attribute instance ([#836](https://github.com/mskvarc/andromeda/issues/836))
- refuse location, observationspace and operationspace as anything but a geo property ([#835](https://github.com/mskvarc/andromeda/issues/835))
- take top-level seals out of a branch before converting the seals left ([#65](https://github.com/mskvarc/andromeda/issues/65))
- take top-level seals out of a branch before converting the seals left ([#65](https://github.com/mskvarc/andromeda/issues/65))
- read the seal conversion's patterns alike whatever standard_conforming_strings is ([#65](https://github.com/mskvarc/andromeda/issues/65))
- drop the seal conversion functions once every branch is converted ([#65](https://github.com/mskvarc/andromeda/issues/65))
- convert stored seals as the broker would, rewriting only rows that hold one ([#65](https://github.com/mskvarc/andromeda/issues/65))
- keep a subscription copy claimed when the source's answer leaves the copy unknown ([#628](https://github.com/mskvarc/andromeda/issues/628))
- bring every snapshot of a tenant through each migration with its live schema ([#65](https://github.com/mskvarc/andromeda/issues/65))
- drop a seal whose sealed types hold a non-reference instead of failing the upgrade ([#65](https://github.com/mskvarc/andromeda/issues/65))
- refuse a registration alias that is no http token ([#830](https://github.com/mskvarc/andromeda/issues/830))
- refuse a source alias that is no http token ([#585](https://github.com/mskvarc/andromeda/issues/585))
- time queue leases and retries on the database clock ([#829](https://github.com/mskvarc/andromeda/issues/829))
- reuse compiled queries and expanded terms only while their `@context` documents are unchanged ([#812](https://github.com/mskvarc/andromeda/issues/812))
- state the three-ordinate position bound as the broker's own, not rfc 7946's ([#75](https://github.com/mskvarc/andromeda/issues/75))
- run the tenant janitor and the context hit flush under task supervision ([#45](https://github.com/mskvarc/andromeda/issues/45))
- stage the close when the server refuses a request head itself ([#124](https://github.com/mskvarc/andromeda/issues/124))
- point the pages of a posted query at the query the broker holds ([#631](https://github.com/mskvarc/andromeda/issues/631))
- time durable deliveries, retries and probes on the database clock ([#531](https://github.com/mskvarc/andromeda/issues/531))
- digest an entity map's type selection alike through either query binding ([#632](https://github.com/mskvarc/andromeda/issues/632))
- read count as its own parameter on the subscription and registration listings ([#630](https://github.com/mskvarc/andromeda/issues/630))
- settle a snapshot partial when one of its queries yields no result ([#644](https://github.com/mskvarc/andromeda/issues/644))
- capture snapshot temporal queries whose lastn pages backwards ([#643](https://github.com/mskvarc/andromeda/issues/643))
- record failed context sources beside a snapshot query's result ([#642](https://github.com/mskvarc/andromeda/issues/642))
- keep nothing of a snapshot query that fails after staging part of its result ([#641](https://github.com/mskvarc/andromeda/issues/641))
- refuse snapshot temporal captures a source cut short at no range ([#640](https://github.com/mskvarc/andromeda/issues/640))
- bound snapshot temporal captures by the federated query limits ([#639](https://github.com/mskvarc/andromeda/issues/639))
- classify failed snapshot queries as the api does ([#638](https://github.com/mskvarc/andromeda/issues/638))
- bound the merged snapshot capture by the federated entity limit ([#93](https://github.com/mskvarc/andromeda/issues/93))
- settle subscription copies by the source's answer and place abandoned ones again ([#628](https://github.com/mskvarc/andromeda/issues/628))
- record a subscription copy before sending it to the source ([#627](https://github.com/mskvarc/andromeda/issues/627))

#### ⚡ Performance

- **notification:** read held successor by index ([#1040](https://github.com/mskvarc/andromeda/issues/1040))
- **subscription:** route a type expression by its alternatives ([#898](https://github.com/mskvarc/andromeda/issues/898))
- build spatial index partitions beside the ones in use during a rebuild ([#997](https://github.com/mskvarc/andromeda/issues/997))
- hold a spatial index back-index record of one placement inline ([#387](https://github.com/mskvarc/andromeda/issues/387))
- pack spatial index entries into shared r-tree leaves ([#386](https://github.com/mskvarc/andromeda/issues/386))
- hold a point in the spatial index as its two coordinates ([#386](https://github.com/mskvarc/andromeda/issues/386))
- hold spatial index entity ids as their spelling ([#385](https://github.com/mskvarc/andromeda/issues/385))
- plan the bounded spatial catch-up read with its horizon ([#994](https://github.com/mskvarc/andromeda/issues/994), [#992](https://github.com/mskvarc/andromeda/issues/992))
- stream a spatial index rebuild's read into its partitions ([#388](https://github.com/mskvarc/andromeda/issues/388))
- run the bounded spatial catch-up read without parallel workers ([#994](https://github.com/mskvarc/andromeda/issues/994))
- seed a tenant's spatial index beside its first requests ([#993](https://github.com/mskvarc/andromeda/issues/993))
- take spatial index writes in off the geo query path ([#992](https://github.com/mskvarc/andromeda/issues/992))
- **postgresql:** turn timescaledb background workers off by default
- create tenant databases as copies of a migrated template
- probe a walked entity's values through its own rows by key ([#981](https://github.com/mskvarc/andromeda/issues/981))
- read a gated page's scopeq matches and census-bounded attrs carriers ([#983](https://github.com/mskvarc/andromeda/issues/983))
- test a walk's filters after its limit and count only named entities in the spatial index ([#983](https://github.com/mskvarc/andromeda/issues/983))
- read a geo-query's matches first on the keyed page and probe it per candidate ([#983](https://github.com/mskvarc/andromeda/issues/983))
- test a walk's filters on each entity it visits so a walk beside attrs keeps the identifier order ([#983](https://github.com/mskvarc/andromeda/issues/983))
- stop the in-memory spatial index at the candidates a narrowing can name ([#983](https://github.com/mskvarc/andromeda/issues/983))
- cut a geo-query's page by a short walk, a bounded spatial read and a full walk ([#983](https://github.com/mskvarc/andromeda/issues/983))
- join the search row of each walked entity so a gated walk keeps the identifier order ([#983](https://github.com/mskvarc/andromeda/issues/983))
- probe each walked entity on its own and read keyed candidates to one bound ([#981](https://github.com/mskvarc/andromeda/issues/981))
- read each keyed conjunct in turn and walk the selection in page order ([#981](https://github.com/mskvarc/andromeda/issues/981))
- key an own-value scalar equality and a number ordering in q ([#981](https://github.com/mskvarc/andromeda/issues/981))
- count a range from 20 000 candidates and read scope paths through their partial index ([#952](https://github.com/mskvarc/andromeda/issues/952), [#884](https://github.com/mskvarc/andromeda/issues/884))
- read a periodic notification's candidates through the query engine ([#933](https://github.com/mskvarc/andromeda/issues/933))
- render sql q from the normal form and key a conjunction by its census-bounded conjunct ([#911](https://github.com/mskvarc/andromeda/issues/911), [#884](https://github.com/mskvarc/andromeda/issues/884))
- prepare in-memory q filters by cost with a shared term memo and one geo relation reading ([#911](https://github.com/mskvarc/andromeda/issues/911))
- add the history tombstone check again without reading history ([#65](https://github.com/mskvarc/andromeda/issues/65))
- try an unretrievable `@context` once per batch ([#208](https://github.com/mskvarc/andromeda/issues/208))
- read only the registrations a batch write can reach ([#204](https://github.com/mskvarc/andromeda/issues/204))
- commit each change clock advance in the round trip that takes the clock ([#571](https://github.com/mskvarc/andromeda/issues/571))
- bound the pool connections writes queued on the change clock hold ([#629](https://github.com/mskvarc/andromeda/issues/629))

This list leaves out 181 internal changes. The [commit history](https://github.com/mskvarc/andromeda/compare/v1.0.0...v1.1.0) has them.

## [1.0.0](https://github.com/mskvarc/andromeda/releases/tag/v1.0.0) - 2026-11-09

Initial release.

<!-- generated by git-cliff -->
