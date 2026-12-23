//! The text an `aggrGroupBy` value key groups on, which is the member name its
//! group is answered under.
//!
//! The groups of one aggregate are the members of a JSON object, and RFC 8259
//! section 4 has the names within an object be unique. The group is therefore
//! decided on the very text it is answered under: values reading as one text
//! are one group whatever their data types, aggregated together, and the
//! reserved names are the texts `@none` and `urn:ngsi-ld:null` like any other.
//!
//! A `Time` and a `DateTime` are stored in another form than the broker serves
//! them in, so each is spelled here as it is served everywhere else, and a
//! String holding that spelling joins its group. The term of a `VocabProperty`
//! is keyed by its IRI, which only the request context shortens, apart from a
//! String of that text ([`crate::group_key_form`]), until a name is given for it
//! ([`crate::group_key_term`]).

use crate::value_text::value_text;
use andromeda_ngsi_ld_vocabulary::{keyword, ngsi_ld_null::NULL_URI};
use andromeda_postgresql_query::temporal_operand::served_instant;
use andromeda_postgresql_schema::temporal::AttributeHistory;
use andromeda_postgresql_seaquery::{
    datetime::with_minimal_fraction,
    literal::{int_literal, text_literal},
};
use andromeda_postgresql_stored_values::value_kind::ValueKind;
use sea_query::{CaseStatement, DynIden, Expr, ExprTrait, Func, IntoIden, SimpleExpr};

/// The text the value of the attribute history row under `row` is keyed by,
/// never SQL `NULL` for a row holding a value.
///
/// The one value with no text is a JSON literal holding `null`, the form clause
/// 4.5.0 leaves a null value. It keys as the URI that clause puts "in all
/// places where URI strings are valid JSON values" for a null.
#[must_use]
pub(crate) fn value_key_text(row: impl IntoIden) -> SimpleExpr {
    let row: DynIden = row.into_iden();
    let column = |column: AttributeHistory| SimpleExpr::from(Expr::col((row.clone(), column)));
    let time_of_day = CaseStatement::new().case(
        column(AttributeHistory::ValueKind).eq(int_literal(i64::from(ValueKind::Time.code()))),
        with_minimal_fraction(column(AttributeHistory::ValueString)),
    );
    Func::coalesce([
        time_of_day.into(),
        served_instant(column(AttributeHistory::ValueDateTime)),
        value_text(row.clone()),
        text_literal(NULL_URI.as_str()),
    ])
    .into()
}

/// `key`, or `@none` where no value is in effect and it is SQL `NULL`.
#[must_use]
pub(crate) fn or_absent_key(key: SimpleExpr) -> SimpleExpr {
    Func::coalesce([key, text_literal(keyword::NONE)]).into()
}

#[cfg(test)]
mod tests {
    use crate::group_key_text::{or_absent_key, value_key_text};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Alias, Expr, Query};

    /// RFC 8259 section 4: one text, one member, so every value that is stored
    /// in another form than it is served in is keyed in the served one.
    #[test]
    fn a_time_and_an_instant_are_keyed_in_the_spelling_they_are_served_in() {
        let statement = Query::select().expr(value_key_text(Alias::new("ahk0"))).to_owned();
        assert_statement_snapshot!("group-key-text-a-time-and-an-instant-are-keyed-in-the-spelling-they-are-served-in", statement);
    }

    #[test]
    fn no_value_in_effect_is_keyed_as_the_text_none() {
        let statement = Query::select().expr(or_absent_key(Expr::col(Alias::new("group_key_0")))).to_owned();
        assert_statement_snapshot!("group-key-text-no-value-in-effect-is-keyed-as-the-text-none", statement);
    }
}
