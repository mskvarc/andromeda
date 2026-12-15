//! A statement as a snapshot test records it: the text the broker prepares,
//! laid out over lines, then the type and value of every numbered marker.
//!
//! The text is rendered the way [`Statement`] hands it to the driver, so a
//! Boolean and a row count appear written into it, and a snapshot fixes what
//! PostgreSQL is sent rather than what a plain sea-query render would show.
//! Laying the text out changes whitespace only, so a change of the statement
//! shows in a snapshot diff on the line of the clause that changed. A value a
//! run is supplied is spelled as the sea-query value it binds as, so a value
//! moved out of a statement's tree reads in its snapshot as it read before.

use crate::{
    bound_value_type::BoundValueType,
    externally_bound::ExternallyBound,
    rendered_text::Binding,
    statement::{Statement, rendering::Rendered},
    statement_shapes::ShapedStatement,
};
use sea_query::{PostgresQueryBuilder, QueryBuilder, Value};
use sqlformat::{Dialect, FormatOptions, Indent, QueryParams};
use std::iter;

/// A statement a snapshot records.
pub trait SnapshotStatement {
    /// The statement's text, and the value of each of its markers in marker
    /// order, `None` for a value sea-query has no form for.
    fn snapshot_parts(&self) -> (String, Vec<Option<Value>>);
}

impl<S: Statement> SnapshotStatement for S {
    fn snapshot_parts(&self) -> (String, Vec<Option<Value>>) {
        let rendered = self.rendered();
        let values = rendered
            .bindings
            .into_iter()
            .map(|binding| match binding {
                Binding::Value(value) => Some(value),
                Binding::Slot(_) | Binding::LastSlot(_) => None,
            })
            .collect();
        (rendered.sql, values)
    }
}

impl<S: Rendered> SnapshotStatement for ExternallyBound<'_, S> {
    fn snapshot_parts(&self) -> (String, Vec<Option<Value>>) {
        self.spelled()
    }
}

impl SnapshotStatement for ShapedStatement<'_> {
    fn snapshot_parts(&self) -> (String, Vec<Option<Value>>) {
        self.spelled()
    }
}

/// The snapshot text of `statement`: its laid-out text, and below it one line
/// per numbered marker naming the value's type and the value as a SQL
/// literal, or saying the value is in an encoding of its own.
#[must_use]
pub fn statement_snapshot(statement: &impl SnapshotStatement) -> String {
    let (text, values) = statement.snapshot_parts();
    let markers = values.iter().enumerate().map(|(position, value)| match value {
        Some(value) => format!(
            "{}: {} {}",
            position + 1,
            BoundValueType::from(value),
            PostgresQueryBuilder.value_to_string(value)
        ),
        None => format!("{}: external", position + 1),
    });
    iter::once(laid_out(&text)).chain(markers).collect::<Vec<_>>().join("\n")
}

/// `text` with each marker `$n` written as the literal of `values[n - 1]`, as
/// sea-query's own inline rendering writes a value; a marker whose value is
/// `None` stays as it is.
pub(crate) fn inlined(text: &str, values: &[Option<Value>]) -> String {
    let mut written = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('$') {
        written.push_str(&rest[..at]);
        let digits = rest[at + 1..].bytes().take_while(u8::is_ascii_digit).count();
        let marker = &rest[at..at + 1 + digits];
        let literal = marker[1..]
            .parse::<usize>()
            .ok()
            .and_then(|number| values.get(number.checked_sub(1)?))
            .and_then(Option::as_ref)
            .map(|value| PostgresQueryBuilder.value_to_string(value));
        written.push_str(literal.as_deref().unwrap_or(marker));
        rest = &rest[at + 1 + digits..];
    }
    written.push_str(rest);
    written
}

/// The statement text `text` laid out over lines as [`statement_snapshot`]
/// lays it out, for the text of a statement bound with external values, which
/// a snapshot cannot spell.
#[must_use]
pub fn laid_out(text: &str) -> String {
    let options = FormatOptions {
        indent: Indent::Spaces(2),
        dialect: Dialect::PostgreSql,
        ..FormatOptions::default()
    };
    sqlformat::format(text, &QueryParams::None, &options)
}

/// Assert that the statement `$statement` matches the snapshot `$name` of the
/// calling crate, as [`statement_snapshot`] renders it.
///
/// Expands to `andromeda_architecture_checks::assert_named_snapshot!`, so the
/// snapshot is named and placed as every snapshot of the workspace is, and
/// the calling crate takes `insta` and `andromeda-architecture-checks` as
/// dev-dependencies.
#[macro_export]
macro_rules! assert_statement_snapshot {
    ($name:expr, $statement:expr $(,)?) => {
        ::andromeda_architecture_checks::assert_named_snapshot!($name, $crate::statement_snapshot::statement_snapshot(&$statement))
    };
}

#[cfg(test)]
mod tests {
    use crate::statement_snapshot::statement_snapshot;
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, Expr, ExprTrait, Query};

    #[test]
    fn a_statement_is_laid_out_over_lines_and_followed_by_its_markers() {
        let select = Query::select()
            .column(Alias::new("id"))
            .from(Alias::new("entities"))
            .and_where(Expr::col(Alias::new("id")).eq("urn:a"))
            .and_where(Expr::col(Alias::new("rank")).gt(7))
            .to_owned();
        assert_eq!(
            statement_snapshot(&select),
            "SELECT\n  \"id\"\nFROM\n  \"entities\"\nWHERE\n  \"id\" = $1\n  AND \"rank\" > $2\n1: String 'urn:a'\n2: Int 7"
        );
    }

    #[test]
    fn a_boolean_and_a_row_count_appear_in_the_text_as_the_driver_is_sent_them() {
        let select = Query::select()
            .column(Alias::new("id"))
            .from(Alias::new("entities"))
            .and_where(Expr::col(Alias::new("deleted")).eq(false))
            .limit(5)
            .to_owned();
        assert_eq!(
            statement_snapshot(&select),
            "SELECT\n  \"id\"\nFROM\n  \"entities\"\nWHERE\n  \"deleted\" = FALSE\nLIMIT\n  5"
        );
    }
}
