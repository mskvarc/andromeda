-- ============================================================================
-- 0067: Registration geometry members
-- ============================================================================
-- Spec: ETSI GS CIM 009 v1.9.1 clauses 4.6.4 and 4.7.2, Table 5.2.9-1
--
-- A registration's `location`, `observationSpace` and `operationSpace` keep
-- their `bbox` and their foreign members (IETF RFC 7946 sections 5 and 6.1)
-- beside their positions, in `location_members`, `observation_space_members`
-- and `operation_space_members`: the members of the geometry object beside
-- `type` and `coordinates`, named and spelled as the geometry is written, so
-- a registration reads back the geometries it was written with. A column
-- holds an object of at least one member, and NULL for an absent geometry and
-- for a geometry written without either.
--
-- The rows written so far take, for each geometry they store, the members
-- their Context Source Property document holds beside it. The document is
-- written whole on every create and update, from the geometries that write
-- stores.
--
-- The checks are added `not valid`, so they test the rows written from now
-- on, and are validated on their own later.
-- ============================================================================
alter table context_source_registrations
    add column location_members json compression lz4,
    add column observation_space_members json compression lz4,
    add column operation_space_members json compression lz4,
    add constraint chk_csr_location_members check (location_members is null or (location is not null and json_typeof(location_members) = 'object')) not valid,
    add constraint chk_csr_observation_space_members check (observation_space_members is null or (observation_space is not null and json_typeof(observation_space_members) = 'object')) not valid,
    add constraint chk_csr_operation_space_members check (operation_space_members is null or (operation_space is not null and json_typeof(operation_space_members) = 'object')) not valid;

-- The members beside `type` and `coordinates` of the geometry object
-- `written`, when the row stores its positions as `stored`, and NULL when it
-- holds none. Temporary, as only the backfill here calls it.
create function pg_temp.geometry_members (stored geometry, written jsonb)
    returns json
    language sql
    immutable
    parallel safe
    return case when stored is not null and jsonb_typeof(written) = 'object' then
        nullif(written - array['type', 'coordinates'], '{}')::json
    end;

update
    context_source_registrations
set
    location_members = pg_temp.geometry_members(location, context_source_properties -> 'https://uri.etsi.org/ngsi-ld/location'),
    observation_space_members = pg_temp.geometry_members(observation_space, context_source_properties -> 'https://uri.etsi.org/ngsi-ld/observationSpace'),
    operation_space_members = pg_temp.geometry_members(operation_space, context_source_properties -> 'https://uri.etsi.org/ngsi-ld/operationSpace')
where
    num_nonnulls(location, observation_space, operation_space) > 0;

drop function pg_temp.geometry_members;
