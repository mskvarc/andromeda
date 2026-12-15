//! A membership test over values a run is supplied, whose text depends on how
//! many there are.
//!
//! [`crate::pg_array::is_any_of`] spells an empty list as `FALSE`, one value
//! as `operand = $n` and several as `operand = ANY($n)`, for the reasons its
//! own documentation gives. A statement rendered once per shape keeps that
//! spelling, so which of the three a list makes is part of its shape: the run
//! supplies the list ([`StatementArguments::membership`]) and the statement
//! is built from what the supply returns ([`is_member_of`]).

use crate::{
    literal::{false_literal, true_literal},
    pg_array::{all, any},
    spelled_value::SpelledValue,
    statement_arguments::StatementArguments,
    statement_slot::Slot,
};
use sea_query::{ExprTrait, SimpleExpr};
use sqlx::{Encode, Postgres, Type};

/// The values a membership test compares against, as supplied to a run.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SuppliedMembership {
    /// No value: the test holds for nothing.
    Empty,
    /// One value, supplied alone.
    Single(Slot),
    /// Two values or more, supplied as one array.
    Several(Slot),
}

impl<'value> StatementArguments<'value> {
    /// Supply `values` to a membership test: the one value alone, or the
    /// whole collection as one array.
    pub fn membership<C, T>(&mut self, values: C) -> SuppliedMembership
    where
        C: AsRef<[T]> + Encode<'value, Postgres> + Type<Postgres> + SpelledValue + Clone + Send + 'value,
        T: Encode<'value, Postgres> + Type<Postgres> + SpelledValue + Clone + Send + 'value,
    {
        let single = match values.as_ref() {
            [] => return SuppliedMembership::Empty,
            [value] => Some(value.clone()),
            [_, _, ..] => None,
        };
        match single {
            Some(value) => SuppliedMembership::Single(self.value(value)),
            None => SuppliedMembership::Several(self.value(values)),
        }
    }
}

/// Whether `operand` is one of the values `membership` supplies: `FALSE` for
/// none, `operand = <value>` for one and `operand = ANY(<array>)` for several,
/// as [`crate::pg_array::is_any_of`] spells it.
#[must_use]
pub fn is_member_of(operand: impl Into<SimpleExpr>, membership: SuppliedMembership) -> SimpleExpr {
    match membership {
        SuppliedMembership::Empty => false_literal(),
        SuppliedMembership::Single(value) => operand.into().eq(value.expr()),
        SuppliedMembership::Several(values) => operand.into().eq(any(values.expr())),
    }
}

/// Whether `operand` is none of the values `membership` supplies: `TRUE` for
/// none, `operand <> <value>` for one and `operand <> ALL(<array>)` for
/// several, as [`crate::pg_array::is_none_of`] spells it.
#[must_use]
pub fn is_not_member_of(operand: impl Into<SimpleExpr>, membership: SuppliedMembership) -> SimpleExpr {
    match membership {
        SuppliedMembership::Empty => true_literal(),
        SuppliedMembership::Single(value) => operand.into().ne(value.expr()),
        SuppliedMembership::Several(values) => operand.into().ne(all(values.expr())),
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        externally_bound::ExternallyBound,
        pg_array::{is_any_of, is_none_of},
        statement_arguments::StatementArguments,
        statement_snapshot::SnapshotStatement,
        supplied_membership::{is_member_of, is_not_member_of},
    };
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, Expr, Query, SelectStatement, Value};

    fn selecting(condition: sea_query::SimpleExpr) -> SelectStatement {
        Query::select().column(Alias::new("k")).from(Alias::new("t")).and_where(condition).take()
    }

    /// A supplied membership spells and binds exactly what the membership
    /// test over the values in the tree does, for every size of list, both
    /// ways round.
    #[test]
    fn a_supplied_membership_reads_as_the_membership_over_its_values() {
        for keys in [Vec::new(), vec![7_i64], vec![7, 9]] {
            let mut arguments = StatementArguments::default();
            let membership = arguments.membership(keys.as_slice());
            let supplied = ExternallyBound::new(selecting(is_member_of(Expr::col(Alias::new("k")), membership)), arguments).snapshot_parts();
            let in_tree = ExternallyBound::new(
                selecting(is_any_of(Expr::col(Alias::new("k")), keys.iter().copied())),
                StatementArguments::default(),
            )
            .snapshot_parts();
            assert_eq!(supplied, in_tree, "{keys:?}");
            let mut arguments = StatementArguments::default();
            let membership = arguments.membership(keys.as_slice());
            let supplied = ExternallyBound::new(selecting(is_not_member_of(Expr::col(Alias::new("k")), membership)), arguments).snapshot_parts();
            let in_tree = ExternallyBound::new(
                selecting(is_none_of(Expr::col(Alias::new("k")), keys.iter().copied())),
                StatementArguments::default(),
            )
            .snapshot_parts();
            assert_eq!(supplied, in_tree, "{keys:?}");
        }
    }

    #[test]
    fn several_values_bind_as_one_array() {
        let keys = [1_i64, 2];
        let mut arguments = StatementArguments::default();
        let membership = arguments.membership(keys.as_slice());
        let (sql, values) = ExternallyBound::new(selecting(is_member_of(Expr::col(Alias::new("k")), membership)), arguments).snapshot_parts();
        assert_eq!(sql, r#"SELECT "k" FROM "t" WHERE "k" = ANY($1)"#);
        assert_eq!(values, vec![Some(Value::from(vec![1_i64, 2]))]);
    }
}
