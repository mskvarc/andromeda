-- ============================================================================
-- 0058: JSON literal instances by attribute
-- ============================================================================
-- Spec: ETSI GS CIM 009 v1.9.1 clauses 4.5.2 and 4.9
--
-- A count that walks the selection reads each Attribute its `q` compares
-- without the Attribute's JSON literal readings while no current instance of
-- it holds a literal, behind a guard that asks for one such instance. The
-- guard is planned for its first row, from an estimate of the literals
-- PostgreSQL takes as independent of the Attribute. Asked through
-- `idx_ca_value_object` alone, it walks the grain index of an Attribute whose
-- 100 000 instances hold arrays and none a literal, 20 155 buffers and 41 ms
-- to find nothing. This index holds only the instances whose value is a JSON
-- literal, keyed by the Attribute, so the guard reads at most the literals of
-- its own Attribute: 2 buffers there, and 3 where half the instances hold
-- one.
--
-- The index is built inside the migrator's transaction, before the broker
-- serves the schema: one pass over the table, holding a lock that blocks
-- writes to it until the transaction commits.
--
-- Codes:
--
--   current_attributes.attribute_kind: 1 Property
-- ============================================================================
create index idx_ca_json_literal on current_attributes (attribute_name_key)
where
    attribute_kind = 1 and value_object @> '{"@type": "@json"}'::jsonb;
