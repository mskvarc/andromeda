-- ============================================================================
-- 0061: Entity location rows
-- ============================================================================
-- Spec: ETSI GS CIM 009 v1.9.1 clauses 4.7.1, 4.10, 4.22 and 4.23
--
-- The hoisted default `location` instance moves out of `entity_search` into a
-- narrow row of its own, `entity_location`, beside it. A move of a located
-- Entity changes the location, its reach and the transaction that wrote it,
-- and nothing a search index keys: held in the search row, each move rewrites
-- that row with a new entry in each of its six indexes, the two GIN pending
-- lists among them. Held in its own row, a move adds an entry to each of the
-- location row's three indexes alone, its primary key, its spatial index and
-- the B-tree on `written_xid`, since the indexed columns it changes rule out a
-- heap-only update, and leaves the search row and its indexes as they are.
--
-- A location row exists for every Entity that holds or has held a hoisted
-- `location` in its current state. It keeps NULL location columns once the
-- location goes, with `written_xid` restamped, so the spatial index catch-up,
-- which reads the rows written since its previous read, learns the Entity
-- left; it goes with the Entity's current state. It carries a copy of the
-- Entity's type keys that no index covers: a typed geo-query tests the type
-- of each box hit on the row it already read, and the catch-up reads the
-- location row alone. Joining the search row of every box hit for its types
-- read 1.5 to 2.4 times the buffers of these reads.
--
-- The fixed-width columns lead and the type keys close the row. A move
-- rewrites the row on its own page while the page has room, and PostgreSQL
-- logs only the bytes between the longest prefix and suffix the two versions
-- share: the key leads, and the type keys, which a move leaves alone, close
-- the row. The fillfactor keeps that room on every page.
--
-- The hoisted `current_attributes` row, the one marked `is_hoisted`, holds
-- its written geometry from here on in `hoisted_geometry`, a column no index
-- names, and nothing in `value_geometry`, `value_geometry_valid` and
-- `value_geometry_reach`, which the instance geometry indexes name.
-- PostgreSQL rewrites a row heap-only only when no column an index names in
-- its key, its expression or its predicate changes, so a move rewrites the
-- hoisted row heap-only while its page has room, and no index may ever name
-- `hoisted_geometry`. Every reader of the instance reads the written geometry
-- from the row it already reads, as `coalesce(value_geometry,
-- hoisted_geometry)`; the location row holds the repaired form the
-- geo-queries, the distance orderings and the spatial index read. A hoisted
-- row of the string kind holds a geometry written as a JSON string (clause
-- 4.7.2) in its own `value_string` and nothing in `hoisted_geometry`; its
-- location row holds the geometry the string parses into, which no reader of
-- the instance reads.
--
-- Codes:
--
--   current_attributes.value_kind: 1 number, 2 string, 3 boolean,
--     4 geometry, 5 object, 6 date-time, 7 uri, 8 date, 9 time,
--     10 declared-number, 11 declared-boolean
--
-- The checks of `current_attributes` that place the geometry of a row of the
-- geometry kind admit it in `hoisted_geometry` on the hoisted row alone, and
-- in `value_geometry` on every other row. They are added `not valid`, so they
-- test the rows written from now on, and are validated on their own later.
--
-- The rows are backfilled from the search rows inside the migrator's
-- transaction, before the broker serves the schema, in one pass over
-- `entity_search`; each keeps the `written_xid` of its search row, so the
-- spatial index catch-up reads none of them again. The key, the reference to
-- `entities` and the indexes are added after the backfill: each index is
-- built in one pass over the new table, and the reference is checked by one
-- join, where a reference declared with the table would check each inserted
-- row on its own and lock its `entities` row. Dropping the moved
-- columns of `entity_search` rewrites no row: PostgreSQL marks them dropped,
-- and the next write of each row leaves their values out. Adding
-- `hoisted_geometry` without a default rewrites no row either. The hoisted
-- rows of the geometry kind then move their geometry into it in one pass,
-- firing the statement-level reference checks of `current_attributes` once
-- over every rewritten row; those checks run after the earlier migrations
-- narrowed them to the keys an update adds, so the pass locks no `entities`
-- row. A moved row keeps its size, the geometry taking the room the indexed
-- column gives up.
-- ============================================================================
create table entity_location (
    entity_key bigint not null,
    -- The clause 4.22 `expiresAt` of the hoisted default `location` instance,
    -- NULL when it carries none. A geo-query reads the hoisted instance only
    -- while this is NULL or ahead of NOW(): clause 4.22 invalidates that one
    -- instance at its own expiry, whatever the Entity's other `location`
    -- instances carry in `current_attributes`.
    location_expires_at timestamptz,
    -- The `xid8` of the transaction that last wrote the row. The insert takes
    -- it from the default and every update sets it. The broker's in-memory
    -- spatial index catches up with every change, whichever connection
    -- committed it, by reading the rows written at or above the `xmin` of its
    -- previous read's snapshot. An `xid8` never wraps, and a transaction below
    -- a snapshot's `xmin` had finished before the snapshot was taken. The read
    -- also stops below its own snapshot's `xmax`, which every row it sees was
    -- written under. A dump restored into another cluster keeps the source
    -- cluster's values, which can lie ahead of the new counter, and the bound
    -- skips such a row until a write restamps it. The full read that seeds the
    -- index reads every located row whatever its value.
    written_xid xid8 not null default pg_current_xact_id(),
    -- The hoisted `location`, its `ST_MakeValid` form when the written one is
    -- invalid. NULL once the Entity lost its `location`.
    location geometry compression lz4,
    -- The rectangle the stored `location` covers when its edges are read as
    -- the great-circle arcs `near` measures along (clause 4.10), NULL where
    -- it extends past the planar bounding box by no more than 1e-6 degrees:
    -- every point, every meridian edge and every edge shorter than about
    -- 2 km. The spatial index keys `coalesce(location_reach, location)`, so a
    -- long edge bowing past its vertices is not dropped by a box test.
    location_reach geometry compression lz4,
    -- `entity_type_names` keys, as the Entity's search row holds them.
    entity_type_name_keys integer[] compression lz4 not null,
    constraint chk_entity_location_entity_type_name_keys_present check (cardinality(entity_type_name_keys) > 0),
    constraint chk_entity_location_srid check (location is null or st_srid(location) = 4326),
    constraint chk_entity_location_zm check (location is null or st_zmflag(location) in (0, 2)),
    constraint chk_entity_location_reach check (location_reach is null or (location is not null and st_srid(location_reach) = 4326 and location_reach ~ location))
)
with (
    vacuum_truncate = false,
    fillfactor = 70,
    autovacuum_vacuum_scale_factor = 0,
    autovacuum_vacuum_threshold = 500,
    autovacuum_analyze_scale_factor = 0.02,
    autovacuum_analyze_threshold = 500,
    autovacuum_vacuum_cost_delay = 0
);

insert into entity_location (
    entity_key,
    location_expires_at,
    written_xid,
    location,
    location_reach,
    entity_type_name_keys)
select
    s.entity_key,
    s.location_expires_at,
    s.written_xid,
    s.location,
    s.location_reach,
    s.entity_type_name_keys
from
    entity_search as s
where
    s.location is not null;

alter table entity_location
    add constraint pk_entity_location primary key (entity_key),
    add constraint fk_entity_location_entity foreign key (entity_key) references entities (entity_key) on delete cascade;

-- Every geo-query on the hoisted `location` tests this box before its exact
-- relation, the planar ones and the spheroidal `near` alike.
create index idx_entity_location_location on entity_location using gist (coalesce(location_reach, location))
where
    location is not null;

-- The planner reads no statistics from the expression of a partial index, so
-- without these it prices that box test at a fixed guess, however many
-- Entities the box holds.
create statistics stx_entity_location_location on (coalesce(location_reach, location))
from entity_location;

-- The spatial index catch-up: a range scan over recently written rows.
create index idx_entity_location_written_xid on entity_location (written_xid);

alter table entity_location
    alter column entity_type_name_keys set statistics 1000;

drop statistics stx_entity_search_location;

drop index idx_entity_search_location;

drop index idx_entity_search_written_xid;

alter table entity_search
    drop constraint chk_entity_search_location_reach,
    drop constraint chk_entity_search_location_srid,
    drop constraint chk_entity_search_location_zm,
    drop column location_reach,
    drop column location,
    drop column location_expires_at,
    drop column written_xid;

-- The hoisted row of the geometry kind holds its written geometry in
-- `hoisted_geometry` and nothing in the three indexed geometry columns; every
-- other row of that kind holds it in `value_geometry`, and a row of any other
-- kind holds no geometry, hoisted or not. Every row still holds exactly one
-- value column.
alter table current_attributes
    add column hoisted_geometry geometry compression lz4,
    drop constraint chk_ca_value_presence,
    drop constraint chk_ca_value_kind_column,
    drop constraint chk_ca_value_geometry_members,
    add constraint chk_ca_value_presence check (num_nonnulls(value_number, value_string, value_boolean, value_geometry, value_object, value_date_time, value_uri, value_long_text, value_long_uri, hoisted_geometry) = 1) not valid,
    add constraint chk_ca_value_kind_column check ((value_kind = 1 and value_number is not null) or (value_kind = 2 and num_nonnulls(value_string, value_long_text) = 1) or (value_kind = 3 and value_boolean is not null) or (value_kind = 4 and num_nonnulls(value_geometry, hoisted_geometry) = 1) or (value_kind = 5 and value_object is not null) or (value_kind = 6 and value_date_time is not null) or (value_kind = 7 and num_nonnulls(value_uri, value_long_uri) = 1) or (value_kind = 8 and value_string is not null) or (value_kind = 9 and value_string is not null) or (value_kind = 10 and value_number is not null and num_nonnulls(value_datatype_key, value_type_key) > 0) or (value_kind = 11 and value_boolean is not null and num_nonnulls(value_datatype_key, value_type_key) > 0)) not valid,
    add constraint chk_ca_value_geometry_members check (value_geometry_members is null or (num_nonnulls(value_geometry, hoisted_geometry) = 1 and jsonb_typeof(value_geometry_members) = 'object')) not valid,
    add constraint chk_ca_hoisted_geometry check ((hoisted_geometry is null or (is_hoisted and value_kind = 4)) and (not is_hoisted or num_nonnulls(value_geometry, value_geometry_valid, value_geometry_reach) = 0)) not valid,
    add constraint chk_ca_hoisted_geometry_form check (hoisted_geometry is null or (st_srid(hoisted_geometry) = 4326 and st_zmflag(hoisted_geometry) in (0, 2))) not valid;

update
    current_attributes
set
    hoisted_geometry = value_geometry,
    value_geometry = null,
    value_geometry_valid = null,
    value_geometry_reach = null
where
    is_hoisted
    and value_kind = 4
    and value_geometry is not null;
