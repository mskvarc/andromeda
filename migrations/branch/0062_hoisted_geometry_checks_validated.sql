-- ============================================================================
-- 0062: Hoisted geometry checks validated
-- ============================================================================
-- Codes:
--
--   current_attributes.value_kind: 4 geometry
--
-- The checks that admit the hoisted row of the geometry kind without a
-- geometry, and require it to hold none, validate here, in a transaction of
-- their own. Each validation reads `current_attributes` under
-- `share update exclusive`.
-- ============================================================================
alter table current_attributes validate constraint chk_ca_value_presence;

alter table current_attributes validate constraint chk_ca_value_kind_column;

alter table current_attributes validate constraint chk_ca_value_geometry_members;

alter table current_attributes validate constraint chk_ca_hoisted_geometry;
