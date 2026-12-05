-- ============================================================================
-- 0057: Sub-attribute rows to re-key
-- ============================================================================
-- Spec: ETSI GS CIM 009 v1.9.1 clauses 4.9 and 4.5.24.2
--
-- `sub_eq_keys` holds the clause 4.9 equality keys of every scalar value of
-- an instance's sub-attribute tree. A JSON literal is read by the JSON it
-- holds, which no `valueType` declares: a sub-attribute holding the literal
-- 5 has the key of the number 5, and a literal string in an array beside a
-- `valueType` naming a number or a time value has the key of a String. A
-- row whose keys a broker computed under another reading of a JSON literal
-- would answer a keyed `q` page otherwise than the walk that rechecks its
-- values.
--
-- A key is a hash the broker computes, so the broker writes the keys again
-- itself. This table lists the rows of the branch whose tree holds a JSON
-- literal, filled inside the migrator's transaction, before the broker
-- serves the schema: one pass over `current_attributes`, which reads
-- 1 000 000 rows, 200 000 of them holding a tree of two sub-attributes, in
-- about 0.2 s. When the broker opens the tenant it takes the listed rows in
-- batches, each in a transaction of its own that locks the rows it re-keys,
-- and removes each batch from the list. A row a write replaced in the
-- meantime holds keys the same code computed, and keying it again gives the
-- same keys. A Snapshot created later fills the list from empty relations,
-- and a clone copies the list beside the rows it lists.
-- ============================================================================
create table sub_attribute_rekeys (
    entity_key bigint not null,
    attribute_name_key integer not null,
    dataset_key text compression lz4 collate "C" not null,
    constraint pk_sub_attribute_rekeys primary key (entity_key, attribute_name_key, dataset_key),
    constraint chk_sub_attribute_rekeys_dataset_key_length check (octet_length(dataset_key) <= 1024)
);

insert into sub_attribute_rekeys (
    entity_key,
    attribute_name_key,
    dataset_key)
select
    ca.entity_key,
    ca.attribute_name_key,
    ca.dataset_key
from
    current_attributes as ca
where
    ca.sub_attributes is not null
    and exists (
        select
        from
            unnest(ca.sub_attributes) as s
        where
            s.value_object @> '{"@type": "@json"}'
            or s.value_object @> '[{"@type": "@json"}]');
