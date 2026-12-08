-- ============================================================================
-- 0051: Hoisted instance marking
-- ============================================================================
-- Spec: ETSI GS CIM 009 v1.9.1 clause 4.5.16.1
--
-- The branch set marks the row of each default `location` instance, which
-- `entity_search` holds hoisted, in every branch, the live one and each
-- Snapshot's. A branch reads no dictionary of the tenant, so the key the
-- dictionary gave `location` reaches it through the function of schema
-- `hoisted_instance_marking`, which nothing else calls. The schema lasts until
-- every branch is marked, and the tenant set drops it once the branch set has
-- run.
-- ============================================================================
create schema hoisted_instance_marking;

-- The `attribute_names` key of the core `location`, NULL while no instance
-- has named it.
create function hoisted_instance_marking.location_key ()
    returns integer
    language sql
    stable
    parallel safe
    return (
        select
            attribute_name_key
        from
            attribute_names
        where
            name = 'https://uri.etsi.org/ngsi-ld/location');
