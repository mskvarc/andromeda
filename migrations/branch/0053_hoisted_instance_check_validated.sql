-- ============================================================================
-- 0053: Hoisted instance check validated
-- ============================================================================
-- The check that only a default instance is marked `is_hoisted` validates
-- here, in a transaction of its own. The validation's read of
-- `current_attributes` takes `share update exclusive`.
-- ============================================================================
alter table current_attributes validate constraint chk_ca_hoisted_instance;
