-- ============================================================================
-- 0070: Encoded geometry conversion in branch rows
-- ============================================================================
-- Spec: ETSI GS CIM 009 v1.9.1 clauses 4.7.2 and 4.10
--
-- Converts the GeoProperty values written as JSON strings that the branch it
-- runs in holds, the live branch or a Snapshot's, with the functions of the
-- tenant's `encoded_geometry_conversion` schema: in the current state, in
-- history and in the notification queue. Each holds the geometry the string
-- encodes and the members a write keeps beside it, as a write of the same
-- geometry stores it. An instance row holds the geometry, its repaired form
-- where it is invalid and its great-circle reach where the reach extends
-- past its planar box. The hoisted default `location` row holds the geometry
-- alone, and its location row already holds the geometry the string parses
-- into. A sub-attribute and a queued instance hold the geometry. Only a row
-- that holds such a string is rewritten, and no modification time changes.
--
-- Codes:
--
--   current_attributes.attribute_kind: 3 GeoProperty
--   current_attributes.value_kind: 2 string, 4 geometry
--   sub_attribute.attribute_kind: 3 GeoProperty
--   sub_attribute.value_kind: 2 string, 4 geometry
--   attribute_instance_record.attribute_kind: 3 GeoProperty
--   attribute_instance_record.value_kind: 2 string, 4 geometry
--
-- `sub_eq_keys` keys a string element as its text and a geometry element not
-- at all, so every current row whose tree held such a string is listed in
-- `sub_attribute_rekeys`, and the broker writes its keys again when it opens
-- the tenant. A row listed already stays listed once.
--
-- The conversion runs in one block, which ends at once when the branch holds
-- no attribute instance, history row or queued event, and names no function
-- of the schema before that test. The tenant set drops the schema once every
-- branch is converted, and a Snapshot branch created after that runs this
-- file over relations that are still empty, so it never names a dropped
-- function. Every branch that holds a row takes this migration before the
-- schema is dropped.
--
-- A history chunk in the columnstore is decompressed only for the streams a
-- statement names as a bound value. A plain statement can name them only
-- through a subquery, which decompresses every batch, so the block reads the
-- streams holding such a string into a variable first, and the bound on the
-- rows one statement may decompress is lifted.
--
-- A `bbox` number is written in the shortest spelling that reads back as its
-- double, which the server writes only while `extra_float_digits` is above
-- zero.
-- ============================================================================
set local timescaledb.max_tuples_decompressed_per_dml_transaction = 0;

set local extra_float_digits = 1;

do $$
declare
    string_streams bigint[];
begin
    if not exists (
        select
        from
            current_attributes)
        and not exists (
            select
            from
                attribute_history)
        and not exists (
            select
            from
                notification_events) then
        return;
    end if;

    with converted as (
        update
            current_attributes as ca
        set
            value_kind = 4,
            value_geometry = case when ca.is_hoisted then
                null
            else
                encoded.geometry
            end,
            value_geometry_valid = case when ca.is_hoisted then
                null
            else
                encoded_geometry_conversion.valid_of(encoded.geometry)
            end,
            value_geometry_reach = case when ca.is_hoisted then
                null
            else
                encoded_geometry_conversion.reach_of(encoded.geometry)
            end,
            hoisted_geometry = case when ca.is_hoisted then
                encoded.geometry
            end,
            value_geometry_members = encoded_geometry_conversion.members_of(encoded.written),
            value_string = null,
            value_long_text = null,
            value_language = null,
            value_datatype_key = null,
            sub_attributes = encoded_geometry_conversion.converted_elements(ca.sub_attributes)
        -- The subquery reads each string once: `offset 0` keeps it from being
        -- pulled up, where the geometry it parses would be parsed again for
        -- each of the three columns derived from it.
        from (
            select
                entity_key,
                attribute_name_key,
                dataset_key,
                coalesce(value_string, value_long_text) as written,
                encoded_geometry_conversion.geometry_of(coalesce(value_string, value_long_text)) as geometry,
                exists (
                    select
                    from
                        unnest(sub_attributes) as element
                    where
                        element.attribute_kind = 3
                        and element.value_kind = 2) as tree_holds_string
            from
                current_attributes
            where
                attribute_kind = 3
                and value_kind = 2
            offset 0) as encoded
        where
            ca.entity_key = encoded.entity_key
            and ca.attribute_name_key = encoded.attribute_name_key
            and ca.dataset_key = encoded.dataset_key
        returning
            ca.entity_key,
            ca.attribute_name_key,
            ca.dataset_key,
            encoded.tree_holds_string
    )
    insert into sub_attribute_rekeys (
        entity_key,
        attribute_name_key,
        dataset_key)
    select
        entity_key,
        attribute_name_key,
        dataset_key
    from
        converted
    where
        tree_holds_string
    on conflict
        do nothing;

    with converted as (
        update
            current_attributes
        set
            sub_attributes = encoded_geometry_conversion.converted_elements(sub_attributes)
        where
            exists (
                select
                from
                    unnest(sub_attributes) as element
                where
                    element.attribute_kind = 3
                    and element.value_kind = 2)
        returning
            entity_key,
            attribute_name_key,
            dataset_key
    )
    insert into sub_attribute_rekeys (
        entity_key,
        attribute_name_key,
        dataset_key)
    select
        entity_key,
        attribute_name_key,
        dataset_key
    from
        converted
    on conflict
        do nothing;

    string_streams := array (
        select distinct
            stream_key
        from
            attribute_history
        where
            exists (
                select
                from
                    unnest(sub_attributes) as element
                where
                    element.attribute_kind = 3
                    and element.value_kind = 2));

    update
        attribute_history
    set
        sub_attributes = encoded_geometry_conversion.converted_elements(sub_attributes)
    where
        stream_key = any (string_streams)
        and exists (
            select
            from
                unnest(sub_attributes) as element
            where
                element.attribute_kind = 3
                and element.value_kind = 2);

    update
        notification_events
    set
        entity_snapshot = case when encoded_geometry_conversion.state_holds_string(entity_snapshot) then
            encoded_geometry_conversion.converted_state(entity_snapshot)
        else
            entity_snapshot
        end,
        previous_snapshot = case when encoded_geometry_conversion.state_holds_string(previous_snapshot) then
            encoded_geometry_conversion.converted_state(previous_snapshot)
        else
            previous_snapshot
        end
    where
        encoded_geometry_conversion.state_holds_string(entity_snapshot)
        or encoded_geometry_conversion.state_holds_string(previous_snapshot);
end
$$;
