//! Reading a text that does not outlive the decoding it feeds.
//!
//! A member the decoding reads from somewhere other than the body (the value
//! the JSON-LD processor read a member as, kept in the holding; a value copied
//! out of the body because the reader lent it only for one call) lives shorter
//! than the borrow a decoding of the body may take. The JSON reader lends every
//! string it can from the text it reads, so its strings are handed over here
//! for the call only, as copies a decoding takes if it keeps them, and the
//! reader then serves a decoding of any lifetime.

use serde::de::{DeserializeSeed, Deserializer, EnumAccess, Error as DeserializeError, MapAccess, SeqAccess, VariantAccess, Visitor};
use std::{fmt, marker::PhantomData};

/// A deserializer over a text that lives `'x`, serving a decoding of any
/// lifetime by lending nothing.
pub(crate) struct UnlentText<'x, D> {
    /// The deserializer as written.
    inner: D,
    /// The lifetime of the text it reads.
    text: PhantomData<&'x ()>,
}

impl<'x, D: Deserializer<'x>> UnlentText<'x, D> {
    /// Read what `inner` delivers without lending any of its text.
    pub(crate) const fn new(inner: D) -> UnlentText<'x, D> {
        UnlentText { inner, text: PhantomData }
    }
}

/// A visitor of the text, handing every string and byte slice to `visitor`
/// for the call only.
struct UnlentVisitor<'x, 'de, V> {
    /// The visitor of the decoding.
    visitor: V,
    /// The lifetimes of the text read and of the decoding.
    lifetimes: PhantomData<(&'x (), &'de ())>,
}

impl<'de, V: Visitor<'de>> UnlentVisitor<'_, 'de, V> {
    /// Hand what is read on to `visitor`.
    const fn new<'x>(visitor: V) -> UnlentVisitor<'x, 'de, V> {
        UnlentVisitor {
            visitor,
            lifetimes: PhantomData,
        }
    }
}

/// A seed of the decoding, reading one value of the text without lending.
struct UnlentSeed<'de, S> {
    /// The seed of the decoding.
    seed: S,
    /// The lifetime of the decoding.
    decoding: PhantomData<&'de ()>,
}

impl<'de, S: DeserializeSeed<'de>> UnlentSeed<'de, S> {
    /// Read one value for `seed`.
    const fn new(seed: S) -> UnlentSeed<'de, S> {
        UnlentSeed { seed, decoding: PhantomData }
    }
}

/// Accesses of the text's arrays, objects and variants, handing their values
/// over without lending.
struct UnlentAccess<'x, A> {
    /// The access as written.
    inner: A,
    /// The lifetime of the text it reads.
    text: PhantomData<&'x ()>,
}

impl<'x, A> UnlentAccess<'x, A> {
    /// Read what `inner` hands over without lending.
    const fn new(inner: A) -> UnlentAccess<'x, A> {
        UnlentAccess { inner, text: PhantomData }
    }
}

/// Implements the `Deserializer` methods that take only a visitor.
macro_rules! forward_unlent {
    ($($method:ident),+ $(,)?) => {
        $(
            fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, D::Error> {
                self.inner.$method(UnlentVisitor::new(visitor))
            }
        )+
    };
}

impl<'de, 'x, D: Deserializer<'x>> Deserializer<'de> for UnlentText<'x, D> {
    type Error = D::Error;

    forward_unlent!(
        deserialize_any,
        deserialize_bool,
        deserialize_i8,
        deserialize_i16,
        deserialize_i32,
        deserialize_i64,
        deserialize_i128,
        deserialize_u8,
        deserialize_u16,
        deserialize_u32,
        deserialize_u64,
        deserialize_u128,
        deserialize_f32,
        deserialize_f64,
        deserialize_char,
        deserialize_str,
        deserialize_string,
        deserialize_bytes,
        deserialize_byte_buf,
        deserialize_option,
        deserialize_unit,
        deserialize_seq,
        deserialize_map,
        deserialize_identifier,
        deserialize_ignored_any,
    );

    fn deserialize_unit_struct<V: Visitor<'de>>(self, name: &'static str, visitor: V) -> Result<V::Value, D::Error> {
        self.inner.deserialize_unit_struct(name, UnlentVisitor::new(visitor))
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(self, name: &'static str, visitor: V) -> Result<V::Value, D::Error> {
        self.inner.deserialize_newtype_struct(name, UnlentVisitor::new(visitor))
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, len: usize, visitor: V) -> Result<V::Value, D::Error> {
        self.inner.deserialize_tuple(len, UnlentVisitor::new(visitor))
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(self, name: &'static str, len: usize, visitor: V) -> Result<V::Value, D::Error> {
        self.inner.deserialize_tuple_struct(name, len, UnlentVisitor::new(visitor))
    }

    fn deserialize_struct<V: Visitor<'de>>(self, name: &'static str, fields: &'static [&'static str], visitor: V) -> Result<V::Value, D::Error> {
        self.inner.deserialize_struct(name, fields, UnlentVisitor::new(visitor))
    }

    fn deserialize_enum<V: Visitor<'de>>(self, name: &'static str, variants: &'static [&'static str], visitor: V) -> Result<V::Value, D::Error> {
        self.inner.deserialize_enum(name, variants, UnlentVisitor::new(visitor))
    }

    fn is_human_readable(&self) -> bool {
        self.inner.is_human_readable()
    }
}

/// Implements the `Visitor` methods that hand over a value lending nothing.
macro_rules! forward_owned_value {
    ($($method:ident($value:ty)),+ $(,)?) => {
        $(
            fn $method<E: DeserializeError>(self, value: $value) -> Result<V::Value, E> {
                self.visitor.$method(value)
            }
        )+
    };
}

impl<'x, 'de, V: Visitor<'de>> Visitor<'x> for UnlentVisitor<'x, 'de, V> {
    type Value = V::Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.visitor.expecting(formatter)
    }

    forward_owned_value!(
        visit_bool(bool),
        visit_i8(i8),
        visit_i16(i16),
        visit_i32(i32),
        visit_i64(i64),
        visit_i128(i128),
        visit_u8(u8),
        visit_u16(u16),
        visit_u32(u32),
        visit_u64(u64),
        visit_u128(u128),
        visit_f32(f32),
        visit_f64(f64),
        visit_char(char),
        visit_str(&str),
        visit_string(String),
        visit_bytes(&[u8]),
        visit_byte_buf(Vec<u8>),
    );

    fn visit_borrowed_str<E: DeserializeError>(self, text: &'x str) -> Result<V::Value, E> {
        self.visitor.visit_str(text)
    }

    fn visit_borrowed_bytes<E: DeserializeError>(self, bytes: &'x [u8]) -> Result<V::Value, E> {
        self.visitor.visit_bytes(bytes)
    }

    fn visit_none<E: DeserializeError>(self) -> Result<V::Value, E> {
        self.visitor.visit_none()
    }

    fn visit_unit<E: DeserializeError>(self) -> Result<V::Value, E> {
        self.visitor.visit_unit()
    }

    fn visit_some<D: Deserializer<'x>>(self, deserializer: D) -> Result<V::Value, D::Error> {
        self.visitor.visit_some(UnlentText::new(deserializer))
    }

    fn visit_newtype_struct<D: Deserializer<'x>>(self, deserializer: D) -> Result<V::Value, D::Error> {
        self.visitor.visit_newtype_struct(UnlentText::new(deserializer))
    }

    fn visit_seq<A: SeqAccess<'x>>(self, elements: A) -> Result<V::Value, A::Error> {
        self.visitor.visit_seq(UnlentAccess::new(elements))
    }

    fn visit_map<A: MapAccess<'x>>(self, members: A) -> Result<V::Value, A::Error> {
        self.visitor.visit_map(UnlentAccess::new(members))
    }

    fn visit_enum<A: EnumAccess<'x>>(self, data: A) -> Result<V::Value, A::Error> {
        self.visitor.visit_enum(UnlentAccess::new(data))
    }
}

impl<'x, 'de, S: DeserializeSeed<'de>> DeserializeSeed<'x> for UnlentSeed<'de, S> {
    type Value = S::Value;

    fn deserialize<D: Deserializer<'x>>(self, deserializer: D) -> Result<S::Value, D::Error> {
        self.seed.deserialize(UnlentText::new(deserializer))
    }
}

impl<'de, 'x, A: SeqAccess<'x>> SeqAccess<'de> for UnlentAccess<'x, A> {
    type Error = A::Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>, A::Error> {
        self.inner.next_element_seed(UnlentSeed::new(seed))
    }

    fn size_hint(&self) -> Option<usize> {
        self.inner.size_hint()
    }
}

impl<'de, 'x, A: MapAccess<'x>> MapAccess<'de> for UnlentAccess<'x, A> {
    type Error = A::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, A::Error> {
        self.inner.next_key_seed(UnlentSeed::new(seed))
    }

    fn next_value_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<T::Value, A::Error> {
        self.inner.next_value_seed(UnlentSeed::new(seed))
    }

    fn size_hint(&self) -> Option<usize> {
        self.inner.size_hint()
    }
}

impl<'de, 'x, A: EnumAccess<'x>> EnumAccess<'de> for UnlentAccess<'x, A> {
    type Error = A::Error;
    type Variant = UnlentAccess<'x, A::Variant>;

    fn variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<(T::Value, UnlentAccess<'x, A::Variant>), A::Error> {
        self.inner
            .variant_seed(UnlentSeed::new(seed))
            .map(|(variant, content)| (variant, UnlentAccess::new(content)))
    }
}

impl<'de, 'x, A: VariantAccess<'x>> VariantAccess<'de> for UnlentAccess<'x, A> {
    type Error = A::Error;

    fn unit_variant(self) -> Result<(), A::Error> {
        self.inner.unit_variant()
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value, A::Error> {
        self.inner.newtype_variant_seed(UnlentSeed::new(seed))
    }

    fn tuple_variant<V: Visitor<'de>>(self, len: usize, visitor: V) -> Result<V::Value, A::Error> {
        self.inner.tuple_variant(len, UnlentVisitor::new(visitor))
    }

    fn struct_variant<V: Visitor<'de>>(self, fields: &'static [&'static str], visitor: V) -> Result<V::Value, A::Error> {
        self.inner.struct_variant(fields, UnlentVisitor::new(visitor))
    }
}

#[cfg(test)]
mod tests {
    use crate::aliased_deserializer::unlent_text::UnlentText;
    use serde::Deserialize;
    use std::{borrow::Cow, collections::BTreeMap};

    /// What a decoding keeps of a text it may borrow from.
    #[derive(Debug, PartialEq, Eq, Deserialize)]
    struct Kept<'a> {
        /// A string the decoding would borrow if it could.
        #[serde(borrow)]
        name: Cow<'a, str>,
        /// Nested members.
        members: BTreeMap<String, Vec<u8>>,
        /// A variant.
        kind: Kind,
    }

    /// A variant of each shape.
    #[derive(Debug, PartialEq, Eq, Deserialize)]
    enum Kind {
        /// A unit variant.
        Plain,
        /// A struct variant.
        Shaped {
            /// Its one field.
            sides: u8,
        },
    }

    #[test]
    fn a_text_shorter_lived_than_the_decoding_is_read_into_copies() {
        let read: Kept<'static> = {
            let text = String::from(r#"{"name":"x","members":{"a":[1,2]},"kind":{"Shaped":{"sides":3}}}"#);
            let mut reader = sonic_rs::Deserializer::from_str(&text);
            Kept::deserialize(UnlentText::new(&mut reader)).expect("a decoding")
        };
        assert!(matches!(read.name, Cow::Owned(_)));
        pretty_assertions::assert_eq!(
            read,
            Kept {
                name: Cow::Borrowed("x"),
                members: BTreeMap::from([("a".to_owned(), vec![1, 2])]),
                kind: Kind::Shaped { sides: 3 },
            }
        );
        let plain: Kind = Kind::deserialize(UnlentText::new(&mut sonic_rs::Deserializer::from_str(r#""Plain""#))).expect("a unit variant");
        pretty_assertions::assert_eq!(plain, Kind::Plain);
    }
}
