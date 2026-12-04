//! The JSON value the structured column of one `attribute_history` row stands
//! for.
//!
//! The structured column keeps a Property's one structured value in its
//! expanded form, so a JSON literal, a `value` written as `{"@type": "@json",
//! "@value": ...}` (clause 4.5.2), is stored as that value object, with the
//! JSON the client wrote under `@value`. Tables 4.5.19.1-1 classify and measure
//! the value the client wrote, by its JSON type: a JSON literal holding a
//! number is a JSON Number, one holding an array is a JSON Array with `avg`,
//! `min`, `max` and `sum` over its size, and a JSON Object has none of them.
//! Every expression that classifies or measures the column therefore reads the
//! literal out of its value object first; any other stored JSON already is the
//! value.

use andromeda_ngsi_ld_vocabulary::keyword;
use andromeda_postgresql_schema::temporal::AttributeHistory;
use andromeda_postgresql_seaquery::{
    collation::{PostgresCollation, collate},
    json_type::{JsonType, jsonb_type_is, jsonb_typed_reading, jsonb_whole_text},
    literal::{int_literal, text_literal},
    pg_operator::PgBinaryOperator,
    pg_type::PostgresType,
};
use andromeda_postgresql_stored_values::attribute_kind::AttributeKind;
use sea_query::{CaseStatement, DynIden, Expr, ExprTrait, Func, IntoIden, SimpleExpr};

/// The JSON the structured column of the history row under `row` stands for:
/// the literal inside the `@json` value object of a Property, and the stored
/// JSON otherwise.
///
/// Only a Property keeps its value in expanded form. A `JsonProperty` keeps
/// the JSON its client wrote, which may itself be an object with `@type` and
/// `@value` members, so its stored JSON is the value whatever it holds.
///
/// `->>` answers SQL NULL for an array or for an object without `@type`, and a
/// node object's `@type` is an IRI or an array of them, never `@json`, so only
/// a JSON literal takes the first branch.
///
/// The literal is taken with `COALESCE` rather than an `ELSE` branch: `->`
/// yields the JSONB `null` for a literal written as `null`, never SQL NULL, so
/// the stored JSON is the fallback only for a row that holds no literal.
#[must_use]
pub fn structured_json(row: impl IntoIden) -> SimpleExpr {
    let row: DynIden = row.into_iden();
    let value_object = || SimpleExpr::from(Expr::col((row.clone(), AttributeHistory::ValueObject)));
    let of_a_property = Expr::col((row.clone(), AttributeHistory::AttributeKind)).eq(int_literal(i64::from(AttributeKind::Property.code())));
    let literal: SimpleExpr = CaseStatement::new()
        .case(
            of_a_property.and(value_object().json_get_text(text_literal(keyword::TYPE)).eq(text_literal(keyword::JSON))),
            value_object().json_get(text_literal(keyword::VALUE)),
        )
        .into();
    Func::coalesce([literal, value_object()]).into()
}

/// The structured JSON of the row under `row` read as `ty` when it is a JSON
/// value of `json_type`, SQL NULL otherwise.
#[must_use]
pub fn structured_reading(row: impl IntoIden, json_type: JsonType, ty: PostgresType) -> SimpleExpr {
    jsonb_typed_reading(structured_json(row), json_type, ty)
}

/// The structured JSON of the row under `row` as the text of its string, under
/// the byte order every text column of the history is declared with, when it is
/// a JSON string; SQL NULL otherwise.
///
/// The text is read with `#>>`, which yields a string without its quotes, so it
/// orders and compares as the same string held in the text column does.
#[must_use]
pub fn structured_string(row: impl IntoIden) -> SimpleExpr {
    let row: DynIden = row.into_iden();
    let string: SimpleExpr = CaseStatement::new()
        .case(
            jsonb_type_is(structured_json(row.clone()), JsonType::String),
            jsonb_whole_text(structured_json(row)),
        )
        .into();
    collate(string, &PostgresCollation::byte_order())
}

/// The structured JSON of the row under `row` as text: a string without its
/// quotes and any other JSON in its JSON spelling, so a JSON literal reads as
/// the text the same value held in a typed column reads as.
#[must_use]
pub fn structured_text(row: impl IntoIden) -> SimpleExpr {
    jsonb_whole_text(structured_json(row))
}

#[cfg(test)]
mod tests {
    use crate::{
        alias::Ah,
        structured_json::{structured_json, structured_reading, structured_string, structured_text},
    };
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, json_type::JsonType, pg_type::PostgresType};
    use sea_query::{Query, SelectStatement, SimpleExpr};

    fn rendered(expr: SimpleExpr) -> SelectStatement {
        Query::select().expr(expr).to_owned()
    }

    /// A JSON literal is read out of its `@json` value object.
    #[test]
    fn a_json_literal_is_read_out_of_its_value_object() {
        let statement = rendered(structured_json(Ah));
        assert_statement_snapshot!("structured-json-a-json-literal-is-read-out-of-its-value-object", statement);
    }

    /// Every other stored JSON is the value itself.
    #[test]
    fn any_other_stored_json_is_the_value_itself() {
        let statement = rendered(structured_json(Ah));
        assert_statement_snapshot!("structured-json-any-other-stored-json-is-the-value-itself", statement);
    }

    /// A `JsonProperty` stores the JSON its client wrote, so an object of its
    /// with `@type` and `@value` members is read as that object, not as a
    /// literal: only a Property's row takes the literal branch.
    #[test]
    fn only_a_property_row_is_read_as_a_json_literal() {
        let statement = rendered(structured_json(Ah));
        assert_statement_snapshot!("structured-json-only-a-property-row-is-read-as-a-json-literal", statement);
    }

    /// The keywords are rendered inline, so the expression shifts no binding a
    /// caller made.
    #[test]
    fn the_expression_binds_no_parameter() {
        let statement = rendered(structured_json(Ah));
        assert_statement_snapshot!("structured-json-the-expression-binds-no-parameter", statement);
    }

    /// A reading casts only a value of its JSON type, so a literal holding a
    /// number is read as a `numeric` and every other value as SQL NULL.
    #[test]
    fn a_reading_casts_only_a_value_of_its_json_type() {
        let statement = rendered(structured_reading(Ah, JsonType::Number, PostgresType::Numeric));
        assert_statement_snapshot!("structured-json-a-reading-casts-only-a-value-of-its-json-type", statement);
    }

    /// A literal string orders under the byte order of the text column, read
    /// without its JSON quotes.
    #[test]
    fn a_literal_string_is_read_without_its_quotes_under_byte_order() {
        let statement = rendered(structured_string(Ah));
        assert_statement_snapshot!("structured-json-a-literal-string-is-read-without-its-quotes-under-byte-order", statement);
    }

    /// The text of the structured JSON is the text of the value it stands for.
    #[test]
    fn the_text_is_the_text_of_the_value_it_stands_for() {
        let statement = rendered(structured_text(Ah));
        assert_statement_snapshot!("structured-json-the-text-is-the-text-of-the-value-it-stands-for", statement);
    }
}
