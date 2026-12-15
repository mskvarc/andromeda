-- ============================================================================
-- 0059: Instance writes checked for new entities
-- ============================================================================
-- The checks of the Entity references of `current_attributes` lock
-- `for key share` only the Entities a statement's rows reference anew, and
-- return before they lock anything when there is none. An insert references
-- anew every Entity its rows name. An `INSERT ... ON CONFLICT DO UPDATE`
-- fires both checks, and the one whose transition table holds no row
-- returns at once.
--
-- An update of an attribute instance keeps its grain, so the Entity its row
-- references is the one it referenced before. The update check locks only the
-- Entities the updated rows reference that the rows before the update did
-- not, read from the two transition tables of the statement. A key an old row
-- of the statement referenced was referenced, and checked, before the
-- statement, and a deletion of its Entity removes the row the statement
-- updates, so it waits on the statement's row lock or leaves nothing to
-- update. An update that keeps every key locks no `entities` row and logs no
-- lock record for it.
--
-- The trigger's own schema names the Entities checked, so PostgreSQL plans
-- the lock each time a check reaches it.
-- ============================================================================
create function check_current_attribute_inserted_entities ()
    returns trigger
    language plpgsql
    as $$
declare
    entity_keys bigint[];
    locked_count bigint;
begin
    entity_keys := array(select distinct written.entity_key from new_rows written);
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

drop trigger trg_ca_entities_insert on current_attributes;

drop trigger trg_ca_entities_update on current_attributes;

drop function check_current_attribute_entities ();

create trigger trg_ca_entities_insert
    after insert on current_attributes referencing new table as new_rows for each statement
    execute function check_current_attribute_inserted_entities ();

create trigger trg_ca_entities_update
    after update on current_attributes referencing old table as old_rows new table as new_rows for each statement
    execute function check_current_attribute_new_entities ();
