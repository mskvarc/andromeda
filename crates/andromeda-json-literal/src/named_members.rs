//! Finding the members of one object by name in one pass over it.
//!
//! The members are read in written order and compared with the names asked
//! for as they are read, a name written with an escape included, so nothing
//! is collected and no name is copied. Every value is passed over with the
//! same check that reading it as a piece applies, so text that is no JSON
//! object finds nothing, wherever it stops being one.

use crate::piece::JsonPiece;
use serde::de::{DeserializeSeed, Deserializer, Error as DeserializeError, IgnoredAny, MapAccess, Visitor};
use std::fmt;

/// Reads the members of one object of `text`, keeping for each of `names` the
/// value of the last member so named as a piece of `text`.
pub(crate) struct NamedMembers<'a, 'n, const N: usize> {
    /// The text the reader reads.
    text: &'a str,
    /// The names asked for.
    names: [&'n str; N],
}

impl<'a, 'n, const N: usize> NamedMembers<'a, 'n, N> {
    /// A reader keeping the members of an object of `text` named `names`.
    pub(crate) const fn new(text: &'a str, names: [&'n str; N]) -> NamedMembers<'a, 'n, N> {
        NamedMembers { text, names }
    }
}

impl<'a, const N: usize> Visitor<'a> for NamedMembers<'a, '_, N> {
    type Value = [Option<JsonPiece<'a>>; N];

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON object")
    }

    fn visit_map<A: MapAccess<'a>>(self, mut map: A) -> Result<[Option<JsonPiece<'a>>; N], A::Error> {
        let mut found = [None; N];
        while let Some(named) = map.next_key_seed(NameAmong(&self.names))? {
            match named.and_then(|index| found.get_mut(index)) {
                Some(slot) => *slot = Some(map.next_value_seed(JsonPiece::seed(self.text))?),
                None => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(found)
    }
}

/// Reads one member name as the index of the first of the names it is equal
/// to, `None` when it is none of them.
struct NameAmong<'s, 'n>(&'s [&'n str]);

impl NameAmong<'_, '_> {
    /// The index of the first name `name` is equal to.
    fn position(&self, name: &str) -> Option<usize> {
        self.0.iter().position(|asked| *asked == name)
    }
}

impl<'de> DeserializeSeed<'de> for NameAmong<'_, '_> {
    type Value = Option<usize>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Option<usize>, D::Error> {
        deserializer.deserialize_str(self)
    }
}

impl Visitor<'_> for NameAmong<'_, '_> {
    type Value = Option<usize>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a member name")
    }

    fn visit_str<E: DeserializeError>(self, name: &str) -> Result<Option<usize>, E> {
        Ok(self.position(name))
    }
}
