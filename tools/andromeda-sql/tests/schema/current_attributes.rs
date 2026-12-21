//! The shape of `current_attributes` and its statement-level references.
//!
//! The grain, the value placement, the partial value indexes, the sub-attribute
//! key column and its index and the triggers that stand in for foreign keys are
//! what every reader and writer of the relation relies on, so their declared
//! text is pinned here.

use crate::repository::{PinError, constraint, constraint_definition, function_definition, index_definition, schema, trigger, written};
use andromeda_sql::{
    declared_schema::{DeclaredSchema, ResolvedType, column::ColumnSource, constraint::ConstraintKind, declared_type::BuiltinType},
    migration_set::MigrationSet,
};
use pretty_assertions::assert_eq;

/// The relation the tests describe.
const TABLE: &str = "current_attributes";

/// Every typed value column, each the one `value_kind` pins.
const VALUE_COLUMNS: [&str; 9] = [
    "value_number",
    "value_string",
    "value_boolean",
    "value_geometry",
    "value_object",
    "value_date_time",
    "value_uri",
    "value_long_text",
    "value_long_uri",
];

/// The column the hoisted row holds its written geometry in, which no index
/// names.
const HOISTED_GEOMETRY: &str = "hoisted_geometry";

/// The value kind codes and the columns each may populate.
const VALUE_KIND_COLUMNS: [(u8, &[&str]); 9] = [
    (1, &["value_number"]),
    (2, &["value_string", "value_long_text"]),
    (3, &["value_boolean"]),
    (4, &["value_geometry", HOISTED_GEOMETRY]),
    (5, &["value_object"]),
    (6, &["value_date_time"]),
    (7, &["value_uri", "value_long_uri"]),
    (8, &["value_string"]),
    (9, &["value_string"]),
];

/// The fields of `relation`, each as `(name, type)`, but `excluded`.
fn fields<'schema>(schema: &'schema DeclaredSchema, relation: &str, excluded: &[&str]) -> Vec<(&'schema str, String)> {
    schema
        .columns()
        .iter()
        .filter(|column| column.relation() == relation && !excluded.contains(&column.name()))
        .map(|column| (column.name(), column.data_type().written()))
        .collect()
}

/// An instance holds as many sub-attribute instances as the value budgets
/// admit, so an element's parent position is an `integer`: a `smallint`
/// would refuse the 32,768th.
#[test]
fn an_element_names_its_parent_by_an_integer_position() -> Result<(), PinError> {
    let schema = schema()?;
    let first = schema
        .columns()
        .iter()
        .find(|column| column.relation() == "sub_attribute" && column.source() == ColumnSource::CompositeType)
        .ok_or_else(|| PinError::Missing("sub_attribute".to_owned()))?;
    assert_eq!(
        (first.name(), schema.resolve(first.data_type())),
        (
            "parent",
            ResolvedType::Builtin {
                element: BuiltinType::Int4,
                array: false
            }
        )
    );
    Ok(())
}

/// A queue holds an Entity's state as `attribute_instance_record`s, which
/// decode as `current_attributes` rows do: the record is the table's columns
/// but `entity_key` and the `sub_eq_keys`, `value_geometry_valid`,
/// `value_geometry_reach`, `is_hoisted` and `hoisted_geometry` a write
/// derives from the instance and its grain, in order and with the same types.
/// The record holds every geometry in `value_geometry`.
#[test]
fn an_instance_record_declares_the_current_attributes_columns_in_order() -> Result<(), PinError> {
    let schema = schema()?;
    let derived = [
        "entity_key",
        "sub_eq_keys",
        "value_geometry_valid",
        "value_geometry_reach",
        "is_hoisted",
        "hoisted_geometry",
    ];
    let record = fields(&schema, "attribute_instance_record", &derived);
    assert!(!record.is_empty(), "no migration declares attribute_instance_record");
    assert_eq!(record, fields(&schema, TABLE, &derived));
    Ok(())
}

/// Every row holds one value column, the one its kind pins; the hoisted row
/// of the geometry kind holds its geometry in `hoisted_geometry` and nothing
/// in the columns the instance geometry indexes name, and every other row of
/// that kind holds it in `value_geometry`.
#[test]
fn every_value_kind_pins_exactly_one_column() -> Result<(), PinError> {
    let schema = schema()?;
    let presence = constraint_definition(&schema, "chk_ca_value_presence")?;
    let values = VALUE_COLUMNS.join(", ");
    assert_eq!(presence, format!("check (num_nonnulls({values}, {HOISTED_GEOMETRY}) = 1) not valid"));
    let placement = constraint_definition(&schema, "chk_ca_value_kind_column")?;
    for (code, columns) in VALUE_KIND_COLUMNS {
        let arm = match columns {
            [column] => format!("(value_kind = {code} and {column} is not null)"),
            many => format!("(value_kind = {code} and num_nonnulls({}) = 1)", many.join(", ")),
        };
        assert!(placement.contains(&arm), "value kind {code} pins no column: {placement}");
    }
    assert_eq!(
        constraint_definition(&schema, "chk_ca_hoisted_geometry")?,
        "check ((hoisted_geometry is null or (is_hoisted and value_kind = 4)) and (not is_hoisted or num_nonnulls(value_geometry, value_geometry_valid, value_geometry_reach) = 0)) not valid"
    );
    assert_eq!(
        constraint_definition(&schema, "chk_ca_hoisted_geometry_form")?,
        "check (hoisted_geometry is null or (st_srid(hoisted_geometry) = 4326 and st_zmflag(hoisted_geometry) in (0, 2))) not valid"
    );
    // A hoisted row of the string kind holds a clause 4.7.2 geometry string
    // and no members; a row of the geometry kind keeps its members beside the
    // geometry, in whichever column it holds it.
    assert_eq!(
        constraint_definition(&schema, "chk_ca_value_geometry_members")?,
        "check (value_geometry_members is null or (num_nonnulls(value_geometry, hoisted_geometry) = 1 and jsonb_typeof(value_geometry_members) = 'object')) not valid"
    );
    for checked in [
        "chk_ca_value_presence",
        "chk_ca_value_kind_column",
        "chk_ca_value_geometry_members",
        "chk_ca_hoisted_geometry",
        "chk_ca_hoisted_geometry_form",
    ] {
        assert!(
            schema
                .validations()
                .iter()
                .any(|validation| validation.table() == TABLE && validation.name() == checked),
            "no migration validates {checked}"
        );
    }
    assert!(!placement.contains("value_kind = 0"), "the tombstone never appears: {placement}");
    for (code, column) in [(10, "value_number"), (11, "value_boolean")] {
        let arm = format!("(value_kind = {code} and {column} is not null and num_nonnulls(value_datatype_key, value_type_key) > 0)");
        assert!(placement.contains(&arm), "declared value kind {code} pins no column and datatype: {placement}");
    }
    assert!(!placement.contains("value_kind = 12"), "there are eleven value kinds: {placement}");
    Ok(())
}

/// The grain is the primary key. Its `datasetId` member is never NULL, the
/// empty string standing for the default instance, so it compares with plain
/// equality.
#[test]
fn the_grain_is_entity_attribute_and_dataset() -> Result<(), PinError> {
    let schema = schema()?;
    assert_eq!(constraint(&schema, "pk_ca_grain")?.kind(), ConstraintKind::PrimaryKey);
    assert_eq!(
        constraint_definition(&schema, "pk_ca_grain")?,
        "primary key (entity_key, attribute_name_key, dataset_key)"
    );
    let dataset_key = schema
        .columns()
        .iter()
        .find(|column| column.relation() == TABLE && column.name() == "dataset_key")
        .ok_or_else(|| PinError::Missing("current_attributes.dataset_key".to_owned()))?;
    assert!(dataset_key.is_not_null(), "the grain key is never NULL");
    assert!(
        schema
            .columns()
            .iter()
            .all(|column| column.relation() != TABLE || column.name() != "dataset_id"),
        "no nullable dataset column stands beside the key"
    );
    Ok(())
}

#[test]
fn every_value_index_is_partial_on_its_column() -> Result<(), PinError> {
    let schema = schema()?;
    let value_indexes: Vec<_> = schema.indexes().iter().filter(|index| index.name().starts_with("idx_ca_value_")).collect();
    assert_eq!(value_indexes.len(), 11, "{value_indexes:#?}");
    for index in value_indexes {
        let column = index
            .name()
            .strip_prefix("idx_ca_")
            .map_or_default(|column| column.strip_suffix("_trgm").unwrap_or(column));
        assert!(VALUE_COLUMNS.contains(&column), "{} keys no value column", index.name());
        let definition = written(&schema, index.origin(), index.definition());
        assert!(definition.starts_with(&format!("on {TABLE} ")), "{definition}");
        assert!(definition.contains(&format!(" where {column} is not null")), "{definition}");
    }
    Ok(())
}

/// A term's candidate read tests the instance's expiry (clause 4.22) and, for
/// a String, a Date or a Time, its value kind beside the value, so each typed
/// B-tree holds them and the Entity key, and the read stays index-only. No
/// other value index includes a column.
#[test]
fn the_typed_value_indexes_hold_the_entity_key_and_expiry() -> Result<(), PinError> {
    let schema = schema()?;
    for (column, included) in [
        ("value_number", "entity_key, expires_at"),
        ("value_string", "entity_key, expires_at, value_kind"),
        ("value_boolean", "entity_key, expires_at"),
        ("value_date_time", "entity_key, expires_at"),
        ("value_uri", "entity_key, expires_at"),
    ] {
        assert_eq!(
            index_definition(&schema, &format!("idx_ca_{column}"))?,
            format!("on {TABLE} (attribute_name_key, {column}) include ({included}) where {column} is not null")
        );
    }
    for index in [
        "idx_ca_value_string_trgm",
        "idx_ca_value_long_text",
        "idx_ca_value_long_text_trgm",
        "idx_ca_value_long_uri",
        "idx_ca_value_object",
        "idx_ca_value_geometry",
    ] {
        let definition = index_definition(&schema, index)?;
        assert!(!definition.contains(" include "), "{definition}");
    }
    Ok(())
}

/// Every geo-query reads the default `location` instance hoisted from its
/// location row, so neither instance geometry index holds it, and its row
/// holds nothing in the columns they name for a move to change.
#[test]
fn the_instance_geometry_indexes_leave_the_hoisted_instance_out() -> Result<(), PinError> {
    let schema = schema()?;
    assert_eq!(
        index_definition(&schema, "idx_ca_value_geometry")?,
        format!(
            "on {TABLE} using gist (attribute_name_key, coalesce(value_geometry_reach, value_geometry_valid, value_geometry)) where value_geometry is not null and not is_hoisted"
        )
    );
    assert_eq!(
        index_definition(&schema, "idx_ca_entity_geometry")?,
        format!("on {TABLE} (attribute_name_key, entity_key) where value_geometry is not null and not is_hoisted")
    );
    Ok(())
}

/// PostgreSQL rewrites a row heap-only only when no column an index names
/// changes, in its keys, its expressions, its included columns or its
/// predicate, so no index and no key constraint of the relation may name the
/// column a move of the hoisted row rewrites.
#[test]
fn no_index_names_the_hoisted_geometry() -> Result<(), PinError> {
    let schema = schema()?;
    let column = schema
        .columns()
        .iter()
        .find(|column| column.relation() == TABLE && column.name() == HOISTED_GEOMETRY)
        .ok_or_else(|| PinError::Missing(format!("{TABLE}.{HOISTED_GEOMETRY}")))?;
    assert_eq!(written(&schema, column.origin(), column.definition()), "geometry compression lz4");
    let indexes: Vec<_> = schema.indexes().iter().filter(|index| index.table() == TABLE).collect();
    assert!(!indexes.is_empty(), "no migration indexes {TABLE}");
    for index in indexes {
        assert!(
            !index.referenced_columns().iter().chain(index.included()).any(|named| named == HOISTED_GEOMETRY),
            "{} names {HOISTED_GEOMETRY}",
            index.name()
        );
    }
    for keyed in schema.constraints().iter().filter(|constraint| {
        constraint.table() == TABLE
            && matches!(
                constraint.kind(),
                ConstraintKind::PrimaryKey | ConstraintKind::Unique | ConstraintKind::Exclusion
            )
    }) {
        assert!(
            !keyed.columns().iter().any(|named| named == HOISTED_GEOMETRY),
            "{keyed:?} names {HOISTED_GEOMETRY}"
        );
    }
    Ok(())
}

/// The mark follows from the grain alone, so a row is never without it, and
/// only a default instance carries it.
#[test]
fn only_a_default_instance_is_marked_hoisted() -> Result<(), PinError> {
    let schema = schema()?;
    let hoisted = schema
        .columns()
        .iter()
        .find(|column| column.relation() == TABLE && column.name() == "is_hoisted")
        .ok_or_else(|| PinError::Missing("current_attributes.is_hoisted".to_owned()))?;
    assert_eq!(written(&schema, hoisted.origin(), hoisted.definition()), "boolean not null default false");
    assert_eq!(
        constraint_definition(&schema, "chk_ca_hoisted_instance")?,
        "check (not is_hoisted or dataset_key = '') not valid"
    );
    assert!(
        schema
            .validations()
            .iter()
            .any(|validation| validation.table() == TABLE && validation.name() == "chk_ca_hoisted_instance"),
        "no migration validates chk_ca_hoisted_instance"
    );
    Ok(())
}

/// A `location` geo-query reads its `datasetId` instances apart from the
/// default ones, which it reads hoisted.
#[test]
fn the_dataset_geometry_index_holds_only_instances_with_a_dataset() -> Result<(), PinError> {
    let schema = schema()?;
    assert_eq!(
        index_definition(&schema, "idx_ca_dataset_value_geometry")?,
        format!(
            "on {TABLE} using gist (attribute_name_key, coalesce(value_geometry_reach, value_geometry_valid, value_geometry)) where value_geometry is not null and dataset_key <> ''"
        )
    );
    Ok(())
}

#[test]
fn the_sub_attribute_key_index_is_partial_and_off_the_pending_list() -> Result<(), PinError> {
    let schema = schema()?;
    assert_eq!(
        index_definition(&schema, "idx_ca_sub_eq_keys")?,
        "on current_attributes using gin (sub_eq_keys) with (fastupdate = off) where sub_eq_keys is not null"
    );
    Ok(())
}

/// The most common pairs are what a probe naming one value kind of one
/// Attribute is priced from.
#[test]
fn the_attribute_value_kind_statistics_keep_the_most_common_pairs() -> Result<(), PinError> {
    let schema = schema()?;
    let statistics = schema
        .statistics()
        .iter()
        .find(|statistics| statistics.name() == "stx_ca_attribute_value_kind")
        .ok_or_else(|| PinError::Missing("stx_ca_attribute_value_kind".to_owned()))?;
    assert_eq!(
        written(&schema, statistics.origin(), statistics.definition()),
        "(dependencies, ndistinct, mcv) on attribute_name_key, value_kind from current_attributes"
    );
    Ok(())
}

/// A row without a keyed value stores NULL, which the partial index leaves
/// out, never an empty array it would index.
#[test]
fn the_sub_attribute_keys_are_null_or_non_empty() -> Result<(), PinError> {
    let schema = schema()?;
    assert_eq!(
        constraint_definition(&schema, "chk_ca_sub_eq_keys_not_empty")?,
        "check (cardinality(sub_eq_keys) > 0)"
    );
    Ok(())
}

/// The keys are a plain column, so ANALYZE gathers its element statistics and
/// no object or function in the database computes them.
#[test]
fn no_statistics_object_or_function_computes_the_sub_attribute_keys() -> Result<(), PinError> {
    let schema = schema()?;
    assert!(!schema.statistics().iter().any(|statistics| statistics.name() == "stx_ca_sub_eq_keys"));
    for name in ["sub_eq_keys", "sub_eq_query_key", "sub_path_hash"] {
        assert!(!schema.functions().iter().any(|function| function.name().name() == name), "{name} is declared");
    }
    Ok(())
}

/// Concurrent writers queue on the posting pages of trigrams the strings of
/// one attribute share, so the string trigram index takes its inserts on a
/// pending list, bounded so a writer's flush and a read's scan stay short.
#[test]
fn the_string_trigram_index_is_on_a_bounded_pending_list() -> Result<(), PinError> {
    let schema = schema()?;
    assert_eq!(
        index_definition(&schema, "idx_ca_value_string_trgm")?,
        "on current_attributes using gin (attribute_name_key int4_ops, value_string collate \"default\" gin_trgm_ops) with (fastupdate = on, gin_pending_list_limit = 64) where value_string is not null"
    );
    Ok(())
}

/// One long value yields about a thousand trigram keys, which would overflow
/// the bound alone.
#[test]
fn the_long_text_trigram_and_object_indexes_stay_off_the_pending_list() -> Result<(), PinError> {
    let schema = schema()?;
    for name in ["idx_ca_value_long_text_trgm", "idx_ca_value_object"] {
        let definition = index_definition(&schema, name)?;
        assert!(definition.contains(" with (fastupdate = off) "), "{name}: {definition}");
    }
    Ok(())
}

#[test]
fn instance_references_are_checked_per_statement() -> Result<(), PinError> {
    let schema = schema()?;
    assert!(
        !schema
            .constraints()
            .iter()
            .any(|constraint| constraint.table() == TABLE && constraint.kind() == ConstraintKind::ForeignKey),
        "current_attributes declares a foreign key"
    );
    // An update keeps its grain, so its check reads both transition tables and
    // locks only the keys the rows reference anew.
    for (what, inserting, updating) in [
        ("entities", "check_current_attribute_inserted_entities", "check_current_attribute_new_entities"),
        (
            "name_keys",
            "check_current_attribute_inserted_name_keys",
            "check_current_attribute_new_name_keys",
        ),
    ] {
        for (event, tables, checking) in [
            ("insert", "new table as new_rows", inserting),
            ("update", "old table as old_rows new table as new_rows", updating),
        ] {
            let declared = trigger(&schema, &format!("trg_ca_{what}_{event}"))?;
            assert_eq!(declared.table(), TABLE);
            assert_eq!(
                written(&schema, declared.origin(), declared.definition()),
                format!("after {event} on {TABLE} referencing {tables} for each statement execute function {checking} ()")
            );
        }
        let anew = function_definition(&schema, updating)?;
        assert!(anew.contains("except"), "{updating} locks every key it reads: {anew}");
    }
    for checking in ["check_current_attribute_inserted_entities", "check_current_attribute_new_entities"] {
        let entities = function_definition(&schema, checking)?;
        assert!(entities.contains("%I.entities where entity_key = any ($1) for key share"), "{entities}");
        assert!(entities.contains("raise foreign_key_violation"), "{entities}");
        assert!(
            entities.contains("if cardinality(entity_keys) = 0 then return null; end if;"),
            "{checking} locks without an Entity to lock: {entities}"
        );
    }
    // The statement that locks names locks `attribute_names` itself even with
    // no key left, so each check returns before it when its rows add no name.
    for (checking, guard) in [
        (
            "check_current_attribute_inserted_name_keys",
            "if not exists (select from new_rows) then return null; end if; with written_names as (",
        ),
        (
            "check_current_attribute_new_name_keys",
            "cross join unnest(stored.sub_attributes) element)) then return null; end if; with added_names as (",
        ),
    ] {
        let names = function_definition(&schema, checking)?;
        for checked in [
            "public.attribute_names",
            "cross join unnest(written.sub_attributes) element",
            "for key share",
            "raise foreign_key_violation",
            guard,
        ] {
            assert!(names.contains(checked), "{checking} lacks `{checked}`: {names}");
        }
        assert!(!names.contains("unit_code"), "a unit code references nothing in the database: {names}");
    }
    Ok(())
}

/// PostgreSQL plans a statement that neither binds nor assigns a PL/pgSQL
/// variable once per session under any plan cache mode, and one that does on
/// every call under `force_custom_plan`. Each name check reads its keys and
/// locks them in one statement of the first kind over its transition tables.
#[test]
fn the_name_checks_bind_no_variable() -> Result<(), PinError> {
    let schema = schema()?;
    for checking in ["check_current_attribute_inserted_name_keys", "check_current_attribute_new_name_keys"] {
        let names = function_definition(&schema, checking)?;
        assert!(
            names.contains("named.attribute_name_key = any (array(select "),
            "{checking} locks names it read into a variable: {names}"
        );
        assert!(!names.contains(":="), "{checking} assigns a variable: {names}");
    }
    Ok(())
}

/// An Entity's ordinals keep their gaps, so they climb; the ordinal ceiling
/// holds each below 2^30, so a stored ordinal plus a shift or a rank stays
/// inside an `integer`. It is added for the rows written from then on and
/// validated by a later migration of its own.
#[test]
fn the_ordinal_ceiling_is_checked_and_validated() -> Result<(), PinError> {
    let schema = schema()?;
    assert_eq!(
        constraint_definition(&schema, "chk_ca_ordinal_ceiling")?,
        format!("check (ordinal < {}) not valid", 1_i64 << 30)
    );
    let added = constraint(&schema, "chk_ca_ordinal_ceiling")?.origin().version();
    assert!(
        schema
            .validations()
            .iter()
            .any(|validation| validation.table() == TABLE && validation.name() == "chk_ca_ordinal_ceiling" && validation.origin().version() > added),
        "no later migration validates chk_ca_ordinal_ceiling"
    );
    assert_eq!(constraint_definition(&schema, "chk_ca_ordinal_non_negative")?, "check (ordinal >= 0)");
    Ok(())
}

#[test]
fn current_attributes_unit_code_id_is_checked_positive() -> Result<(), PinError> {
    let schema = schema()?;
    assert_eq!(constraint_definition(&schema, "chk_ca_unit_code_id_positive")?, "check (unit_code_id > 0)");
    Ok(())
}

#[test]
fn attribute_history_unit_code_id_is_checked_positive() -> Result<(), PinError> {
    let schema = schema()?;
    assert_eq!(
        constraint_definition(&schema, "chk_attribute_history_unit_code_id_positive")?,
        "check (unit_code_id > 0)"
    );
    Ok(())
}

#[test]
fn no_tenant_relation_is_named_unit_codes() -> Result<(), PinError> {
    let schema = schema()?;
    for table in ["unit_codes", "unit_code_catalog_metadata"] {
        assert!(!schema.tables().iter().any(|declared| declared.name() == table), "a migration declares {table}");
    }
    Ok(())
}

#[test]
fn the_entity_check_is_a_branch_relation_and_the_name_check_is_live_only() -> Result<(), PinError> {
    let schema = schema()?;
    for name in ["trg_ca_entities_insert", "trg_ca_entities_update"] {
        assert_eq!(schema.set_of(trigger(&schema, name)?.origin()), Some(MigrationSet::Branch), "{name}");
    }
    for name in ["trg_ca_name_keys_insert", "trg_ca_name_keys_update"] {
        assert_eq!(schema.set_of(trigger(&schema, name)?.origin()), Some(MigrationSet::Tenant), "{name}");
    }
    Ok(())
}

#[test]
fn the_entity_cascade_is_one_statement() -> Result<(), PinError> {
    let schema = schema()?;
    let cascade = trigger(&schema, "trg_entities_current_attributes_cascade")?;
    assert_eq!(cascade.table(), "entities");
    assert_eq!(
        written(&schema, cascade.origin(), cascade.definition()),
        "after delete on entities referencing old table as old_rows for each statement execute function cascade_entity_current_attributes ()"
    );
    let body = function_definition(&schema, "cascade_entity_current_attributes")?;
    assert!(body.contains("delete from %I.current_attributes where entity_key = any ($1)"), "{body}");
    assert!(body.contains("using array(select deleted.entity_key from old_rows deleted)"), "{body}");
    Ok(())
}
