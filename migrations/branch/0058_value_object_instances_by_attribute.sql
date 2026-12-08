-- ============================================================================
-- 0058: Value object instances by attribute
-- ============================================================================
-- Spec: ETSI GS CIM 009 v1.9.1 clauses 4.5.2 and 4.9
--
-- A count that walks the selection reads each attribute its `q` compares
-- without the attribute's readings of `value_object` while no current
-- instance of it holds what they read, behind a guard with one probe per
-- attribute. An attribute whose terms read a structured value or a
-- `languageMap` is probed for an instance holding an Object value, one whose
-- terms read only a JSON literal for a Property instance holding a literal.
-- Each probe is planned for its first row. With `idx_ca_value_object` the
-- only index on `value_object`, the literal probe walks `pk_ca_grain` for an
-- attribute whose 100 000 instances hold arrays and none a literal, reading
-- 20 155 buffers in 41 ms to find nothing, and the Object probe reads every
-- Object instance of its attribute from that GIN index.
--
-- Codes:
--
--   current_attributes.attribute_kind: 1 Property
--   current_attributes.value_kind: 5 object
--
-- Each index here holds only the instances one probe asks for, keyed by the
-- attribute, `idx_ca_object_kind` those holding an Object value and
-- `idx_ca_json_literal` those holding a JSON literal. Only a Property's value
-- object is a JSON literal, so the literal index holds Property instances
-- alone, as the probe asks. A probe so reads at most what it asks for of its
-- own attribute. The Object probe reads 1 buffer under an attribute holding
-- Strings alone, and the literal probe 2 buffers where no literal is held and
-- 3 where half the instances hold one.
--
-- Both indexes are built inside the migrator's transaction, before the broker
-- serves the schema, in one pass over the table each, holding a lock that
-- blocks writes to it until the transaction commits.
-- ============================================================================
create index idx_ca_object_kind on current_attributes (attribute_name_key)
where
    value_kind = 5;

create index idx_ca_json_literal on current_attributes (attribute_name_key)
where
    attribute_kind = 1 and value_object @> '{"@type": "@json"}'::jsonb;
