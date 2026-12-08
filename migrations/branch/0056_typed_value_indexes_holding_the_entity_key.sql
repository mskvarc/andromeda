-- ============================================================================
-- 0056: Typed value indexes holding the entity key
-- ============================================================================
-- Spec: ETSI GS CIM 009 v1.9.1 clauses 4.9 and 4.22
--
-- A keyed page reads the Entity keys of a `q` term's standing instances
-- through the term's typed value index. The attribute and the value narrow
-- the entries, each instance is tested for its expiry, and a String, a Date
-- or a Time for its value kind. Each of the five typed value indexes
-- includes the Entity key and the expiry, and the string index the value
-- kind too, so the read takes them from the index and visits the table only
-- for an entry on a page changed since the last vacuum. Among 80 000
-- Vehicles the keys of the 8 672 `speed>107` instances read that way in
-- 0.6 ms, where a visit to the table for each takes 5.7 ms.
--
-- An included column turns off the deduplication of equal keys, so an index
-- whose values repeat, a boolean, a URI many instances name or a String
-- status, holds one entry per row instead of one posting list per value.
-- An included column is also one an index names, so an update that changes
-- an instance's `expires_at` alone is not heap-only, and adds an entry to
-- every index that holds the row.
--
-- The indexes are dropped and built again under their own names, keys and
-- predicates inside the migrator's transaction, before the broker serves the
-- schema, in one pass over the table for each. Dropping an index takes an
-- `access exclusive` lock on the table, which blocks its reads and writes
-- until the transaction commits.
-- ============================================================================
drop index idx_ca_value_number;

drop index idx_ca_value_string;

drop index idx_ca_value_boolean;

drop index idx_ca_value_date_time;

drop index idx_ca_value_uri;

-- One partial B-tree per typed column, led by the attribute key, for plans
-- that drive from the attribute side, each holding what a term's candidate
-- read tests beside the value.
create index idx_ca_value_number on current_attributes (attribute_name_key, value_number) include (entity_key, expires_at)
where
    value_number is not null;

create index idx_ca_value_string on current_attributes (attribute_name_key, value_string) include (entity_key, expires_at, value_kind)
where
    value_string is not null;

create index idx_ca_value_boolean on current_attributes (attribute_name_key, value_boolean) include (entity_key, expires_at)
where
    value_boolean is not null;

create index idx_ca_value_date_time on current_attributes (attribute_name_key, value_date_time) include (entity_key, expires_at)
where
    value_date_time is not null;

create index idx_ca_value_uri on current_attributes (attribute_name_key, value_uri) include (entity_key, expires_at)
where
    value_uri is not null;
