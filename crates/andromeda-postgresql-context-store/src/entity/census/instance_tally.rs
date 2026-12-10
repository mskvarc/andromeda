//! The tally of each written shape's attribute instances, `census_instances`:
//! one row per shape and per name and family its instances carry, with the
//! number of instances of that name and family.
//!
//! A shape's instance arrays hold one element per instance, so an Entity with
//! many `datasetId` instances of a name carries arrays as long as its instance
//! count, and its pre-image and post-image are two shapes that seldom net out.
//! Three ledgers count instances: per type, name and family, per name, and the
//! carriers per type and name. The tally expands each shape's arrays once and
//! groups the elements by name and family, so every ledger reads a few rows per
//! shape, weighs a row by its instance count, and never expands an array
//! itself.
//!
//! Each shape is numbered with `ROW_NUMBER() OVER ()`. Two shapes may share
//! their types and their signed row count, and the carrier ledger counts a name
//! once per shape, so it tells the shapes apart by that number.
//!
//! An instance's name and family are read from the two aligned image arrays in
//! lockstep: two set-returning functions in one select list advance together,
//! which pairs the elements position by position because the stored arrays
//! always have the same length (`chk_entity_search_attribute_instances_aligned`).

use crate::entity::census::delta::{CensusCte, Shape};
use andromeda_postgresql_seaquery::{
    aggregate::{count_all, row_number},
    literal::true_literal,
    unnest::unnest_of,
};
use sea_query::{Expr, Iden, JoinType, Query, SelectStatement, SimpleExpr, WindowStatement};

/// The columns of [`CensusCte::Instances`] besides the shape's `types` and
/// `rows`, which keep their [`Shape`] names.
#[derive(Iden, Clone, Copy)]
pub(crate) enum Tally {
    /// The number of the shape among the statement's shapes, unique per shape
    /// and meaningless across statements.
    ShapeId,
    /// An attribute name key the shape's instances carry.
    NameKey,
    /// The attribute family code of the instances of that name.
    Kind,
    /// How many of the shape's instances carry that name and family, at least
    /// one.
    Instances,
}

/// The numbered shapes, `shape`.
#[derive(Iden, Clone, Copy)]
#[iden = "shape"]
struct NumberedShape;

/// One shape's instances grouped by name and family, `held`.
#[derive(Iden, Clone, Copy)]
#[iden = "held"]
struct Held;

/// One shape's instances, one row per array position, `u`.
#[derive(Iden, Clone, Copy)]
#[iden = "u"]
struct Unnested;

/// `SELECT shape.shape_id, shape.types, shape.rows, held.name_key, held.kind,
/// held.instances FROM (<census_shapes numbered>) AS shape INNER JOIN LATERAL
/// (SELECT u.name_key, u.kind, COUNT(*) AS instances FROM (<the shape's
/// instances>) AS u GROUP BY u.name_key, u.kind) AS held ON TRUE`.
///
/// A shape without instances has no row: no instance ledger counts it.
pub(crate) fn instance_tally() -> SelectStatement {
    let numbered = Query::select()
        .columns([Shape::Types, Shape::Names, Shape::Kinds, Shape::Rows].map(|column| (CensusCte::Shapes, column)))
        .expr_window_as(row_number(), WindowStatement::new(), Tally::ShapeId)
        .from(CensusCte::Shapes)
        .take();
    let unnested = |column: Shape| SimpleExpr::from(unnest_of(Expr::col((NumberedShape, column))));
    let elements = Query::select()
        .expr_as(unnested(Shape::Names), Tally::NameKey)
        .expr_as(unnested(Shape::Kinds), Tally::Kind)
        .take();
    let held = Query::select()
        .columns([Tally::NameKey, Tally::Kind].map(|column| (Unnested, column)))
        .expr_as(count_all(), Tally::Instances)
        .from_subquery(elements, Unnested)
        .group_by_col((Unnested, Tally::NameKey))
        .group_by_col((Unnested, Tally::Kind))
        .take();
    Query::select()
        .column((NumberedShape, Tally::ShapeId))
        .columns([Shape::Types, Shape::Rows].map(|column| (NumberedShape, column)))
        .columns([Tally::NameKey, Tally::Kind, Tally::Instances].map(|column| (Held, column)))
        .from_subquery(numbered, NumberedShape)
        .join_lateral(JoinType::InnerJoin, held, Held, true_literal())
        .take()
}

#[cfg(test)]
mod tests {
    use crate::entity::census::instance_tally::instance_tally;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;

    /// Every shape is numbered, and its arrays are expanded once and grouped
    /// by name and family, so the ledgers read the counts rather than the
    /// instances.
    #[test]
    fn each_shapes_instances_are_counted_once_before_any_ledger_reads_them() {
        assert_statement_snapshot!(
            "census-instance-tally-each-shapes-instances-are-counted-once-before-any-ledger-reads-them",
            instance_tally()
        );
    }
}
