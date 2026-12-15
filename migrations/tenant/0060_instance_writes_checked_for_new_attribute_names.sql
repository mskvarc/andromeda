-- ============================================================================
-- 0060: Instance writes checked for new attribute names
-- ============================================================================
-- The checks of the attribute name references of the live
-- `current_attributes`, those of its rows and those of every element of
-- `sub_attributes`, lock `for key share` only the names a statement's rows
-- reference anew, and return before they read `attribute_names` when there
-- is none. An insert references anew every name its rows name, and returns
-- at once when its transition table holds no row. An update references anew
-- the names its rows reference that the rows before the update did not, read
-- from the two transition tables of the statement. A key an old row of the
-- statement referenced was referenced, and checked, before the statement,
-- and the dictionary never deletes or re-keys a row. An update that keeps the
-- names of its rows, as a write restating a value does, takes no lock on
-- `attribute_names`, neither on the relation nor on a row, and logs no lock
-- record.
--
-- Each check reads the names and locks them in one statement that neither
-- binds nor assigns a PL/pgSQL variable. PostgreSQL plans such a statement
-- once per session whatever the plan cache mode of the writing transaction,
-- where under `force_custom_plan` it plans one that binds or assigns a
-- variable on every call. That statement locks the relation even when no
-- name is left to lock, so the update check first reads whether its rows
-- add a name from the transition tables alone.
-- ============================================================================
create function check_current_attribute_inserted_name_keys ()
    returns trigger
    language plpgsql
    as $$
declare
    name_count bigint;
    locked_count bigint;
begin
    if not exists (select from new_rows) then
        return null;
    end if;
    with written_names as (
        select written.attribute_name_key from new_rows written
        union
        select element.attribute_name_key from new_rows written cross join unnest(written.sub_attributes) element)
    select count(*), (
        select count(*)
        from (select from public.attribute_names named where named.attribute_name_key = any (array(select written_names.attribute_name_key from written_names)) for key share) locked)
    into name_count, locked_count
    from written_names;
    if locked_count < name_count then
        raise foreign_key_violation
        using message = 'current attribute of no attribute name', table = tg_table_name;
    end if;
    return null;
end
$$;

create function check_current_attribute_new_name_keys ()
    returns trigger
    language plpgsql
    as $$
declare
    name_count bigint;
    locked_count bigint;
begin
    if not exists (
        (select written.attribute_name_key from new_rows written
         union
         select element.attribute_name_key from new_rows written cross join unnest(written.sub_attributes) element)
        except
        (select stored.attribute_name_key from old_rows stored
         union
         select element.attribute_name_key from old_rows stored cross join unnest(stored.sub_attributes) element)) then
        return null;
    end if;
    with added_names as (
        (select written.attribute_name_key from new_rows written
         union
         select element.attribute_name_key from new_rows written cross join unnest(written.sub_attributes) element)
        except
        (select stored.attribute_name_key from old_rows stored
         union
         select element.attribute_name_key from old_rows stored cross join unnest(stored.sub_attributes) element))
    select count(*), (
        select count(*)
        from (select from public.attribute_names named where named.attribute_name_key = any (array(select added_names.attribute_name_key from added_names)) for key share) locked)
    into name_count, locked_count
    from added_names;
    if locked_count < name_count then
        raise foreign_key_violation
        using message = 'current attribute of no attribute name', table = tg_table_name;
    end if;
    return null;
end
$$;

drop trigger trg_ca_name_keys_insert on current_attributes;

drop trigger trg_ca_name_keys_update on current_attributes;

drop function check_current_attribute_name_keys ();

create trigger trg_ca_name_keys_insert
    after insert on current_attributes referencing new table as new_rows for each statement
    execute function check_current_attribute_inserted_name_keys ();

create trigger trg_ca_name_keys_update
    after update on current_attributes referencing old table as old_rows new table as new_rows for each statement
    execute function check_current_attribute_new_name_keys ();
