-- ============================================================================
-- 0060: Instance updates checked for new attribute names
-- ============================================================================
-- The update check of the attribute name references of the live
-- `current_attributes`, those of its rows and those of every element of
-- `sub_attributes`, locks `for key share` only the names the updated rows
-- reference that the rows before the update did not, read from the two
-- transition tables of the statement. A key an old row of the statement
-- referenced was referenced, and checked, before the statement, and the
-- dictionary never deletes or re-keys a row. An update that keeps the names
-- of its rows, as a write restating a value does, locks no `attribute_names`
-- row and logs no lock record for it.
--
-- The insert check is unchanged.
-- ============================================================================
create function check_current_attribute_new_name_keys ()
    returns trigger
    language plpgsql
    as $$
declare
    name_keys integer[];
    locked_count bigint;
begin
    name_keys := array(
        (select written.attribute_name_key from new_rows written
         union
         select element.attribute_name_key from new_rows written cross join unnest(written.sub_attributes) element)
        except
        (select stored.attribute_name_key from old_rows stored
         union
         select element.attribute_name_key from old_rows stored cross join unnest(stored.sub_attributes) element));
    if cardinality(name_keys) = 0 then
        return null;
    end if;
    select count(*) into locked_count
    from (select from public.attribute_names named where named.attribute_name_key = any (name_keys) for key share) locked;
    if locked_count < cardinality(name_keys) then
        raise foreign_key_violation
        using message = 'current attribute of no attribute name', table = tg_table_name;
    end if;
    return null;
end
$$;

drop trigger trg_ca_name_keys_update on current_attributes;

create trigger trg_ca_name_keys_update
    after update on current_attributes referencing old table as old_rows new table as new_rows for each statement
    execute function check_current_attribute_new_name_keys ();
