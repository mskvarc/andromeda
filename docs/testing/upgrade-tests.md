# Upgrade tests

`tools/andromeda-upgrade-tests` rehearses the upgrade of a tenant database that holds the data an earlier release stored. Each test creates a database of its own on a PostgreSQL server, builds it at the schema the earlier release sealed, writes the rows that release stored, applies the migrations this build embeds, and reads the result back.

The tests run the broker's own migration sets, so a rehearsal applies the migrations a deployed tenant applies, in the order it applies them. A rehearsal starts from the schema a sealed release left, v1.0.0 or v1.1.0. `public` is built by the tenant migrator run up to the last version that release sealed, recorded in the tenant ledger. A Snapshot's branch schema is built by the branch migrator run up to the same version inside the schema, with the schema first on the search path and recorded in the schema's own ledger, beside the Snapshot's control record and preparation row as that release wrote them. A group that rehearses what v1.1.0 converted starts from v1.0.0. Each test of a migration no sealed release holds runs once from each release, as `from_v1_0_0` and `from_v1_1_0`, since a tenant of either upgrades through it. The upgrade is `migrate_tenant_db`, the call the broker makes when it opens a tenant whose schema is behind, or, for the platform database, which is also the default tenant's, `migrate_platform_db`, the call the broker makes when it starts. The rows are written with sea-query statements, and a composite column of the old shape is filled from a JSON document with `jsonb_populate_record`, because no type of the broker binds that shape. A test writes the rows of a Snapshot branch through a pool whose connections put that branch's schema first on the search path, so the same statements write the live branch and every Snapshot branch.

The tests never reach a broker over the network, and they don't need one. They need a PostgreSQL server with the `PostGIS`, `TimescaleDB` and `ltree` extensions and a login that may create databases and extensions.

## What is covered

The crate's one test target, `upgrade`, has seventeen groups of tests.

`seal` covers the conversion of data-integrity seals (see [Data-integrity seals](../data-integrity-seals.md)), which migrations 0032, 0033 and 0034 perform.

- A complete seal in current state becomes a typed seal of value kind 12, with its two seals in fields of their own and its proof typed. The broker's own decoder reads it back with every member as written.
- A seal naming a type no Entity carries adds it to the type dictionary, and a type named twice is sealed once, at its first position.
- A seal naming a type and a value that is no reference is dropped with its own sub-attributes.
- A seal missing a proof member is dropped with its children, and the sibling behind it is kept with its parent renumbered.
- A seal no write admits is dropped beside a complete one that is kept. The cases are a `created` that clause 4.6.3 doesn't spell (a seventh fractional digit, an offset, lowercase designators, a day its month lacks, hour 24, second 60, no seconds, no datatype), an empty `cryptosuite`, a value of two proofs, a missing or empty subproperty, the NGSI-LD Null as the entity or a type, an entity that is no URI, is named by reference or is 1024 bytes long, and a seal that is a Relationship.
- Seals at the edges of what the broker accepts are kept and read back through the broker's own decoder: a URL port of 65535, leading zeros included, a `created` on the leap day of year 0000, a `created` with a comma before its fraction, an IRI made of the first and last characters of the first three `ucschar` ranges, and a URL with no path one byte below the identifier bound. A port of 65536, a noncharacter between two `ucschar` ranges and a URL at the identifier bound drop their seal.
- The conversion tests a host name alike on a server that reads a backslash in a plain string constant as an escape, where `standard_conforming_strings` is off. A seal naming a host of two labels joined by an underscore is dropped there too, and one naming an ordinary host is kept.
- Every URI the conversion admits is one the broker reads. A corpus of some 46,000 candidates crosses the hosts, ports, paths, queries and fragments of a URL and the opaque paths of other schemes, and each one the conversion's own test admits is parsed by the broker, is at most one byte longer in the spelling the broker stores, and is an identifier when it is within the bound.
- A top-level `ngsildproof` leaves current state and the search row, nets out of the census ledgers, and takes its history streams, rows and instance claims with it. The instances behind it in current state close up their ordinals, as a write removing it would.
- A seal among the sub-attributes of a top-level `ngsildproof` leaves with it unconverted, so a type only that seal names is never added to the type dictionary.
- The streams of a top-level `ngsildproof` are counted out of the stream census under every type the Entity's identity row records for its Evolution, the types the broker counts a stream under, and no type membership row is read for them.
- A seal in a history row, a pending change snapshot, a notification event snapshot and an append intent entry is converted, and a top-level seal entry of an intent is dropped.
- A top-level seal held only in the previous state of a pending change or a notification event is dropped, and the instances behind it close up their ordinals.
- A top-level seal a pending change or a notification event touched leaves the change's three aligned arrays, its transition, attribute name and `datasetId` together, even when neither state holds it any longer.
- In a database that names `ngsildproof`, a pending change, a notification event and an append intent that hold no seal keep the row versions v1.0.0 wrote, so the upgrade rewrites no queued row it does not convert.
- Seals in history the columnstore holds are converted, and a top-level seal's stream leaves it, while the session lets one statement decompress a single row. The columnstore is turned on with the layout the broker gives it and every chunk is converted, as the broker does at runtime, since no migration does.
- The check that a tombstone of history holds nothing beside its deletion is added again without `proof_seals` and without reading a row of history, so the hypertable and the chunks v1.0.0 wrote hold it unvalidated. It refuses a tombstone holding a member all the same, in rowstore history and in history the columnstore holds.
- The upgrade leaves no `seal_conversion` schema. Migration 0034 drops it with its functions once every branch is converted, and the two functions that convert the queues are temporary and dropped by migration 0032 itself.
- A database that never stored a seal upgrades with nothing changed.

`lockstep` covers how every schema of a tenant database moves through the migrations together, as [Schema](../database/schema.md#migrations) describes.

- A published and a staging Snapshot convert their seals as the live branch does. The seal of an attribute becomes typed, a top-level seal leaves the current state, the search row and the census, and every schema's ledger ends at the last migration.
- `snapshot_preparation` keeps no branch version and no upgrade failure of its own.
- An upgrade cut short after `public` applied the seal conversion resumes with the Snapshot branch, which converts its seals before the types change.
- A Snapshot branch whose seal conversion fails stops the upgrade with an error naming the Snapshot, its branch and the migration. `public` and the Snapshot branch migrated before it stay at the conversion, and the failing branch keeps its seal as v1.0.0 stored it. Once the branch can take the conversion, the next upgrade brings every schema through the last migration and converts the seals the failing branch kept.
- A Snapshot branch whose ledger cannot be read stops the upgrade before any migration runs, with an error naming the branch.
- A branch schema no control record names, which the expiry sweep drops, is never migrated, so it keeps no tenant from opening even when it could not take a migration.
- A Snapshot created through the broker's own creation path after the upgrade builds its branch through every branch migration, against the types the later tenant migrations changed and without the conversion functions the upgrade dropped.
- A database no migration has reached takes the whole tenant set.
- A database whose ledger records an applied branch migration other than the one this build embeds is refused, even when nothing is left to apply.
- A database stamped with a schema version ahead of this build is refused by the probe, even with extension work due, and by the migration run, and neither changes its stamp or its ledger.
- The platform database runs the platform set and then converts the seals of its live branch and its Snapshot branch, with every ledger at the last migration of its set.

`tenancy` covers the tenant registry of a platform database, fresh or as v1.0.0 left it, opened by the broker's own registry as the broker opens it when it starts, and the tenant template the registry prepares then (see [Schema](../database/schema.md#tenant-template)). Each test names its tenant databases and its template after a prefix of its own and drops the template it made. It also covers the columns history skips chunks on, which a tenant registers when it opens: two opens of one tenant at once register each column once, and a column v1.0.0 registered twice, which makes every history write that needs a new chunk fail, is registered once again, through the broker's own temporal store.

- A tenant v1.0.0 registered is served from the database name the registry stores for it, the name v1.0.0 derived from a 32-bit hash. The registry never derives that name again.
- A tenant whose provisioning v1.0.0 left unfinished is provisioned under the database name v1.0.0 stored for it.
- A tenant registered after the upgrade whose name shares its label with a v1.0.0 tenant, `Acme` beside `acme`, gets the database name this build derives, distinct from the stored one.
- A registry started on a fresh platform database, and one started on a v1.0.0 platform database, each build `template_<prefix>`, locked with no session left on it once closed sessions have gone, and provision a new tenant at the current schema from it. The database of a tenant v1.0.0 established keeps its identity and its v1.0.0 ledger until the tenant is opened.
- A registry started again keeps its template in place, the same database and locked.
- A template at the schema v1.0.0 sealed is brought forward in place, the same database and locked again, and a copy of it keeps the template's ledger rows and stands at the current schema.
- A template a start left unlocked and unmigrated is brought forward and locked in place.
- A type name v1.0.0 interned that is no IRI, as it stored an `objectType` or a `vocab` written with a `{` or a `%` that two hexadecimal digits do not follow, is read back by the type dictionary after the upgrade, so a tenant holding one still opens.
- A template whose stamp is ahead of this build, or names another migration set at this build's version, is dropped and built again.
- Two tenants provisioned one after the other are both copies, sharing the template's ledger instants, and each carries a schema stamp instant of its own. Four tenants provisioned side by side are all copies of the one template.
- A provisional tenant whose database an earlier provisioning left at the v1.0.0 schema is migrated in that database, which keeps its identity and its v1.0.0 ledger rows.
- A provisional tenant whose database an unfinished `DROP DATABASE` left invalid, as a server restart during its retirement leaves it, reads as empty. A retirement within the tenant's time to live keeps it, and one past it drops the database and removes the row, after which the tenant is provisioned into a valid database at the current schema.
- A provisional tenant whose database is invalid is provisioned into a database created afresh under the same name.
- An established tenant whose database is invalid is kept by a retirement, its database and its row left in place.
- A copy whose provisioning stopped before its stamp was renewed is given a stamp instant of its own when the tenant is provisioned again.
- A copy records a history row, so its hypertable takes a chunk of its own.
- A template an unfinished `DROP DATABASE` left invalid, unlocked as a drop leaves it, is built again when the registry starts, and locked.
- A template dropped behind the registry's back leaves the next tenant created empty and migrated to the current schema.
- A template a session holds leaves the next tenant created empty and migrated to the current schema, and a template a session holds when this build must build it again is left in place while the registry serves and creates new tenants empty.

`extension` covers a tenant database whose extensions lag the versions the server ships, as an image upgrade leaves them, or that its catalogue records in a state no update reaches.

- A role that does not hold the privileges of the extension's owner reads the schema as current and leaves the installed version in place, since only the owner may update it. The owner's extension reconciliation updates it and ends the idle sessions of its role, which loaded the floor's library, so a pool that held one carries on with a new session.
- An update held back past every retry by a transaction that read a `timescaledb_information` view, which the update replaces, fails with SQLSTATE `55P03` and leaves the installed version, and the schema still reads as needing migration. Once the transaction ends, the next update makes it.
- An update the same transaction holds back for longer than the database's `idle_in_transaction_session_timeout` still completes, because the session holding the update lock idles while the update runs on its own connection and never meets that timeout.
- An update abandoned while it waits for its lock leaves the installed version, and the next update makes it.
- A TimescaleDB below the floor, at 2.30.2, with a newer version shipped reads as needing migration rather than as refused, and the migration run updates it past the floor and accepts it.
- A `pg_repack` recorded below the shipped version, which ships no update scripts, is dropped and created again at the shipped version. While a view outside the extension depends on one of its members, as a repack run's leftovers do, the drop is refused and the recorded version stays, and once the view is gone the next reconciliation recreates it.
- A PostGIS version recorded as `ANY`, as `postgis_extensions_upgrade` leaves it while it runs, is refused by the probe and by the extension reconciliation, naming PostGIS.

`entity_map` covers the Entity Maps a v1.0.0 tenant stored.

- Migration 0039 removes every stored map, its entries and its links: a map v1.0.0 stored records only a digest of its filters as written, which compares with no follow-up request, so a request naming it is answered as one naming an expired map. The migration creates the three relations again with the operation that created a map and the digests of its request in columns of their own.

`registration` covers the Context Source Property document a `csf` filter reads, which every registration row stores and migration 0037 brings to the shape this build writes.

- A document v1.0.0 stored holds the `startAt` and `endAt` of `observationInterval` and `managementInterval` as plain strings. After the upgrade it equals, member for member, the document this build's own builder writes for the same registration, each instant declared as a `DateTime` with its text kept, an open interval still without `endAt`.
- A member a registrant added that holds an object with a `startAt` of its own keeps it as written, and a document holding no time interval comes through unchanged.

`scope_query` covers the `scopeQ` a v1.0.0 tenant stored with the bare `/#` beside other Scopes, which migration 0041 rewrites in the queries of its Snapshots and migration 0042 in the Subscriptions of every branch, the live one and each Snapshot's, with the functions of a schema migration 0043 drops.

- A `scopeQ` v1.0.0 stored with the bare `/#` beside other Scopes reads back through the broker's own repository as the expression it meant, in a Subscription of the live branch, in the queries and the temporal queries a Snapshot was captured by, and in a Subscription of a Snapshot's branch. `/#,/CompanyA` becomes `/#`, `(/#;/CompanyA),/CompanyB` becomes `/CompanyA,/CompanyB`, and a group holding only `/#` makes the whole query `/#`. A `scopeQ` with no such `/#`, the bare `/#` alone and a group of patterns ending in `/#` included, reads back as stored, and the `q` beside a Snapshot query's `scopeQ` reads back as written.

`query_name` covers the names holding a colon a v1.0.0 tenant stored unquoted in a `q`, a `csf` or an `orderBy` term, which migration 0044 quotes in the queries of its Snapshots and migration 0045 in the Subscriptions of every branch, the live one and each Snapshot's, with the function of a schema migration 0046 drops.

- The rewrite, judged on its own in a tenant stopped after migration 0044, quotes each unquoted name holding a colon and nothing else. A double-quoted token and everything where an operand stands are copied as they are, the last type of a list glued to the name after it keeps its colon and quotes only a name holding one (`Store:category` stays, `Store:ex:category` becomes `Store:"ex:category"`), and the rewrite applied twice gives what it gives once.
- The `q`, the `q_written_members` and the `csf` of a Subscription, entity and Context Source Registration Subscriptions alike, read back after the upgrade as the filters v1.0.0 read, in the live branch and in a Snapshot's. The upgrade stores each such name quoted, `urn:x:weight>1000` as `"urn:x:weight">1000` and `rel{urn:x:b}` as `rel{"urn:x:b"}`, a hop with no type list, as v1.0.0 read it. The broker writes the first back as `urn:x:weight>1000` and keeps the second quoted, since an unquoted colon at the head of a hop's braces ends a type list. A Subscription holding no such name keeps the row version v1.0.0 wrote.
- The `q`, the `csf` and the `orderBy` terms of the queries a Snapshot was captured by, stored in their creator's spelling, read back as v1.0.0 read them. `sensor{ex:humidity}`, which v1.0.0 read as a prefixed attribute, is stored as `sensor{"ex:humidity"}` and written back so, never as the type `ex`. Everywhere else the quotes change no reading, so the broker writes `rel{Building,Store:ex:category}` (which v1.0.0 wrote for a prefixed attribute after a bare last type and could not read back), `urn:x:tier=="gold";ex:region=="north"` and `ex:speed;desc` back as v1.0.0 stored them.
- The upgrade leaves no `query_name_rewrite` schema, a Snapshot created after it builds its branch through migration 0045 over an empty `subscriptions`, and a tenant that stored no Subscription and no Snapshot upgrades with nothing changed.

`subscription` covers the Subscription rows a v1.0.0 tenant stored, whose check on context-source rows migration 0038 adds again without `dataset_ids`, whose `q` this build reads with each pattern written bare, which needs no migration, and the companions and copies it placed, which migration 0040 lets owe the receiver this build serves, and the deliveries it queued, which migration 0047 gives the commit instant and the write position of the change each notifies, and requires of every delivery queued after it, and whose holds migration 0048 makes probe with the earliest change still queued. The hold tests drive the broker's own delivery queue, recording each claim in a round of its own and each settlement in a round of its own unless a test says otherwise.

- A context-source Subscription row holds the `datasetId` its client wrote after the upgrade, and the check still holds `local_only` at its default. The check is added without reading a row, and the rows v1.0.0 stored stay.
- A `q` v1.0.0 stored with its patterns in quotes reads back through the broker's own repository with each pattern bare, so `~="^Mer(c|z)edes$"` becomes `~=^Mer(c|z)edes$` and a backslash stays as written. A pattern the bare form would end early or trim, such as `"a|b"` or `" Merc"`, keeps its quotes.
- A tenant that has not adopted the receiver this build serves is due at once. Adopting it, through the broker's own repository, makes the companion and the copy v1.0.0 placed owe it, and leaves out a copy whose claim is open. Once both are recorded as updated, adopting the same receiver again owes nothing, and only the open claim's lease is left due.
- A delivery v1.0.0 queued carries its event's commit instant and write position after the upgrade, so three deliveries queued in key order read back in the order of their changes, the earlier commit first and the two events of one write by their positions. A delivery queued after the upgrade without them is refused by the check.
- Two failures of one Subscription recorded in separate rounds, the later change's first, take one hold, leave the earlier change's delivery in the claim order and set the later one aside, and the next claim takes the earlier one alone.
- Two failures of one Subscription recorded in one round do the same, though the later change's delivery has the smaller key and its failure is the first the round records.
- A held Subscription whose two deliveries are both due offers the claim only the one of the earlier change, though it was queued second and has the larger key, in the queue order and in the order that serves the fewest in flight first.
- A held Subscription whose delivery of the earliest change is in flight under another worker's lease offers the claim nothing, in either order, though a later delivery of it is due.
- An exhausted probe passes the hold to the delivery of the next change, which leaves the set aside due exactly one retry step after the exhaustion's transaction began, while the delivery of the change after it stays set aside and the hold stays.
- An exhausted probe with nothing of its Subscription left queued deletes the hold.
- An exhausted delivery that was in flight beside the probe since before the hold leaves the probe's due instant and the hold as they were.
- A hold v1.0.0 left with a later change as its probe and the earliest change set aside is brought to the rule by the upgrade: the earliest change rejoins the claim order, the stored probe is set aside, a delivery in flight keeps its lease and stays out of the set aside, the hold stays without a probe column, and a claim takes the earliest change.

`history_index` covers the `createdAt` stream index of history, which migration 0049 builds again without its predicate, so it holds every row of a stream, deletions included, in the live history and in the history of every Snapshot branch (see [Schema](../database/schema.md#stream-removal)). The tenant a test upgrades holds the observations and deletions of two Entities in a chunk converted to the columnstore with the layout the broker gives it and in a later chunk the rowstore holds, and a Snapshot branch holding history of its own in its plain table.

- The upgrade brings `public` and the Snapshot branch to the last migration of their sets.
- The `createdAt` index of the hypertable, its copy on the rowstore chunk and the index of the Snapshot's history each key the stream and `created_at` and carry no predicate.
- Every history row reads back after the upgrade, so each stream holds as many rows and as many deletions as before, in the live history and in the Snapshot's.
- A removal naming streams alone, the statement Delete Temporal Evolution and Delete Attribute from Temporal Evolution run, reads the rowstore chunk through the chunk's copy of the index, with sequential scans disabled in its transaction. Before the upgrade no index serves it, and the same plan reads the chunk whole.
- The pre-count an unbounded `deleteAll` of the temporal delete-by-query extension runs before it deletes anything, which counts the history rows of the streams it names so that `max_matches` can refuse the request whole, reads the rowstore chunk through the same copy of the index, with sequential scans disabled in its transaction. Before the upgrade the same plan reads the chunk whole.
- The probe an unbounded `deleteAll` of the temporal delete-by-query extension runs before it removes the streams it emptied, which looks for a surviving history row of each stream, reads the rowstore chunk through the same copy of the index, with sequential scans disabled in its transaction. Before the upgrade the same plan reads the chunk whole.
- Delete Temporal Evolution through the broker's own temporal store removes every history row of an Entity from both chunks, its deletions included, and leaves the other Entity's history, while the session lets one statement decompress a single row. The removal names the streams alone, so the converted chunk's batches of those streams go whole, and the chunk stays in the columnstore.
- The delete of an unbounded `deleteAll` of the temporal delete-by-query extension, bound as the broker binds it with the `TRUE` its empty window renders as, removes the same rows from both chunks while the session lets one statement decompress a single row. The planner folds the `TRUE` away, so the converted chunk's batches of those streams go whole.

`stream_buckets` covers the stream buckets migration 0050 creates and fills from the history each branch holds (see [Schema](../database/schema.md#stream-buckets)). The tenant a test upgrades holds, in the live branch, a parked vehicle observed twice at one position, the second time in a later step of the write clock, a moving vehicle observed at two positions of one bucket, the second with altitude, beside a position without `observedAt`, an empty geometry, a deletion and a later position in a chunk the rowstore holds, a zone recorded with its great-circle reach and a stream of numbers, the first chunk converted to the columnstore, and in a published Snapshot's branch a position of its own.

- Each branch holds exactly one bucket per stream and fifteen-minute step of `observedAt` it recorded a geometry in, each recorded through the end of the step of the write clock its latest row was recorded in.
- A static position keeps its own box, two positions of one bucket widen it outwards to the grid of 0.01 degree, a position with altitude is boxed flat, and a reach boxes its geometry.
- A row without `observedAt`, an empty geometry, a deletion and a stream of numbers fill no bucket.
- The bucket index is defined in `public` and in the Snapshot's schema, keyed by attribute, box and bucket.

`hoisted_instance` covers the mark migrations 0051 to 0054 give the default `location` instance, the one held twice, in its `current_attributes` row and hoisted onto `entity_location` (see [Schema](../database/schema.md#spatial)). The tenant a test upgrades holds, in the live branch and in a published Snapshot's branch, an Entity with a default `location`, hoisted onto its search row as the release wrote it, a `location` with a `datasetId` and a default `observationSpace`, and an Entity with a `location` with a `datasetId` alone.

- Only the default `location` instances carry the mark, in both branches: not a `location` instance with a `datasetId`, not the default instance of another GeoProperty.
- Both instance geometry indexes, `idx_ca_value_geometry` and `idx_ca_entity_geometry`, leave the marked rows out, in `public` and in the Snapshot's schema.

`entity_location` covers the location rows migration 0061 moves the hoisted default `location` into, and the column of the hoisted `current_attributes` row it moves the written geometry into, `hoisted_geometry`, which no index names (see [Schema](../database/schema.md#spatial)). The tenant a test upgrades holds, in the live branch and in a published Snapshot's branch, an Entity whose `location` is a valid Point, one whose `location` is an invalid bow-tie Polygon, held as written in its instance row and repaired on its search row, and one whose `location` is written as a JSON string (clause 4.7.2), each with the search row the release wrote. The test reads each branch's search locations and instance geometries before the upgrade and compares them byte for byte as EWKB.

- Each Entity has a location row in both branches, holding its type keys and the `location` its search row held, the invalid one in its repaired form.
- The hoisted instance row of the geometry kind holds in `hoisted_geometry` the geometry its `value_geometry` held, and nothing in `value_geometry`, `value_geometry_valid` and `value_geometry_reach`.
- The hoisted row of the string kind keeps its string and holds no geometry.

`carrier_census` covers the carrier census migration 0055 creates and fills from the search rows each branch holds (see [Schema](../database/schema.md#reading-a-page-of-entities)). The tenant a test upgrades holds, in the live branch, an Entity with two instances of one name and one of another, an Entity with the other name alone and an Entity of two types, and in a published Snapshot's branch an Entity of its own.

- Each branch's ledger nets to one carrier per Entity, type and name its instances carry: two instances of a name count once, an Entity of two types counts under both, and each branch counts its own search rows.
- The index the page reads the ledger through is defined in `public` and in the Snapshot's schema, keyed by type and name.

`typed_value_index` covers migration 0056, which builds the five typed value indexes again holding the Entity key and the instance's expiry, and the string index the value kind too, so a term's candidate read takes its keys index-only (see [Schema](../database/schema.md#reading-a-page-of-entities)). The tenant a test upgrades holds, in the live branch and in a published Snapshot's branch, an Entity with a number instance and an Entity whose number instance has expired. No broker runs, so no expiry sweep has purged the expired row.

- Each of `idx_ca_value_number`, `idx_ca_value_string`, `idx_ca_value_boolean`, `idx_ca_value_date_time` and `idx_ca_value_uri` keeps its name, key and predicate and includes `entity_key` and `expires_at`, the string index `value_kind` as well, in `public` and in the Snapshot's schema.
- The standing number instance's Entity key reads back by its name and value in both branches, and the candidate read's expiry filter, `expires_at IS NULL OR expires_at > now()`, leaves out the expired instance's Entity.

`sub_attribute_rekey` covers migration 0057, which lists the rows whose sub-attribute tree holds a JSON literal in the live branch and in every Snapshot's, and the pass the broker runs when it opens a tenant, which writes the equality keys of each listed row again as a write computes them and empties each list (see [Schema](../database/schema.md#migrations)). The tenant a test upgrades holds, in the live branch, an Entity whose instance has a sub-attribute holding the JSON literal 5, an Entity whose sub-attribute holds an array of the JSON literal `"4"` and the number 7 under the `valueType` `xsd:integer`, stored with the keys both sealed releases computed for the numbers 4 and 7, and an Entity whose sub-attribute holds a String, and in a published Snapshot's branch an Entity of its own holding the literal 5. The pass runs through the broker's own entity type name cache, which names the `valueType`, and the array is keyed again with the String `"4"` in place of the number 4.

`value_object_index` covers the two indexes migration 0058 builds for the probes of a count's value object guard (see [Schema](../database/schema.md#reading-a-page-of-entities)). The tenant a test upgrades holds, in the live branch and in a published Snapshot's branch, an Entity holding a structured value, one holding a JSON literal, one holding an array beside a literal and one holding a number.

- `idx_ca_object_kind` keys by attribute the instances whose value kind is Object, and `idx_ca_json_literal` the Property instances whose value object is a JSON literal, in `public` and in the Snapshot's schema.

The suite's upgrade tests carry the same upgrade end to end, against a broker upgraded from v1.0.0 on its database, as [Test suite](test-suite.md#the-upgrade-stack) describes.

## Running

The crate is a member of the root Cargo workspace but not one of its default members, so `cargo test`, `cargo check` and `cargo clippy` without `--workspace` skip it. Its test target fails without a server, so the default nextest profile in `.config/nextest.toml` leaves it out with a default filter, and every other profile inherits it. Every `cargo nextest run`, the CI unit-test step and the command in [Getting started](../contributing/getting-started.md) among them, runs the crate's own unit tests and its architecture check and skips the rehearsals, and a test target added later is skipped the same way. A filterset given with `-E` narrows that set and never widens it. The `upgrade` profile selects the crate instead, and `upgrade-verdict` adds a JUnit report to it. The CI clippy step lints the whole crate with the rest of the workspace.

CI runs the rehearsals as the `upgrade` suite tree, as [Test suite](test-suite.md) describes, on every push to `main` and every run of `ci` started by hand. A pull request skips it, as it skips every tree. The tree runs the published database image and the runner, whose nextest archive carries the rehearsals beside the suite, over the stack `tools/andromeda-test-suite/stacks/upgrade`, which is one PostgreSQL server and the runner. `tools/andromeda-test-suite/run-suite.sh upgrade` runs the same tree locally.

To run the rehearsals on the host, start a server from the image the stacks use, built from the working tree, which ships `TimescaleDB` in its TSL edition. Its superuser is `andromeda`, and `POSTGRES_PASSWORD` sets the password. The container publishes its port on the loopback interface only, on a port of its own, so it neither clashes with a PostgreSQL already running on the host nor accepts connections from the network.

```sh
docker build -t andromeda-postgresql:upgrade-tests docker/images/postgresql
docker run -d --name upgrade-tests-postgres -e POSTGRES_PASSWORD=upgrade -p 127.0.0.1:55432:5432 andromeda-postgresql:upgrade-tests
```

`ANDROMEDA_UPGRADE_TESTS__SERVER` names the server. It's a PostgreSQL URL with an administrative login, naming any database the login may connect to. The tests derive the URL of each database they create from it. Run the target from the repository root.

```sh
ANDROMEDA_UPGRADE_TESTS__SERVER=postgres://andromeda:upgrade@127.0.0.1:55432/andromeda cargo nextest run --profile upgrade -p andromeda-upgrade-tests
```

Without `--profile upgrade`, the run selects none of the rehearsals.

Every test creates a database named `upgrade_` followed by a random identifier, so the tests run in parallel and share nothing. A test that passes drops its database. A failing test leaves its database behind, so you can inspect what the upgrade left in it, and a later run never reuses it.

`cargo nextest run -p andromeda-upgrade-tests` runs the crate's own unit tests, which need no server.
