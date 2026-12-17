-- ============================================================================
-- 0078: Durations as intervals validated
-- ============================================================================
-- The check that a registration declaring no `management` stores none of its
-- members, which now names `management_cache_duration_interval`, validates
-- here, in a transaction of its own. The validation reads
-- `context_source_registrations` under `share update exclusive`.
-- ============================================================================
alter table context_source_registrations validate constraint chk_csr_management_presence;
