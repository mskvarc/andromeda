//! The text of a statement the broker prepares, and the values its numbered
//! markers stand for.
//!
//! Under `plan_cache_mode = auto` PostgreSQL keeps a generic plan, made once
//! without the parameter values, only when its estimated cost is not above the
//! average of the custom plans before it. A generic plan reads a bound `LIMIT`
//! or `OFFSET` as a tenth of its input and a bound boolean as an unknown
//! predicate, so a statement carrying either never looks cheap enough and is
//! planned again on every execution. A row count of `LIMIT` or `OFFSET` and a
//! non-NULL boolean are written into the text instead: both are typed integers
//! and booleans, never text a caller wrote, and the few distinct values keep
//! the number of statement texts within the connection's statement cache.
//! Every other value binds to a numbered marker.
//!
//! A read names one marker for every value it binds identically
//! ([`BindingIdentity`]), so a value it repeats is sent and converted once. A
//! read's text then depends on which of its values are equal as well as on
//! its shape, so any two of its values of one type that happen to be equal
//! give the read a text of its own, which each connection prepares once. A
//! write binds each value at each of its places, so its text never depends on
//! which of the values it writes coincide.

use crate::binding_identity::BindingIdentity;
use derive_more::Display;
use sea_query::{QueryBuilder, SqlWriter, Value, Values};
use std::fmt::{self, Write};

/// Whether a value bound again names the marker of the value it repeats.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MarkerSharing {
    /// Every value takes a marker of its own, wherever an identical one was
    /// bound before.
    PerPlace,
    /// A value bound identically to one before names that value's marker.
    Shared,
}

/// Statement text under construction, with the values bound so far.
#[derive(Debug, Display)]
#[display("{text}")]
pub(crate) struct StatementText {
    /// The text written so far, markers numbered `$1..` in value order.
    text: String,
    /// The bound values, in marker order.
    values: Vec<Value>,
    /// Whether a repeated value names the marker it was first bound to.
    sharing: MarkerSharing,
}

impl StatementText {
    /// Text not yet written, whose markers are shared as `sharing` says.
    pub(crate) const fn new(sharing: MarkerSharing) -> StatementText {
        StatementText {
            text: String::new(),
            values: Vec::new(),
            sharing,
        }
    }

    /// The finished text and its bound values, in marker order.
    pub(crate) fn into_parts(self) -> (String, Values) {
        (self.text, Values(self.values))
    }

    /// Whether the next value is the row count of a `LIMIT` or `OFFSET`
    /// clause, which sea-query writes as the keyword, a space and the value.
    fn at_row_count(&self) -> bool {
        self.text.ends_with(" LIMIT ") || self.text.ends_with(" OFFSET ")
    }

    /// The number of the marker standing for `value`: the marker of the
    /// identical value bound before when markers are shared, else a new one.
    ///
    /// A statement binds at most a few hundred values, so the bound ones are
    /// searched in turn.
    fn marker_of(&mut self, value: Value) -> usize {
        let bound = match self.sharing {
            MarkerSharing::Shared => {
                BindingIdentity::of(&value).and_then(|identity| self.values.iter().position(|bound| BindingIdentity::of(bound).as_ref() == Some(&identity)))
            }
            MarkerSharing::PerPlace => None,
        };
        if let Some(position) = bound {
            position + 1
        } else {
            self.values.push(value);
            self.values.len()
        }
    }
}

impl Write for StatementText {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.text.write_str(text)
    }

    fn write_char(&mut self, character: char) -> fmt::Result {
        self.text.write_char(character)
    }
}

impl SqlWriter for StatementText {
    fn push_param<T: QueryBuilder>(&mut self, value: Value, _builder: &T) {
        if let Value::Bool(Some(flag)) = value {
            self.text.push_str(if flag { "TRUE" } else { "FALSE" });
        } else if let Value::BigUnsigned(Some(count)) = value
            && self.at_row_count()
        {
            self.text.push_str(&count.to_string());
        } else {
            let marker = self.marker_of(value);
            self.text.push('$');
            self.text.push_str(&marker.to_string());
        }
    }

    fn as_writer(&mut self) -> &mut dyn Write {
        self
    }
}

#[cfg(test)]
mod tests {
    use crate::statement_text::{MarkerSharing, StatementText};
    use pretty_assertions::assert_eq;
    use proptest::prelude::{Just, Strategy, prop, prop_oneof, proptest};
    use sea_query::{Alias, ArrayType, Expr, ExprTrait, PostgresQueryBuilder, Query, SelectStatement, Value};

    fn rendered_as(select: &SelectStatement, sharing: MarkerSharing) -> (String, Vec<Value>) {
        let mut text = StatementText::new(sharing);
        select.build_collect_into(PostgresQueryBuilder, &mut text);
        let (sql, values) = text.into_parts();
        (sql, values.0)
    }

    fn rendered(select: &SelectStatement) -> (String, Vec<Value>) {
        rendered_as(select, MarkerSharing::PerPlace)
    }

    #[test]
    fn a_limit_and_an_offset_are_written_into_the_text() {
        let (sql, values) = rendered(
            Query::select()
                .column(Alias::new("id"))
                .from(Alias::new("entities"))
                .and_where(Expr::col(Alias::new("id")).eq("urn:a"))
                .limit(20)
                .offset(40),
        );
        assert_eq!(sql, r#"SELECT "id" FROM "entities" WHERE "id" = $1 LIMIT 20 OFFSET 40"#);
        assert_eq!(values, vec![Value::String(Some("urn:a".to_owned()))]);
    }

    #[test]
    fn a_fence_offset_inside_a_subquery_is_written_into_the_text() {
        let fenced = Query::select().column(Alias::new("key")).from(Alias::new("staged")).offset(0).take();
        let (sql, values) = rendered(Query::select().column(Alias::new("key")).from_subquery(fenced, Alias::new("s")).limit(1));
        assert_eq!(sql, r#"SELECT "key" FROM (SELECT "key" FROM "staged" OFFSET 0) AS "s" LIMIT 1"#);
        assert_eq!(values, Vec::new());
    }

    #[test]
    fn a_boolean_is_written_into_the_text_and_numbering_skips_it() {
        let (sql, values) = rendered(
            Query::select()
                .expr(Expr::val(true))
                .from(Alias::new("entities"))
                .and_where(Expr::col(Alias::new("deleted")).eq(false))
                .and_where(Expr::col(Alias::new("id")).eq("urn:a")),
        );
        assert_eq!(sql, r#"SELECT TRUE FROM "entities" WHERE "deleted" = FALSE AND "id" = $1"#);
        assert_eq!(values, vec![Value::String(Some("urn:a".to_owned()))]);
    }

    #[test]
    fn a_null_boolean_stays_bound() {
        let (sql, values) = rendered(Query::select().expr(Expr::val(Option::<bool>::None)));
        assert_eq!(sql, "SELECT $1");
        assert_eq!(values, vec![Value::Bool(None)]);
    }

    #[test]
    fn an_unsigned_value_outside_a_row_count_stays_bound() {
        let (sql, values) = rendered(Query::select().expr(Expr::val(7_u64)));
        assert_eq!(sql, "SELECT $1");
        assert_eq!(values, vec![Value::BigUnsigned(Some(7))]);
    }

    /// `"id" = 'urn:a' OR "key" = 14 OR "id" = 'urn:a' OR "other" = 14_i64`.
    fn repeating() -> SelectStatement {
        Query::select()
            .column(Alias::new("id"))
            .from(Alias::new("entities"))
            .and_where(
                Expr::col(Alias::new("id"))
                    .eq("urn:a")
                    .or(Expr::col(Alias::new("key")).eq(14))
                    .or(Expr::col(Alias::new("id")).eq("urn:a"))
                    .or(Expr::col(Alias::new("other")).eq(14_i64)),
            )
            .take()
    }

    #[test]
    fn a_shared_value_bound_again_names_its_first_marker() {
        let (sql, values) = rendered_as(&repeating(), MarkerSharing::Shared);
        assert_eq!(sql, r#"SELECT "id" FROM "entities" WHERE "id" = $1 OR "key" = $2 OR "id" = $1 OR "other" = $3"#);
        assert_eq!(values, vec![Value::from("urn:a"), Value::Int(Some(14)), Value::BigInt(Some(14))]);
    }

    #[test]
    fn a_value_bound_at_each_place_takes_a_marker_at_each() {
        let (sql, values) = rendered_as(&repeating(), MarkerSharing::PerPlace);
        assert_eq!(sql, r#"SELECT "id" FROM "entities" WHERE "id" = $1 OR "key" = $2 OR "id" = $3 OR "other" = $4"#);
        assert_eq!(values.len(), 4);
    }

    #[test]
    fn a_repeated_array_takes_a_marker_at_each_place() {
        let array = || Expr::val(Value::Array(ArrayType::Int, Some(Box::new(vec![Value::Int(Some(1))]))));
        let (sql, values) = rendered_as(&Query::select().expr(array()).expr(array()).take(), MarkerSharing::Shared);
        assert_eq!(sql, "SELECT $1, $2");
        assert_eq!(values.len(), 2);
    }

    /// A value from a pool small enough that values repeat.
    fn repeated_value() -> impl Strategy<Value = Value> {
        prop_oneof![
            (0..3_i32).prop_map(|key| Value::Int(Some(key))),
            (0..3_i64).prop_map(|key| Value::BigInt(Some(key))),
            prop::sample::select(vec!["a", "b"]).prop_map(Value::from),
            Just(Value::String(None)),
            prop::sample::select(vec![0.0_f64, -0.0, 1.5]).prop_map(|number| Value::Double(Some(number))),
        ]
    }

    proptest! {
        #[test]
        fn every_shared_marker_stands_for_the_value_at_its_place(placed in prop::collection::vec(repeated_value(), 1..40)) {
            let select = placed.iter().fold(Query::select(), |mut select, value| {
                select.expr(Expr::val(value.clone()));
                select
            });
            let (sql, values) = rendered_as(&select, MarkerSharing::Shared);
            let markers: Vec<usize> = sql
                .trim_start_matches("SELECT ")
                .split(", ")
                .map(|marker| marker.trim_start_matches('$').parse().expect("a numbered marker"))
                .collect();
            assert_eq!(markers.len(), placed.len());
            for (marker, value) in markers.iter().zip(&placed) {
                let bound = values.get(marker - 1).expect("a marker within the bound values");
                assert_eq!(format!("{bound:?}"), format!("{value:?}"));
            }
            for (position, value) in values.iter().enumerate() {
                assert!(values.iter().skip(position + 1).all(|other| format!("{other:?}") != format!("{value:?}")), "{values:?}");
            }
        }
    }
}
