//! The values one run of a statement is supplied, each named in the
//! statement by its [`Slot`].
//!
//! A value supplied to a run binds in its own encoding, by reference, straight
//! from the column the caller staged it in: no sea-query value is built for it,
//! no expression tree holds it and no renderer copies it. Two kinds of value
//! are supplied, which differ only in where their markers are numbered:
//!
//! - [`StatementArguments::value`], a value numbered where the statement places
//!   it, as a value of the expression tree is, and spelled in a snapshot as the
//!   sea-query value it binds as ([`SpelledValue`]);
//! - [`StatementArguments::external`], a value sea-query has no form for (an
//!   array of a composite type, encoded field for field by the type's own
//!   binary encoding), numbered after every other marker of the statement, in
//!   supply order, and bound only when the statement places it: the server
//!   decodes every argument it is sent, used or not.
//!
//! A value placed at several places of a write is bound at each, as a value of
//! the tree is: a copy at every place but the last, which takes the value
//! itself. A value a statement places once, as every array is, is never
//! copied. An external value is bound once, every place naming its one marker.

use crate::{
    spelled_value::SpelledValue,
    statement_slot::{Slot, SlotNumbering},
};
use sqlx::{Arguments, Encode, Postgres, Type, error::BoxDynError, postgres::PgArguments};
use thiserror::Error;

/// A slot the text of a statement names that its run was supplied no value
/// for.
#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
#[error("the statement names slot {slot}, and its run was supplied {supplied} values")]
pub(crate) struct UnsuppliedSlot {
    /// The slot named.
    slot: usize,
    /// How many values the run was supplied.
    supplied: usize,
}

/// A value bound again after the place its text named as its last.
#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
#[error("the statement binds the value of slot {slot} after its last place")]
pub(crate) struct SlotBoundAfterLast {
    /// The slot bound again.
    slot: usize,
}

/// Whether a place of a slot is the last its text binds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SlotUse {
    /// The text binds the slot again at a later marker.
    Repeated,
    /// The text binds the slot at no later marker.
    Last,
}

/// A value numbered where the statement places it, bound at each of its
/// places.
trait PlacedArgument: Send {
    /// Add a copy of the value as the next argument of `arguments`.
    fn bind_copy(&self, arguments: &mut PgArguments) -> Result<(), BoxDynError>;

    /// Add the value itself as the next argument of `arguments`.
    fn bind(self: Box<Self>, arguments: &mut PgArguments) -> Result<(), BoxDynError>;

    /// The sea-query value the value binds as.
    #[cfg(any(test, feature = "test-support"))]
    fn spelled(&self) -> sea_query::Value;
}

/// A value in an encoding of its own, bound once.
trait ExternalArgument: Send {
    /// Add the value as the next argument of `arguments`.
    fn bind(self: Box<Self>, arguments: &mut PgArguments) -> Result<(), BoxDynError>;
}

/// A value numbered where the statement places it.
struct Placed<T>(T);

impl<'value, T> PlacedArgument for Placed<T>
where
    T: Encode<'value, Postgres> + Type<Postgres> + SpelledValue + Clone + Send + 'value,
{
    fn bind_copy(&self, arguments: &mut PgArguments) -> Result<(), BoxDynError> {
        // clone: the text binds this value again at a later marker, which takes it.
        arguments.add(self.0.clone())
    }

    fn bind(self: Box<Self>, arguments: &mut PgArguments) -> Result<(), BoxDynError> {
        arguments.add(self.0)
    }

    #[cfg(any(test, feature = "test-support"))]
    fn spelled(&self) -> sea_query::Value {
        self.0.spelled()
    }
}

/// A value in an encoding of its own, numbered after the statement's other
/// markers.
struct External<T>(T);

impl<'value, T> ExternalArgument for External<T>
where
    T: Encode<'value, Postgres> + Type<Postgres> + Send + 'value,
{
    fn bind(self: Box<Self>, arguments: &mut PgArguments) -> Result<(), BoxDynError> {
        arguments.add(self.0)
    }
}

/// One value supplied to a run, `None` once bound at its last place.
enum Supplied<'value> {
    /// A value numbered where the statement places it.
    Placed(Option<Box<dyn PlacedArgument + 'value>>),
    /// A value in an encoding of its own.
    External(Option<Box<dyn ExternalArgument + 'value>>),
}

/// The values one run of a statement is supplied, in supply order.
#[derive(Default)]
pub struct StatementArguments<'value> {
    /// One entry per slot, in slot order.
    values: Vec<Supplied<'value>>,
}

impl<'value> StatementArguments<'value> {
    /// Supply `value`, numbered where the statement places it, and return its
    /// slot.
    pub fn value<T>(&mut self, value: T) -> Slot
    where
        T: Encode<'value, Postgres> + Type<Postgres> + SpelledValue + Clone + Send + 'value,
    {
        self.supply(Supplied::Placed(Some(Box::new(Placed(value)))), SlotNumbering::InPlace)
    }

    /// Supply `value` in its own encoding, numbered after the statement's
    /// other markers, and return its slot.
    pub fn external<T>(&mut self, value: T) -> Slot
    where
        T: Encode<'value, Postgres> + Type<Postgres> + Send + 'value,
    {
        self.supply(Supplied::External(Some(Box::new(External(value)))), SlotNumbering::AfterValues)
    }

    /// Supply `value`, numbered as `numbering` says.
    fn supply(&mut self, value: Supplied<'value>, numbering: SlotNumbering) -> Slot {
        self.values.push(value);
        Slot::new(self.values.len() - 1, numbering)
    }

    /// How many values the run is supplied.
    pub(crate) const fn len(&self) -> usize {
        self.values.len()
    }

    /// Add the value of `slot` as the next argument of `arguments`, the value
    /// itself at the last place its text binds it and a copy before.
    pub(crate) fn bind(&mut self, slot: usize, place: SlotUse, arguments: &mut PgArguments) -> Result<(), BoxDynError> {
        let supplied = self.values.len();
        let bound_after_last = SlotBoundAfterLast { slot };
        match (self.values.get_mut(slot), place) {
            (Some(Supplied::Placed(value)), SlotUse::Repeated) => value.as_ref().ok_or(bound_after_last)?.bind_copy(arguments),
            (Some(Supplied::Placed(value)), SlotUse::Last) => value.take().ok_or(bound_after_last)?.bind(arguments),
            (Some(Supplied::External(value)), SlotUse::Repeated | SlotUse::Last) => value.take().ok_or(bound_after_last)?.bind(arguments),
            (None, SlotUse::Repeated | SlotUse::Last) => Err(UnsuppliedSlot { slot, supplied }.into()),
        }
    }

    /// The sea-query value the value of `slot` binds as, `None` for one
    /// sea-query has no form for.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn spelled(&self, slot: usize) -> Option<sea_query::Value> {
        match self.values.get(slot)? {
            Supplied::Placed(value) => value.as_ref().map(|value| value.spelled()),
            Supplied::External(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        spelled_value::SpelledValue,
        statement_arguments::{SlotUse, StatementArguments},
        value_binding::bind_value,
    };
    use pretty_assertions::assert_eq;
    use sea_query::prelude::{DateTime, Utc, Uuid};
    use sqlx::{Encode, Postgres, Type, postgres::PgArguments};

    /// Assert that `value` binds as the sea-query value it is spelled as binds:
    /// each bound alone, their arguments carry the same type and the same
    /// bytes.
    fn agrees<T>(value: T)
    where
        T: Encode<'static, Postgres> + Type<Postgres> + SpelledValue + Clone + Send + 'static,
    {
        let mut supplied = StatementArguments::default();
        let slot = supplied.value(value);
        let spelled = supplied.spelled(slot.index()).expect("a spelled value");
        let mut direct = PgArguments::default();
        supplied.bind(slot.index(), SlotUse::Last, &mut direct).expect("a bindable value");
        let mut through_value = PgArguments::default();
        bind_value(&mut through_value, spelled).expect("a bindable sea-query value");
        assert_eq!(format!("{direct:?}"), format!("{through_value:?}"));
    }

    #[test]
    fn every_supplied_type_binds_as_the_value_it_is_spelled_as() {
        agrees(true);
        agrees(7_i16);
        agrees(7_i32);
        agrees(7_i64);
        agrees(0.5_f64);
        agrees("urn:a");
        agrees("urn:a".to_owned());
        agrees(DateTime::<Utc>::UNIX_EPOCH);
        agrees(Uuid::nil());
        agrees(Some(7_i64));
        agrees(Option::<&str>::None);
        agrees(vec![Some("a"), None]);
        agrees(vec!["a", "b"]);
        agrees(vec![Some(1_i64), None]);
        agrees(vec![1_i32]);
        agrees(vec![Some(2_i16)]);
        agrees(vec![Some(true), None]);
        agrees(vec![Some(DateTime::<Utc>::UNIX_EPOCH), None]);
        let bytes: &[u8] = &[1, 2];
        agrees(bytes);
        agrees(vec![Some(bytes), None]);
    }

    #[test]
    fn a_slot_no_value_was_supplied_for_is_refused() {
        let mut supplied = StatementArguments::default();
        let refusal = supplied.bind(2, SlotUse::Last, &mut PgArguments::default()).expect_err("an unsupplied slot");
        assert_eq!(refusal.to_string(), "the statement names slot 2, and its run was supplied 0 values");
    }
}
