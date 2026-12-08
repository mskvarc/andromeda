-- ============================================================================
-- 0055: Entity type carrier census
-- ============================================================================
-- Spec: ETSI GS CIM 009 v1.9.1 clauses 4.21, 5.5.9 and 5.7.2.5
--
-- A query under a `pick` or an `omit` does not select an Entity the
-- projection would leave with no member, so a page tests every Entity it
-- walks, the ones its offset skips included. Where every Entity of a type
-- carries an attribute the projection keeps, the test keeps all of them,
-- and the page can walk the type without it.
--
-- This ledger counts, per type and attribute name, the Entities carrying at
-- least one instance of the name. An Entity counts once per name however
-- many of its `datasetId` instances carry the name, which
-- `entity_type_attribute_census` cannot tell apart. Like the discovery census
-- it holds signed changes, which every statement that inserts, rewrites or
-- deletes `entity_search` rows adds in the same statement, from its own
-- `RETURNING`, as each image's types crossed with the distinct names of its
-- instances. A rewrite that keeps an Entity's names nets out, so a write of
-- values alone adds no row. The census fold keeps it near one row per key.
--
-- A page reads it by type and name on every request, so it has an index by
-- that key, as `stream_type_census` has. A write adds an entry only with a
-- row, when it changes which names the Entities of a type carry.
--
-- The ledger is filled from the branch's own search rows inside the
-- migrator's transaction, before the broker serves the schema, in one pass
-- over `entity_search`. A Snapshot created later fills it from empty
-- relations, and a clone copies the ledger beside the search rows it counts.
-- ============================================================================
create table entity_type_carrier_census (
    carrier_delta bigint not null,
    entity_type_name_key integer not null,
    attribute_name_key integer not null,
    constraint chk_entity_type_carrier_census_carrier_delta check (carrier_delta <> 0)
)
with (
    vacuum_truncate = false,
    autovacuum_vacuum_insert_scale_factor = 0,
    autovacuum_vacuum_insert_threshold = 500,
    autovacuum_vacuum_scale_factor = 0,
    autovacuum_vacuum_threshold = 200,
    autovacuum_analyze_scale_factor = 0.02,
    autovacuum_analyze_threshold = 200,
    autovacuum_vacuum_cost_delay = 0
);

insert into entity_type_carrier_census (
    carrier_delta,
    entity_type_name_key,
    attribute_name_key)
select
    count(*),
    t.entity_type_name_key,
    n.attribute_name_key
from
    entity_search as s
    cross join lateral unnest(s.entity_type_name_keys) as t (entity_type_name_key)
    cross join lateral ( select distinct
            unnest(s.attribute_instance_name_keys) as attribute_name_key) as n
group by
    t.entity_type_name_key,
    n.attribute_name_key;

-- The carriers of the attributes a projection keeps, read by type.
create index idx_entity_type_carrier_census_type_attribute on entity_type_carrier_census (entity_type_name_key, attribute_name_key);

-- An append ledger folded by deletion has no natural key, so a replica
-- identifies a deleted row by all of its columns.
alter table entity_type_carrier_census replica identity
    full;
