//! The text of a statement the broker prepares, and what its numbered markers
//! bind.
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
//! Every other value binds to a numbered marker, and so does every slot the
//! text places in place of a value a run is supplied
//! ([`crate::statement_slot`]): its marker is numbered where it stands, as the
//! value would be.
//!
//! A read names one marker for every value it binds identically
//! ([`BindingIdentity`]), and one for every place of one slot, so a value it
//! repeats is sent and converted once. A read's text then depends on which of
//! the values of its tree are equal as well as on its shape, so any two of
//! them of one type that happen to be equal give the read a text of its own,
//! which each connection prepares once. A write binds each value and each slot
//! at each of its places, so its text never depends on which of the values it
//! writes coincide.

use crate::{
    binding_identity::BindingIdentity,
    rendered_text::{Binding, RenderedText},
    statement_slot::{Slot, SlotNumbering},
};
use derive_more::Display;
use sea_query::{QueryBuilder, SqlWriter, Value};
use std::fmt::{self, Write};

/// Whether a value bound again names the marker of the value it repeats.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MarkerSharing {
    /// Every value takes a marker of its own, wherever an identical one was
    /// bound before.
    PerPlace,
    /// A value bound identically to one before, or a slot placed before,
    /// names that marker.
    Shared,
}

/// Statement text under construction, with the bindings of its markers so
/// far.
#[derive(Debug, Display)]
#[display("{text}")]
pub(crate) struct StatementText {
    /// The text written so far, markers numbered `$1..` in binding order.
    text: String,
    /// The binding of each marker, in marker order.
    bindings: Vec<Binding>,
    /// Whether a repeated value or slot names the marker it was first bound
    /// to.
    sharing: MarkerSharing,
}

impl StatementText {
    /// Text not yet written, whose markers are shared as `sharing` says.
    pub(crate) const fn new(sharing: MarkerSharing) -> StatementText {
        StatementText {
            text: String::new(),
            bindings: Vec::new(),
            sharing,
        }
    }

    /// The finished text and the binding of each marker, in marker order.
    pub(crate) fn into_rendered(self) -> RenderedText {
        RenderedText {
            sql: self.text,
            bindings: self.bindings,
        }
    }

    /// Whether the next value is the row count of a `LIMIT` or `OFFSET`
    /// clause, which sea-query writes as the keyword, a space and the value.
    fn at_row_count(&self) -> bool {
        self.text.ends_with(" LIMIT ") || self.text.ends_with(" OFFSET ")
    }

    /// The number of the marker standing for `binding`: the marker of the
    /// same binding made before when markers are shared, else a new one.
    ///
    /// A statement binds at most a few hundred values, so the bindings made
    /// are searched in turn.
    fn marker_of(&mut self, binding: Binding) -> usize {
        let bound = match self.sharing {
            MarkerSharing::Shared => self.bindings.iter().position(|bound| same_binding(bound, &binding)),
            MarkerSharing::PerPlace => None,
        };
        if let Some(position) = bound {
            position + 1
        } else {
            self.bindings.push(binding);
            self.bindings.len()
        }
    }

    /// Write the marker standing for `binding`.
    fn write_marker(&mut self, binding: Binding) {
        let marker = self.marker_of(binding);
        self.text.push('$');
        self.text.push_str(&marker.to_string());
    }
}

/// Whether `left` and `right` are one parameter: the same slot, or two values
/// of the tree bound identically.
fn same_binding(left: &Binding, right: &Binding) -> bool {
    match (left, right) {
        (Binding::Slot(left) | Binding::LastSlot(left), Binding::Slot(right) | Binding::LastSlot(right)) => left == right,
        (Binding::Value(left), Binding::Value(right)) => {
            BindingIdentity::of(left).is_some_and(|identity| BindingIdentity::of(right).as_ref() == Some(&identity))
        }
        (Binding::Slot(_) | Binding::LastSlot(_), Binding::Value(_)) | (Binding::Value(_), Binding::Slot(_) | Binding::LastSlot(_)) => false,
    }
}

impl Write for StatementText {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        match Slot::of_marker(text) {
            Some(slot) if slot.numbering() == SlotNumbering::InPlace => self.write_marker(Binding::Slot(slot.index())),
            Some(_) | None => self.text.push_str(text),
        }
        Ok(())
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
            self.write_marker(Binding::Value(value));
        }
    }

    fn as_writer(&mut self) -> &mut dyn Write {
        self
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        rendered_text::Binding,
        statement_slot::{Slot, SlotNumbering},
        statement_text::{MarkerSharing, StatementText},
    };
    use pretty_assertions::assert_eq;
    use proptest::prelude::{Just, Strategy, prop, prop_oneof, proptest};
    use sea_query::{Alias, ArrayType, Expr, ExprTrait, PostgresQueryBuilder, Query, SelectStatement, Value};

    fn rendered_as(select: &SelectStatement, sharing: MarkerSharing) -> (String, Vec<Value>) {
        let mut text = StatementText::new(sharing);
        select.build_collect_into(PostgresQueryBuilder, &mut text);
        text.into_rendered().into_sql_and_values()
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

    /// `"id" = <slot 0> OR "key" = 14 OR "id" = <slot 0> OR "other" = <slot 1>`.
    fn slotted() -> SelectStatement {
        let first = Slot::new(0, SlotNumbering::InPlace);
        let second = Slot::new(1, SlotNumbering::InPlace);
        Query::select()
            .column(Alias::new("id"))
            .from(Alias::new("entities"))
            .and_where(
                Expr::col(Alias::new("id"))
                    .eq(first.expr())
                    .or(Expr::col(Alias::new("key")).eq(14))
                    .or(Expr::col(Alias::new("id")).eq(first.expr()))
                    .or(Expr::col(Alias::new("other")).eq(second.expr())),
            )
            .take()
    }

    fn slotted_as(sharing: MarkerSharing) -> (String, Vec<Binding>) {
        let mut text = StatementText::new(sharing);
        slotted().build_collect_into(PostgresQueryBuilder, &mut text);
        let rendered = text.into_rendered();
        (rendered.sql, rendered.bindings)
    }

    #[test]
    fn a_slot_is_numbered_where_it_stands_among_the_values_of_the_tree() {
        let (sql, bindings) = slotted_as(MarkerSharing::PerPlace);
        assert_eq!(sql, r#"SELECT "id" FROM "entities" WHERE "id" = $1 OR "key" = $2 OR "id" = $3 OR "other" = $4"#);
        assert!(
            matches!(
                bindings[..],
                [Binding::Slot(0), Binding::Value(Value::Int(Some(14))), Binding::Slot(0), Binding::Slot(1)]
            ),
            "{bindings:?}"
        );
    }

    #[test]
    fn a_read_names_one_marker_for_every_place_of_one_slot() {
        let (sql, bindings) = slotted_as(MarkerSharing::Shared);
        assert_eq!(sql, r#"SELECT "id" FROM "entities" WHERE "id" = $1 OR "key" = $2 OR "id" = $1 OR "other" = $3"#);
        assert!(
            matches!(bindings[..], [Binding::Slot(0), Binding::Value(Value::Int(Some(14))), Binding::Slot(1)]),
            "{bindings:?}"
        );
    }

    #[test]
    fn a_slot_numbered_after_the_values_stays_a_marker_while_the_text_is_written() {
        let external = Slot::new(0, SlotNumbering::AfterValues);
        let mut text = StatementText::new(MarkerSharing::PerPlace);
        Query::select().expr(external.expr()).take().build_collect_into(PostgresQueryBuilder, &mut text);
        let rendered = text.into_rendered();
        assert_eq!(rendered.sql, "SELECT \u{0}x0\u{0}");
        assert!(rendered.bindings.is_empty());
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
