//! The children of a compacted node: the elements of an array in order and
//! the members of an object in the order of their names, each handed over one
//! at a time to a walk of the node and to a visitor decoding it, and the
//! variant an object of one member names (as `serde_json` reads an externally
//! tagged variant). A visitor that stops before the last child is refused, as
//! `serde_json`'s reader refuses text left in an array or object.

use crate::{
    compacted::{Compacted, CompactedMember, CompactedObject},
    compacted_deserializer::{CompactedDeserializer, NameDeserializer},
    compacted_key::CompactedKey,
};
use andromeda_ngsi_ld_representation::compact_node::{WalkedChildren, compact_member_name::CompactMemberName};
use serde::{
    Deserialize,
    de::{DeserializeSeed, Deserializer, EnumAccess, Error as DeserializeError, MapAccess, SeqAccess, VariantAccess, Visitor},
};
use serde_json::Error as JsonError;
use std::{borrow::Cow, slice::Iter};
use thiserror::Error;

/// A member value asked for before the member's name.
#[derive(Debug, Error)]
#[error("a member value was asked for before its name")]
struct ValueBeforeName;

/// Visit the elements of `items` with `visitor`, refusing elements it leaves.
pub(crate) fn visit_elements<'n, V: Visitor<'n>>(items: &'n [Compacted<'_>], visitor: V) -> Result<V::Value, JsonError> {
    let mut elements = CompactedElements::new(items);
    let value = visitor.visit_seq(&mut elements)?;
    match elements.items.len() {
        0 => Ok(value),
        _ => Err(JsonError::invalid_length(items.len(), &"fewer elements in the array")),
    }
}

/// Visit the members of `members` with `visitor`, refusing members it leaves.
pub(crate) fn visit_members<'n, V: Visitor<'n>>(members: &'n CompactedObject<'_>, visitor: V) -> Result<V::Value, JsonError> {
    let mut entries = CompactedMembers::new(members);
    let value = visitor.visit_map(&mut entries)?;
    match entries.members.len() {
        0 => Ok(value),
        _ => Err(JsonError::invalid_length(members.len(), &"fewer members in the object")),
    }
}

/// The elements of an array node, handed over in order.
#[derive(Debug)]
pub(crate) struct CompactedElements<'n, 'a> {
    /// The elements not handed over yet.
    items: Iter<'n, Compacted<'a>>,
}

impl<'n, 'a> CompactedElements<'n, 'a> {
    /// The elements of `items`, none handed over yet.
    pub(crate) fn new(items: &'n [Compacted<'a>]) -> CompactedElements<'n, 'a> {
        CompactedElements { items: items.iter() }
    }
}

impl<'n, 'a> Iterator for CompactedElements<'n, 'a> {
    type Item = &'n Compacted<'a>;

    fn next(&mut self) -> Option<&'n Compacted<'a>> {
        self.items.next()
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.items.size_hint()
    }
}

impl WalkedChildren for CompactedElements<'_, '_> {}

impl<'n> SeqAccess<'n> for CompactedElements<'n, '_> {
    type Error = JsonError;

    fn next_element_seed<T: DeserializeSeed<'n>>(&mut self, seed: T) -> Result<Option<T::Value>, JsonError> {
        self.items.next().map(|item| seed.deserialize(CompactedDeserializer(item))).transpose()
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.items.len())
    }
}

/// The members of an object node, handed over in the order of their names,
/// each name borrowed from the tree.
#[derive(Debug)]
pub(crate) struct CompactedMembers<'n, 'a> {
    /// The members not handed over yet.
    members: Iter<'n, CompactedMember<'a>>,
    /// The value of the member whose name a visitor was handed last, which a
    /// walk never sets.
    value: Option<&'n Compacted<'a>>,
}

impl<'n, 'a> CompactedMembers<'n, 'a> {
    /// The members of `members`, none handed over yet.
    pub(crate) fn new(members: &'n CompactedObject<'a>) -> CompactedMembers<'n, 'a> {
        CompactedMembers {
            members: members.iter(),
            value: None,
        }
    }
}

impl<'n, 'a> Iterator for CompactedMembers<'n, 'a> {
    type Item = (CompactMemberName<'n>, &'n Compacted<'a>);

    fn next(&mut self) -> Option<(CompactMemberName<'n>, &'n Compacted<'a>)> {
        self.members.next().map(|(key, value)| (compact_member_name(key), value))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.members.size_hint()
    }
}

impl WalkedChildren for CompactedMembers<'_, '_> {}

impl<'n> MapAccess<'n> for CompactedMembers<'n, '_> {
    type Error = JsonError;

    fn next_key_seed<K: DeserializeSeed<'n>>(&mut self, seed: K) -> Result<Option<K::Value>, JsonError> {
        let Some((name, value)) = self.members.next() else {
            return Ok(None);
        };
        self.value = Some(value);
        seed.deserialize(NameDeserializer(name)).map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'n>>(&mut self, seed: V) -> Result<V::Value, JsonError> {
        match self.value.take() {
            Some(value) => seed.deserialize(CompactedDeserializer(value)),
            None => Err(JsonError::custom(ValueBeforeName)),
        }
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.members.len())
    }
}

/// The name of the member under `key`: the attribute name the walk checked
/// the key as, or its text.
fn compact_member_name(key: &CompactedKey) -> CompactMemberName<'_> {
    match key.name() {
        Some(name) => CompactMemberName::Checked(name),
        None => CompactMemberName::Written(Cow::Borrowed(key)),
    }
}

/// The variant an object of one member names, and its content.
pub(crate) struct Variant<'n, 'a> {
    /// The variant's name.
    pub(crate) name: &'n str,
    /// The variant's content.
    pub(crate) content: CompactedDeserializer<'n, 'a>,
}

impl<'n, 'a> EnumAccess<'n> for Variant<'n, 'a> {
    type Error = JsonError;
    type Variant = CompactedDeserializer<'n, 'a>;

    fn variant_seed<V: DeserializeSeed<'n>>(self, seed: V) -> Result<(V::Value, CompactedDeserializer<'n, 'a>), JsonError> {
        seed.deserialize(NameDeserializer(self.name)).map(|variant| (variant, self.content))
    }
}

impl<'n> VariantAccess<'n> for CompactedDeserializer<'n, '_> {
    type Error = JsonError;

    fn unit_variant(self) -> Result<(), JsonError> {
        Deserialize::deserialize(self)
    }

    fn newtype_variant_seed<T: DeserializeSeed<'n>>(self, seed: T) -> Result<T::Value, JsonError> {
        seed.deserialize(self)
    }

    fn tuple_variant<V: Visitor<'n>>(self, _len: usize, visitor: V) -> Result<V::Value, JsonError> {
        self.deserialize_seq(visitor)
    }

    fn struct_variant<V: Visitor<'n>>(self, fields: &'static [&'static str], visitor: V) -> Result<V::Value, JsonError> {
        self.deserialize_struct("", fields, visitor)
    }
}
