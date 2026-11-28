//! When two values a statement binds are one parameter: when the driver
//! sends both as the same type and the same bytes.
//!
//! A read places one value at many places: an operand in each arm of its
//! comparison and each branch of a gated page that reads it, an attribute key
//! in every probe of the attribute. Bound at each place, the value reaches
//! PostgreSQL once per place, each received and converted on its own when
//! the statement is bound. A value identical to one bound before names that
//! value's marker instead.
//!
//! Identity is strict, so sharing a marker never changes what a parameter
//! holds. The variant is kept, so an `int4` and an `int8` of one number stay
//! two parameters. A float is compared by its bits, so `0.0` and `-0.0` stay
//! two, and a decimal by its digits and its scale, so `107` and `107.0`,
//! which `numeric` keeps apart, stay two. An array is a set a request or a
//! write carries, whose comparison costs its length, and an enum or an
//! instant in a zone other than UTC never binds, so none of them shares a
//! marker.

use sea_query::{
    Value,
    prelude::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Utc, Uuid, bigdecimal::num_bigint},
};
use std::borrow::Cow;

/// What a bound value binds as, borrowed from it: two values with one
/// identity are sent as one parameter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BindingIdentity<'v> {
    /// A boolean, `NULL` the only one left to bind once the text holds the
    /// others.
    Bool(Option<bool>),
    /// A signed 8-bit integer.
    TinyInt(Option<i8>),
    /// A signed 16-bit integer.
    SmallInt(Option<i16>),
    /// A signed 32-bit integer.
    Int(Option<i32>),
    /// A signed 64-bit integer.
    BigInt(Option<i64>),
    /// An unsigned 8-bit integer.
    TinyUnsigned(Option<u8>),
    /// An unsigned 16-bit integer.
    SmallUnsigned(Option<u16>),
    /// An unsigned 32-bit integer.
    Unsigned(Option<u32>),
    /// An unsigned 64-bit integer.
    BigUnsigned(Option<u64>),
    /// The bits of a single precision float.
    Float(Option<u32>),
    /// The bits of a double precision float.
    Double(Option<u64>),
    /// A text.
    String(Option<&'v str>),
    /// A single character.
    Char(Option<char>),
    /// A binary string.
    Bytes(Option<&'v [u8]>),
    /// A calendar date.
    ChronoDate(Option<NaiveDate>),
    /// A time of day.
    ChronoTime(Option<NaiveTime>),
    /// A timestamp without time zone.
    ChronoDateTime(Option<NaiveDateTime>),
    /// An instant held in UTC.
    ChronoDateTimeUtc(Option<DateTime<Utc>>),
    /// A universally unique identifier.
    Uuid(Option<Uuid>),
    /// The unscaled digits and the scale of a decimal.
    BigDecimal(Option<(Cow<'v, num_bigint::BigInt>, i64)>),
}

impl<'v> BindingIdentity<'v> {
    /// The identity of `value`, `None` for a value bound at each of its
    /// places: an array, an enum, or an instant in a zone other than UTC.
    pub(crate) fn of(value: &'v Value) -> Option<BindingIdentity<'v>> {
        match value {
            Value::Bool(value) => Some(BindingIdentity::Bool(*value)),
            Value::TinyInt(value) => Some(BindingIdentity::TinyInt(*value)),
            Value::SmallInt(value) => Some(BindingIdentity::SmallInt(*value)),
            Value::Int(value) => Some(BindingIdentity::Int(*value)),
            Value::BigInt(value) => Some(BindingIdentity::BigInt(*value)),
            Value::TinyUnsigned(value) => Some(BindingIdentity::TinyUnsigned(*value)),
            Value::SmallUnsigned(value) => Some(BindingIdentity::SmallUnsigned(*value)),
            Value::Unsigned(value) => Some(BindingIdentity::Unsigned(*value)),
            Value::BigUnsigned(value) => Some(BindingIdentity::BigUnsigned(*value)),
            Value::Float(value) => Some(BindingIdentity::Float(value.map(f32::to_bits))),
            Value::Double(value) => Some(BindingIdentity::Double(value.map(f64::to_bits))),
            Value::String(value) => Some(BindingIdentity::String(value.as_deref())),
            Value::Char(value) => Some(BindingIdentity::Char(*value)),
            Value::Bytes(value) => Some(BindingIdentity::Bytes(value.as_deref())),
            Value::ChronoDate(value) => Some(BindingIdentity::ChronoDate(*value)),
            Value::ChronoTime(value) => Some(BindingIdentity::ChronoTime(*value)),
            Value::ChronoDateTime(value) => Some(BindingIdentity::ChronoDateTime(*value)),
            Value::ChronoDateTimeUtc(value) => Some(BindingIdentity::ChronoDateTimeUtc(*value)),
            Value::Uuid(value) => Some(BindingIdentity::Uuid(*value)),
            Value::BigDecimal(value) => Some(BindingIdentity::BigDecimal(value.as_deref().map(|decimal| decimal.as_bigint_and_scale()))),
            Value::Array(..) | Value::Enum(_) | Value::ChronoDateTimeLocal(_) | Value::ChronoDateTimeWithTimeZone(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::binding_identity::BindingIdentity;
    use pretty_assertions::assert_eq;
    use sea_query::{
        ArrayType,
        Value,
        prelude::{BigDecimal, DateTime, Utc},
    };
    use std::str::FromStr;

    /// Whether `left` and `right` are sent as one parameter.
    fn shared(left: &Value, right: &Value) -> Option<bool> {
        Some(BindingIdentity::of(left)? == BindingIdentity::of(right)?)
    }

    fn decimal(text: &str) -> Value {
        Value::BigDecimal(Some(Box::new(BigDecimal::from_str(text).expect("a decimal"))))
    }

    #[test]
    fn identical_values_of_one_type_are_one_parameter() {
        for value in [
            Value::Int(Some(14)),
            Value::String(Some("urn:ngsi-ld:GtfsTrip:1".to_owned())),
            Value::BigUnsigned(Some(1000)),
            Value::Double(Some(0.5)),
            Value::String(None),
            Value::Bool(None),
            decimal("107"),
            Value::ChronoDateTimeUtc(Some(DateTime::<Utc>::UNIX_EPOCH)),
        ] {
            assert_eq!(shared(&value, &value.clone()), Some(true), "{value:?}");
        }
    }

    #[test]
    fn one_number_bound_as_two_types_is_two_parameters() {
        assert_eq!(shared(&Value::Int(Some(14)), &Value::BigInt(Some(14))), Some(false));
        assert_eq!(shared(&Value::TinyInt(Some(1)), &Value::SmallInt(Some(1))), Some(false));
        assert_eq!(shared(&Value::Int(None), &Value::String(None)), Some(false));
    }

    #[test]
    fn a_float_and_its_negative_zero_are_two_parameters() {
        assert_eq!(shared(&Value::Double(Some(0.0)), &Value::Double(Some(-0.0))), Some(false));
        assert_eq!(shared(&Value::Float(Some(0.0)), &Value::Float(Some(-0.0))), Some(false));
    }

    #[test]
    fn a_decimal_of_another_scale_is_another_parameter() {
        assert_eq!(shared(&decimal("107"), &decimal("107.0")), Some(false));
        assert_eq!(shared(&decimal("107.0"), &decimal("107.0")), Some(true));
    }

    #[test]
    fn an_array_an_enum_or_a_zoned_instant_shares_no_parameter() {
        let array = Value::Array(ArrayType::String, Some(Box::new(vec![Value::String(Some("a".to_owned()))])));
        assert_eq!(BindingIdentity::of(&array), None);
        assert_eq!(BindingIdentity::of(&Value::ChronoDateTimeLocal(None)), None);
        assert_eq!(BindingIdentity::of(&Value::ChronoDateTimeWithTimeZone(None)), None);
    }
}
