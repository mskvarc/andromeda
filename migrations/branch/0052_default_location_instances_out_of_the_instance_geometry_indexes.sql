-- ============================================================================
-- 0052: Default location instances out of the instance geometry indexes
-- ============================================================================
-- Spec: ETSI GS CIM 009 v1.9.1 clauses 4.5.16.1, 4.10 and 4.23
--
-- The default `location` instance, the one carrying no `datasetId`, is held
-- twice, in its `current_attributes` row and hoisted into the `location`
-- columns of `entity_search`, where every `location` geo-query and distance
-- ordering reads it. No reader looks it up through the two instance geometry
-- indexes, `idx_ca_value_geometry` and `idx_ca_entity_geometry`, which serve
-- the other GeoProperties and the `location` instances carrying a
-- `datasetId`, yet each move of a located Entity rewrites its row and adds an
-- entry to both of them.
--
-- `is_hoisted` marks that row. It follows from the grain alone, the core
-- `location` name with the empty `dataset_key`, so a row keeps it for life,
-- and both indexes leave the marked rows out. A move then adds an entry to
-- the primary key alone, unless the location instance has sub-attributes
-- holding keyed scalar values, which `idx_ca_sub_eq_keys` indexes. Every
-- reader of the two indexes states `not is_hoisted`, so the planner proves
-- their predicate from the statement's own text under a generic plan as under
-- a custom one. The instance hoisted when every instance carries a
-- `datasetId` is not marked. Which one that is depends on the others, so it
-- stays in both indexes, where the `datasetId` arm reads it.
--
-- The check holds the mark to default instances. It is added `not valid`, so
-- it tests only the rows written from now on, and validated on its own later.
--
-- The rows of the branch are marked inside the migrator's transaction, before
-- the broker serves the schema, in one pass over the table, with the key of
-- `location` the tenant's `hoisted_instance_marking` schema reads from the
-- dictionary. No index names the mark yet, so the pass rewrites each marked
-- row on its own page where the page has room, adding no index entry. The
-- marking update fires `trg_ca_entities_update`, which takes `for key share`
-- on the `entities` row of each located Entity, and, on the live branch,
-- `trg_ca_name_keys_update`, which reads the transition table of every marked
-- row and takes `for key share` on the attribute names it references. The
-- block ends at once when the branch holds no attribute instance. The tenant
-- set drops the schema once every branch is marked, and a Snapshot branch
-- created after that runs this file over relations that are still empty, so
-- it never names the dropped function. It ends too while no instance has
-- named `location`. The two indexes are then built again under their own
-- names over the unmarked rows.
-- ============================================================================
alter table current_attributes
    add column is_hoisted boolean not null default false,
    add constraint chk_ca_hoisted_instance check (not is_hoisted or dataset_key = '') not valid;

do $$
declare
    location_key integer;
begin
    if not exists (
        select
        from
            current_attributes) then
        return;
    end if;
    location_key := hoisted_instance_marking.location_key();
    if location_key is null then
        return;
    end if;
    update
        current_attributes
    set
        is_hoisted = true
    where
        attribute_name_key = location_key
        and dataset_key = '';
end
$$;

drop index idx_ca_value_geometry;

drop index idx_ca_entity_geometry;

-- Geo-queries against a named GeoProperty (clause 4.10) test this box in
-- every relation before its exact predicate. The default `location` instance
-- is read hoisted, so it is not held here.
create index idx_ca_value_geometry on current_attributes using gist (attribute_name_key, coalesce(value_geometry_reach, value_geometry_valid, value_geometry))
where
    value_geometry is not null and not is_hoisted;

-- The correlated instance lookup and the distance ordering of clause 4.23,
-- which read the default `location` instance hoisted as well.
create index idx_ca_entity_geometry on current_attributes (attribute_name_key, entity_key)
where
    value_geometry is not null and not is_hoisted;
