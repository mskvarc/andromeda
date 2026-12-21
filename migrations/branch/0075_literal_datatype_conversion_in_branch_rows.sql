-- ============================================================================
-- 0075: Literal datatype conversion in branch rows
-- ============================================================================
-- Spec: ETSI GS CIM 009 v1.9.1 clauses 4.5.2 and 4.9
--
-- Converts the values the branch it runs in holds, the live branch or a
-- Snapshot's, with the functions of the tenant's
-- `literal_datatype_conversion` schema: in the current state, in history and
-- in the notification queue. A Property value or sub-attribute value whose
-- own datatype and `valueType` are both declared moves to the kind its own
-- datatype gives it, and a typed member of a structured value beside a
-- `valueType` takes the spelling its own datatype commits it in. No
-- modification time changes.
--
-- Codes:
--
--   current_attributes.attribute_kind: 1 Property, 7 ListProperty
--   current_attributes.value_kind: 2 string, 5 object, 10 declared-number,
--     11 declared-boolean
--   attribute_history.attribute_kind: 1 Property, 7 ListProperty
--   attribute_history.value_kind: 0 tombstone, 1 number, 2 string,
--     3 boolean, 5 object, 10 declared-number, 11 declared-boolean
--   sub_attribute.attribute_kind: 1 Property, 7 ListProperty
--   sub_attribute.value_kind: 2 string, 5 object, 10 declared-number,
--     11 declared-boolean
--   attribute_instance_record.attribute_kind: 1 Property, 7 ListProperty
--   attribute_instance_record.value_kind: 2 string, 5 object,
--     10 declared-number, 11 declared-boolean
--   temporal_attribute_streams.shape_mask: bit 0 a Property number, bit 1 a
--     Property string, bit 2 a Property Boolean
--
-- `sub_eq_keys` keys each value of a sub-attribute tree by the data type its
-- declarations give it, so every current row whose tree holds a value that
-- may read otherwise is listed in `sub_attribute_rekeys`, and the broker
-- writes its keys again when it opens the tenant. A row listed already stays
-- listed once.
--
-- A history row that moves from one kind to another moves its stream from
-- one recorded shape to another. Each such stream records again the Property
-- shapes its rows hold: a number (a number, a declared number, or a JSON
-- literal holding a number), a string (a string, or a JSON literal holding
-- one) and a Boolean (a Boolean, a declared Boolean, or a JSON literal
-- holding one).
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
-- streams holding a candidate into a variable first, and the bound on the
-- rows one statement may decompress is lifted.
-- ============================================================================
set local timescaledb.max_tuples_decompressed_per_dml_transaction = 0;

do $$
declare
    candidate_streams bigint[];
    shape_streams bigint[];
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

    update
        current_attributes as ca
    set
        value_kind = converted.converted_kind,
        value_number = converted.converted_number,
        value_string = case when octet_length(converted.converted_written) <= 2048 then
            converted.converted_written
        end,
        value_long_text = case when octet_length(converted.converted_written) > 2048 then
            converted.converted_written
        end,
        value_boolean = converted.converted_flag
    from (
        select
            candidate.entity_key,
            candidate.attribute_name_key,
            candidate.dataset_key,
            held.converted_kind,
            held.converted_number,
            held.converted_written,
            held.converted_flag
        from
            current_attributes as candidate
            cross join lateral literal_datatype_conversion.converted_scalar(candidate.value_kind, candidate.value_number, coalesce(candidate.value_string, candidate.value_long_text), candidate.value_boolean, literal_datatype_conversion.name_of(candidate.value_datatype_key), literal_datatype_conversion.name_of(candidate.value_type_key)) as held
        where
            candidate.attribute_kind = 1
            and candidate.value_kind in (2, 10, 11)
            and candidate.value_datatype_key is not null
            and candidate.value_type_key is not null) as converted
    where
        ca.entity_key = converted.entity_key
        and ca.attribute_name_key = converted.attribute_name_key
        and ca.dataset_key = converted.dataset_key
        and ca.value_kind <> converted.converted_kind;

    update
        current_attributes
    set
        value_object = literal_datatype_conversion.respelled(value_object)
    where
        attribute_kind in (1, 7)
        and value_kind = 5
        and value_type_key is not null
        and literal_datatype_conversion.respelled(value_object) is distinct from value_object;

    with converted as (
        update
            current_attributes
        set
            sub_attributes = literal_datatype_conversion.converted_elements(sub_attributes)
        where
            literal_datatype_conversion.tree_holds_candidate(sub_attributes)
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

    candidate_streams := array (
        select distinct
            stream_key
        from
            attribute_history
        where
            literal_datatype_conversion.is_candidate(attribute_kind, value_kind, value_datatype_key, value_type_key)
            or literal_datatype_conversion.tree_holds_candidate(sub_attributes));

    -- `attribute_history` has no key to join a converted row back by, so a
    -- candidate row is converted once to test whether its kind moves and once
    -- to set it.
    with converted as (
        update
            attribute_history
        set
            (value_kind,
                value_number,
                value_string,
                value_boolean) = (
                select
                    held.converted_kind,
                    held.converted_number,
                    held.converted_written,
                    held.converted_flag
                from
                    literal_datatype_conversion.converted_scalar(value_kind, value_number, value_string, value_boolean, literal_datatype_conversion.name_of(value_datatype_key), literal_datatype_conversion.name_of(value_type_key)) as held)
        where
            stream_key = any (candidate_streams)
            and attribute_kind = 1
            and value_kind in (2, 10, 11)
            and value_datatype_key is not null
            and value_type_key is not null
            and (
                select
                    held.converted_kind
                from
                    literal_datatype_conversion.converted_scalar(value_kind, value_number, value_string, value_boolean, literal_datatype_conversion.name_of(value_datatype_key), literal_datatype_conversion.name_of(value_type_key)) as held) <> value_kind
        returning
            stream_key
    )
    select
        array (
            select distinct
                stream_key
            from
                converted) into shape_streams;

    update
        attribute_history
    set
        value_object = literal_datatype_conversion.respelled(value_object)
    where
        stream_key = any (candidate_streams)
        and attribute_kind in (1, 7)
        and value_kind = 5
        and value_type_key is not null
        and literal_datatype_conversion.respelled(value_object) is distinct from value_object;

    update
        attribute_history
    set
        sub_attributes = literal_datatype_conversion.converted_elements(sub_attributes)
    where
        stream_key = any (candidate_streams)
        and literal_datatype_conversion.tree_holds_candidate(sub_attributes);

    update
        temporal_attribute_streams as streams
    set
        shape_mask = set_bit(set_bit(set_bit(streams.shape_mask, 0, shapes.number::integer), 1, shapes.string::integer), 2, shapes.flag::integer)
    from (
        select
            recorded.stream_key,
            bool_or(recorded.value_kind in (1, 10)
                or jsonb_typeof(recorded.literal) is not distinct from 'number') as number,
            bool_or(recorded.value_kind = 2
                or jsonb_typeof(recorded.literal) is not distinct from 'string') as string,
            bool_or(recorded.value_kind in (3, 11)
                or jsonb_typeof(recorded.literal) is not distinct from 'boolean') as flag
        from (
            select
                stream_key,
                value_kind,
                case when value_kind = 5 then
                    coalesce(
                        case when value_object ->> '@type' = '@json' then
                            value_object -> '@value'
                        end, value_object)
                end as literal
            from
                attribute_history
            where
                stream_key = any (shape_streams)
                and attribute_kind = 1
                and value_kind <> 0) as recorded
        group by
            recorded.stream_key) as shapes
    where
        streams.stream_key = shapes.stream_key;

    update
        notification_events
    set
        entity_snapshot = case when literal_datatype_conversion.state_holds_candidate(entity_snapshot) then
            literal_datatype_conversion.converted_state(entity_snapshot)
        else
            entity_snapshot
        end,
        previous_snapshot = case when literal_datatype_conversion.state_holds_candidate(previous_snapshot) then
            literal_datatype_conversion.converted_state(previous_snapshot)
        else
            previous_snapshot
        end
    where
        literal_datatype_conversion.state_holds_candidate(entity_snapshot)
        or literal_datatype_conversion.state_holds_candidate(previous_snapshot);
end
$$;
