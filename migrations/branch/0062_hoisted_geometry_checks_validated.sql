-- ============================================================================
-- 0062: Hoisted geometry checks validated
-- ============================================================================
-- Codes:
--
--   current_attributes.value_kind: 1 number, 2 string, 3 boolean,
--     4 geometry, 5 object, 6 date-time, 7 uri, 8 date, 9 time,
--     10 declared-number, 11 declared-boolean
--
-- The checks that place the written geometry of the hoisted row in
-- `hoisted_geometry` and every other row's in `value_geometry`, and that hold
-- `hoisted_geometry` to the form a stored geometry takes, validate here, in a
-- transaction of their own. Each validation reads `current_attributes` under
-- `share update exclusive`.
-- ============================================================================
alter table current_attributes validate constraint chk_ca_value_presence;

alter table current_attributes validate constraint chk_ca_value_kind_column;

alter table current_attributes validate constraint chk_ca_value_geometry_members;

alter table current_attributes validate constraint chk_ca_hoisted_geometry;

alter table current_attributes validate constraint chk_ca_hoisted_geometry_form;
