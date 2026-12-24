//! The value of a Property that holds a language map, whatever order each map
//! was written in.
//!
//! The `@context` of the write says which terms are language maps, and only
//! the expanded value is stored. There a language map is what a member of a
//! node object holds: an array of language-tagged strings, which JSON-LD 1.1
//! section 4.3 leaves without an order. An array of such strings a client wrote
//! without a language map expands to the same JSON-LD and is the same value. A
//! JSON-LD list is held in one `@list` member and a Property's own array at the
//! top of the column, so both are told from it and keep their order.
//!
//! Such a map can stand at any depth, and SQL has no expression that rewrites
//! JSON at every depth. The value is therefore taken apart instead: one line
//! for each part no node object stands in, behind the member names and
//! positions that lead there, a language map in the order of
//! [`crate::language_map_order`]. Two values are the same exactly when their
//! lines are. What a value object holds is one value, a JSON literal (clause
//! 4.5.2) included, so nothing inside it is reordered.

use crate::language_map_order::in_language_order;
use andromeda_ngsi_ld_vocabulary::keyword;
use andromeda_postgresql_schema::temporal::AttributeHistory;
use andromeda_postgresql_seaquery::{
    cast::cast,
    catalog_function::generate_series,
    json_type::{JsonType, jsonb_type_is},
    jsonb::{jsonb_array_length, jsonb_build_array, jsonb_each, jsonb_path_exists, to_jsonb},
    literal::{false_literal, int_literal, text_literal},
    pg_array::array_of_subquery,
    pg_operator::PgBinaryOperator,
    pg_type::PostgresType,
};
use andromeda_postgresql_stored_values::attribute_kind::AttributeKind;
use sea_query::{
    CaseStatement,
    CommonTableExpression,
    DynIden,
    Expr,
    ExprTrait,
    Func,
    Iden,
    IntoIden,
    JoinType,
    Order,
    Query,
    SelectStatement,
    SimpleExpr,
    UnionType,
    WithClause,
};

/// The families whose value is stored expanded and can hold a language map
/// inside it. A `JsonProperty` keeps the JSON its client wrote, which no
/// `@context` gives a meaning.
const FAMILIES: [AttributeKind; 2] = [AttributeKind::Property, AttributeKind::ListProperty];

/// The jsonpath of a language tag at any depth.
const LANGUAGE_TAG: &str = r#"$.**."@language""#;

/// The jsonpath of an element of an array that can hold a language map: a node
/// object or another array. The arrays among the elements of an array are read
/// for their own elements, which is what a `lax` path does before a filter.
const NODE_AMONG_THE_ELEMENTS: &str = r#"$[*] ? (@.type() == "array" || @.type() == "object" && !exists(@."@value"))"#;

/// The recursive table of everything a value holds, each beside the way to it.
#[derive(Iden, Clone, Copy)]
#[iden = "held"]
struct Held;

/// What one object or array holds, as one step of the walk finds it.
#[derive(Iden, Clone, Copy)]
#[iden = "step"]
struct Step;

/// The members of one object, as `jsonb_each` answers them.
#[derive(Iden, Clone, Copy)]
#[iden = "member"]
struct Member;

/// The position of one element of an array, counted from zero.
#[derive(Iden, Clone, Copy)]
#[iden = "element"]
struct Element;

/// The columns of the walk and of `jsonb_each`.
#[derive(Iden, Clone, Copy)]
enum Column {
    /// The member names and positions that lead to a value, a JSONB array.
    #[iden = "path"]
    Path,
    /// The name of a member.
    #[iden = "key"]
    Key,
    /// The JSON found there.
    #[iden = "value"]
    Value,
    /// Whether a node object stands in it, so the walk goes into it.
    #[iden = "holds_a_node"]
    HoldsANode,
}

/// The value of the history row under `row` as the array of its lines; SQL
/// `NULL` for a value no language tag stands in and for a value object, whose
/// stored JSON tells them apart as it is.
#[must_use]
pub(crate) fn nested_maps_in_order(row: impl IntoIden) -> SimpleExpr {
    let row: DynIden = row.into_iden();
    let stored = || Expr::col((row.clone(), AttributeHistory::ValueObject));
    let of_a_family = Expr::col((row.clone(), AttributeHistory::AttributeKind)).is_in(FAMILIES.map(|family| int_literal(i64::from(family.code()))));
    let mut lines = Query::select();
    lines
        .with_cte(held_by(&stored()))
        .expr(held(Column::Path).concat_jsonb(jsonb_build_array(held(Column::Value))))
        .from(Held)
        .and_where(held(Column::HoldsANode).not())
        .order_by((Held, Column::Path), Order::Asc);
    CaseStatement::new()
        .case(
            of_a_family
                .and(is_a_value_object(&stored()).not())
                .and(jsonb_path_exists(stored(), LANGUAGE_TAG)),
            to_jsonb(array_of_subquery(lines)),
        )
        .into()
}

/// A column of the value the walk stands at.
fn held(column: Column) -> SimpleExpr {
    Expr::col((Held, column))
}

/// Whether `value` is a JSON-LD value object.
fn is_a_value_object(value: &SimpleExpr) -> SimpleExpr {
    // clone: both tests read the borrowed value.
    // `?` finds a string among the elements of an array too, so the type is
    // tested beside it.
    jsonb_type_is(value.clone(), JsonType::Object).and(value.clone().jsonb_has_key(text_literal(keyword::VALUE)))
}

/// Whether a node object stands in `value`, `value` itself included. An object
/// without members holds nothing and is a value like a scalar.
fn holds_a_node(value: &SimpleExpr) -> SimpleExpr {
    // clone: every test reads the borrowed value.
    let of = |json_type: JsonType| jsonb_type_is(value.clone(), json_type);
    let is_empty = value.clone().eq(cast(text_literal("{}"), PostgresType::Jsonb));
    CaseStatement::new()
        .case(of(JsonType::Object), is_a_value_object(value).or(is_empty).not())
        .case(of(JsonType::Array), jsonb_path_exists(value.clone(), NODE_AMONG_THE_ELEMENTS))
        .finally(false_literal())
        .into()
}

/// `WITH RECURSIVE held (path, value, holds_a_node)`: `value` itself, then what
/// each object and array found holds, as far as a node object stands in it.
fn held_by(value: &SimpleExpr) -> WithClause {
    let mut seed = Query::select();
    seed.expr(cast(text_literal("[]"), PostgresType::Jsonb))
        // clone: the value is projected beside the test that reads it.
        .expr(value.clone())
        .expr(holds_a_node(value));
    let step = |column: Column| Expr::col((Step, column));
    let mut steps = members();
    steps.union(UnionType::All, elements());
    let mut walk = Query::select();
    walk.expr(held(Column::Path).concat_jsonb(step(Column::Path)))
        .expr(step(Column::Value))
        .expr(holds_a_node(&step(Column::Value)))
        .from(Held)
        .join_lateral(JoinType::Join, steps, Step, SimpleExpr::from(true))
        .and_where(held(Column::HoldsANode));
    seed.union(UnionType::All, walk);
    let table = CommonTableExpression::new()
        .table_name(Held)
        .columns([Column::Path, Column::Value, Column::HoldsANode])
        .query(seed)
        .to_owned();
    WithClause::new().recursive(true).cte(table).to_owned()
}

/// The members of the object the walk stands at, an array under any other
/// keyword than `@list` in the order of its language tags; no row for anything
/// but an object.
fn members() -> SelectStatement {
    let value = || Expr::col((Member, Column::Value));
    // The array is measured inside its own branch: only a `CASE` keeps the
    // length from a value that is no array.
    let unordered = CaseStatement::new().case(
        jsonb_type_is(value(), JsonType::Array).and(Expr::col((Member, Column::Key)).ne(text_literal(keyword::LIST))),
        in_language_order(&value()),
    );
    let object = CaseStatement::new().case(jsonb_type_is(held(Column::Value), JsonType::Object), held(Column::Value));
    Query::select()
        .expr_as(to_jsonb(Expr::col((Member, Column::Key))), Column::Path)
        .expr_as(Func::coalesce([unordered.into(), value()]), Column::Value)
        .from_function(jsonb_each(object.into()), Member)
        .take()
}

/// The elements of the array the walk stands at, by their positions; no row
/// for anything but an array.
fn elements() -> SelectStatement {
    let last = CaseStatement::new().case(
        jsonb_type_is(held(Column::Value), JsonType::Array),
        jsonb_array_length(held(Column::Value)).sub(int_literal(1)),
    );
    Query::select()
        .expr(to_jsonb(Expr::col(Element)))
        .expr(held(Column::Value).json_get(Expr::col(Element)))
        .from_function(generate_series(int_literal(0), last.into()), Element)
        .take()
}

#[cfg(test)]
mod tests {
    use crate::nested_language_maps::nested_maps_in_order;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Alias, Query};

    /// JSON-LD 1.1 section 4.3: an array is unordered and a list is not, so
    /// only a member other than `@list` is read in the order of its tags.
    #[test]
    fn a_value_is_taken_apart_with_each_language_map_in_the_order_of_its_tags() {
        let statement = Query::select().expr(nested_maps_in_order(Alias::new("ah"))).to_owned();
        assert_statement_snapshot!(
            "nested-language-maps-a-value-is-taken-apart-with-each-language-map-in-the-order-of-its-tags",
            statement
        );
    }
}
