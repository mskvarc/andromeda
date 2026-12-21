-- ============================================================================
-- 0074: Literal datatype conversion
-- ============================================================================
-- Spec: ETSI GS CIM 009 v1.9.1 clauses 4.5.2 and 4.9
--
-- A literal's own datatype decides its data type and its spelling when the
-- broker recognises it, and the `valueType` beside it only when the literal
-- carries none or one the broker does not recognise. A Property value or
-- sub-attribute value held under the kind its `valueType` gave it is moved to
-- the kind its own datatype gives it: a string in the lexical space of its own
-- XSD numeric datatype moves to the declared number kind, one whose own
-- datatype is `xsd:boolean` to the declared Boolean kind, and a declared
-- number or Boolean whose own datatype is another recognised datatype returns
-- to the string kind in the spelling it was served in. A typed member of a
-- value held as structured JSON beside a `valueType` is spelled in the
-- canonical lexical form of its own datatype. The queues of the tenant are
-- converted here, the branch set then converts every branch, the live one and
-- each Snapshot's, and the tenant set then drops the functions. No
-- modification time changes, and no history row or notification is added.
--
-- Codes:
--
--   sub_attribute.attribute_kind: 1 Property, 7 ListProperty
--   sub_attribute.value_kind: 2 string, 5 object, 10 declared-number,
--     11 declared-boolean
--   attribute_instance_record.attribute_kind: 1 Property, 7 ListProperty
--   attribute_instance_record.value_kind: 2 string, 5 object,
--     10 declared-number, 11 declared-boolean
--   temporal_entry.entry_kind: 1 observation
--   temporal_entry.attribute_kind: 1 Property, 7 ListProperty
--   temporal_entry.value_kind: 2 string, 5 object, 10 declared-number,
--     11 declared-boolean
--
-- `data_type` answers 1 for a number, 2 for a Boolean, 3 for a String and 4
-- for a time value, the data type a recognised datatype gives a literal, and
-- NULL for a datatype the broker does not recognise. `number_spelling`
-- answers 1 for the plain decimal notation of `xsd:decimal` and the integer
-- datatypes and 2 for the number spelling of `xsd:float` and `xsd:double`.
--
-- The functions of schema `literal_datatype_conversion` serve this conversion
-- and the branch set's, and nothing else calls one. The two functions that
-- convert the queue composites serve this file alone, so they live in
-- `pg_temp` and the file drops them at its end.
-- ============================================================================
create schema literal_datatype_conversion;

-- The data type the datatype `datatype` gives a literal.
create function literal_datatype_conversion.data_type (datatype text)
    returns smallint
    language sql
    immutable
    parallel safe
    return case when datatype in ('http://www.w3.org/2001/XMLSchema#decimal', 'http://www.w3.org/2001/XMLSchema#integer', 'http://www.w3.org/2001/XMLSchema#long', 'http://www.w3.org/2001/XMLSchema#int', 'http://www.w3.org/2001/XMLSchema#short', 'http://www.w3.org/2001/XMLSchema#byte', 'http://www.w3.org/2001/XMLSchema#nonNegativeInteger', 'http://www.w3.org/2001/XMLSchema#positiveInteger', 'http://www.w3.org/2001/XMLSchema#nonPositiveInteger', 'http://www.w3.org/2001/XMLSchema#negativeInteger', 'http://www.w3.org/2001/XMLSchema#unsignedLong', 'http://www.w3.org/2001/XMLSchema#unsignedInt', 'http://www.w3.org/2001/XMLSchema#unsignedShort', 'http://www.w3.org/2001/XMLSchema#unsignedByte', 'http://www.w3.org/2001/XMLSchema#float', 'http://www.w3.org/2001/XMLSchema#double') then
        1
    when datatype = 'http://www.w3.org/2001/XMLSchema#boolean' then
        2
    when datatype in ('http://www.w3.org/2001/XMLSchema#string', 'http://www.w3.org/2001/XMLSchema#date', 'http://www.w3.org/2001/XMLSchema#time', 'http://www.w3.org/2001/XMLSchema#dateTime', 'http://www.w3.org/2001/XMLSchema#dateTimeStamp', 'http://www.w3.org/2001/XMLSchema#gYear', 'http://www.w3.org/2001/XMLSchema#gMonth', 'http://www.w3.org/2001/XMLSchema#gDay', 'http://www.w3.org/2001/XMLSchema#gYearMonth', 'http://www.w3.org/2001/XMLSchema#gMonthDay', 'http://www.w3.org/2001/XMLSchema#duration', 'http://www.w3.org/2001/XMLSchema#yearMonthDuration', 'http://www.w3.org/2001/XMLSchema#dayTimeDuration', 'http://www.w3.org/2001/XMLSchema#hexBinary', 'http://www.w3.org/2001/XMLSchema#base64Binary', 'http://www.w3.org/2001/XMLSchema#anyURI', 'http://www.w3.org/2001/XMLSchema#language', 'http://www.w3.org/2001/XMLSchema#normalizedString', 'http://www.w3.org/2001/XMLSchema#token', 'http://www.w3.org/2001/XMLSchema#NMTOKEN', 'http://www.w3.org/2001/XMLSchema#Name', 'http://www.w3.org/2001/XMLSchema#NCName', 'http://www.w3.org/1999/02/22-rdf-syntax-ns#langString', 'http://www.w3.org/1999/02/22-rdf-syntax-ns#JSON') then
        3
    when datatype in ('https://uri.etsi.org/ngsi-ld/DateTime', 'https://uri.etsi.org/ngsi-ld/Date', 'https://uri.etsi.org/ngsi-ld/Time') then
        4
    end;

-- The values the XSD integer datatype `datatype` admits: every integer for
-- `xsd:integer`, NULL for a datatype that is no integer datatype.
create function literal_datatype_conversion.integer_range (datatype text)
    returns numrange
    language sql
    immutable
    parallel safe
    return case datatype
    when 'http://www.w3.org/2001/XMLSchema#integer' then
        numrange(null, null)
    when 'http://www.w3.org/2001/XMLSchema#long' then
        numrange(-9223372036854775808, 9223372036854775807, '[]')
    when 'http://www.w3.org/2001/XMLSchema#int' then
        numrange(-2147483648, 2147483647, '[]')
    when 'http://www.w3.org/2001/XMLSchema#short' then
        numrange(-32768, 32767, '[]')
    when 'http://www.w3.org/2001/XMLSchema#byte' then
        numrange(-128, 127, '[]')
    when 'http://www.w3.org/2001/XMLSchema#nonNegativeInteger' then
        numrange(0, null)
    when 'http://www.w3.org/2001/XMLSchema#positiveInteger' then
        numrange(1, null)
    when 'http://www.w3.org/2001/XMLSchema#nonPositiveInteger' then
        numrange(null, 0, '(]')
    when 'http://www.w3.org/2001/XMLSchema#negativeInteger' then
        numrange(null, -1, '(]')
    when 'http://www.w3.org/2001/XMLSchema#unsignedLong' then
        numrange(0, 18446744073709551615, '[]')
    when 'http://www.w3.org/2001/XMLSchema#unsignedInt' then
        numrange(0, 4294967295, '[]')
    when 'http://www.w3.org/2001/XMLSchema#unsignedShort' then
        numrange(0, 65535, '[]')
    when 'http://www.w3.org/2001/XMLSchema#unsignedByte' then
        numrange(0, 255, '[]')
    end;

-- The spelling of the numeric datatype `datatype`, NULL for any other.
create function literal_datatype_conversion.number_spelling (datatype text)
    returns smallint
    language sql
    immutable
    parallel safe
    return case when datatype in ('http://www.w3.org/2001/XMLSchema#float', 'http://www.w3.org/2001/XMLSchema#double') then
        2
    when literal_datatype_conversion.data_type(datatype) = 1 then
        1
    end;

-- The expanded IRI the `entity_type_names` key `key` names.
create function literal_datatype_conversion.name_of (key integer)
    returns text
    language sql
    stable
    parallel safe
    return (
        select
            name
        from
            entity_type_names
        where
            entity_type_name_key = key);

-- The number the lexical form `written` of the XSD numeric datatype
-- `datatype` names, NULL when `written` lies outside the lexical space of
-- `datatype`, its value outside the datatype's range, or past what `numeric`
-- holds. `INF`, `-INF` and `NaN` belong to `xsd:float` and `xsd:double` alone
-- and are the `numeric` values `Infinity`, `-Infinity` and `NaN`. Its plans
-- are generic, and its `set` clause keeps any query from inlining it: a plan
-- made with a caller's values folds the cast of a text the validity test
-- refuses, and the cast then fails the statement.
create function literal_datatype_conversion.number_of (written text, datatype text)
    returns numeric
    language sql
    stable
    parallel safe
    set plan_cache_mode = force_generic_plan
    return case when datatype in ('http://www.w3.org/2001/XMLSchema#float', 'http://www.w3.org/2001/XMLSchema#double') then
        case when written = 'INF' then
            'Infinity'::numeric
        when written = '-INF' then
            '-Infinity'::numeric
        when written = 'NaN' then
            'NaN'::numeric
        when written ~ '^[+-]?([0-9]+(\.[0-9]*)?|\.[0-9]+)([eE][+-]?[0-9]+)?$'
            and pg_input_is_valid(written, 'numeric') then
            written::numeric
        end
    when datatype = 'http://www.w3.org/2001/XMLSchema#decimal' then
        case when written ~ '^[+-]?([0-9]+(\.[0-9]*)?|\.[0-9]+)$'
            and pg_input_is_valid(written, 'numeric') then
            written::numeric
        end
    when written ~ '^[+-]?[0-9]+$'
        and pg_input_is_valid(written, 'numeric') then
        case when written::numeric <@ literal_datatype_conversion.integer_range(datatype) then
            written::numeric
        end
    end;

-- The Boolean the `xsd:boolean` lexical form `written` names, NULL when it
-- names none.
create function literal_datatype_conversion.boolean_of (written text)
    returns boolean
    language sql
    immutable
    parallel safe
    return case when written in ('true', '1') then
        true
    when written in ('false', '0') then
        false
    end;

-- The finite non-zero `number` in the broker's number spelling. Its digits
-- are its significant digits and its scale the power of ten that divides
-- them. A value more than five zeros below the decimal point is written as
-- one digit, the rest after a point, `E` and the exponent; one with more
-- than fifteen zeros before the point as its digits, `e+` and the zeros;
-- every other in plain decimal notation.
create function literal_datatype_conversion.finite_floating_text (number numeric)
    returns text
    language sql
    immutable
    parallel safe
    return (
        select
            case when greatest(parts.scale - length(parts.digits), 0) > 5 then
                parts.sign || left(parts.digits, 1) || case when length(parts.digits) > 1 then
                    '.' || substr(parts.digits, 2)
                else
                    ''
                end || 'E' || (length(parts.digits) - parts.scale - 1)::text
            when greatest(0 - parts.scale, 0) > 15 then
                parts.sign || parts.digits || 'e+' || (0 - parts.scale)::text
            else
                trim_scale(number)::text
            end
        from (
            select
                case when number < 0 then
                    '-'
                else
                    ''
                end as sign,
                case when position('.' in plain.spelled) > 0 then
                    ltrim(split_part(plain.spelled, '.', 1) || split_part(plain.spelled, '.', 2), '0')
                else
                    rtrim(plain.spelled, '0')
                end as digits,
                case when position('.' in plain.spelled) > 0 then
                    length(split_part(plain.spelled, '.', 2))
                else
                    length(rtrim(plain.spelled, '0')) - length(plain.spelled)
                end as scale
            from (
                select
                    trim_scale(abs(number))::text as spelled) as plain) as parts);

-- `number` in the canonical lexical form of the spelling `spelling`: plain
-- decimal notation, or the broker's number spelling. A value beyond the
-- decimals is `INF`, `-INF` or `NaN` in either.
create function literal_datatype_conversion.declared_text (number numeric, spelling smallint)
    returns text
    language sql
    immutable
    parallel safe
    return case when number = 'NaN'::numeric then
        'NaN'
    when number = 'Infinity'::numeric then
        'INF'
    when number = '-Infinity'::numeric then
        '-INF'
    when number = 0 then
        '0'
    when spelling = 2 then
        literal_datatype_conversion.finite_floating_text(number)
    else
        trim_scale(number)::text
    end;

-- The text a literal written as `written` and declared as its own datatype
-- `datatype` is held in: a number or a Boolean in the canonical lexical form
-- of that datatype, any other literal as it is. A text held for a Boolean
-- under a numeric datatype names the number 1 or 0, the only texts both
-- datatypes admit.
create function literal_datatype_conversion.committed_text (written text, datatype text)
    returns text
    language sql
    stable
    parallel safe
    return case literal_datatype_conversion.data_type(datatype)
    when 1 then
        coalesce(literal_datatype_conversion.declared_text(literal_datatype_conversion.number_of(case written when 'true' then '1' when 'false' then '0' else written end, datatype), literal_datatype_conversion.number_spelling(datatype)), written)
    when 2 then
        coalesce(literal_datatype_conversion.boolean_of(written)::text, written)
    else
        written
    end;

-- `structured`, JSON held beside a `valueType`, with every typed member that
-- is a value of it spelled as its own datatype commits it: the members of an
-- array and of an `@list` object, at every depth. A node object is no value
-- of the `valueType`, and its members are left as they are. PL/pgSQL, as it
-- calls itself.
create function literal_datatype_conversion.respelled (structured jsonb)
    returns jsonb
    language plpgsql
    stable
    parallel safe
    as $$
begin
    if jsonb_typeof(structured) = 'array' then
        return (
            select
                coalesce(jsonb_agg(literal_datatype_conversion.respelled(member.item) order by member.position), '[]'::jsonb)
            from
                jsonb_array_elements(structured) with ordinality as member (item, position));
    end if;
    if jsonb_typeof(structured) = 'object' and structured ? '@list' then
        return jsonb_set(structured, '{@list}', literal_datatype_conversion.respelled(structured -> '@list'));
    end if;
    if jsonb_typeof(structured) = 'object' and jsonb_typeof(structured -> '@value') = 'string' and jsonb_typeof(structured -> '@type') = 'string' then
        return jsonb_set(structured, '{@value}', to_jsonb(literal_datatype_conversion.committed_text(structured ->> '@value', structured ->> '@type')));
    end if;
    return structured;
end
$$;

-- The value kind, number, text and Boolean that hold a value of the kind
-- `kind`, holding `number`, `written` or `flag`, whose own datatype is
-- `datatype` beside the `valueType` `value_type`, under the kind its own
-- datatype gives it. A string outside the lexical space or the range of its
-- own numeric datatype, and a number its own Boolean datatype reads no
-- Boolean from, are left as they are.
create function literal_datatype_conversion.converted_scalar (kind smallint, number numeric, written text, flag boolean, datatype text, value_type text, out converted_kind smallint, out converted_number numeric, out converted_written text, out converted_flag boolean)
    language sql
    stable
    parallel safe
    begin atomic
        select
            coalesce(moved.moved_kind, kind),
            case when moved.moved_kind is null then
                number
            else
                moved.read_number
            end,
            case when moved.moved_kind is null then
                written
            else
                moved.read_text
            end,
            case when moved.moved_kind is null then
                flag
            else
                moved.read_flag
            end
        from (
            select
                (
                    case when readings.read_number is not null then
                        10
                    when readings.read_flag is not null then
                        11
                    when readings.read_text is not null then
                        2
                    end)::smallint as moved_kind,
                readings.read_number,
                readings.read_text,
                readings.read_flag
            from (
                select
                    case when family.data_type = 1 and kind = 2 then
                        literal_datatype_conversion.number_of(written, datatype)
                    when family.data_type = 1 and kind = 11 then
                        literal_datatype_conversion.number_of(case when flag then '1' else '0' end, datatype)
                    end as read_number,
                    case when family.data_type = 2 and kind = 2 then
                        literal_datatype_conversion.boolean_of(written)
                    when family.data_type = 2 and kind = 10 then
                        case when number = 1 then true when number = 0 then false end
                    end as read_flag,
                    case when family.data_type = 3 and kind = 10 then
                        literal_datatype_conversion.declared_text(number, literal_datatype_conversion.number_spelling(value_type))
                    when family.data_type = 3 and kind = 11 then
                        flag::text
                    end as read_text
                from (
                    select
                        literal_datatype_conversion.data_type(datatype) as data_type) as family) as readings) as moved;
    end;

-- Whether a value of the family `attribute_kind` under the value kind
-- `value_kind`, declaring its own datatype as `datatype_key` beside the
-- `valueType` `value_type_key`, may read otherwise under its own datatype:
-- a Property scalar declaring both, or the structured value of a Property or
-- a `ListProperty` beside a `valueType`.
create function literal_datatype_conversion.is_candidate (attribute_kind smallint, value_kind smallint, datatype_key integer, value_type_key integer)
    returns boolean
    language sql
    immutable
    parallel safe
    return value_type_key is not null
    and ((attribute_kind = 1
            and value_kind in (2, 10, 11)
            and datatype_key is not null)
        or (attribute_kind in (1, 7)
            and value_kind = 5));

-- `element` with its value under the kind and in the spelling its own
-- datatype gives it. PL/pgSQL, as it replaces fields of a composite value.
create function literal_datatype_conversion.converted_element (element sub_attribute)
    returns sub_attribute
    language plpgsql
    stable
    parallel safe
    as $$
begin
    if not literal_datatype_conversion.is_candidate(element.attribute_kind, element.value_kind, element.value_datatype_key, element.value_type_key) then
        return element;
    end if;
    if element.value_kind = 5 then
        element.value_object := literal_datatype_conversion.respelled(element.value_object);
        return element;
    end if;
    select
        held.converted_kind,
        held.converted_number,
        held.converted_written,
        held.converted_flag into element.value_kind,
        element.value_number,
        element.value_string,
        element.value_boolean
    from
        literal_datatype_conversion.converted_scalar(element.value_kind, element.value_number, element.value_string, element.value_boolean, literal_datatype_conversion.name_of(element.value_datatype_key), literal_datatype_conversion.name_of(element.value_type_key)) as held;
    return element;
end
$$;

-- The sub-attributes `elements` of an instance, each converted, in their
-- order. `strict`, as the body would turn an absent tree into an empty one.
create function literal_datatype_conversion.converted_elements (elements sub_attribute[])
    returns sub_attribute[]
    language sql
    stable
    strict
    parallel safe
    return array (
        select
            literal_datatype_conversion.converted_element(elements[position])
        from
            generate_subscripts(elements, 1) as position
        order by
            position);

-- Whether the sub-attributes `elements` hold a candidate element.
create function literal_datatype_conversion.tree_holds_candidate (elements sub_attribute[])
    returns boolean
    language sql
    immutable
    parallel safe
    return exists (
        select
        from
            unnest(elements) as element
        where
            literal_datatype_conversion.is_candidate(element.attribute_kind, element.value_kind, element.value_datatype_key, element.value_type_key));

-- `instance` with its value, held in `value_string` or past its bound in
-- `value_long_text` when it is a string, and its sub-attributes converted.
-- PL/pgSQL, as it replaces fields of a composite value.
create function literal_datatype_conversion.converted_instance (instance attribute_instance_record)
    returns attribute_instance_record
    language plpgsql
    stable
    parallel safe
    as $$
begin
    if literal_datatype_conversion.is_candidate(instance.attribute_kind, instance.value_kind, instance.value_datatype_key, instance.value_type_key) then
        if instance.value_kind = 5 then
            instance.value_object := literal_datatype_conversion.respelled(instance.value_object);
        else
            select
                held.converted_kind,
                held.converted_number,
                case when octet_length(held.converted_written) <= 2048 then
                    held.converted_written
                end,
                case when octet_length(held.converted_written) > 2048 then
                    held.converted_written
                end,
                held.converted_flag into instance.value_kind,
                instance.value_number,
                instance.value_string,
                instance.value_long_text,
                instance.value_boolean
            from
                literal_datatype_conversion.converted_scalar(instance.value_kind, instance.value_number, coalesce(instance.value_string, instance.value_long_text), instance.value_boolean, literal_datatype_conversion.name_of(instance.value_datatype_key), literal_datatype_conversion.name_of(instance.value_type_key)) as held;
        end if;
    end if;
    instance.sub_attributes := literal_datatype_conversion.converted_elements(instance.sub_attributes);
    return instance;
end
$$;

-- The top-level instances `instances` of a state, each converted, in their
-- order. `strict`, as the body would turn an absent list into an empty one.
create function literal_datatype_conversion.converted_instances (instances attribute_instance_record[])
    returns attribute_instance_record[]
    language sql
    stable
    strict
    parallel safe
    return array (
        select
            literal_datatype_conversion.converted_instance(instances[position])
        from
            generate_subscripts(instances, 1) as position
        order by
            position);

-- `state` with every instance converted. PL/pgSQL, as it replaces a field of
-- a composite value.
create function literal_datatype_conversion.converted_state (state entity_state_record)
    returns entity_state_record
    language plpgsql
    stable
    parallel safe
    as $$
begin
    state.instances := literal_datatype_conversion.converted_instances(state.instances);
    return state;
end
$$;

-- Whether `state` holds a candidate value, as a top-level instance or among
-- the sub-attributes of one.
create function literal_datatype_conversion.state_holds_candidate (state entity_state_record)
    returns boolean
    language sql
    immutable
    parallel safe
    return exists (
        select
        from
            unnest((state).instances) as instance
        where
            literal_datatype_conversion.is_candidate(instance.attribute_kind, instance.value_kind, instance.value_datatype_key, instance.value_type_key)
            or literal_datatype_conversion.tree_holds_candidate(instance.sub_attributes));

-- A change a respond-async job owes with each of its states converted when
-- it holds a candidate. PL/pgSQL, as it replaces fields of a composite value.
create function pg_temp.converted_pending_change_event (event pending_change_event)
    returns pending_change_event
    language plpgsql
    stable
    parallel safe
    as $$
begin
    if literal_datatype_conversion.state_holds_candidate(event.entity_snapshot) then
        event.entity_snapshot := literal_datatype_conversion.converted_state(event.entity_snapshot);
    end if;
    if literal_datatype_conversion.state_holds_candidate(event.previous_snapshot) then
        event.previous_snapshot := literal_datatype_conversion.converted_state(event.previous_snapshot);
    end if;
    return event;
end
$$;

-- An entry of a temporal append intent with its value and its sub-attributes
-- converted. PL/pgSQL, as it replaces fields of a composite value.
create function pg_temp.converted_temporal_entry (entry temporal_entry)
    returns temporal_entry
    language plpgsql
    stable
    parallel safe
    as $$
begin
    if entry.entry_kind = 1 and literal_datatype_conversion.is_candidate(entry.attribute_kind, entry.value_kind, entry.value_datatype_key, entry.value_type_key) then
        if entry.value_kind = 5 then
            entry.value_object := literal_datatype_conversion.respelled(entry.value_object);
        else
            select
                held.converted_kind,
                held.converted_number,
                held.converted_written,
                held.converted_flag into entry.value_kind,
                entry.value_number,
                entry.value_string,
                entry.value_boolean
            from
                literal_datatype_conversion.converted_scalar(entry.value_kind, entry.value_number, entry.value_string, entry.value_boolean, literal_datatype_conversion.name_of(entry.value_datatype_key), literal_datatype_conversion.name_of(entry.value_type_key)) as held;
        end if;
    end if;
    entry.sub_attributes := literal_datatype_conversion.converted_elements(entry.sub_attributes);
    return entry;
end
$$;

update
    pending_side_effects
set
    events = array (
        select
            pg_temp.converted_pending_change_event(events[position])
        from
            generate_subscripts(events, 1) as position
        order by
            position)
    where
        exists (
            select
            from
                unnest(events) as queued
            where
                literal_datatype_conversion.state_holds_candidate(queued.entity_snapshot)
                or literal_datatype_conversion.state_holds_candidate(queued.previous_snapshot));

update
    temporal_append_intents
set
    entries = array (
        select
            pg_temp.converted_temporal_entry(entries[position])
        from
            generate_subscripts(entries, 1) as position
        order by
            position)
    where
        exists (
            select
            from
                unnest(entries) as entry
            where (entry.entry_kind = 1
                and literal_datatype_conversion.is_candidate(entry.attribute_kind, entry.value_kind, entry.value_datatype_key, entry.value_type_key))
            or literal_datatype_conversion.tree_holds_candidate(entry.sub_attributes));

drop function pg_temp.converted_pending_change_event, pg_temp.converted_temporal_entry;
