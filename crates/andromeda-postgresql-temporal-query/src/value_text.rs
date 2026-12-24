//! One attribute history row's value as text, whatever field holds it.
//!
//! A row holds its value in the one field its value kind is placed in, so the
//! value as text is the coalesce of every value field, each cast to text.
//! `distinctCount` tells values apart by it, beside their data type, and an
//! `aggrGroupBy` value key groups on it, so both fold the same fields, which
//! are read off [`ValueField`] rather than listed again.
//!
//! The structured field is read as the JSON it stands for, so a JSON literal
//! reads as the text of the JSON it holds, the text the same value held in a
//! typed field reads as (Table 4.5.19.1-1 measures a literal by its JSON). A
//! `languageMap` reads in one order of its languages, whatever order its
//! client wrote them in. A Property's value with a language map inside it
//! reads as the lines [`crate::nested_language_maps`] takes it apart into, a
//! text that stands for the value and is no JSON a read answers.

use crate::{language_map_order::language_map_in_order, nested_language_maps::nested_maps_in_order, structured_json::structured_json};
use andromeda_postgresql_seaquery::{cast::cast, json_type::jsonb_whole_text, pg_type::PostgresType};
use andromeda_postgresql_stored_values::value_placement::ValueField;
use sea_query::{DynIden, Expr, Func, IntoIden, SimpleExpr};
use strum::IntoEnumIterator;

/// The value of the attribute history row under `row`, as text; SQL `NULL` for
/// a tombstone and for a JSON literal holding `null`, which has no text.
#[must_use]
pub(crate) fn value_text(row: impl IntoIden) -> SimpleExpr {
    let row: DynIden = row.into_iden();
    Func::coalesce(ValueField::iter().map(|field| {
        match field {
            ValueField::Object => jsonb_whole_text(
                Func::coalesce([
                    language_map_in_order(row.clone()),
                    nested_maps_in_order(row.clone()),
                    structured_json(row.clone()),
                ])
                .into(),
            ),
            ValueField::Number | ValueField::String | ValueField::Boolean | ValueField::Geometry | ValueField::DateTime | ValueField::Uri => {
                cast(Expr::col((row.clone(), field.in_history())), PostgresType::Text)
            }
        }
    }))
    .into()
}

#[cfg(test)]
mod tests {
    use crate::value_text::value_text;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Alias, Query};

    #[test]
    fn every_value_column_is_folded_once() {
        let statement = Query::select().expr(value_text(Alias::new("ah"))).to_owned();
        assert_statement_snapshot!("value-text-every-value-column-is-folded-once", statement);
    }

    /// RFC 8259 section 4 makes an object unordered, so a `languageMap` reads
    /// as one text in whatever order its languages were written, and so does a
    /// Property's value with a language map inside it.
    #[test]
    fn a_language_map_reads_in_the_order_of_its_languages() {
        let statement = Query::select().expr(value_text(Alias::new("ah"))).to_owned();
        assert_statement_snapshot!("value-text-a-language-map-reads-in-the-order-of-its-languages", statement);
    }

    /// A JSON literal and the same value held in a typed field read as one
    /// text, so `distinctCount` counts them once and a value key groups them
    /// together.
    #[test]
    fn a_json_literal_reads_as_the_text_of_the_json_it_holds() {
        let statement = Query::select().expr(value_text(Alias::new("ah"))).to_owned();
        assert_statement_snapshot!("value-text-a-json-literal-reads-as-the-text-of-the-json-it-holds", statement);
    }
}
