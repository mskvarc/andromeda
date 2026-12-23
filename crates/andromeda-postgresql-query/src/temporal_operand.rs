//! Lifting a declared time value read out of JSONB into the domain clause 4.9 orders it in.
//!
//! A value is a time value only when it is declared as one (annex C.6), so the
//! lift is guarded by the declaration, not by the shape of the text: `datatype`
//! is the expanded datatype IRI the value carries (a value node's `@type`, or
//! the `valueType` beside it), and the lift yields `NULL` unless it names the
//! lift's form. A declared value is committed in its served spelling, so a
//! `DateTime` reads as an instant and a `Time` is brought to the fixed-width
//! encoding whose byte order is chronological.
//!
//! The cast is also guarded by `pg_input_is_valid` (PostgreSQL 16+), which asks
//! the `timestamptz` input function whether the text is a real instant without
//! raising, the ISO 8601 year `0000` written as that function reads it
//! ([`with_iso_year_zero`]): a document member is only supposed to hold what admission let in,
//! and an unguarded cast over one that does not aborts the whole statement
//! rather than declining to match that one row. Neither check can raise, so the
//! `CASE`'s `WHEN` is always safe to evaluate, whatever order PostgreSQL
//! evaluates its conjuncts in, and a row that fails either does not match, in
//! either polarity.
//!
//! Each lift is a `CASE` that binds no value of its own. It is rendered once
//! where it is built ([`spliced_case`]) when its text and datatype bind no
//! value either, and stays a `CASE` when one does. A page reads one at every
//! place it compares the value, over columns and inline literals that bind
//! none.

use andromeda_ngsi_ld_lexicon::time::value::TimeValueForm;
use andromeda_postgresql_seaquery::{
    cast::cast_compound,
    datetime::{pg_input_is_valid, to_char, with_iso_year_zero, with_minimal_fraction_and_iso_year},
    literal::text_literal,
    pg_operator::PgBinaryOperator,
    pg_type::PostgresType,
    spliced_case::spliced_case,
};
use sea_query::{CaseStatement, ExprTrait, SimpleExpr};
use strum::IntoEnumIterator;

/// The date a bare time of day is anchored to while it is read as a
/// `timestamptz`, carrying the `T` that joins it to the time of day.
///
/// Discarded immediately afterwards: only the time of day survives `to_char`.
/// The designator is always `Z`, so the date cannot shift the time of day.
const TIME_ANCHOR: &str = "1970-01-01T";

/// The `to_char` template of the fixed-width storage encoding of a time of
/// day, `HH:MM:SS.ffffff`, to which the designator `Z` is appended.
pub(crate) const STORED_TIME_TEMPLATE: &str = "HH24:MI:SS.US";

/// The `to_char` template of an instant with six fractional digits and the
/// designator `Z`, its era after it.
///
/// `to_char` writes the ISO 8601 year `0000` as the year 1 before the era, so
/// the era is written with the instant and read back into the year.
const INSTANT_WITH_ERA_TEMPLATE: &str = "YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"BC";

/// The `timestamptz` `instant` as the text the broker serves an instant in:
/// `2026-04-12T08:00:00Z`, `...:00.250Z` or `...:00.123456Z`, in UTC.
#[must_use]
pub fn served_instant(instant: SimpleExpr) -> SimpleExpr {
    with_minimal_fraction_and_iso_year(to_char(instant.at_time_zone(text_literal("UTC")), INSTANT_WITH_ERA_TEMPLATE))
}

/// Whether `datatype` names `form`.
fn declares(datatype: SimpleExpr, form: TimeValueForm) -> SimpleExpr {
    datatype.eq(text_literal(form.iri().as_str()))
}

/// Whether `datatype` names one of the three time value forms; `NULL` when
/// `datatype` is `NULL`.
///
/// A literal declared as one is a time value rather than a String (annex C.6),
/// so no String operator reads it.
#[must_use]
pub fn declares_time_value(datatype: SimpleExpr) -> SimpleExpr {
    datatype.is_in(TimeValueForm::iter().map(|form| text_literal(form.iri().as_str())))
}

/// A text declared as a `DateTime`, lifted to `timestamptz`; `NULL` otherwise.
#[must_use]
pub fn declared_date_time(text: SimpleExpr, datatype: SimpleExpr) -> SimpleExpr {
    let text = with_iso_year_zero(text);
    let guard = declares(datatype, TimeValueForm::DateTime).and(pg_input_is_valid(text.clone(), PostgresType::Timestamptz)); // clone: the guard and the cast read one text
    spliced_case(CaseStatement::new().case(guard, cast_compound(text, PostgresType::Timestamptz)))
}

/// A text declared as a `Date`, as itself; `NULL` otherwise.
///
/// A date has one spelling, fixed-width and zero-padded, so text order over it
/// is chronological order.
#[must_use]
pub fn declared_date(text: SimpleExpr, datatype: SimpleExpr) -> SimpleExpr {
    spliced_case(CaseStatement::new().case(declares(datatype, TimeValueForm::Date), text))
}

/// A text declared as a `Time`, in its fixed-width storage encoding
/// `HH:MM:SS.ffffffZ`; `NULL` otherwise.
///
/// The result is text rather than a `time` value: the encoding is fixed-width
/// and UTC, so byte-wise order over it is chronological order, the comparison a
/// stored row makes against its `COLLATE "C"` string column.
#[must_use]
pub fn declared_time(text: SimpleExpr, datatype: SimpleExpr) -> SimpleExpr {
    let anchored = text_literal(TIME_ANCHOR).concat_text(text);
    let guard = declares(datatype, TimeValueForm::Time).and(pg_input_is_valid(anchored.clone(), PostgresType::Timestamptz)); // clone: the guard and the cast read one text
    let fixed_width = to_char(
        cast_compound(anchored, PostgresType::Timestamptz).at_time_zone(text_literal("UTC")),
        STORED_TIME_TEMPLATE,
    )
    .concat_text(text_literal("Z"));
    spliced_case(CaseStatement::new().case(guard, fixed_width))
}

#[cfg(test)]
mod tests {
    use crate::temporal_operand::{declared_date, declared_date_time, declared_time, served_instant};
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, json_type::jsonb_whole_text};
    use sea_query::{Alias, Expr, Query, SelectStatement, SimpleExpr};

    fn text() -> SimpleExpr {
        Expr::col(Alias::new("text"))
    }

    /// The text of a JSON value, as a comparison against one hands it to a
    /// lift.
    fn json_text() -> SimpleExpr {
        jsonb_whole_text(Expr::col(Alias::new("stored")))
    }

    fn datatype() -> SimpleExpr {
        Expr::col(Alias::new("datatype"))
    }

    fn render(expr: SimpleExpr) -> SelectStatement {
        Query::select().expr(expr).to_owned()
    }

    fn every_lift(text: impl Fn() -> SimpleExpr, datatype: impl Fn() -> SimpleExpr) -> [SimpleExpr; 3] {
        [
            declared_date_time(text(), datatype()),
            declared_date(text(), datatype()),
            declared_time(text(), datatype()),
        ]
    }

    #[test]
    fn a_served_instant_is_written_in_utc_and_in_the_iso_year() {
        assert_statement_snapshot!(
            "temporal-operand-a-served-instant-is-written-in-utc-and-in-the-iso-year",
            render(served_instant(Expr::col(Alias::new("observed_at"))))
        );
    }

    #[test]
    fn every_lift_over_columns_and_inline_literals_is_spliced() {
        for lift in every_lift(text, datatype).into_iter().chain(every_lift(json_text, datatype)) {
            assert!(matches!(lift, SimpleExpr::Keyword(_)), "{lift:?}");
        }
    }

    #[test]
    fn every_lift_over_a_bound_datatype_stays_a_case() {
        for lift in every_lift(text, || Expr::val("https://example.org/datatype")) {
            assert!(matches!(lift, SimpleExpr::Case(_)), "{lift:?}");
        }
    }

    /// Annex C.6: a value is a time value only when it is declared as one, so
    /// each lift reads the declaration and no regular expression.
    #[test]
    fn each_lift_is_guarded_by_the_declared_datatype_of_its_form() {
        for (index, statement) in [
            render(declared_date_time(text(), datatype())),
            render(declared_date(text(), datatype())),
            render(declared_time(text(), datatype())),
        ]
        .into_iter()
        .enumerate()
        {
            assert_statement_snapshot!(
                format!("temporal-operand-each-lift-is-guarded-by-the-declared-datatype-of-its-form-{}", index + 1),
                statement
            );
        }
    }

    #[test]
    fn a_date_time_lift_validates_before_it_casts() {
        assert_statement_snapshot!(
            "temporal-operand-a-date-time-lift-validates-before-it-casts",
            render(declared_date_time(text(), datatype()))
        );
    }

    #[test]
    fn a_time_lift_renders_the_fixed_width_storage_encoding() {
        assert_statement_snapshot!(
            "temporal-operand-a-time-lift-renders-the-fixed-width-storage-encoding",
            render(declared_time(text(), datatype()))
        );
    }

    #[test]
    fn every_lift_returns_null_rather_than_failing_on_an_undeclared_value() {
        for (index, statement) in [
            render(declared_date_time(text(), datatype())),
            render(declared_date(text(), datatype())),
            render(declared_time(text(), datatype())),
        ]
        .into_iter()
        .enumerate()
        {
            assert_statement_snapshot!(
                format!(
                    "temporal-operand-every-lift-returns-null-rather-than-failing-on-an-undeclared-value-{}",
                    index + 1
                ),
                statement
            );
        }
    }
}
