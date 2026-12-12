-- ============================================================================
-- 0068: Registration geometry members validated
-- ============================================================================
-- The checks that hold `location_members`, `observation_space_members` and
-- `operation_space_members` to an object beside a stored geometry validate
-- here, in a transaction of their own. The validation reads
-- `context_source_registrations` under `share update exclusive`.
-- ============================================================================
alter table context_source_registrations validate constraint chk_csr_location_members;

alter table context_source_registrations validate constraint chk_csr_observation_space_members;

alter table context_source_registrations validate constraint chk_csr_operation_space_members;
