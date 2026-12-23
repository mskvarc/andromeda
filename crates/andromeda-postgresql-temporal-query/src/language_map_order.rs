//! The languages of a `languageMap` in one order.
//!
//! A `languageMap` is a JSON object keyed by language (clause 4.5.18.2), so the
//! order its client wrote the languages in is no part of the value (RFC 8259
//! section 4). The structured column keeps it in expanded form, an array of one
//! language-tagged string per text, in the order written. Two spellings of one
//! map are told to be one value by reading both in the order of their language
//! tags. The texts of one language are a JSON array, whose order is part of
//! the value, so they stay in theirs.

use andromeda_ngsi_ld_vocabulary::keyword;
use andromeda_postgresql_schema::temporal::AttributeHistory;
use andromeda_postgresql_seaquery::{
    catalog_function::generate_series,
    collation::{PostgresCollation, collate},
    jsonb::{jsonb_array_length, to_jsonb},
    literal::{int_literal, text_literal},
    pg_array::array_of_subquery,
    pg_operator::PgBinaryOperator,
};
use andromeda_postgresql_stored_values::attribute_kind::AttributeKind;
use sea_query::{CaseStatement, DynIden, Expr, ExprTrait, Iden, IntoIden, Order, Query, SimpleExpr};

/// The position of one text in the stored array, counted from zero.
#[derive(Iden, Clone, Copy)]
#[iden = "position"]
struct Position;

/// The expanded `languageMap` of the history row under `row`, its languages in
/// the byte order of their tags; SQL `NULL` for a row of another family and
/// for a map of one text, which has one order.
///
/// The text of `@none` carries no `@language` and comes last.
#[must_use]
pub(crate) fn language_map_in_order(row: impl IntoIden) -> SimpleExpr {
    let row: DynIden = row.into_iden();
    let map = || SimpleExpr::from(Expr::col((row.clone(), AttributeHistory::ValueObject)));
    let of_a_language_property = Expr::col((row.clone(), AttributeHistory::AttributeKind)).eq(int_literal(i64::from(AttributeKind::LanguageProperty.code())));
    let text = || map().json_get(Expr::col(Position));
    let mut in_order = Query::select();
    in_order
        .expr(text())
        .from_function(generate_series(int_literal(0), jsonb_array_length(map()).sub(int_literal(1))), Position)
        .order_by_expr(
            collate(text().json_get_text(text_literal(keyword::LANGUAGE)), &PostgresCollation::byte_order()),
            Order::Asc,
        )
        .order_by(Position, Order::Asc);
    // The length is read inside the family's branch: only a `CASE` keeps it
    // from a structured value that is no array.
    let several = CaseStatement::new().case(jsonb_array_length(map()).gt(int_literal(1)), to_jsonb(array_of_subquery(in_order)));
    CaseStatement::new().case(of_a_language_property, several).into()
}

#[cfg(test)]
mod tests {
    use crate::language_map_order::language_map_in_order;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Alias, Query};

    #[test]
    fn a_language_map_is_read_in_the_order_of_its_tags_and_each_array_in_its_own() {
        let statement = Query::select().expr(language_map_in_order(Alias::new("ah"))).to_owned();
        assert_statement_snapshot!(
            "language-map-order-a-language-map-is-read-in-the-order-of-its-tags-and-each-array-in-its-own",
            statement
        );
    }
}
