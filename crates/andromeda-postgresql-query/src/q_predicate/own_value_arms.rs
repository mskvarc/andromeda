//! The readings of an instance's own value that an ordering or a range
//! compares (clause 4.9): the typed column holding the operand's kind, for an
//! operand a string can compare with every string of a `languageMap`, and for
//! an operand a JSON value can compare with the JSON literal a Property holds.
//!
//! The term's condition is their disjunction. The index path of the term reads
//! each arm on its own, so all are built here once and none can drift from the
//! condition the page rechecks.

use crate::q_predicate::value_object_guard::ValueObjectReading;
use andromeda_ngsi_ld_query::filter::reading::{
    operand::{Comparison, Operand},
    target_kind::TargetKind,
};
use sea_query::{Condition, SimpleExpr};

/// The readings of an instance's own value a comparison holds over.
#[derive(Debug, Clone)]
pub struct OwnValueArms {
    /// The comparison against the typed column holding the operand's kind.
    pub typed: Condition,
    /// The comparison against each typed field's columns alone, one field
    /// each, without the value kind a field is read beside, which every row
    /// `typed` keeps passes
    /// ([`typed_field_keys`](crate::q_predicate::typed_column::typed_field_keys)).
    pub keys: Vec<SimpleExpr>,
    /// The comparison against the strings of a `languageMap`, `None` for an
    /// operand no language string compares with (a number, a boolean or a time
    /// value).
    pub language: Option<SimpleExpr>,
    /// The comparison against the JSON literal a Property holds, `None` for
    /// an operand no JSON value compares with (a time value).
    pub literal: Option<Condition>,
}

impl OwnValueArms {
    /// The arms with the readings of `value_object` (the strings of a
    /// `languageMap` and the JSON literal) as `reading` says.
    #[must_use]
    pub(crate) fn reading(self, reading: ValueObjectReading) -> OwnValueArms {
        OwnValueArms {
            language: reading.kept_object(self.language),
            literal: reading.kept_literal(self.literal),
            ..self
        }
    }

    /// The term's condition: some reading holds.
    #[must_use]
    pub fn either(self) -> Condition {
        match (self.language, self.literal) {
            (None, None) => self.typed,
            (language, literal) => Condition::any().add(self.typed).add_option(language).add_option(literal),
        }
    }
}

/// Whether an ordering against `operand`, or a range with `operand` as its
/// lower bound, reads the strings of a `languageMap`, as it does where a
/// String orders against `operand`.
#[must_use]
pub(crate) const fn orders_language_strings(operand: &Operand) -> bool {
    operand.compares_with(TargetKind::String, Comparison::Order)
}

#[cfg(test)]
mod tests {
    use crate::q_predicate::own_value_arms::OwnValueArms;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Alias, Condition, Expr, ExprTrait, Query, SelectStatement};

    fn render(arms: OwnValueArms) -> SelectStatement {
        Query::select().cond_where(arms.either()).to_owned()
    }

    #[test]
    fn every_reading_is_disjoined() {
        let arms = OwnValueArms {
            typed: Condition::all().add(Expr::col(Alias::new("t")).gt(1)),
            keys: vec![Expr::col(Alias::new("t")).gt(1)],
            language: Some(Expr::col(Alias::new("l")).gt(2)),
            literal: Some(Condition::all().add(Expr::col(Alias::new("j")).gt(3))),
        };
        assert_statement_snapshot!("own-value-arms-every-reading-is-disjoined", render(arms));
    }

    #[test]
    fn an_operand_no_string_compares_with_reads_the_typed_column_alone() {
        let arms = OwnValueArms {
            typed: Condition::all().add(Expr::col(Alias::new("t")).gt(1)),
            keys: vec![Expr::col(Alias::new("t")).gt(1)],
            language: None,
            literal: None,
        };
        assert_statement_snapshot!("own-value-arms-an-operand-no-string-compares-with-reads-the-typed-column-alone", render(arms));
    }
}
