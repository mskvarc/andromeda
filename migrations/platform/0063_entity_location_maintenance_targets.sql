-- ============================================================================
-- 0063: Entity location maintenance targets
-- ============================================================================
-- The maintenance controller vacuums, analyses and repacks `entity_location`,
-- the location row every move of a located Entity rewrites, as it does the
-- other heaps of an Entity's current state. Its three targets take the codes
-- after the last one, the repack first, so the repack codes stay one range.
--
-- Codes:
--
--   postgresql_maintenance_targets.target: 56 entity_location_repack,
--     57 entity_location, 58 entity_location_statistics
--   postgresql_maintenance_repack_runs.target: 56 entity_location_repack
--
-- The checks bounding the stored targets are widened to the new codes. They
-- are added `not valid`, so they test the rows written from now on, and are
-- validated on their own later.
-- ============================================================================
alter table postgresql_maintenance_targets
    drop constraint chk_postgresql_maintenance_targets_target,
    add constraint chk_postgresql_maintenance_targets_target check (target between 1 and 58) not valid;

alter table postgresql_maintenance_repack_runs
    drop constraint chk_postgresql_maintenance_repack_runs_target,
    add constraint chk_postgresql_maintenance_repack_runs_target check (target between 46 and 56) not valid;
