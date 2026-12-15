//! The sea-query value a value a statement is run with binds as, so a snapshot
//! spells it as it spells a value of the expression tree.
//!
//! A value supplied to a run binds in its own encoding, straight from the
//! column it was staged in, and never passes through a sea-query value. A
//! snapshot still names the type and spells the literal of every marker, so
//! each such value has the sea-query value it binds as: the same variant, so a
//! snapshot taken before a value moved out of the tree reads the same after.
//! An array is a `Vec` or a slice of its elements, each element a value or its
//! typed `NULL`, and a value borrowed is spelled as the value it borrows.

use sea_query::{
    ArrayType,
    Value,
    prelude::{DateTime, Utc, Uuid},
};

/// A value a statement is run with, spelled as the sea-query value it binds
/// as.
pub trait SpelledValue {
    /// The sea-query value this value binds as.
    fn spelled(&self) -> Value;
}

/// A value that may stand as an element of an array a statement is run with.
pub trait SpelledElement: SpelledValue {
    /// The element type tag of an array of such values.
    fn array_type() -> ArrayType;

    /// The `NULL` of this value's type.
    fn null() -> Value;
}

/// Spell each scalar as the sea-query variant it binds as, and as an array
/// element of that variant.
macro_rules! spelled_scalars {
    ($($scalar:ty => $variant:ident, |$value:ident| $spelled:expr;)+) => {
        $(
            impl SpelledValue for $scalar {
                fn spelled(&self) -> Value {
                    let $value = self;
                    Value::$variant(Some($spelled))
                }
            }

            impl SpelledElement for $scalar {
                fn array_type() -> ArrayType {
                    ArrayType::$variant
                }

                fn null() -> Value {
                    Value::$variant(None)
                }
            }
        )+
    };
}

spelled_scalars! {
    bool => Bool, |value| *value;
    i16 => SmallInt, |value| *value;
    i32 => Int, |value| *value;
    i64 => BigInt, |value| *value;
    f64 => Double, |value| *value;
    String => String, |value| value.clone();
    &str => String, |value| (*value).to_owned();
    DateTime<Utc> => ChronoDateTimeUtc, |value| *value;
    Uuid => Uuid, |value| *value;
    &[u8] => Bytes, |value| value.to_vec();
    Vec<u8> => Bytes, |value| value.clone();
}

impl<T: SpelledElement> SpelledValue for Option<T> {
    fn spelled(&self) -> Value {
        self.as_ref().map_or_else(T::null, SpelledValue::spelled)
    }
}

impl<T: SpelledElement> SpelledElement for Option<T> {
    fn array_type() -> ArrayType {
        T::array_type()
    }

    fn null() -> Value {
        T::null()
    }
}

impl<T: SpelledElement> SpelledValue for [T] {
    fn spelled(&self) -> Value {
        Value::Array(T::array_type(), Some(Box::new(self.iter().map(SpelledValue::spelled).collect())))
    }
}

impl<T: SpelledElement> SpelledValue for Vec<T> {
    fn spelled(&self) -> Value {
        self.as_slice().spelled()
    }
}

impl<T: SpelledValue + ?Sized> SpelledValue for &T {
    fn spelled(&self) -> Value {
        (**self).spelled()
    }
}

#[cfg(test)]
mod tests {
    use crate::spelled_value::SpelledValue;
    use pretty_assertions::assert_eq;
    use sea_query::{
        ArrayType,
        Value,
        prelude::{DateTime, Utc},
    };

    #[test]
    fn a_scalar_is_spelled_as_the_variant_it_binds_as() {
        assert_eq!(7_i64.spelled(), Value::BigInt(Some(7)));
        assert_eq!("urn:a".spelled(), Value::String(Some("urn:a".to_owned())));
        assert_eq!(
            DateTime::<Utc>::UNIX_EPOCH.spelled(),
            Value::ChronoDateTimeUtc(Some(DateTime::<Utc>::UNIX_EPOCH))
        );
        assert_eq!(Option::<i32>::None.spelled(), Value::Int(None));
    }

    #[test]
    fn an_array_holds_each_element_or_its_typed_null() {
        assert_eq!(
            vec![Some("a"), None].spelled(),
            Value::Array(
                ArrayType::String,
                Some(Box::new(vec![Value::String(Some("a".to_owned())), Value::String(None)]))
            )
        );
        let bytes: &[u8] = &[1, 2];
        assert_eq!(
            vec![Some(bytes), None].spelled(),
            Value::Array(ArrayType::Bytes, Some(Box::new(vec![Value::Bytes(Some(vec![1, 2])), Value::Bytes(None)])))
        );
    }
}
