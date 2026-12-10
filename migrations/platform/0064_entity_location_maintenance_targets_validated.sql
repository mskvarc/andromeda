-- ============================================================================
-- 0064: Entity location maintenance targets validated
-- ============================================================================
-- Codes:
--
--   postgresql_maintenance_targets.target: 56 entity_location_repack,
--     57 entity_location, 58 entity_location_statistics
--   postgresql_maintenance_repack_runs.target: 56 entity_location_repack
--
-- The widened checks of the stored maintenance targets validate here, in a
-- transaction of their own. Each validation reads its table under
-- `share update exclusive`.
-- ============================================================================
alter table postgresql_maintenance_targets validate constraint chk_postgresql_maintenance_targets_target;

alter table postgresql_maintenance_repack_runs validate constraint chk_postgresql_maintenance_repack_runs_target;
