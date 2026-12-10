//! The `instances` staging every statement writing `current_attributes` rows
//! reads them from.
//!
//! The rows are transposed into one array per column and expanded with
//! `UNNEST` under the alias `r`, then projected once, in the common table
//! expression `instances`, into the types the columns store: the EWKB of a
//! geometry is read as written and its repaired form derived beside it, and
//! the `objectType` keys and the
//! sub-attribute equality keys are cast from their array literals. Each row's elements travel in a `sub_attribute_tree`,
//! because PostgreSQL arrays are rectangular; an `UNNEST` of several arrays
//! expands a composite element into its fields, so the staged column is the
//! tree's one field, the `sub_attribute[]` itself. Every row carries its
//! Entity's identifier, which is how a statement pairs it with the Entity row
//! it writes: never by position.
//!
//! Beside the columns it lands in, a row carries whether it keeps the
//! `hoisted_geometry` its stored row holds, `hoisted_kept`, and its placement
//! among its Entity's rows: an absolute `ordinal`, or a `shift` of its stored
//! ordinal, or the grain of the kept row it follows and its `rank` after it.
//! Exactly one of the three is set, and a statement derives the stored ordinal
//! from it.

use andromeda_postgresql_schema::current::{CurrentAttributes, Entities};
use andromeda_postgresql_seaquery::{
    cast::cast,
    pg_type::PostgresType,
    postgis::{repaired_when_invalid, st_geom_from_ewkb},
    unnest::{UnnestAliased, UnnestColumn, unnest_call},
};
use sea_query::{CommonTableExpression, Expr, Iden, Query, SimpleExpr};

/// The row staging alias, `r`.
///
/// Spelled nowhere else in a statement, so the single `AS "r"` its table
/// source emits is the one [`with_instances_alias`] names the columns of.
#[derive(Iden, Clone, Copy)]
#[iden = "r"]
struct Staged;

/// The common table expression, `instances`, every statement writing rows
/// reads them from.
#[derive(Iden, Clone, Copy)]
#[iden = "instances"]
pub(crate) struct Instances;

/// The staged column saying whether a row keeps the `hoisted_geometry` its
/// stored row holds, `hoisted_kept`; true only on a hoisted row whose geometry
/// the update leaves as that row holds it, which stages no geometry.
#[derive(Iden, Clone, Copy)]
#[iden = "hoisted_kept"]
pub(crate) struct HoistedKept;

/// A staged column that places a row among its Entity's rows rather than
/// landing in one of its columns.
#[derive(Iden, Clone, Copy)]
pub(crate) enum PlacementColumn {
    /// `shift`, added to the stored ordinal of a kept row; NULL on a row
    /// placed otherwise.
    Shift,
    /// `after_attribute_name_key`, the attribute key of the kept row a new
    /// instance follows; NULL when none precedes it or the row is placed
    /// otherwise.
    AfterAttributeNameKey,
    /// `after_dataset_key`, the dataset key of the kept row a new instance
    /// follows; NULL with `after_attribute_name_key`.
    AfterDatasetKey,
    /// `rank`, the number of new instances written up to and including this
    /// one; NULL on a row placed otherwise.
    Rank,
}

/// The placement columns the staging carries after the row columns, in bind
/// order.
pub(crate) const PLACEMENT_COLUMNS: [PlacementColumn; 4] = [
    PlacementColumn::Shift,
    PlacementColumn::AfterAttributeNameKey,
    PlacementColumn::AfterDatasetKey,
    PlacementColumn::Rank,
];

/// The array type each placement column binds as.
const fn placement_type(column: PlacementColumn) -> PostgresType {
    match column {
        PlacementColumn::Shift | PlacementColumn::AfterAttributeNameKey | PlacementColumn::Rank => PostgresType::IntegerArray,
        PlacementColumn::AfterDatasetKey => PostgresType::TextArray,
    }
}

/// Every `current_attributes` column a row is written with, the Entity's key
/// aside, in bind order. The staging carries the same columns, after the
/// Entity's identifier and before `hoisted_kept` and the placement columns.
pub(crate) const ROW_COLUMNS: [CurrentAttributes; 29] = [
    CurrentAttributes::AttributeNameKey,
    CurrentAttributes::DatasetKey,
    CurrentAttributes::IsHoisted,
    CurrentAttributes::Ordinal,
    CurrentAttributes::AttributeKind,
    CurrentAttributes::ValueKind,
    CurrentAttributes::ValueNumber,
    CurrentAttributes::ValueString,
    CurrentAttributes::ValueLongText,
    CurrentAttributes::ValueBoolean,
    CurrentAttributes::ValueDateTime,
    CurrentAttributes::ValueGeometry,
    CurrentAttributes::ValueGeometryReach,
    CurrentAttributes::ValueGeometryMembers,
    CurrentAttributes::ValueObject,
    CurrentAttributes::ValueUri,
    CurrentAttributes::ValueLongUri,
    CurrentAttributes::ValueDatatypeKey,
    CurrentAttributes::ValueLanguage,
    CurrentAttributes::ValueTypeKey,
    CurrentAttributes::ObjectTypeKeys,
    CurrentAttributes::UnitCodeId,
    CurrentAttributes::ObservedAt,
    CurrentAttributes::CreatedAt,
    CurrentAttributes::ModifiedAt,
    CurrentAttributes::ExpiresAt,
    CurrentAttributes::SubAttributes,
    CurrentAttributes::SubEqKeys,
    CurrentAttributes::HoistedGeometry,
];

/// The `current_attributes` columns the staging derives from the staged ones
/// rather than binding: the repaired form of the written geometry.
const DERIVED_COLUMNS: [CurrentAttributes; 1] = [CurrentAttributes::ValueGeometryValid];

/// Every `current_attributes` column `instances` holds, the Entity's key
/// aside: the staged columns in bind order, then the derived ones.
pub(crate) fn written_columns() -> impl Iterator<Item = CurrentAttributes> {
    ROW_COLUMNS.into_iter().chain(DERIVED_COLUMNS)
}

/// The array type each staged column binds as: the column's own type, but
/// EWKB for a geometry, an array literal for the `objectType` keys and for the
/// sub-attribute equality keys, and the carrier composite for the elements.
const fn staged_type(column: CurrentAttributes) -> PostgresType {
    match column {
        CurrentAttributes::AttributeNameKey | CurrentAttributes::Ordinal | CurrentAttributes::ValueDatatypeKey | CurrentAttributes::ValueTypeKey => {
            PostgresType::IntegerArray
        }
        CurrentAttributes::AttributeKind | CurrentAttributes::ValueKind | CurrentAttributes::UnitCodeId => PostgresType::SmallintArray,
        CurrentAttributes::ValueNumber => PostgresType::NumericArray,
        CurrentAttributes::ValueBoolean | CurrentAttributes::IsHoisted => PostgresType::BooleanArray,
        CurrentAttributes::ValueDateTime
        | CurrentAttributes::ObservedAt
        | CurrentAttributes::CreatedAt
        | CurrentAttributes::ModifiedAt
        | CurrentAttributes::ExpiresAt => PostgresType::TimestamptzArray,
        CurrentAttributes::ValueGeometry | CurrentAttributes::ValueGeometryReach | CurrentAttributes::HoistedGeometry => PostgresType::ByteaArray,
        CurrentAttributes::ValueGeometryMembers | CurrentAttributes::ValueObject => PostgresType::JsonbArray,
        CurrentAttributes::SubAttributes => PostgresType::SubAttributeTreeArray,
        CurrentAttributes::Table
        | CurrentAttributes::EntityKey
        | CurrentAttributes::ValueGeometryValid
        | CurrentAttributes::DatasetKey
        | CurrentAttributes::ValueString
        | CurrentAttributes::ValueLongText
        | CurrentAttributes::ValueUri
        | CurrentAttributes::ValueLongUri
        | CurrentAttributes::ValueLanguage
        | CurrentAttributes::ObjectTypeKeys
        | CurrentAttributes::SubEqKeys => PostgresType::TextArray,
    }
}

/// The staging columns, `AS r(id, …, hoisted_kept, shift,
/// after_attribute_name_key, after_dataset_key, rank)`, in bind order.
pub(crate) fn staged_columns() -> Vec<UnnestColumn> {
    let mut columns = vec![UnnestColumn::new(Entities::Id, PostgresType::TextArray)];
    columns.extend(ROW_COLUMNS.map(|column| UnnestColumn::new(column, staged_type(column))));
    columns.push(UnnestColumn::new(HoistedKept, PostgresType::BooleanArray));
    columns.extend(PLACEMENT_COLUMNS.map(|column| UnnestColumn::new(column, placement_type(column))));
    columns
}

/// The stored value of one column, read from the staged columns: `r.<column>`
/// as the column stores it, or what a derived column derives from them.
fn projected(column: CurrentAttributes) -> SimpleExpr {
    let staged: SimpleExpr = Expr::col((Staged, column));
    match column {
        CurrentAttributes::ValueGeometry | CurrentAttributes::ValueGeometryReach | CurrentAttributes::HoistedGeometry => st_geom_from_ewkb(staged),
        CurrentAttributes::ValueGeometryValid => repaired_when_invalid(st_geom_from_ewkb(Expr::col((Staged, CurrentAttributes::ValueGeometry)))),
        CurrentAttributes::ObjectTypeKeys => cast(staged, PostgresType::IntegerArray),
        CurrentAttributes::SubEqKeys => cast(staged, PostgresType::BigintArray),
        CurrentAttributes::Table
        | CurrentAttributes::EntityKey
        | CurrentAttributes::CreatedAt
        | CurrentAttributes::ModifiedAt
        | CurrentAttributes::AttributeNameKey
        | CurrentAttributes::Ordinal
        | CurrentAttributes::AttributeKind
        | CurrentAttributes::ValueKind
        | CurrentAttributes::ValueDateTime
        | CurrentAttributes::ObservedAt
        | CurrentAttributes::ExpiresAt
        | CurrentAttributes::ValueDatatypeKey
        | CurrentAttributes::ValueTypeKey
        | CurrentAttributes::UnitCodeId
        | CurrentAttributes::ValueBoolean
        | CurrentAttributes::DatasetKey
        | CurrentAttributes::ValueNumber
        | CurrentAttributes::ValueString
        | CurrentAttributes::ValueLanguage
        | CurrentAttributes::ValueGeometryMembers
        | CurrentAttributes::ValueObject
        | CurrentAttributes::ValueUri
        | CurrentAttributes::ValueLongText
        | CurrentAttributes::ValueLongUri
        | CurrentAttributes::SubAttributes
        | CurrentAttributes::IsHoisted => staged,
    }
}

/// The `instances` CTE over `arrays`, one expression per staged column in
/// [`staged_columns`] order
/// ([`StagedRows::into_arrays`](crate::current_attribute::staged_rows::StagedRows::into_arrays)):
/// `instances AS (SELECT r.id, r.attribute_name_key, …, r.hoisted_kept, r.shift, … FROM UNNEST(…) AS r(id, …))`.
///
/// Its columns carry the names of the `current_attributes` columns they land
/// in ([`written_columns`]), beside `id`, `hoisted_kept` and the placement
/// columns. The statement it joins must be passed through
/// [`with_instances_alias`] to name the source's columns.
pub(crate) fn instances_cte(arrays: Vec<SimpleExpr>) -> CommonTableExpression {
    let columns = staged_columns();
    let source = unnest_call(columns.iter().zip(arrays));
    let mut select = Query::select();
    select.expr_as(Expr::col((Staged, Entities::Id)), Entities::Id);
    for column in written_columns() {
        select.expr_as(projected(column), column);
    }
    select.expr_as(Expr::col((Staged, HoistedKept)), HoistedKept);
    for column in PLACEMENT_COLUMNS {
        select.expr_as(Expr::col((Staged, column)), column);
    }
    select.from_function(source, Staged);
    CommonTableExpression::new().table_name(Instances).query(select.take()).to_owned()
}

/// `statement`, the row staging's source named `r(id, …)` after its columns.
pub(crate) fn with_instances_alias<S>(statement: UnnestAliased<S>) -> UnnestAliased<S> {
    statement.with_columns(Staged, &staged_columns())
}

#[cfg(test)]
mod tests {
    use crate::{
        current_attribute::staging::{PLACEMENT_COLUMNS, ROW_COLUMNS, Staged, instances_cte, staged_columns},
        statement_text::text_of,
    };
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, unnest::UnnestAliased};
    use sea_query::{Expr, Query, WithClause};

    /// One array per staged column: the identifier, then every row column,
    /// the hoisted mark among them as a `boolean[]` and the hoisted row's
    /// written geometry as EWKB, then whether that geometry is kept, then the
    /// placement columns.
    #[test]
    fn the_staging_names_one_column_per_array() {
        let mut with_clause = WithClause::new();
        let arrays = (0..35).map(|index| Expr::val(vec![index])).collect();
        with_clause.cte(instances_cte(arrays));
        pretty_assertions::assert_eq!(staged_columns().len(), 1 + ROW_COLUMNS.len() + 1 + PLACEMENT_COLUMNS.len());
        pretty_assertions::assert_eq!(staged_columns().len(), 35);
        assert_statement_snapshot!(
            "staging-the-staging-names-one-column-per-array",
            UnnestAliased::new(with_clause.query(Query::select().take())).with_columns(Staged, &staged_columns())
        );
    }

    /// Clause 4.7.2 admits a geometry RFC 7946 section 3.1.6 does not call
    /// simple: it is stored as written, its repair derived beside it.
    #[test]
    fn the_staging_holds_the_written_geometry_and_derives_its_repair() {
        let mut with_clause = WithClause::new();
        let arrays = (0..35).map(|index| Expr::val(vec![index])).collect();
        with_clause.cte(instances_cte(arrays));
        let sql = text_of(&UnnestAliased::new(with_clause.query(Query::select().take())).with_columns(Staged, &staged_columns()));
        assert!(
            sql.contains(
                r#"(CASE WHEN (ST_IsValid(ST_GeomFromEWKB("r"."value_geometry"))) THEN NULL ELSE ST_MakeValid(ST_GeomFromEWKB("r"."value_geometry")) END) AS "value_geometry_valid""#
            ),
            "{sql}"
        );
        pretty_assertions::assert_eq!(sql.matches("ST_MakeValid").count(), 1, "{sql}");
    }
}
