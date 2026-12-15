//! The text a statement renders to, and what each of its numbered markers
//! binds.
//!
//! Each marker `$n` stands for one binding: a value of the expression tree,
//! which the text carries for every run, or a slot, which names a value the
//! run is supplied ([`StatementArguments`]). A slot numbered in place took its
//! number while the text was written ([`crate::statement_text`]); a slot
//! numbered after the statement's values is still a marker when the text is
//! written and is numbered when the text is finished, after every other
//! marker, in slot order, and only when the text places it.

use crate::{
    statement_arguments::{SlotUse, StatementArguments},
    statement_slot::{Slot, SlotNumbering},
    value_binding::bind_value,
};
use sea_query::Value;
use sqlx::{error::BoxDynError, postgres::PgArguments};
use std::{collections::HashSet, fmt::Write};
use thiserror::Error;

/// What one numbered marker of a statement binds.
#[derive(Clone, Debug)]
pub(crate) enum Binding {
    /// A value of the expression tree.
    Value(Value),
    /// The value a run supplies for this slot.
    Slot(usize),
    /// The value a run supplies for this slot, at the last marker the text
    /// binds it at.
    LastSlot(usize),
}

/// A slot marker left in a finished text, which no binding stands for: a
/// slot numbered in place that writing the text did not see whole, or a NUL
/// character outside any marker.
#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
#[error("the statement text holds a slot marker it never numbered")]
pub(crate) struct UnnumberedSlot;

/// A statement's text, its markers numbered `$1..`, and the binding of each
/// marker in marker order.
#[derive(Debug)]
pub struct RenderedText {
    /// The text.
    pub(crate) sql: String,
    /// One binding per marker, in marker order.
    pub(crate) bindings: Vec<Binding>,
}

impl RenderedText {
    /// The same text with `rewrite` applied, its bindings untouched: a
    /// rewrite that moves no marker, such as one that spells an alias.
    #[must_use]
    pub(crate) fn rewritten(self, rewrite: impl FnOnce(String) -> String) -> RenderedText {
        RenderedText {
            sql: rewrite(self.sql),
            bindings: self.bindings,
        }
    }

    /// The text with every slot numbered after the statement's values given
    /// its number: after every other marker, in slot order, a slot the text
    /// places several times one marker. The last marker of each slot is
    /// marked as its last.
    ///
    /// # Errors
    ///
    /// Returns [`UnnumberedSlot`] when the text holds a marker of a slot
    /// numbered in place, which writing the text numbers, or anything else
    /// between marker delimiters.
    pub(crate) fn finished(self) -> Result<RenderedText, UnnumberedSlot> {
        if !Slot::marks(&self.sql) {
            return Ok(self.with_last_slots_marked());
        }
        let mut placed = Slot::pieces(&self.sql)
            .skip(1)
            .step_by(2)
            .map(after_values_slot)
            .collect::<Result<Vec<_>, _>>()?;
        placed.sort_unstable();
        placed.dedup();
        let RenderedText { sql, mut bindings } = self;
        let first = bindings.len() + 1;
        let mut numbered = String::with_capacity(sql.len());
        for (position, piece) in Slot::pieces(&sql).enumerate() {
            if position % 2 == 0 {
                numbered.push_str(piece);
            } else {
                let rank = placed.binary_search(&after_values_slot(piece)?).map_err(|_absent| UnnumberedSlot)?;
                write!(numbered, "${}", first + rank).map_err(|_unwritable| UnnumberedSlot)?;
            }
        }
        bindings.extend(placed.into_iter().map(Binding::Slot));
        Ok(RenderedText { sql: numbered, bindings }.with_last_slots_marked())
    }

    /// The same text with the last marker of each slot marked as its last.
    fn with_last_slots_marked(mut self) -> RenderedText {
        let mut later = HashSet::new();
        for binding in self.bindings.iter_mut().rev() {
            if let Binding::Slot(slot) = *binding
                && later.insert(slot)
            {
                *binding = Binding::LastSlot(slot);
            }
        }
        self
    }

    /// The finished text, and its driver arguments with every slot bound
    /// from `supplied`.
    pub(crate) fn bound(self, supplied: &mut StatementArguments<'_>) -> (String, Result<PgArguments, BoxDynError>) {
        match self.finished() {
            Ok(RenderedText { sql, bindings }) => {
                let mut arguments = PgArguments::default();
                let bound = bindings.into_iter().try_for_each(|binding| match binding {
                    Binding::Value(value) => bind_value(&mut arguments, value),
                    Binding::Slot(slot) => supplied.bind(slot, SlotUse::Repeated, &mut arguments),
                    Binding::LastSlot(slot) => supplied.bind(slot, SlotUse::Last, &mut arguments),
                });
                (sql, bound.map(|()| arguments))
            }
            Err(unnumbered) => (String::new(), Err(unnumbered.into())),
        }
    }
}

/// The driver arguments of `bindings`, every value of the tree copied and
/// every slot bound from `supplied`, for a text bound again on every run.
pub(crate) fn bound_again(bindings: &[Binding], supplied: &mut StatementArguments<'_>) -> Result<PgArguments, BoxDynError> {
    let mut arguments = PgArguments::default();
    for binding in bindings {
        match binding {
            Binding::Value(value) => bind_value(&mut arguments, value.clone())?,
            Binding::Slot(slot) => supplied.bind(*slot, SlotUse::Repeated, &mut arguments)?,
            Binding::LastSlot(slot) => supplied.bind(*slot, SlotUse::Last, &mut arguments)?,
        }
    }
    Ok(arguments)
}

/// The slot numbered after the statement's values that the marker body
/// `piece` stands for.
fn after_values_slot(piece: &str) -> Result<usize, UnnumberedSlot> {
    Slot::of_marker_body(piece)
        .filter(|slot| slot.numbering() == SlotNumbering::AfterValues)
        .map(Slot::index)
        .ok_or(UnnumberedSlot)
}

#[cfg(test)]
impl RenderedText {
    /// The text and the values of a statement whose every binding is a value
    /// of its tree.
    pub(crate) fn into_sql_and_values(self) -> (String, Vec<Value>) {
        let values = self
            .bindings
            .into_iter()
            .map(|binding| match binding {
                Binding::Value(value) => value,
                Binding::Slot(slot) | Binding::LastSlot(slot) => panic!("slot {slot} where a value of the tree was expected"),
            })
            .collect();
        (self.sql, values)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        rendered_text::{Binding, RenderedText},
        statement_slot::{Slot, SlotNumbering},
    };
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, Expr, ExprTrait, PostgresQueryBuilder, Query, Value};

    fn rendered_marker(slot: Slot) -> String {
        Query::select()
            .expr(slot.expr())
            .to_string(PostgresQueryBuilder)
            .trim_start_matches("SELECT ")
            .to_owned()
    }

    /// `SELECT $1, <x1>, <x0>, <x1>` with one value of the tree.
    fn with_external_markers() -> RenderedText {
        let first = Slot::new(0, SlotNumbering::AfterValues);
        let second = Slot::new(1, SlotNumbering::AfterValues);
        RenderedText {
            sql: format!(
                "SELECT $1, {}, {}, {}",
                rendered_marker(second),
                rendered_marker(first),
                rendered_marker(second)
            ),
            bindings: vec![Binding::Value(Value::Int(Some(7)))],
        }
    }

    #[test]
    fn a_slot_numbered_after_the_values_takes_the_numbers_after_them_in_slot_order() {
        let finished = with_external_markers().finished().expect("numbered markers");
        assert_eq!(finished.sql, "SELECT $1, $3, $2, $3");
        assert_eq!(finished.bindings.len(), 3);
        assert!(
            matches!(finished.bindings[1..], [Binding::LastSlot(0), Binding::LastSlot(1)]),
            "{:?}",
            finished.bindings
        );
    }

    #[test]
    fn a_slot_the_text_does_not_place_takes_no_number() {
        let third = Slot::new(2, SlotNumbering::AfterValues);
        let text = RenderedText {
            sql: format!("SELECT {}", rendered_marker(third)),
            bindings: Vec::new(),
        };
        let finished = text.finished().expect("numbered markers");
        assert_eq!(finished.sql, "SELECT $1");
        assert!(matches!(finished.bindings[..], [Binding::LastSlot(2)]), "{:?}", finished.bindings);
    }

    #[test]
    fn a_marker_numbered_in_place_left_in_the_text_is_refused() {
        let text = RenderedText {
            sql: Query::select()
                .expr(Expr::col(Alias::new("a")).eq(Slot::new(0, SlotNumbering::InPlace).expr()))
                .to_string(PostgresQueryBuilder),
            bindings: Vec::new(),
        };
        assert!(text.finished().is_err());
    }
}
