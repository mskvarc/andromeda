-- ============================================================================
-- 0059: Instance updates checked for new entities
-- ============================================================================
-- An update of an attribute instance keeps its grain, so the Entity its row
-- references is the one it referenced before. The update check of the Entity
-- references of `current_attributes` locks `for key share` only the Entities
-- the updated rows reference that the rows before the update did not, read
-- from the two transition tables of the statement. A key an old row of the
-- statement referenced was referenced, and checked, before the statement, and
-- a deletion of its Entity removes the row the statement updates, so it waits
-- on the statement's row lock or leaves nothing to update. An update that
-- keeps every key locks no `entities` row and logs no lock record for it.
--
-- The insert check is unchanged. The trigger's own schema names the Entities
-- checked, as for the insert check.
-- ============================================================================
create function check_current_attribute_new_entities ()
    returns trigger
    language plpgsql
    as $$
declare
    entity_keys bigint[];
    locked_count bigint;
begin
    entity_keys := array(
        select written.entity_key from new_rows written
        except
        select stored.entity_key from old_rows stored);
    if cardinality(entity_keys) = 0 then
        return null;
    end if;
    execute format('select count(*) from (select from %I.entities where entity_key = any ($1) for key share) locked', tg_table_schema) into locked_count
    using entity_keys;
    if locked_count < cardinality(entity_keys) then
        raise foreign_key_violation
        using message = 'current attribute of no entity', table = tg_table_name;
    end if;
    return null;
end
$$;

drop trigger trg_ca_entities_update on current_attributes;

create trigger trg_ca_entities_update
    after update on current_attributes referencing old table as old_rows new table as new_rows for each statement
    execute function check_current_attribute_new_entities ();
