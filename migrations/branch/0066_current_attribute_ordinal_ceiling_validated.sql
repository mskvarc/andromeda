-- ============================================================================
-- 0066: Current attribute ordinal ceiling validated
-- ============================================================================
-- The check that bounds every `current_attributes.ordinal` below 2^30
-- validates here, in a transaction of its own. The validation reads
-- `current_attributes` under `share update exclusive`.
-- ============================================================================
alter table current_attributes validate constraint chk_ca_ordinal_ceiling;
