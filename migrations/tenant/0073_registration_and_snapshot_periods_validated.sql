-- ============================================================================
-- 0073: Registration and Snapshot periods validated
-- ============================================================================
-- The checks that hold `management_cooldown_milliseconds` and
-- `management_timeout_milliseconds` to a finite number greater than 0, and
-- the check that a registration declaring no `management` stores none of its
-- members, validate here, in a transaction of their own. The validation reads
-- `context_source_registrations` under `share update exclusive`.
-- ============================================================================
alter table context_source_registrations validate constraint chk_csr_management_presence;

alter table context_source_registrations validate constraint chk_csr_management_cooldown_milliseconds_positive;

alter table context_source_registrations validate constraint chk_csr_management_timeout_milliseconds_positive;
